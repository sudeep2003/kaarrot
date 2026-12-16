use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use futures_util::StreamExt;
use kaarrot_ipc::Event;
use sha2::{Digest, Sha256};
use tokio::fs;
use tokio::io::AsyncWriteExt;

use kaarrot_platform::ctx::Ctx;

const CONNECT_TIMEOUT_SECS: u64 = 20;
const RESPONSE_TIMEOUT_SECS: u64 = 30;
const IDLE_TIMEOUT_SECS: u64 = 60;

use super::registry::{ArchiveKind, BinarySpec};
use super::InstalledBinary;

pub use kaarrot_core::InstallProgress;

const USER_AGENT: &str = concat!(
    "curl/0.1 kaarrot-installer/",
    env!("CARGO_PKG_VERSION"),
    " (https://kaarrot.com)"
);

pub fn http_client() -> Result<&'static reqwest::Client> {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    if let Some(client) = CLIENT.get() {
        return Ok(client);
    }

    kaarrot_platform::ensure_ring_provider();
    let builder = reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(CONNECT_TIMEOUT_SECS))
        .redirect(no_downgrade_redirects());
    let client = with_windows_proxy(
        builder,
        environment_names_a_proxy(),
        kaarrot_platform::proxy::windows_system_proxy(),
    )?
    .build()
    .context("could not build the HTTP client (TLS backend failed to initialise)")?;

    Ok(CLIENT.get_or_init(|| client))
}

fn with_windows_proxy(
    mut builder: reqwest::ClientBuilder,
    environment_has_proxy: bool,
    system: Option<kaarrot_platform::proxy::SystemProxy>,
) -> Result<reqwest::ClientBuilder> {
    let Some(system) = system.filter(|_| !environment_has_proxy) else {
        return Ok(builder);
    };
    let bypass = reqwest::NoProxy::from_string(&system.bypass);
    if let Some(url) = &system.http {
        let proxy = reqwest::Proxy::http(url).with_context(|| format!("bad proxy `{url}`"))?;
        builder = builder.proxy(proxy.no_proxy(bypass.clone()));
    }
    if let Some(url) = &system.https {
        let proxy = reqwest::Proxy::https(url).with_context(|| format!("bad proxy `{url}`"))?;
        builder = builder.proxy(proxy.no_proxy(bypass.clone()));
    }
    tracing::info!(
        "downloads use the proxy in Windows' settings (http {}, https {})",
        system.http.as_deref().unwrap_or("none"),
        system.https.as_deref().unwrap_or("none")
    );
    Ok(builder)
}

fn environment_names_a_proxy() -> bool {
    ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"]
        .iter()
        .any(|name| std::env::var_os(name).is_some_and(|v| !v.is_empty()))
}

const MAX_REDIRECTS: usize = 10;

pub fn no_downgrade_redirects() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        match redirect_refusal(attempt.previous(), attempt.url()) {
            Some(reason) => attempt.error(reason),
            None => attempt.follow(),
        }
    })
}

fn redirect_refusal(previous: &[reqwest::Url], next: &reqwest::Url) -> Option<String> {
    if previous.len() > MAX_REDIRECTS {
        return Some(format!("stopped after {MAX_REDIRECTS} redirects"));
    }
    let was_https = previous.iter().any(|url| url.scheme() == "https");
    (was_https && next.scheme() != "https").then(|| {
        format!("refused a redirect from HTTPS to {next} — the download would travel unencrypted")
    })
}

pub const SENTINEL_FILE: &str = ".kaarrot-installed";

pub async fn install(ctx: &Ctx, name: &str) -> Result<InstalledBinary> {
    let spec = super::resolve(ctx, name)
        .await
        .ok_or_else(|| anyhow!("Unknown binary: {name}"))?;
    install_spec(ctx, &spec, false).await
}

fn target_lock(target_dir: &Path) -> Arc<tokio::sync::Mutex<()>> {
    static LOCKS: std::sync::Mutex<BTreeMap<PathBuf, Arc<tokio::sync::Mutex<()>>>> =
        std::sync::Mutex::new(BTreeMap::new());
    let mut locks = match LOCKS.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    Arc::clone(locks.entry(target_dir.to_path_buf()).or_default())
}

