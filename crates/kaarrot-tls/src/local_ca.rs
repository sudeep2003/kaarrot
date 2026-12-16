use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{anyhow, Context, Result};
use sqlx::SqlitePool;
use time::{Duration, OffsetDateTime};
use tokio::sync::Mutex;

use kaarrot_core::domain::CA_COMMON_NAME;
use kaarrot_db::sqlite::settings;
use kaarrot_platform::ctx::Ctx;
use kaarrot_platform::{ActiveTrustStore, CaFingerprint, HelperInvocation, TrustStore as _};
use kaarrot_vhost::elevate;

use crate::issue::{CertAuthority, Validity};
use crate::CertPair;

const TRUSTED_KEY: &str = "local_ca_trusted";

const CA_LIFETIME: Duration = Duration::days(3650);

const LEAF_LIFETIME: Duration = Duration::days(820);

const BACKDATE: Duration = Duration::days(1);

const ISSUER_FILE: &str = "issuer.sha256";

pub struct CertManager {
    ca: Mutex<Option<Arc<CertAuthority>>>,
    trusted_recorded: Mutex<bool>,
}

impl Default for CertManager {
    fn default() -> Self {
        Self::new()
    }
}

impl CertManager {
    #[must_use]
    pub fn new() -> Self {
        Self {
            ca: Mutex::new(None),
            trusted_recorded: Mutex::new(false),
        }
    }

    pub async fn hydrate_from_settings(&self, db: &SqlitePool) -> Result<()> {
        if settings::get(db, TRUSTED_KEY).await?.as_deref() == Some("true") {
            *self.trusted_recorded.lock().await = true;
        }
        Ok(())
    }

    pub async fn root_ca_installed(&self) -> bool {
        *self.trusted_recorded.lock().await
    }

    pub async fn load_or_create(&self, ctx: &Ctx) -> Result<Arc<CertAuthority>> {
        let mut slot = self.ca.lock().await;
        if let Some(ca) = slot.as_ref() {
            return Ok(Arc::clone(ca));
        }
        let (cert_path, key_path) = ca_paths(ctx)?;
        let ca = match (
            read_optional(&cert_path).await?,
            read_optional(&key_path).await?,
        ) {
            (Some(cert), Some(key)) => CertAuthority::from_pem(&cert, &key).map_err(|e| {
                anyhow!(
                    "the local certificate authority in {} could not be read ({e}); \
                     move that folder aside to make a new one",
                    cert_path.parent().map_or_else(String::new, |p| p.display().to_string())
                )
            })?,
            (None, None) => {
                let now = OffsetDateTime::now_utc();
                let validity = Validity::new(now - BACKDATE, now + CA_LIFETIME)
                    .map_err(|e| anyhow!("{e}"))?;
                let ca = CertAuthority::generate(CA_COMMON_NAME, validity)
                    .map_err(|e| anyhow!("could not create the local certificate authority: {e}"))?;
                write_atomically(&key_path, ca.key_pem().as_bytes()).await?;
                write_atomically(&cert_path, ca.cert_pem().as_bytes()).await?;
                tracing::info!(
                    fingerprint = %CaFingerprint::from_der(ca.cert_der()).to_hex(),
                    "created the local certificate authority"
                );
                ca
            }
            _ => {
                return Err(anyhow!(
                    "the local certificate authority in {} is incomplete (one of its two \
                     files is missing); move that folder aside to make a new one",
                    cert_path.parent().map_or_else(String::new, |p| p.display().to_string())
                ))
            }
        };
        let ca = Arc::new(ca);
        *slot = Some(Arc::clone(&ca));
        Ok(ca)
    }

    pub async fn root_ca_trusted_now(&self, ctx: &Ctx) -> Option<bool> {
        let ca = self.load_or_create(ctx).await.ok()?;
        let fingerprint = CaFingerprint::from_der(ca.cert_der());
        let (cert_path, _) = ca_paths(ctx).ok()?;
        tokio::task::spawn_blocking(move || {
            ActiveTrustStore.is_trusted(&cert_path, &fingerprint).ok()
        })
        .await
        .ok()
        .flatten()
    }

    pub async fn install_root_ca(&self, ctx: &Ctx, db: &SqlitePool) -> Result<()> {
        if self.root_ca_trusted_now(ctx).await == Some(true) {
            self.record_trusted(db, true).await?;
            return Ok(());
        }
        let ca = self.load_or_create(ctx).await?;
        let (cert_path, _) = ca_paths(ctx)?;
        let invocation = HelperInvocation::InstallCa {
            ca_pem_path: cert_path,
            fp: CaFingerprint::from_der(ca.cert_der()),
        };
        run_helper(&invocation)
            .await
            .context("the local certificate authority was not trusted")?;
        self.record_trusted(db, true).await?;
        tracing::info!("the local certificate authority is now trusted by this computer");
        Ok(())
    }

