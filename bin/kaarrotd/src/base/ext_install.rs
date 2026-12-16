use std::path::{Path, PathBuf};

use serde::Deserialize;
use sha2::{Digest, Sha256};

use kaarrot_core::domain::PhpVersion;
use kaarrot_php::base::Downloader;
use kaarrot_platform::PlatformDirs;

const RELEASE_BASE: &str = "https://github.com/kaarrot/kaarrot-php-ext/releases/latest/download";

#[derive(Debug, Deserialize)]
struct ManifestFile {
    name: String,
    php: String,
    os: String,
    arch: String,
    sha256: String,
}

#[derive(Debug, Deserialize)]
struct Manifest {
    files: Vec<ManifestFile>,
}

struct ExtSpec {
    manifest_name: &'static str,
    so_name: &'static str,
    label: &'static str,
}

const DUMP_SPEC: ExtSpec = ExtSpec {
    manifest_name: "manifest.json",
    so_name: "kaarrot-dump.so",
    label: "kaarrot-dump",
};

const PCOV_SPEC: ExtSpec = ExtSpec {
    manifest_name: "pcov-manifest.json",
    so_name: "pcov.so",
    label: "pcov",
};

fn host_os_arch() -> (&'static str, &'static str) {
    (std::env::consts::OS, std::env::consts::ARCH)
}

fn so_path_named(dirs: &PlatformDirs, v: PhpVersion, so_name: &str) -> PathBuf {
    dirs.data
        .join("php-ext")
        .join(format!("php-{v}"))
        .join(so_name)
}

#[must_use]
pub fn so_path(dirs: &PlatformDirs, v: PhpVersion) -> PathBuf {
    so_path_named(dirs, v, DUMP_SPEC.so_name)
}

#[must_use]
pub fn pcov_so_path(dirs: &PlatformDirs, v: PhpVersion) -> PathBuf {
    so_path_named(dirs, v, PCOV_SPEC.so_name)
}

#[must_use]
pub fn installed_versions(dirs: &PlatformDirs) -> Vec<PhpVersion> {
    kaarrot_php::base::discover_bundled(dirs)
        .map(|v| v.into_iter().map(|(ver, _)| ver).collect())
        .unwrap_or_default()
}

pub async fn ensure_for_installed(dirs: &PlatformDirs, dl: &dyn Downloader) {
    ensure_for_installed_spec(dirs, dl, &DUMP_SPEC).await;
}

pub async fn ensure_pcov_for_installed(dirs: &PlatformDirs, dl: &dyn Downloader) {
    let versions: Vec<PhpVersion> = installed_versions(dirs)
        .into_iter()
        .filter(|v| !v.is_legacy())
        .collect();
    if versions.is_empty() || versions.iter().all(|v| pcov_so_path(dirs, *v).is_file()) {
        return;
    }
    ensure_for_installed_spec(dirs, dl, &PCOV_SPEC).await;
}

async fn ensure_for_installed_spec(dirs: &PlatformDirs, dl: &dyn Downloader, spec: &ExtSpec) {
    let Some(manifest) = fetch_manifest(dl, spec.manifest_name, spec.label).await else {
        return;
    };
    let (os, arch) = host_os_arch();
    for v in installed_versions(dirs)
        .into_iter()
        .filter(|v| !v.is_legacy())
    {
        let minor = v.to_string();
        let Some(file) = manifest
            .files
            .iter()
            .find(|f| f.php == minor && f.os == os && f.arch == arch)
        else {
            tracing::info!(php = %minor, os, arch, ext = spec.label, "no extension published for this triple");
            continue;
        };
        let dest = so_path_named(dirs, v, spec.so_name);
        if existing_matches(&dest, &file.sha256) {
            continue;
        }
        match download_and_place(dl, &file.name, &file.sha256, &dest).await {
            Ok(()) => tracing::info!(php = %minor, ext = spec.label, "installed PHP extension"),
            Err(e) => {
                tracing::warn!(php = %minor, ext = spec.label, error = %e, "failed to install PHP extension");
            }
        }
    }
}