async fn install_spec(ctx: &Ctx, spec: &BinarySpec, fresh: bool) -> Result<InstalledBinary> {
    let base_dir = binaries_root(ctx)?;
    let target_dir = base_dir.join(&spec.name).join(&spec.version);
    let sentinel = target_dir.join(SENTINEL_FILE);

    let lock = target_lock(&target_dir);
    let _installing = lock.lock().await;

    let old = if fresh && target_dir.exists() {
        Some(set_aside(&target_dir, &spec.name).await?)
    } else {
        None
    };
    let outcome = install_into(ctx, spec, &base_dir, &target_dir, &sentinel).await;
    if let Some(old) = old {
        match &outcome {
            Ok(()) => {
                if let Err(e) = fs::remove_dir_all(&old).await {
                    tracing::warn!("could not remove the replaced install at {}: {e}", old.display());
                }
            }
            Err(_) => restore(&old, &target_dir).await,
        }
    }
    outcome?;

    let installed = InstalledBinary {
        name: spec.name.clone(),
        version: spec.version.clone(),
        install_path: target_dir.to_string_lossy().to_string(),
        installed_at: chrono::Utc::now().to_rfc3339(),
    };

    ctx.emit(Event::BinaryInstalled(kaarrot_ipc::event::BinaryInstalled {
        name: installed.name.clone(),
        version: installed.version.clone(),
    }));

    Ok(installed)
}

fn aside_path(target_dir: &Path) -> PathBuf {
    let mut name = target_dir.file_name().unwrap_or_default().to_os_string();
    name.push(".replaced");
    target_dir.with_file_name(name)
}

async fn set_aside(target_dir: &Path, name: &str) -> Result<PathBuf> {
    let old = aside_path(target_dir);
    if old.exists() {
        fs::remove_dir_all(&old).await.ok();
    }
    fs::rename(target_dir, &old).await.map_err(|e| {
        anyhow!(
            "{name} is still in use, so it was not reinstalled and the current install was left              as it was — stop whatever runs it and try again ({e})"
        )
    })?;
    Ok(old)
}

async fn restore(old: &Path, target_dir: &Path) {
    fs::remove_dir_all(target_dir).await.ok();
    if let Err(e) = fs::rename(old, target_dir).await {
        tracing::error!(
            "could not restore {} after a failed reinstall: {e}",
            target_dir.display()
        );
    }
}

async fn install_into(
    ctx: &Ctx,
    spec: &BinarySpec,
    base_dir: &Path,
    target_dir: &Path,
    sentinel: &Path,
) -> Result<()> {
    if sentinel.exists() {
        tracing::info!("{} {} already installed", spec.name, spec.version);
    } else {
        if target_dir.exists() {
            tracing::warn!(
                "Removing partial install of {} {} at {}",
                spec.name,
                spec.version,
                target_dir.display()
            );
            fs::remove_dir_all(target_dir).await.ok();
        }
        fs::create_dir_all(target_dir).await?;

        let result: Result<()> = async {
            let archive_path = download_with_retry(ctx, spec, base_dir).await?;
            extract(&archive_path, target_dir, &spec.archive, &spec.name).await?;
            fs::remove_file(&archive_path).await.ok();
            fs::write(
                sentinel,
                format!("{} {} installed at {}", spec.name, spec.version, chrono::Utc::now().to_rfc3339()),
            )
            .await?;
            Ok(())
        }
        .await;

        if let Err(e) = result {
            tracing::error!(
                "Install of {} {} failed: {e}. Cleaning up partial directory.",
                spec.name,
                spec.version
            );
            fs::remove_dir_all(target_dir).await.ok();
            return Err(e);
        }
    }
    Ok(())
}

pub async fn reinstall(ctx: &Ctx, name: &str) -> Result<InstalledBinary> {
    let spec = super::resolve(ctx, name)
        .await
        .ok_or_else(|| anyhow!("Unknown binary: {name}"))?;
    install_spec(ctx, &spec, true).await
}

