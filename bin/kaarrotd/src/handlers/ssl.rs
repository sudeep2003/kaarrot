use std::path::Path;

use kaarrot_core::{
    CertDetails, SslCert,
};

use kaarrot_platform::ctx::Ctx;

use crate::state::AppState;

fn parse_cert_status(pem_bytes: &[u8]) -> (String, String) {
    let fallback = || ("unknown".to_string(), "valid".to_string());
    let Ok((_, pem)) = x509_parser::pem::parse_x509_pem(pem_bytes) else {
        return fallback();
    };
    let Ok(cert) = pem.parse_x509() else {
        return fallback();
    };
    let not_after = cert.validity().not_after.timestamp();
    let days_left = (not_after - chrono::Utc::now().timestamp()) / 86_400;
    let state = if days_left < 0 {
        "expired"
    } else if days_left <= 14 {
        "expiring"
    } else {
        "valid"
    };
    let expiry = chrono::DateTime::from_timestamp(not_after, 0)
        .map(|dt| dt.format("%Y-%m-%d").to_string())
        .unwrap_or_else(|| "unknown".to_string());
    (expiry, state.to_string())
}

async fn read_cert(certs_root: &Path, domain: &str) -> Option<SslCert> {
    let bytes = tokio::fs::read(certs_root.join(domain).join("cert.pem"))
        .await
        .ok()?;
    let (expiry, state) = parse_cert_status(&bytes);
    Some(SslCert {
        name: domain.to_string(),
        host: domain.to_string(),
        state,
        expiry,
    })
}

pub async fn list_certs(ctx: &Ctx) -> Result<Vec<SslCert>, String> {
    let certs_root = ctx.app_data_dir().map_err(|e| e.to_string())?.join("certs");
    let mut entries = match tokio::fs::read_dir(&certs_root).await {
        Ok(e) => e,
        Err(_) => return Ok(Vec::new()),
    };
    let mut out = Vec::new();
    while let Some(entry) = entries.next_entry().await.map_err(|e| e.to_string())? {
        if !entry.file_type().await.map(|t| t.is_dir()).unwrap_or(false) {
            continue;
        }
        let domain = entry.file_name().to_string_lossy().to_string();
        if let Some(cert) = read_cert(&certs_root, &domain).await {
            out.push(cert);
        }
    }
    out.sort_by(|a, b| a.host.cmp(&b.host));
    Ok(out)
}

fn parse_cert_details(pem_bytes: &[u8]) -> Option<CertDetails> {
    use sha2::{Digest, Sha256};

    let (_, pem) = x509_parser::pem::parse_x509_pem(pem_bytes).ok()?;
    let cert = pem.parse_x509().ok()?;
    let fmt = |ts: i64| {
        chrono::DateTime::from_timestamp(ts, 0)
            .map(|d| d.format("%Y-%m-%d").to_string())
            .unwrap_or_else(|| "unknown".to_string())
    };
    let fingerprint = Sha256::digest(&pem.contents)
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":");
    Some(CertDetails {
        issuer: cert.issuer().to_string(),
        subject: cert.subject().to_string(),
        valid_from: fmt(cert.validity().not_before.timestamp()),
        valid_to: fmt(cert.validity().not_after.timestamp()),
        serial: cert.raw_serial_as_string(),
        fingerprint: format!("SHA256 {fingerprint}"),
    })
}

fn cert_domain(host: &str) -> Result<String, String> {
    let tld = kaarrot_core::domain::Tld::default();
    let domain = kaarrot_core::domain::Domain::parse(host, tld.as_str())
        .map_err(|e| format!("`{host}` is not a site domain: {e}"))?;
    if domain.is_wildcard() {
        return Err(format!(
            "`{host}` is a wildcard — certificates are issued per site domain"
        ));
    }
    Ok(domain.to_fqdn(tld.as_str()))
}

pub async fn get_cert_details(ctx: &Ctx, host: String) -> Result<CertDetails, String> {
    let host = cert_domain(&host)?;
    let cert_pem = ctx
        .app_data_dir()
        .map_err(|e| e.to_string())?
        .join("certs")
        .join(&host)
        .join("cert.pem");
    let bytes = tokio::fs::read(&cert_pem)
        .await
        .map_err(|_| format!("no certificate found for {host}"))?;
    parse_cert_details(&bytes).ok_or_else(|| format!("could not parse the certificate for {host}"))
}

pub async fn get_root_ca_trusted(ctx: &Ctx, state: &AppState) -> Result<bool, String> {
    Ok(match state.certs.root_ca_trusted_now(ctx).await {
        Some(trusted) => trusted,
        None => state.certs.root_ca_installed().await,
    })
}

pub async fn trust_root_ca(ctx: &Ctx, state: &AppState) -> Result<(), String> {
    state
        .certs
        .install_root_ca(ctx, &state.db)
        .await
        .map_err(|e| e.to_string())
}

pub async fn renew_cert(ctx: &Ctx, state: &AppState, domain: String) -> Result<SslCert, String> {
    let domain = cert_domain(&domain)?;
    state
        .certs
        .generate(ctx, &domain)
        .await
        .map_err(|e| e.to_string())?;
    for server in ["apache", "nginx"] {
        if let Err(e) = state.orchestrator.reload_if_running(ctx, server).await {
            tracing::warn!("{server} did not reload after renewing {domain}: {e}");
        }
    }
    let certs_root = ctx.app_data_dir().map_err(|e| e.to_string())?.join("certs");
    read_cert(&certs_root, &domain)
        .await
        .ok_or_else(|| format!("renewed cert for {domain} but could not read it back"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn a_site_domain_is_accepted_and_normalised() {
        assert_eq!(cert_domain("shop.test").unwrap(), "shop.test");
        assert_eq!(cert_domain("SHOP.Test.").unwrap(), "shop.test");
        assert_eq!(cert_domain("www.shop.test").unwrap(), "www.shop.test");
    }

    #[test]
    fn anything_that_is_not_a_site_domain_is_refused() {
        for bad in [
            "",
            "../../outside",
            "..\\..\\outside",
            "D:/projects/outside",
            "C:\\Windows",
            "-uninstall",
            "-csr=C:/x.csr",
            "*.shop.test",
            "shop.example",
            "shop",
            "a/b.test",
            "test",
        ] {
            assert!(cert_domain(bad).is_err(), "accepted {bad:?}");
        }
    }

    #[tokio::test]
    async fn certificate_details_never_leave_the_certificates_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        std::fs::create_dir_all(data.join("certs")).unwrap();
        std::fs::create_dir_all(tmp.path().join("outside")).unwrap();
        std::fs::write(tmp.path().join("outside").join("cert.pem"), b"not a certificate").unwrap();
        let ctx = Ctx::with_dirs(data, None, std::sync::Arc::new(kaarrot_platform::ctx::NullSink));

        for host in ["../../outside", tmp.path().join("outside").display().to_string().as_str()] {
            let err = get_cert_details(&ctx, host.to_owned()).await.unwrap_err();
            assert!(err.contains("is not a site domain"), "{host}: {err}");
        }
    }
}