async fn fetch_manifest(dl: &dyn Downloader, manifest_name: &str, label: &str) -> Option<Manifest> {
    let url = format!("{RELEASE_BASE}/{manifest_name}");
    match dl.download(&url).await {
        Ok(bytes) => match serde_json::from_slice::<Manifest>(&bytes) {
            Ok(m) => Some(m),
            Err(e) => {
                tracing::warn!(error = %e, ext = label, "manifest parse failed");
                None
            }
        },
        Err(e) => {
            tracing::warn!(error = %e, ext = label, "manifest download failed");
            None
        }
    }
}

pub(crate) fn existing_matches(path: &Path, want: &str) -> bool {
    match std::fs::read(path) {
        Ok(bytes) => sha256_hex(&bytes).eq_ignore_ascii_case(want),
        Err(_) => false,
    }
}

async fn download_and_place(
    dl: &dyn Downloader,
    name: &str,
    want_sha: &str,
    dest: &Path,
) -> std::io::Result<()> {
    let url = format!("{RELEASE_BASE}/{name}");
    let bytes = dl
        .download(&url)
        .await
        .map_err(|e| std::io::Error::other(format!("download {name}: {e}")))?;
    let got = sha256_hex(&bytes);
    if !got.eq_ignore_ascii_case(want_sha) {
        return Err(std::io::Error::other(format!(
            "sha256 mismatch for {name}: got {got}, want {want_sha}"
        )));
    }
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let seq = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = dest.with_extension(format!("so.{}.{}.tmp", std::process::id(), seq));
    std::fs::write(&tmp, &bytes)?;
    std::fs::rename(&tmp, dest)?;
    Ok(())
}