    async fn record_trusted(&self, db: &SqlitePool, trusted: bool) -> Result<()> {
        settings::set(db, TRUSTED_KEY, if trusted { "true" } else { "false" }).await?;
        *self.trusted_recorded.lock().await = trusted;
        Ok(())
    }

    pub async fn generate(&self, ctx: &Ctx, domain: &str) -> Result<CertPair> {
        let ca = self.load_or_create(ctx).await?;
        let now = OffsetDateTime::now_utc();
        let validity =
            Validity::new(now - BACKDATE, now + LEAF_LIFETIME).map_err(|e| anyhow!("{e}"))?;
        let leaf = ca
            .issue_leaf(&[domain.to_owned()], validity)
            .map_err(|e| anyhow!("could not issue a certificate for {domain}: {e}"))?;

        let dir = site_dir(ctx, domain)?;
        tokio::fs::create_dir_all(&dir).await?;
        let cert_path = dir.join("cert.pem");
        let key_path = dir.join("key.pem");
        write_atomically(&key_path, leaf.key_pem().as_bytes()).await?;
        write_atomically(&cert_path, leaf.cert_pem().as_bytes()).await?;
        write_atomically(
            &dir.join(ISSUER_FILE),
            CaFingerprint::from_der(ca.cert_der()).to_hex().as_bytes(),
        )
        .await?;

        Ok(CertPair {
            domain: domain.into(),
            cert_path: cert_path.display().to_string(),
            key_path: key_path.display().to_string(),
        })
    }

    pub fn cert_path(ctx: &Ctx, domain: &str) -> Result<Option<CertPair>> {
        let dir = site_dir(ctx, domain)?;
        let cert = dir.join("cert.pem");
        let key = dir.join("key.pem");
        if cert.exists() && key.exists() {
            Ok(Some(CertPair {
                domain: domain.into(),
                cert_path: cert.display().to_string(),
                key_path: key.display().to_string(),
            }))
        } else {
            Ok(None)
        }
    }

    pub async fn remove(ctx: &Ctx, domain: &str) -> Result<()> {
        let dir = site_dir(ctx, domain)?;
        if dir.exists() {
            tokio::fs::remove_dir_all(&dir).await?;
        }
        Ok(())
    }
}

pub async fn ensure_cert(ctx: &Ctx, certs: &CertManager, domain: &str) -> Result<CertPair> {
    let ca = certs.load_or_create(ctx).await?;
    if let Some(existing) = CertManager::cert_path(ctx, domain)? {
        let issuer = read_optional(&site_dir(ctx, domain)?.join(ISSUER_FILE)).await?;
        if issued_by(issuer.as_deref(), &CaFingerprint::from_der(ca.cert_der())) {
            return Ok(existing);
        }
        tracing::info!("re-issuing the certificate for {domain}: a different CA issued it");
    }
    certs.generate(ctx, domain).await
}

fn issued_by(recorded: Option<&str>, ca: &CaFingerprint) -> bool {
    recorded.is_some_and(|hex| hex.trim() == ca.to_hex())
}

pub fn root_ca_path(ctx: &Ctx) -> Result<PathBuf> {
    Ok(ca_paths(ctx)?.0)
}

pub async fn untrust_root_ca(ctx: &Ctx) -> Result<bool> {
    let (cert_path, _) = ca_paths(ctx)?;
    let Some(pem) = read_optional(&cert_path).await? else {
        return Ok(false);
    };
    let fingerprint = CaFingerprint::from_pem(&pem)
        .ok_or_else(|| anyhow!("{} is not a certificate", cert_path.display()))?;
    let present =
        tokio::task::spawn_blocking(move || ActiveTrustStore.is_present_system(&fingerprint))
            .await
            .map_err(|e| anyhow!("{e}"))?
            .map_err(|e| anyhow!("{e}"))?;
    if !present {
        return Ok(false);
    }
    run_helper(&HelperInvocation::UninstallCa { fp: fingerprint })
        .await
        .context("the local certificate authority is still trusted")?;
    Ok(true)
}

async fn run_helper(invocation: &HelperInvocation) -> Result<()> {
    let argv = invocation
        .to_argv()
        .into_iter()
        .map(|arg| {
            arg.into_string()
                .map_err(|arg| anyhow!("a helper argument is not valid Unicode: {arg:?}"))
        })
        .collect::<Result<Vec<String>>>()?;
    let args: Vec<&str> = argv.iter().map(String::as_str).collect();
    elevate::run_elevated(&elevate::helper_path()?, &args).await
}

fn ca_paths(ctx: &Ctx) -> Result<(PathBuf, PathBuf)> {
    let dir = ctx.app_data_dir()?.join("ca");
    Ok((dir.join("root-ca.pem"), dir.join("root-ca-key.pem")))
}

fn site_dir(ctx: &Ctx, domain: &str) -> Result<PathBuf> {
    Ok(ctx.app_data_dir()?.join("certs").join(domain))
}

async fn read_optional(path: &Path) -> Result<Option<String>> {
    match tokio::fs::read_to_string(path).await {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(anyhow!("could not read {}: {e}", path.display())),
    }
}