pub fn is_install_valid(install_path: &Path) -> bool {
    install_path.join(SENTINEL_FILE).exists()
}

fn binaries_root(ctx: &Ctx) -> Result<PathBuf> {
    let dir = ctx.app_data_dir()?.join("binaries");
    Ok(dir)
}

const DOWNLOAD_ATTEMPTS: usize = 3;

const RETRY_BACKOFF: [Duration; 2] = [Duration::from_secs(2), Duration::from_secs(5)];

#[derive(Debug)]
struct TransientDownload(String);

impl std::fmt::Display for TransientDownload {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for TransientDownload {}

fn with_causes(e: &dyn std::error::Error) -> String {
    let mut out = e.to_string();
    let mut source = e.source();
    while let Some(cause) = source {
        let text = cause.to_string();
        if !out.contains(&text) {
            out.push_str(": ");
            out.push_str(&text);
        }
        source = cause.source();
    }
    out
}

async fn download_with_retry(ctx: &Ctx, spec: &BinarySpec, base_dir: &Path) -> Result<PathBuf> {
    let mut attempt = 1;
    loop {
        match download(ctx, spec, base_dir).await {
            Ok(path) => return Ok(path),
            Err(e) if attempt < DOWNLOAD_ATTEMPTS && e.is::<TransientDownload>() => {
                let wait = RETRY_BACKOFF
                    .get(attempt - 1)
                    .copied()
                    .unwrap_or(Duration::from_secs(5));
                tracing::warn!(
                    "{}: attempt {attempt} of {DOWNLOAD_ATTEMPTS} failed ({e}); retrying in {}s",
                    spec.name,
                    wait.as_secs()
                );
                tokio::time::sleep(wait).await;
                attempt += 1;
            }
            Err(e) => return Err(e),
        }
    }
}

async fn download(ctx: &Ctx, spec: &BinarySpec, base_dir: &Path) -> Result<PathBuf> {
    let cache_dir = base_dir.join("_downloads");
    fs::create_dir_all(&cache_dir).await?;
    let archive_path = cache_dir.join(format!(
        "{}-{}.{}",
        spec.name,
        spec.version,
        archive_ext(&spec.archive)
    ));

    let resp = tokio::time::timeout(
        Duration::from_secs(RESPONSE_TIMEOUT_SECS),
        http_client()?.get(&spec.url).send(),
    )
    .await
    .map_err(|_| {
        anyhow::Error::new(TransientDownload(format!(
            "timed out after {RESPONSE_TIMEOUT_SECS}s waiting for {} — check your network/proxy",
            spec.url
        )))
    })?
    .map_err(|e| anyhow::Error::new(TransientDownload(format!("GET {}: {}", spec.url, with_causes(&e)))))?;

    let status = resp.status();
    if status.is_server_error() {
        return Err(anyhow::Error::new(TransientDownload(format!(
            "HTTP {status} from {}",
            spec.url
        ))));
    }
    let resp = resp
        .error_for_status()
        .with_context(|| format!("HTTP error for {}", spec.url))?;

    if let Some(ct) = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
    {
        if ct.starts_with("text/html") {
            return Err(anyhow!(
                "{} returned text/html instead of an archive — the pinned URL is likely stale",
                spec.url
            ));
        }
    }

    let total = resp.content_length().unwrap_or(0);
    let mut stream = resp.bytes_stream();
    let mut file = fs::File::create(&archive_path).await?;
    let mut downloaded: u64 = 0;
    let mut last_pct: u8 = 0;
    let mut last_emit_mib: u64 = 0;
    let mut hasher = Sha256::new();

    loop {
        let next = tokio::time::timeout(Duration::from_secs(IDLE_TIMEOUT_SECS), stream.next())
            .await
            .map_err(|_| {
                anyhow::Error::new(TransientDownload(format!(
                    "download stalled: no data for {IDLE_TIMEOUT_SECS}s from {} ({downloaded} of {total} bytes)",
                    spec.url
                )))
            })?;
        let Some(chunk) = next else { break };
        let chunk = chunk.map_err(|e| {
            anyhow::Error::new(TransientDownload(format!(
                "download of {} interrupted after {downloaded} of {total} bytes: {}",
                spec.url,
                with_causes(&e)
            )))
        })?;
        hasher.update(&chunk);
        file.write_all(&chunk).await?;
        downloaded += chunk.len() as u64;
        if let Some(pct) = next_progress(downloaded, total, &mut last_pct, &mut last_emit_mib) {
            ctx.emit(Event::BinaryDownload(InstallProgress {
                name: spec.name.clone(),
                progress_pct: pct,
                downloaded_bytes: downloaded,
                total_bytes: total,
            }));
        }
    }
    file.flush().await?;

    validate_archive_magic(&archive_path, &spec.archive).await?;

    let actual = hex::encode(hasher.finalize());
    verify_checksum(spec.sha256.as_deref(), &actual, &spec.name)?;

    Ok(archive_path)
}

fn verify_checksum(expected: Option<&str>, actual_hex: &str, name: &str) -> Result<()> {
    let expected = expected
        .map(str::trim)
        .filter(|exp| super::registry::is_pinned_sha256(exp))
        .ok_or_else(|| {
            anyhow!(
                "{name}: no usable SHA-256 is pinned for this binary — refusing to install \
                 bytes whose integrity cannot be checked"
            )
        })?;
    if actual_hex.eq_ignore_ascii_case(expected) {
        tracing::info!("{name}: checksum verified");
        Ok(())
    } else {
        Err(anyhow!(
            "{name}: checksum mismatch (expected {expected}, got {actual_hex}) — refusing a tampered or corrupt download"
        ))
    }
}

const MAGIC_HEAD_BYTES: u64 = 80;

async fn validate_archive_magic(path: &Path, kind: &ArchiveKind) -> Result<()> {
    use tokio::io::AsyncReadExt as _;

    let mut bytes = Vec::new();
    fs::File::open(path)
        .await?
        .take(MAGIC_HEAD_BYTES)
        .read_to_end(&mut bytes)
        .await?;
    if bytes.len() < 4 {
        return Err(anyhow!(
            "{} is too small ({} bytes) to be a valid archive",
            path.display(),
            bytes.len()
        ));
    }
    let head = &bytes[..4];
    let ok = match kind {
        ArchiveKind::Zip => {
            head[0] == 0x50
                && head[1] == 0x4b
                && (head[2] == 0x03 || head[2] == 0x05 || head[2] == 0x07)
        }
        ArchiveKind::TarGz => head[0] == 0x1f && head[1] == 0x8b,
        ArchiveKind::Raw => true,
    };
    if !ok {
        let preview = String::from_utf8_lossy(&bytes);
        return Err(anyhow!(
            "{} does not look like a valid {:?} archive (first bytes: {:02x?}, preview: {:?})",
            path.display(),
            kind,
            head,
            preview
        ));
    }
    Ok(())
}

async fn extract(
    archive: &Path,
    target: &Path,
    kind: &ArchiveKind,
    spec_name: &str,
) -> Result<()> {
    let archive = archive.to_path_buf();
    let target = target.to_path_buf();
    let kind = kind.clone();
    let canonical = canonical_binary_name(spec_name);
    let spec_name = spec_name.to_string();
    tokio::task::spawn_blocking(move || -> Result<()> {
        match kind {
            ArchiveKind::Zip => super::archive::extract_zip_except(
                &archive,
                &target,
                super::registry::skipped_members(&spec_name),
            )?,
            ArchiveKind::TarGz => super::archive::extract_tar_gz(&archive, &target)?,
            ArchiveKind::Raw => {
                std::fs::copy(&archive, target.join(&canonical))?;
                set_executable(&target.join(&canonical));
            }
        }
        Ok(())
    })
    .await??;
    Ok(())
}

fn canonical_binary_name(spec_name: &str) -> String {
    let base = spec_name.split('-').next().unwrap_or(spec_name);
    if cfg!(target_os = "windows") {
        format!("{base}.exe")
    } else {
        base.to_string()
    }
}

#[cfg(unix)]
fn set_executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(meta) = std::fs::metadata(path) {
        let mut perms = meta.permissions();
        perms.set_mode(0o755);
        let _ = std::fs::set_permissions(path, perms);
    }
}