static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    fn dirs_in(tmp: &Path) -> PlatformDirs {
        PlatformDirs {
            config: tmp.join("c"),
            data: tmp.join("d"),
            state: tmp.join("s"),
            cache: tmp.join("ca"),
            runtime: tmp.join("r"),
        }
    }

    #[test]
    fn so_path_is_sibling_of_php_installs() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = dirs_in(tmp.path());
        let p = so_path(&dirs, PhpVersion::new(8, 5));
        assert!(p.ends_with("php-ext/php-8.5/kaarrot-dump.so"));
        assert!(!p.starts_with(dirs.data.join("php").join("php-8.5")));
    }

    #[test]
    fn pcov_so_path_is_sibling_of_dump_so() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = dirs_in(tmp.path());
        let p = pcov_so_path(&dirs, PhpVersion::new(8, 4));
        assert!(p.ends_with("php-ext/php-8.4/pcov.so"));
        assert_eq!(p.parent(), so_path(&dirs, PhpVersion::new(8, 4)).parent());
    }

    #[test]
    fn sha256_hex_matches_known_vector() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn existing_matches_detects_correct_and_wrong_hash() {
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join("x.so");
        std::fs::write(&f, b"hello").unwrap();
        let good = sha256_hex(b"hello");
        assert!(existing_matches(&f, &good));
        assert!(!existing_matches(&f, "deadbeef"));
        assert!(!existing_matches(&tmp.path().join("missing.so"), &good));
    }

    #[test]
    fn host_os_arch_uses_std_env_consts() {
        let (os, arch) = host_os_arch();
        assert_eq!(os, std::env::consts::OS);
        assert_eq!(arch, std::env::consts::ARCH);
    }

    #[test]
    fn so_path_named_layout() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = dirs_in(tmp.path());
        let p = so_path_named(&dirs, PhpVersion::new(8, 3), "custom.so");
        assert!(p.ends_with("php-ext/php-8.3/custom.so"));
    }

    struct FakeDownloader {
        routes: std::collections::HashMap<String, Vec<u8>>,
        calls: std::sync::atomic::AtomicUsize,
    }

    impl FakeDownloader {
        fn new(routes: std::collections::HashMap<String, Vec<u8>>) -> Self {
            Self {
                routes,
                calls: std::sync::atomic::AtomicUsize::new(0),
            }
        }

        fn call_count(&self) -> usize {
            self.calls.load(std::sync::atomic::Ordering::Relaxed)
        }
    }

    #[async_trait::async_trait]
    impl Downloader for FakeDownloader {
        async fn download(&self, url: &str) -> Result<Vec<u8>, kaarrot_php::base::DownloadError> {
            self.calls
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            for (suffix, bytes) in &self.routes {
                if url.ends_with(suffix) {
                    return Ok(bytes.clone());
                }
            }
            Err(kaarrot_php::base::DownloadError::Transport {
                url: url.to_owned(),
                reason: "no route".into(),
            })
        }
    }

    #[tokio::test]
    async fn fetch_manifest_parses_valid_json() {
        let body = serde_json::json!({
            "files": [
                {"name":"kaarrot-dump-php8.4-macos-aarch64.so","php":"8.4","os":"macos","arch":"aarch64","sha256":"ab"}
            ]
        })
        .to_string();
        let dl = FakeDownloader::new(
            [("manifest.json".to_owned(), body.into_bytes())]
                .into_iter()
                .collect(),
        );
        let m = fetch_manifest(&dl, "manifest.json", "kaarrot-dump")
            .await
            .expect("manifest parses");
        assert_eq!(m.files.len(), 1);
        assert_eq!(m.files[0].php, "8.4");
    }

    #[tokio::test]
    async fn fetch_manifest_none_on_bad_json_or_transport() {
        let dl = FakeDownloader::new(
            [("manifest.json".to_owned(), b"not json".to_vec())]
                .into_iter()
                .collect(),
        );
        assert!(fetch_manifest(&dl, "manifest.json", "kaarrot-dump")
            .await
            .is_none());
        let empty = FakeDownloader::new(std::collections::HashMap::new());
        assert!(fetch_manifest(&empty, "manifest.json", "kaarrot-dump")
            .await
            .is_none());
    }

    #[tokio::test]
    async fn ensure_pcov_skips_network_when_no_php_installed() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = dirs_in(tmp.path());
        let dl = FakeDownloader::new(std::collections::HashMap::new());
        ensure_pcov_for_installed(&dirs, &dl).await;
        assert_eq!(
            dl.call_count(),
            0,
            "no PHP installed: must not hit the network"
        );
    }

    fn fake_install(dirs: &PlatformDirs, v: PhpVersion) {
        let base = dirs.data.join("php").join(format!("php-{v}")).join("sbin");
        std::fs::create_dir_all(&base).unwrap();
        std::fs::write(base.join("php-fpm"), b"x").unwrap();
    }

    #[tokio::test]
    async fn ensure_pcov_skips_network_when_only_missing_is_legacy() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = dirs_in(tmp.path());
        fake_install(&dirs, PhpVersion::new(8, 4));
        fake_install(&dirs, PhpVersion::new(7, 4));
        let pcov = pcov_so_path(&dirs, PhpVersion::new(8, 4));
        std::fs::create_dir_all(pcov.parent().unwrap()).unwrap();
        std::fs::write(&pcov, b"so").unwrap();
        let dl = FakeDownloader::new(std::collections::HashMap::new());
        ensure_pcov_for_installed(&dirs, &dl).await;
        assert_eq!(
            dl.call_count(),
            0,
            "the only version without pcov is legacy (7.4), which is skipped — no fetch"
        );
    }

    #[tokio::test]
    async fn ensure_for_installed_is_noop_without_versions() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = dirs_in(tmp.path());
        let body = serde_json::json!({ "files": [] }).to_string();
        let dl = FakeDownloader::new(
            [("manifest.json".to_owned(), body.into_bytes())]
                .into_iter()
                .collect(),
        );
        ensure_for_installed(&dirs, &dl).await;
        assert!(!dirs.data.join("php-ext").exists());
        assert_eq!(
            dl.call_count(),
            1,
            "fetches the manifest once, then places no .so because no PHP is installed"
        );
    }
}