async fn write_atomically(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let partial = path.with_extension("partial");
    tokio::fs::write(&partial, bytes)
        .await
        .with_context(|| format!("could not write {}", partial.display()))?;
    tokio::fs::rename(&partial, path)
        .await
        .with_context(|| format!("could not replace {}", path.display()))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::sync::Arc;

    use kaarrot_platform::ctx::{Ctx, NullSink};

    use super::*;

    fn ctx(dir: &Path) -> Ctx {
        Ctx::with_dirs(dir.to_path_buf(), None, Arc::new(NullSink))
    }

    #[tokio::test]
    async fn the_ca_is_created_once_and_read_back_after_that() {
        let dir = tempfile::tempdir().unwrap();
        let first = CertManager::new().load_or_create(&ctx(dir.path())).await.unwrap();
        let again = CertManager::new().load_or_create(&ctx(dir.path())).await.unwrap();
        assert_eq!(first.fingerprint_sha256(), again.fingerprint_sha256());

        let pem = std::fs::read_to_string(root_ca_path(&ctx(dir.path())).unwrap()).unwrap();
        assert_eq!(pem, first.cert_pem());
        assert_eq!(
            crate::issue::subject_common_name(first.cert_der()).as_deref(),
            Some(CA_COMMON_NAME)
        );
    }

    #[tokio::test]
    async fn a_damaged_ca_is_reported_not_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let (cert, key) = ca_paths(&ctx(dir.path())).unwrap();
        std::fs::create_dir_all(cert.parent().unwrap()).unwrap();
        std::fs::write(&cert, "not a certificate").unwrap();
        std::fs::write(&key, "not a key").unwrap();

        let err = CertManager::new()
            .load_or_create(&ctx(dir.path()))
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("could not be read"), "{err}");
        assert_eq!(std::fs::read_to_string(&cert).unwrap(), "not a certificate");
    }

    #[tokio::test]
    async fn a_site_certificate_is_issued_by_the_ca_without_any_trust_step() {
        let dir = tempfile::tempdir().unwrap();
        let certs = CertManager::new();
        let pair = ensure_cert(&ctx(dir.path()), &certs, "shop.test").await.unwrap();

        let ca = certs.load_or_create(&ctx(dir.path())).await.unwrap();
        let leaf_pem = std::fs::read_to_string(&pair.cert_path).unwrap();
        let leaf_der = pem::parse(&leaf_pem).unwrap().into_contents();
        let (_, leaf) = x509_parser::parse_x509_certificate(&leaf_der).unwrap();
        let (_, root) = x509_parser::parse_x509_certificate(ca.cert_der()).unwrap();
        assert_eq!(leaf.issuer(), root.subject());
        leaf.verify_signature(Some(root.public_key())).unwrap();
        let sans = leaf.subject_alternative_name().unwrap().unwrap();
        assert!(format!("{:?}", sans.value).contains("shop.test"));
        assert!(std::path::Path::new(&pair.key_path).is_file());
        assert!(!certs.root_ca_installed().await);
    }

    #[tokio::test]
    async fn an_existing_certificate_is_kept_while_its_ca_is_current() {
        let dir = tempfile::tempdir().unwrap();
        let certs = CertManager::new();
        let first = ensure_cert(&ctx(dir.path()), &certs, "shop.test").await.unwrap();
        let before = std::fs::read_to_string(&first.cert_path).unwrap();
        ensure_cert(&ctx(dir.path()), &certs, "shop.test").await.unwrap();
        assert_eq!(std::fs::read_to_string(&first.cert_path).unwrap(), before);
    }

    #[tokio::test]
    async fn a_certificate_from_another_ca_is_reissued() {
        let dir = tempfile::tempdir().unwrap();
        let site = site_dir(&ctx(dir.path()), "shop.test").unwrap();
        std::fs::create_dir_all(&site).unwrap();
        std::fs::write(site.join("cert.pem"), "old certificate").unwrap();
        std::fs::write(site.join("key.pem"), "old key").unwrap();

        let pair = ensure_cert(&ctx(dir.path()), &CertManager::new(), "shop.test")
            .await
            .unwrap();
        let now = std::fs::read_to_string(&pair.cert_path).unwrap();
        assert!(now.contains("BEGIN CERTIFICATE"), "{now}");
        assert!(site.join(ISSUER_FILE).is_file());
    }

    #[test]
    fn the_issuer_record_must_name_the_current_ca() {
        let ca = CaFingerprint::new([0xab; 32]);
        assert!(issued_by(Some(&ca.to_hex()), &ca));
        assert!(issued_by(Some(&format!("{}\n", ca.to_hex())), &ca));
        assert!(!issued_by(Some(&CaFingerprint::new([1; 32]).to_hex()), &ca));
        assert!(!issued_by(None, &ca));
    }

    #[test]
    fn the_site_certificate_stays_within_the_825_day_ceiling() {
        assert!((LEAF_LIFETIME + BACKDATE).whole_days() <= 825);
    }
}