#[cfg(not(unix))]
fn set_executable(_path: &Path) {
}

fn archive_ext(kind: &ArchiveKind) -> &'static str {
    match kind {
        ArchiveKind::Zip => "zip",
        ArchiveKind::TarGz => "tar.gz",
        ArchiveKind::Raw => "bin",
    }
}

fn next_progress(downloaded: u64, total: u64, last_pct: &mut u8, last_emit_mib: &mut u64) -> Option<u8> {
    if total > 0 {
        let pct = ((downloaded * 100) / total).min(100) as u8;
        (pct != *last_pct).then(|| {
            *last_pct = pct;
            pct
        })
    } else {
        let mib = downloaded / (1024 * 1024);
        (mib != *last_emit_mib).then(|| {
            *last_emit_mib = mib;
            0
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::{download_with_retry, next_progress, verify_checksum, TransientDownload};
    use crate::BinarySpec;
    use kaarrot_core::ArchiveKind;
    use kaarrot_platform::ctx::{Ctx, NullSink};
    use sha2::{Digest, Sha256};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn zip_like_body() -> Vec<u8> {
        let mut body = b"PK\x03\x04".to_vec();
        body.extend(std::iter::repeat_n(0x5a_u8, 64 * 1024));
        body
    }

    fn url(s: &str) -> reqwest::Url {
        reqwest::Url::parse(s).unwrap()
    }

    #[test]
    fn a_redirect_from_https_to_http_is_refused() {
        let secure = [url("https://example.org/tool.zip")];
        assert!(super::redirect_refusal(&secure, &url("http://example.org/tool.zip")).is_some());
        assert!(super::redirect_refusal(&secure, &url("https://cdn.example.net/tool.zip")).is_none());
        assert!(super::redirect_refusal(&[url("http://a.test/x")], &url("http://b.test/y")).is_none());
        let secure_then_plain = [url("https://a.test/x"), url("https://b.test/y")];
        assert!(super::redirect_refusal(&secure_then_plain, &url("ftp://c.test/z")).is_some());
    }

    #[tokio::test]
    async fn the_shared_client_uses_the_redirect_policy() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut req = [0u8; 1024];
                    let _ = sock.read(&mut req).await;
                    let _ = sock
                        .write_all(b"HTTP/1.1 302 Found\r\nLocation: /loop\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                        .await;
                    let _ = sock.shutdown().await;
                });
            }
        });
        let err = super::http_client().unwrap().get(format!("{base}/loop")).send().await.unwrap_err();
        let chain = format!("{:?}", anyhow::Error::from(err));
        assert!(chain.contains("stopped after 10 redirects"), "{chain}");
    }

    async fn flaky_server(body: Vec<u8>, drops: usize) -> (String, Arc<AtomicUsize>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/fixture.zip", listener.local_addr().unwrap());
        let served = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&served);
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else { break };
                let n = counter.fetch_add(1, Ordering::SeqCst);
                let body = body.clone();
                tokio::spawn(async move {
                    let mut req = [0u8; 2048];
                    let _ = sock.read(&mut req).await;
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/zip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = sock.write_all(head.as_bytes()).await;
                    let end = if n < drops { body.len() / 2 } else { body.len() };
                    let _ = sock.write_all(&body[..end]).await;
                    let _ = sock.shutdown().await;
                });
            }
        });
        (url, served)
    }

    fn spec(url: &str, sha256: &str) -> BinarySpec {
        BinarySpec {
            name: "fixture".into(),
            version: "1.0".into(),
            url: url.into(),
            sha256: Some(sha256.into()),
            archive: ArchiveKind::Zip,
        }
    }

    fn ctx(dir: &std::path::Path) -> Ctx {
        Ctx::with_dirs(dir.to_path_buf(), None, Arc::new(NullSink))
    }

    #[tokio::test]
    async fn concurrent_installs_of_one_binary_share_one_download() {
        let body = b"fixture binary".to_vec();
        let pin = hex::encode(Sha256::digest(&body));
        let (url, served) = flaky_server(body.clone(), 0).await;
        let tmp = tempfile::tempdir().unwrap();
        let ctx = ctx(tmp.path());
        let mut fixture = spec(&url, &pin);
        fixture.archive = ArchiveKind::Raw;

        let (first, second) = tokio::join!(
            super::install_spec(&ctx, &fixture, false),
            super::install_spec(&ctx, &fixture, false)
        );
        first.unwrap();
        second.unwrap();
        assert_eq!(served.load(Ordering::SeqCst), 1, "the second install waited for the first");
        let target = tmp.path().join("binaries").join("fixture").join("1.0");
        assert!(target.join(super::SENTINEL_FILE).exists());
    }

    #[tokio::test]
    async fn a_dropped_connection_is_retried_and_the_download_completes() {
        let body = zip_like_body();
        let pin = hex::encode(Sha256::digest(&body));
        let (url, served) = flaky_server(body.clone(), 1).await;
        let tmp = tempfile::tempdir().unwrap();

        let path = download_with_retry(&ctx(tmp.path()), &spec(&url, &pin), tmp.path())
            .await
            .expect("the second attempt should succeed");
        assert_eq!(std::fs::read(path).unwrap(), body);
        assert_eq!(served.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn a_checksum_mismatch_is_not_retried() {
        let (url, served) = flaky_server(zip_like_body(), 0).await;
        let tmp = tempfile::tempdir().unwrap();
        let err = download_with_retry(&ctx(tmp.path()), &spec(&url, &"0".repeat(64)), tmp.path())
            .await
            .unwrap_err();
        assert!(err.to_string().contains("checksum mismatch"), "{err}");
        assert!(!err.is::<TransientDownload>());
        assert_eq!(served.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_connection_that_keeps_dropping_fails_with_its_cause() {
        let body = zip_like_body();
        let pin = hex::encode(Sha256::digest(&body));
        let (url, served) = flaky_server(body, usize::MAX).await;
        let tmp = tempfile::tempdir().unwrap();
        let err = download_with_retry(&ctx(tmp.path()), &spec(&url, &pin), tmp.path())
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("interrupted after"), "{err}");
        assert!(
            err.matches(": ").count() >= 2,
            "the cause beneath reqwest's own message is missing: {err}"
        );
        assert_eq!(served.load(Ordering::SeqCst), 3);
    }

    const PIN: &str = "a6b7de9fdccb28456f5b1f884920fe0b2425aadfca25c63ae1c0969d43bb355b";

    #[test]
    fn accepts_a_matching_pin_in_either_case() {
        assert!(verify_checksum(Some(PIN), PIN, "apache").is_ok());
        assert!(
            verify_checksum(Some(&PIN.to_uppercase()), PIN, "apache").is_ok(),
            "hex case is not part of the digest"
        );
        assert!(
            verify_checksum(Some(&format!("  {PIN}\n")), PIN, "apache").is_ok(),
            "a pin pasted with stray whitespace still identifies the same bytes"
        );
    }

    #[test]
    fn rejects_a_mismatched_pin() {
        let err = verify_checksum(Some(PIN), &"0".repeat(64), "apache")
            .unwrap_err()
            .to_string();
        assert!(err.contains("checksum mismatch"), "unexpected error: {err}");
    }

    #[test]
    fn refuses_to_install_without_a_pin() {
        for absent in [None, Some(""), Some("   "), Some("not-a-hash")] {
            let err = verify_checksum(absent, PIN, "apache")
                .unwrap_err()
                .to_string();
            assert!(
                err.contains("no usable SHA-256 is pinned"),
                "{absent:?} should be refused, got: {err}"
            );
        }
    }

    #[test]
    fn emits_by_percent_when_total_known() {
        let (mut pct, mut mib) = (0u8, 0u64);
        assert_eq!(next_progress(50, 100, &mut pct, &mut mib), Some(50));
        assert_eq!(next_progress(50, 100, &mut pct, &mut mib), None);
        assert_eq!(next_progress(100, 100, &mut pct, &mut mib), Some(100));
        assert_eq!(next_progress(120, 100, &mut pct, &mut mib), None);
        assert_eq!(mib, 0);
    }

    #[test]
    fn falls_back_to_bytes_when_total_unknown() {
        let (mut pct, mut mib) = (0u8, 0u64);
        let mib_bytes = 1024 * 1024;
        assert_eq!(next_progress(500_000, 0, &mut pct, &mut mib), None);
        assert_eq!(next_progress(mib_bytes, 0, &mut pct, &mut mib), Some(0));
        assert_eq!(next_progress(mib_bytes + 10, 0, &mut pct, &mut mib), None);
        assert_eq!(next_progress(2 * mib_bytes, 0, &mut pct, &mut mib), Some(0));
        assert_eq!(pct, 0);
        assert_eq!(mib, 2);
    }
    #[cfg(windows)]
    #[tokio::test]
    async fn a_held_install_is_left_whole_when_it_cannot_be_set_aside() {
        use std::os::windows::fs::OpenOptionsExt as _;
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("php-8.4").join("8.4.24");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join(super::SENTINEL_FILE), b"ok").unwrap();
        std::fs::write(target.join("php8.dll"), b"dll").unwrap();
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(target.join("php8.dll"))
            .unwrap();

        let err = super::set_aside(&target, "php-8.4").await.unwrap_err().to_string();
        assert!(err.contains("still in use"), "{err}");
        assert!(super::is_install_valid(&target), "the sentinel went");
        assert!(target.join("php8.dll").exists());
        assert!(!super::aside_path(&target).exists());
        drop(held);
    }

    #[tokio::test]
    async fn a_failed_reinstall_puts_the_old_install_back() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("redis").join("7.4");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join(super::SENTINEL_FILE), b"ok").unwrap();

        let old = super::set_aside(&target, "redis").await.unwrap();
        assert!(!target.exists());
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("partial"), b"x").unwrap();
        super::restore(&old, &target).await;

        assert!(super::is_install_valid(&target));
        assert!(!target.join("partial").exists());
        assert!(!old.exists());
    }

}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod proxy_tests {
    use super::with_windows_proxy;
    use kaarrot_platform::proxy::SystemProxy;
    use std::sync::{Arc, Mutex};

    async fn server(body: &'static str) -> (String, Arc<Mutex<Vec<String>>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&seen);
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let log = Arc::clone(&log);
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    let request = String::from_utf8_lossy(&buf[..n]).into_owned();
                    log.lock().unwrap().push(request.lines().next().unwrap_or("").to_owned());
                    let reply = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(reply.as_bytes()).await;
                });
            }
        });
        (addr, seen)
    }

    #[tokio::test]
    async fn downloads_use_the_windows_proxy_and_local_traffic_goes_direct() {
        kaarrot_platform::ensure_ring_provider();
        let (proxy, through_proxy) = server("via-proxy").await;
        let (direct, _) = server("direct").await;
        let system = SystemProxy {
            http: Some(format!("http://{proxy}")),
            https: None,
            bypass: "localhost,127.0.0.1,::1,.test".to_owned(),
        };

        let client = with_windows_proxy(reqwest::Client::builder(), false, Some(system.clone()))
            .unwrap()
            .build()
            .unwrap();
        let body = client.get("http://downloads.invalid/file").send().await.unwrap().text().await.unwrap();
        assert_eq!(body, "via-proxy");
        assert_eq!(
            through_proxy.lock().unwrap().as_slice(),
            ["GET http://downloads.invalid/file HTTP/1.1"],
            "the proxy must see the download, in absolute form"
        );
        let body = client.get(format!("http://{direct}/")).send().await.unwrap().text().await.unwrap();
        assert_eq!(body, "direct", "loopback must not go through the proxy");

        let client = with_windows_proxy(reqwest::Client::builder().no_proxy(), true, Some(system))
            .unwrap()
            .build()
            .unwrap();
        let _ = client.get("http://downloads.invalid/again").send().await;
        assert_eq!(through_proxy.lock().unwrap().len(), 1, "the Windows proxy was used anyway");
    }

}
