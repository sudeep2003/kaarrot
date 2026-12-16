use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use async_trait::async_trait;

use kaarrot_core::domain::PhpVersion;
use kaarrot_php::base::{
    current_os_arch, is_safe_member, listing_sig_url, listing_url, Artifact, BinaryKind,
    DownloadError, Downloader, PhpError,
};
use kaarrot_platform::PlatformDirs;

pub struct ReqwestDownloader {
    client: reqwest::Client,
}

const PROGRESS_STEP: u64 = 4 * 1024 * 1024;

fn emit_byte_progress(
    tx: &ProgressTx,
    label: &str,
    done: u64,
    total: Option<u64>,
    last: &AtomicU64,
) {
    let prev = last.load(Ordering::Relaxed);
    let first = prev == u64::MAX;
    let complete = total.is_some_and(|t| done >= t);
    if !first && !complete && done < prev.wrapping_add(PROGRESS_STEP) {
        return;
    }
    last.store(done, Ordering::Relaxed);
    let mb = |b: u64| {
        let tenths = b.saturating_mul(10) / (1024 * 1024);
        format!("{}.{} MB", tenths / 10, tenths % 10)
    };
    let line = match total {
        Some(t) => format!("Downloading {label}: {} / {}", mb(done), mb(t)),
        None => format!("Downloading {label}: {}", mb(done)),
    };
    let _ = tx.send(line);
}

impl ReqwestDownloader {
    #[must_use]
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            .user_agent(concat!("kaarrot/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(30))
            .read_timeout(Duration::from_secs(60))
            .redirect(kaarrot_binaries::installer::no_downgrade_redirects())
            .build()
            .unwrap_or_default();
        Self { client }
    }
}

impl Default for ReqwestDownloader {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Downloader for ReqwestDownloader {
    async fn download(&self, url: &str) -> Result<Vec<u8>, DownloadError> {
        self.download_with_progress(url, &|_, _| {}).await
    }

    async fn download_with_progress(
        &self,
        url: &str,
        progress: &(dyn Fn(u64, Option<u64>) + Send + Sync),
    ) -> Result<Vec<u8>, DownloadError> {
        let transport = |e: reqwest::Error| DownloadError::Transport {
            url: url.to_owned(),
            reason: e.to_string(),
        };
        let mut resp = self
            .client
            .get(url)
            .send()
            .await
            .map_err(transport)?
            .error_for_status()
            .map_err(transport)?;
        let total = resp.content_length();
        let cap = total.map_or(0, |n| n.min(64 * 1024 * 1024) as usize);
        let mut buf = Vec::with_capacity(cap);
        progress(0, total);
        while let Some(chunk) = resp.chunk().await.map_err(transport)? {
            buf.extend_from_slice(&chunk);
            progress(buf.len() as u64, total);
        }
        Ok(buf)
    }
}

#[async_trait]
impl kaarrot_services::supervise::Downloader for ReqwestDownloader {
    async fn download(
        &self,
        url: &str,
    ) -> Result<Vec<u8>, kaarrot_services::supervise::DownloadError> {
        kaarrot_services::supervise::Downloader::download_with_progress(self, url, &|_, _| {}).await
    }

    async fn download_with_progress(
        &self,
        url: &str,
        progress: &(dyn Fn(u64, Option<u64>) + Send + Sync),
    ) -> Result<Vec<u8>, kaarrot_services::supervise::DownloadError> {
        Downloader::download_with_progress(self, url, progress)
            .await
            .map_err(|e| match e {
                DownloadError::Transport { url, reason } => {
                    kaarrot_services::supervise::DownloadError::Transport { url, reason }
                }
                other => kaarrot_services::supervise::DownloadError::Transport {
                    url: url.to_owned(),
                    reason: other.to_string(),
                },
            })
    }
}

pub type ProgressTx = tokio::sync::mpsc::UnboundedSender<String>;

fn note(progress: Option<&ProgressTx>, msg: impl Into<String>) {
    if let Some(tx) = progress {
        let _ = tx.send(msg.into());
    }
}

pub(crate) async fn fetch_verified_listing(
    dl: &dyn Downloader,
    public_key: &str,
    channel: kaarrot_php::base::Channel,
) -> Result<String, PhpError> {
    let body = dl.download(&listing_url(channel)).await?;
    let sig = dl.download(&listing_sig_url(channel)).await?;
    let sig = String::from_utf8_lossy(&sig);
    kaarrot_update::verify_minisign(public_key, &sig, &body).map_err(|e| {
        tracing::warn!(error = %e, "php listing signature verification failed");
        PhpError::ListingUntrusted
    })?;
    String::from_utf8(body).map_err(|e| PhpError::ListingParse {
        detail: format!("listing body is not valid UTF-8: {e}"),
    })
}

pub async fn install(
    version: PhpVersion,
    dirs: &PlatformDirs,
    dl: &dyn Downloader,
    public_key: &str,
    progress: Option<&ProgressTx>,
) -> Result<(), PhpError> {
    let (os, arch) = current_os_arch()?;
    let channel = kaarrot_php::base::Channel::of(version);
    note(progress, format!("Resolving PHP {version}…"));
    let listing = fetch_verified_listing(dl, public_key, channel).await?;
    let artifact = kaarrot_php::base::resolve_from_listing(&listing, version, os, arch, channel)?;
    tracing::info!(%version, patch = %artifact.full_version, revision = artifact.revision, "resolved PHP build; downloading");
    note(
        progress,
        format!("Found PHP {} — downloading…", artifact.full_version),
    );

    let php_root = dirs.data.join("php");
    fs_ctx(std::fs::create_dir_all(&php_root), &php_root)?;

    let staging = php_root.join(format!(
        ".staging-{}-{}",
        artifact.install_dir_name,
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&staging);

    if let Err(e) = stage(&artifact, dl, &staging, progress).await {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(e);
    }

    note(progress, "Finalising install…");
    let final_dir = php_root.join(&artifact.install_dir_name);
    if final_dir.exists() {
        if let Err(e) = std::fs::remove_dir_all(&final_dir) {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(fs_err(&final_dir, &e));
        }
    }
    fs_ctx(std::fs::rename(&staging, &final_dir), &final_dir)
}

pub fn write_cli_ini(
    dirs: &PlatformDirs,
    settings: &std::collections::BTreeMap<String, String>,
    ca_bundle: Option<&Path>,
    extensions: &std::collections::BTreeMap<PhpVersion, Vec<kaarrot_config::ExtEntry>>,
    version_settings: &std::collections::BTreeMap<
        PhpVersion,
        std::collections::BTreeMap<String, String>,
    >,
    directives: &std::collections::BTreeMap<PhpVersion, std::collections::BTreeMap<String, String>>,
) -> std::io::Result<()> {
    std::fs::create_dir_all(&dirs.data)?;
    let base = decorate_cli_ini(
        &kaarrot_core::domain::php_settings::render_cli_ini(settings),
        ca_bundle,
    );
    kaarrot_php::base::io::atomic_write::write(&dirs.data.join("php-cli.ini"), base.as_bytes())?;

    let no_overrides = std::collections::BTreeMap::new();
    let installed =
        kaarrot_php::base::discover_bundled(dirs).map_err(|e| std::io::Error::other(e.to_string()))?;
    for (v, _) in installed {
        let refs: Vec<(&str, bool)> = extensions
            .get(&v)
            .map(|es| {
                es.iter()
                    .filter(|e| Path::new(&e.path).is_file())
                    .map(|e| (e.path.as_str(), e.zend))
                    .collect()
            })
            .unwrap_or_default();
        let effective = kaarrot_core::domain::php_settings::merge_effective(
            settings,
            version_settings.get(&v).unwrap_or(&no_overrides),
        );
        let mut body = kaarrot_core::domain::php_settings::render_cli_ini_with_ext(&effective, &refs);
        if let Some(dirs_for_v) = directives.get(&v) {
            body.push_str(&kaarrot_core::domain::php_directives::render_ini_lines(dirs_for_v));
        }
        let contents = decorate_cli_ini(&body, ca_bundle);
        let name = format!("php-cli-{}.{}.ini", v.major, v.minor);
        kaarrot_php::base::io::atomic_write::write(&dirs.data.join(name), contents.as_bytes())?;
    }
    Ok(())
}

fn decorate_cli_ini(body: &str, ca_bundle: Option<&Path>) -> String {
    let mut contents = format!(
        "; Generated by Kaarrot — CLI PHP defaults (PHPRC target). Manage via the GUI or `kaarrot`.\n{body}"
    );
    if let Some(path) = ca_bundle {
        use std::fmt::Write as _;
        if let Some(p) = kaarrot_core::domain::php_settings::sanitize_ca_bundle_path(path) {
            let _ = write!(contents, "openssl.cafile = {p}\ncurl.cainfo = {p}\n");
        }
    }
    contents
}

const VERSION_MARKER: &str = ".kaarrot-version";

const REVISION_MARKER: &str = ".kaarrot-revision";

async fn stage(
    artifact: &Artifact,
    dl: &dyn Downloader,
    staging: &Path,
    progress: Option<&ProgressTx>,
) -> Result<(), PhpError> {
    fetch_and_extract(
        dl,
        &artifact.cli_url,
        &artifact.cli_sha256,
        BinaryKind::Cli,
        staging,
        progress,
        "CLI",
    )
    .await?;
    fetch_and_extract(
        dl,
        &artifact.fpm_url,
        &artifact.fpm_sha256,
        BinaryKind::Fpm,
        staging,
        progress,
        "FPM",
    )
    .await?;
    fs_ctx(std::fs::create_dir_all(staging), staging)?;
    let marker = staging.join(VERSION_MARKER);
    fs_ctx(std::fs::write(&marker, &artifact.full_version), &marker)?;
    let rev_marker = staging.join(REVISION_MARKER);
    fs_ctx(
        std::fs::write(&rev_marker, artifact.revision.to_string()),
        &rev_marker,
    )?;
    Ok(())
}

#[must_use]
pub fn installed_patch(dirs: &PlatformDirs, minor: PhpVersion) -> Option<String> {
    let marker = dirs
        .data
        .join("php")
        .join(format!("php-{}.{}", minor.major, minor.minor))
        .join(VERSION_MARKER);
    let v = std::fs::read_to_string(marker).ok()?;
    let v = v.trim().to_owned();
    if v.is_empty() {
        None
    } else {
        Some(v)
    }
}

#[must_use]
pub fn installed_revision(dirs: &PlatformDirs, minor: PhpVersion) -> u32 {
    let marker = dirs
        .data
        .join("php")
        .join(format!("php-{}.{}", minor.major, minor.minor))
        .join(REVISION_MARKER);
    std::fs::read_to_string(marker)
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0)
}

async fn fetch_and_extract(
    dl: &dyn Downloader,
    url: &str,
    expected_sha256: &str,
    kind: BinaryKind,
    staging: &Path,
    progress: Option<&ProgressTx>,
    label: &str,
) -> Result<(), PhpError> {
    tracing::info!(%url, "downloading PHP binary");
    let bytes = match progress {
        Some(tx) => {
            let last = AtomicU64::new(u64::MAX);
            let cb = |done: u64, total: Option<u64>| {
                emit_byte_progress(tx, label, done, total, &last);
            };
            dl.download_with_progress(url, &cb).await?
        }
        None => dl.download(url).await?,
    };
    if !kaarrot_update::sha256_hex(&bytes).eq_ignore_ascii_case(expected_sha256) {
        tracing::warn!(%url, "PHP tarball sha256 mismatch");
        return Err(PhpError::ShaMismatch {
            file: url.to_owned(),
        });
    }
    let binary = extract_member(&bytes, kind, url)?;

    let mut target = staging.to_path_buf();
    for seg in kind.install_segments() {
        target.push(seg);
    }
    if let Some(parent) = target.parent() {
        fs_ctx(std::fs::create_dir_all(parent), parent)?;
    }
    fs_ctx(std::fs::write(&target, binary), &target)?;
    make_executable(&target)?;
    Ok(())
}

fn extract_member(gz_bytes: &[u8], kind: BinaryKind, url: &str) -> Result<Vec<u8>, PhpError> {
    let want = kind.archive_member();
    let decoder = flate2::read::GzDecoder::new(gz_bytes);
    let mut archive = tar::Archive::new(decoder);
    let entries = archive.entries().map_err(|e| extract_err(url, &e))?;

    let mut found: Option<Vec<u8>> = None;
    for entry in entries {
        let mut entry = entry.map_err(|e| extract_err(url, &e))?;
        let path = entry.path().map_err(|e| extract_err(url, &e))?;
        let name = path.to_string_lossy().into_owned();
        if !is_safe_member(&name) {
            return Err(extract_msg(url, format!("unsafe archive member {name:?}")));
        }
        if !entry.header().entry_type().is_file() {
            return Err(extract_msg(
                url,
                format!("archive contains a non-regular entry {name:?}"),
            ));
        }
        if path.file_name().and_then(|s| s.to_str()) != Some(want) {
            return Err(extract_msg(
                url,
                format!("unexpected archive member {name:?}"),
            ));
        }
        if found.is_some() {
            return Err(extract_msg(url, format!("duplicate {want:?} in archive")));
        }
        let mut buf = Vec::new();
        entry
            .read_to_end(&mut buf)
            .map_err(|e| extract_err(url, &e))?;
        found = Some(buf);
    }
    found.ok_or_else(|| extract_msg(url, format!("{want:?} not found in archive")))
}

#[cfg(unix)]
fn make_executable(path: &Path) -> Result<(), PhpError> {
    use std::os::unix::fs::PermissionsExt;
    fs_ctx(
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)),
        path,
    )
}

#[cfg(not(unix))]
fn make_executable(_path: &Path) -> Result<(), PhpError> {
    Ok(())
}

fn fs_ctx<T>(r: std::io::Result<T>, path: &Path) -> Result<T, PhpError> {
    r.map_err(|e| fs_err(path, &e))
}

fn fs_err(path: &Path, e: &std::io::Error) -> PhpError {
    PhpError::Extract {
        what: path.display().to_string(),
        detail: e.to_string(),
    }
}

fn extract_err(url: &str, e: &dyn std::fmt::Display) -> PhpError {
    extract_msg(url, e.to_string())
}

fn extract_msg(url: &str, detail: String) -> PhpError {
    PhpError::Extract {
        what: url.to_owned(),
        detail,
    }
}

#[must_use]
pub fn cli_binary_path(dirs: &PlatformDirs, version: PhpVersion) -> PathBuf {
    let mut p = dirs
        .data
        .join("php")
        .join(format!("php-{}.{}", version.major, version.minor));
    for seg in BinaryKind::Cli.install_segments() {
        p.push(seg);
    }
    p
}

#[must_use]
pub fn cli_phprc(dirs: &PlatformDirs, version: PhpVersion) -> Option<PathBuf> {
    let per_version = dirs
        .data
        .join(format!("php-cli-{}.{}.ini", version.major, version.minor));
    if per_version.is_file() {
        return Some(per_version);
    }
    let base = dirs.data.join("php-cli.ini");
    base.is_file().then_some(base)
}

#[must_use]
pub fn shim_dir(dirs: &PlatformDirs) -> PathBuf {
    dirs.data.join("bin")
}

#[cfg(unix)]
pub(crate) fn place_symlink(link: &Path, target: &Path) -> Result<(), PhpError> {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let parent = link
        .parent()
        .ok_or_else(|| fs_err(link, &std::io::Error::other("shim link has no parent")))?;
    let name = link
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| fs_err(link, &std::io::Error::other("shim link has no file name")))?;
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = parent.join(format!(".{name}.tmp-{}-{seq}", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    fs_ctx(std::os::unix::fs::symlink(target, &tmp), &tmp)?;
    fs_ctx(std::fs::rename(&tmp, link), link)?;
    Ok(())
}

#[cfg(unix)]
pub fn set_default_shim(dirs: &PlatformDirs, kaarrot_bin: &Path) -> Result<PathBuf, PhpError> {
    let bin = shim_dir(dirs);
    fs_ctx(std::fs::create_dir_all(&bin), &bin)?;
    place_symlink(&bin.join("php"), kaarrot_bin)?;
    Ok(bin)
}

#[cfg(not(unix))]
pub fn set_default_shim(dirs: &PlatformDirs, _kaarrot_bin: &Path) -> Result<PathBuf, PhpError> {
    Ok(shim_dir(dirs))
}

#[cfg(unix)]
fn versioned_shim_name(v: PhpVersion, cover: bool) -> String {
    if cover {
        format!("php{}.{}cover", v.major, v.minor)
    } else {
        format!("php{}.{}", v.major, v.minor)
    }
}

#[cfg(unix)]
fn managed_shim_version(name: &str) -> Option<PhpVersion> {
    let rest = name.strip_prefix("php")?;
    let rest = rest.strip_suffix("cover").unwrap_or(rest);
    let (maj, min) = rest.split_once('.')?;
    if maj.is_empty() || min.is_empty() {
        return None;
    }
    let major: u8 = maj.parse().ok()?;
    let minor: u8 = min.parse().ok()?;
    if maj != major.to_string() || min != minor.to_string() {
        return None;
    }
    Some(PhpVersion::new(major, minor))
}

#[cfg(unix)]
pub fn reconcile_shims(dirs: &PlatformDirs, kaarrot_bin: &Path) -> Result<(), PhpError> {
    let bin = shim_dir(dirs);
    fs_ctx(std::fs::create_dir_all(&bin), &bin)?;

    let installed: Vec<PhpVersion> = kaarrot_php::base::discover_bundled(dirs)
        .map_err(|e| {
            fs_err(
                &dirs.data.join("php"),
                &std::io::Error::other(e.to_string()),
            )
        })?
        .into_iter()
        .map(|(v, _)| v)
        .collect();

    for &v in &installed {
        place_symlink(&bin.join(versioned_shim_name(v, false)), kaarrot_bin)?;
        if !v.is_legacy() {
            place_symlink(&bin.join(versioned_shim_name(v, true)), kaarrot_bin)?;
        }
    }
    place_symlink(&bin.join("phpcover"), kaarrot_bin)?;

    if !installed.is_empty() {
        let php = bin.join("php");
        if std::fs::read_link(&php).ok().as_deref() != Some(kaarrot_bin) {
            place_symlink(&php, kaarrot_bin)?;
        }
    }

    let entries = match std::fs::read_dir(&bin) {
        Ok(e) => e,
        Err(ref e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(fs_err(&bin, &e)),
    };
    for entry in entries.flatten() {
        let fname = entry.file_name();
        let Some(name) = fname.to_str() else { continue };
        if name == "php" || name == "phpcover" {
            continue;
        }
        let Some(v) = managed_shim_version(name) else {
            continue;
        };
        let stale_legacy_cover = name.ends_with("cover") && v.is_legacy();
        if installed.contains(&v) && !stale_legacy_cover {
            continue;
        }
        let path = entry.path();
        let is_link = std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink());
        if is_link {
            let _ = std::fs::remove_file(&path);
        }
    }
    Ok(())
}

#[cfg(not(unix))]
pub fn reconcile_shims(_dirs: &PlatformDirs, _kaarrot_bin: &Path) -> Result<(), PhpError> {
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use std::io::Write as _;

    fn gzip_tar_single(name: &str, body: &[u8], mode: u32) -> Vec<u8> {
        let mut header = tar::Header::new_gnu();
        header.set_path(name).unwrap();
        header.set_size(body.len() as u64);
        header.set_mode(mode);
        header.set_entry_type(tar::EntryType::Regular);
        header.set_cksum();
        let mut tar_bytes = Vec::new();
        {
            let mut builder = tar::Builder::new(&mut tar_bytes);
            builder.append(&header, body).unwrap();
            builder.finish().unwrap();
        }
        let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        enc.write_all(&tar_bytes).unwrap();
        enc.finish().unwrap()
    }

    fn gzip_tar_symlink(name: &str, target: &str) -> Vec<u8> {
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_size(0);
        header.set_mode(0o777);
        let mut tar_bytes = Vec::new();
        {
            let mut builder = tar::Builder::new(&mut tar_bytes);
            builder.append_link(&mut header, name, target).unwrap();
            builder.finish().unwrap();
        }
        let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        enc.write_all(&tar_bytes).unwrap();
        enc.finish().unwrap()
    }

    #[test]
    fn write_cli_ini_appends_cert_lines_only_with_a_bundle() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = dirs_in(tmp.path());
        let settings = std::collections::BTreeMap::new();

        let exts = std::collections::BTreeMap::new();
        let no_vs = std::collections::BTreeMap::new();
        let no_dirs = std::collections::BTreeMap::new();
        write_cli_ini(&dirs, &settings, None, &exts, &no_vs, &no_dirs).unwrap();
        let without = std::fs::read_to_string(dirs.data.join("php-cli.ini")).unwrap();
        assert!(!without.contains("openssl.cafile"));
        assert!(!without.contains("curl.cainfo"));

        let bundle = dirs.data.join("cacert.pem");
        write_cli_ini(&dirs, &settings, Some(&bundle), &exts, &no_vs, &no_dirs).unwrap();
        let with = std::fs::read_to_string(dirs.data.join("php-cli.ini")).unwrap();
        assert!(with.contains(&format!("openssl.cafile = {}\n", bundle.display())));
        assert!(with.contains(&format!("curl.cainfo = {}\n", bundle.display())));

        for bad in ["/d/ca\ncert.pem", "/d/ca;cert.pem", "/d/ca#cert.pem"] {
            write_cli_ini(
                &dirs,
                &settings,
                Some(Path::new(bad)),
                &exts,
                &no_vs,
                &no_dirs,
            )
            .unwrap();
            let injected = std::fs::read_to_string(dirs.data.join("php-cli.ini")).unwrap();
            assert!(
                !injected.contains("openssl.cafile"),
                "not skipped for {bad:?}"
            );
            assert!(!injected.contains("curl.cainfo"), "not skipped for {bad:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn write_cli_ini_scopes_overrides_and_directives_to_the_version_file() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = dirs_in(tmp.path());
        let fpm_dir = dirs.data.join("php").join("php-8.3").join("sbin");
        std::fs::create_dir_all(&fpm_dir).unwrap();
        std::fs::write(fpm_dir.join("php-fpm"), b"#!/bin/sh\n").unwrap();

        let settings =
            std::collections::BTreeMap::from([("memory_limit".to_string(), "512M".to_string())]);
        let exts = std::collections::BTreeMap::new();
        let v83 = kaarrot_core::domain::PhpVersion::new(8, 3);
        let version_settings = std::collections::BTreeMap::from([(
            v83,
            std::collections::BTreeMap::from([("memory_limit".to_string(), "1G".to_string())]),
        )]);
        let directives = std::collections::BTreeMap::from([(
            v83,
            std::collections::BTreeMap::from([("xdebug.mode".to_string(), "debug".to_string())]),
        )]);
        write_cli_ini(
            &dirs,
            &settings,
            None,
            &exts,
            &version_settings,
            &directives,
        )
        .unwrap();

        let base = std::fs::read_to_string(dirs.data.join("php-cli.ini")).unwrap();
        assert!(base.contains("memory_limit = 512M\n"), "got: {base}");
        assert!(!base.contains("1G"), "override leaked into base: {base}");
        assert!(
            !base.contains("xdebug.mode"),
            "directive leaked into base: {base}"
        );

        let per = std::fs::read_to_string(dirs.data.join("php-cli-8.3.ini")).unwrap();
        assert!(per.contains("memory_limit = 1G\n"), "got: {per}");
        assert!(!per.contains("512M"), "global shadowed override: {per}");
        assert!(per.contains("xdebug.mode = debug\n"), "got: {per}");
    }

    #[test]
    fn extract_member_returns_the_single_binary() {
        let gz = gzip_tar_single("php", b"ELF-cli-bytes", 0o755);
        let out = extract_member(&gz, BinaryKind::Cli, "u").unwrap();
        assert_eq!(out, b"ELF-cli-bytes");
    }

    #[test]
    fn extract_member_rejects_wrong_name() {
        let gz = gzip_tar_single("evil", b"x", 0o755);
        assert!(extract_member(&gz, BinaryKind::Cli, "u").is_err());
    }

    #[test]
    fn extract_member_rejects_symlink_entry() {
        let gz = gzip_tar_symlink("php", "/home/user/.bashrc");
        let err = extract_member(&gz, BinaryKind::Cli, "u").unwrap_err();
        assert!(matches!(err, PhpError::Extract { .. }), "got {err:?}");
    }

    fn dirs_in(tmp: &Path) -> PlatformDirs {
        PlatformDirs {
            config: tmp.join("c"),
            data: tmp.join("d"),
            state: tmp.join("s"),
            cache: tmp.join("ca"),
            runtime: tmp.join("r"),
        }
    }

    #[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]
    struct FakeDownloader {
        manifest: String,
        minisig: String,
        cli: Vec<u8>,
        fpm: Vec<u8>,
    }

    #[async_trait]
    impl Downloader for FakeDownloader {
        async fn download(&self, url: &str) -> Result<Vec<u8>, DownloadError> {
            if url.ends_with(".minisig") {
                Ok(self.minisig.clone().into_bytes())
            } else if url.contains(".json") {
                Ok(self.manifest.clone().into_bytes())
            } else if url.contains("-cli-") {
                Ok(self.cli.clone())
            } else if url.contains("-fpm-") {
                Ok(self.fpm.clone())
            } else {
                Err(DownloadError::Transport {
                    url: url.to_owned(),
                    reason: "unexpected url".into(),
                })
            }
        }
    }

    #[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]
    fn signed_manifest_for(
        php: &str,
        minor: &str,
        revision: u32,
        cli: &[u8],
        fpm: &[u8],
    ) -> crate::base::test_support::SignedManifest {
        let (os, arch) = current_os_arch().unwrap();
        let manifest = format!(
            r#"{{ "schema": 1, "builds": [
                {{ "php": "{php}", "minor": "{minor}", "os": "{os}", "arch": "{arch}", "revision": {revision},
                   "cli": {{ "file": "php-{php}-{revision}-cli-{os}-{arch}.tar.gz", "sha256": "{cli_sha}", "size": {cli_len} }},
                   "fpm": {{ "file": "php-{php}-{revision}-fpm-{os}-{arch}.tar.gz", "sha256": "{fpm_sha}", "size": {fpm_len} }} }}
            ] }}"#,
            os = os.as_str(),
            arch = arch.as_str(),
            cli_sha = kaarrot_update::sha256_hex(cli),
            fpm_sha = kaarrot_update::sha256_hex(fpm),
            cli_len = cli.len(),
            fpm_len = fpm.len(),
        );
        crate::base::test_support::sign_manifest(&manifest)
    }

    #[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]
    const KEY: &str = kaarrot_update::PHP_LISTING_PUBLIC_KEY;

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[tokio::test]
    async fn install_lays_down_both_binaries_executable() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = dirs_in(tmp.path());
        let cli = gzip_tar_single("php", b"CLI-BYTES", 0o755);
        let fpm = gzip_tar_single("php-fpm", b"FPM-BYTES", 0o755);
        let signed = signed_manifest_for("8.5.7", "8.5", 1, &cli, &fpm);
        let dl = FakeDownloader {
            manifest: signed.manifest.clone(),
            minisig: signed.minisig.clone(),
            cli,
            fpm,
        };

        install(PhpVersion::new(8, 5), &dirs, &dl, &signed.public_key, None)
            .await
            .unwrap();

        let base = dirs.data.join("php").join("php-8.5");
        assert_eq!(
            std::fs::read(base.join("bin").join("php")).unwrap(),
            b"CLI-BYTES"
        );
        assert_eq!(
            std::fs::read(base.join("sbin").join("php-fpm")).unwrap(),
            b"FPM-BYTES"
        );
        assert_eq!(
            installed_patch(&dirs, PhpVersion::new(8, 5)).as_deref(),
            Some("8.5.7")
        );
        assert_eq!(installed_revision(&dirs, PhpVersion::new(8, 5)), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(base.join("bin").join("php"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o111, 0o111, "cli binary should be executable");
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[tokio::test]
    async fn install_rejects_sha_mismatch_and_writes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = dirs_in(tmp.path());
        let cli = gzip_tar_single("php", b"CLI-BYTES", 0o755);
        let fpm = gzip_tar_single("php-fpm", b"FPM-BYTES", 0o755);
        let signed = signed_manifest_for("8.5.7", "8.5", 1, &cli, &fpm);
        let dl = FakeDownloader {
            manifest: signed.manifest.clone(),
            minisig: signed.minisig.clone(),
            cli: gzip_tar_single("php", b"TAMPERED", 0o755),
            fpm,
        };
        let err = install(PhpVersion::new(8, 5), &dirs, &dl, &signed.public_key, None)
            .await
            .unwrap_err();
        assert!(matches!(err, PhpError::ShaMismatch { .. }), "got {err:?}");
        assert!(!dirs.data.join("php").join("php-8.5").exists());
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[tokio::test]
    async fn install_rejects_untrusted_listing() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = dirs_in(tmp.path());
        let cli = gzip_tar_single("php", b"CLI-BYTES", 0o755);
        let fpm = gzip_tar_single("php-fpm", b"FPM-BYTES", 0o755);
        let signed = signed_manifest_for("8.5.7", "8.5", 1, &cli, &fpm);
        let dl = FakeDownloader {
            manifest: signed.manifest.clone(),
            minisig: signed.minisig.clone(),
            cli,
            fpm,
        };
        let err = install(PhpVersion::new(8, 5), &dirs, &dl, KEY, None)
            .await
            .unwrap_err();
        assert!(matches!(err, PhpError::ListingUntrusted), "got {err:?}");
        assert!(!dirs.data.join("php").join("php-8.5").exists());
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[tokio::test]
    async fn fetch_verified_listing_rejects_tampered_body() {
        let cli = gzip_tar_single("php", b"CLI-BYTES", 0o755);
        let fpm = gzip_tar_single("php-fpm", b"FPM-BYTES", 0o755);
        let signed = signed_manifest_for("8.5.7", "8.5", 1, &cli, &fpm);
        let dl = FakeDownloader {
            manifest: signed.manifest.replace("8.5.7", "8.5.9"),
            minisig: signed.minisig.clone(),
            cli,
            fpm,
        };
        let err = fetch_verified_listing(&dl, &signed.public_key, kaarrot_php::base::Channel::Stable)
            .await
            .unwrap_err();
        assert!(matches!(err, PhpError::ListingUntrusted), "got {err:?}");
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[tokio::test]
    async fn install_legacy_version_lands_in_versioned_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = dirs_in(tmp.path());
        let cli = gzip_tar_single("php", b"LEGACY-CLI", 0o755);
        let fpm = gzip_tar_single("php-fpm", b"LEGACY-FPM", 0o755);
        let signed = signed_manifest_for("7.4.33", "7.4", 1, &cli, &fpm);
        let dl = FakeDownloader {
            manifest: signed.manifest.clone(),
            minisig: signed.minisig.clone(),
            cli,
            fpm,
        };
        install(PhpVersion::new(7, 4), &dirs, &dl, &signed.public_key, None)
            .await
            .unwrap();
        assert!(dirs
            .data
            .join("php")
            .join("php-7.4")
            .join("bin")
            .join("php")
            .exists());
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[tokio::test]
    async fn install_errors_when_version_not_published_and_writes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = dirs_in(tmp.path());
        let cli = gzip_tar_single("php", b"x", 0o755);
        let fpm = gzip_tar_single("php-fpm", b"y", 0o755);
        let signed = signed_manifest_for("8.4.21", "8.4", 1, &cli, &fpm);
        let dl = FakeDownloader {
            manifest: signed.manifest.clone(),
            minisig: signed.minisig.clone(),
            cli,
            fpm,
        };
        let err = install(PhpVersion::new(8, 5), &dirs, &dl, &signed.public_key, None)
            .await
            .unwrap_err();
        assert!(
            matches!(err, PhpError::VersionUnavailable { .. }),
            "got {err:?}"
        );
        assert!(!dirs.data.join("php").join("php-8.5").exists());
    }

    #[test]
    fn cli_binary_path_layout() {
        let dirs = PlatformDirs {
            config: "/c".into(),
            data: "/d".into(),
            state: "/s".into(),
            cache: "/ca".into(),
            runtime: "/r".into(),
        };
        assert_eq!(
            cli_binary_path(&dirs, PhpVersion::new(8, 5)),
            PathBuf::from("/d/php/php-8.5/bin/php")
        );
    }

    #[test]
    fn cli_phprc_prefers_per_version_then_base_then_none() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = PlatformDirs {
            config: tmp.path().join("c"),
            data: tmp.path().join("d"),
            state: tmp.path().join("s"),
            cache: tmp.path().join("ca"),
            runtime: tmp.path().join("r"),
        };
        std::fs::create_dir_all(&dirs.data).unwrap();
        let v = PhpVersion::new(8, 5);

        assert_eq!(cli_phprc(&dirs, v), None);

        let base = dirs.data.join("php-cli.ini");
        std::fs::write(&base, "; base\n").unwrap();
        assert_eq!(cli_phprc(&dirs, v), Some(base.clone()));

        let per_version = dirs.data.join("php-cli-8.5.ini");
        std::fs::write(&per_version, "; per-version\n").unwrap();
        assert_eq!(cli_phprc(&dirs, v), Some(per_version));
    }

    #[cfg(unix)]
    #[test]
    fn managed_shim_version_matches_only_canonical_names() {
        assert_eq!(managed_shim_version("php8.4"), Some(PhpVersion::new(8, 4)));
        assert_eq!(
            managed_shim_version("php8.4cover"),
            Some(PhpVersion::new(8, 4))
        );
        assert_eq!(managed_shim_version("php"), None);
        assert_eq!(managed_shim_version("phpcover"), None);
        assert_eq!(managed_shim_version("php8"), None);
        assert_eq!(managed_shim_version("php8.4.1"), None);
        assert_eq!(managed_shim_version("phpunit"), None);
        assert_eq!(managed_shim_version("php8.4covers"), None);
        assert_eq!(managed_shim_version("php08.04"), None);
        assert_eq!(managed_shim_version("php8.04"), None);
    }

    #[cfg(unix)]
    #[test]
    fn versioned_shim_name_is_dotted() {
        let v = PhpVersion::new(8, 4);
        assert_eq!(versioned_shim_name(v, false), "php8.4");
        assert_eq!(versioned_shim_name(v, true), "php8.4cover");
    }

    #[cfg(unix)]
    #[test]
    fn reconcile_creates_versioned_and_cover_shims_and_prunes_stale() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = dirs_in(tmp.path());
        let kaarrot_bin = tmp.path().join("kaarrot");
        std::fs::write(&kaarrot_bin, b"#!fake").unwrap();

        let mk = |v: PhpVersion| {
            let base = dirs
                .data
                .join("php")
                .join(format!("php-{}.{}", v.major, v.minor));
            std::fs::create_dir_all(base.join("bin")).unwrap();
            std::fs::create_dir_all(base.join("sbin")).unwrap();
            std::fs::write(base.join("bin").join("php"), b"cli").unwrap();
            std::fs::write(base.join("sbin").join("php-fpm"), b"fpm").unwrap();
        };
        mk(PhpVersion::new(8, 4));

        let bin = shim_dir(&dirs);
        std::fs::create_dir_all(&bin).unwrap();
        std::os::unix::fs::symlink(&kaarrot_bin, bin.join("php8.2cover")).unwrap();
        std::fs::write(bin.join("keep.txt"), b"user file").unwrap();

        reconcile_shims(&dirs, &kaarrot_bin).unwrap();

        assert!(bin.join("php8.4cover").exists());
        assert!(bin.join("phpcover").exists());
        assert_eq!(std::fs::read_link(bin.join("php8.4")).unwrap(), kaarrot_bin);
        assert_eq!(std::fs::read_link(bin.join("php")).unwrap(), kaarrot_bin);
        assert!(!bin.join("php8.2cover").exists());
        assert!(bin.join("keep.txt").exists());
    }

    #[cfg(unix)]
    #[test]
    fn reconcile_gives_legacy_a_version_shim_but_no_cover_shim() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = dirs_in(tmp.path());
        let kaarrot_bin = tmp.path().join("kaarrot");
        std::fs::write(&kaarrot_bin, b"#!fake").unwrap();

        let mk = |v: PhpVersion| {
            let base = dirs
                .data
                .join("php")
                .join(format!("php-{}.{}", v.major, v.minor));
            std::fs::create_dir_all(base.join("bin")).unwrap();
            std::fs::create_dir_all(base.join("sbin")).unwrap();
            std::fs::write(base.join("bin").join("php"), b"cli").unwrap();
            std::fs::write(base.join("sbin").join("php-fpm"), b"fpm").unwrap();
        };
        mk(PhpVersion::new(7, 4));
        mk(PhpVersion::new(8, 4));

        let bin = shim_dir(&dirs);
        std::fs::create_dir_all(&bin).unwrap();
        std::os::unix::fs::symlink(&kaarrot_bin, bin.join("php7.4cover")).unwrap();

        reconcile_shims(&dirs, &kaarrot_bin).unwrap();

        assert!(
            bin.join("php7.4").exists(),
            "legacy version shim is created"
        );
        assert!(
            !bin.join("php7.4cover").exists(),
            "no cover shim for a legacy version, and a stale one is pruned"
        );
        assert!(bin.join("php8.4cover").exists(), "stable cover shim stays");
    }

    #[cfg(unix)]
    #[test]
    fn reconcile_points_php_at_wrapper_regardless_of_config_default() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = dirs_in(tmp.path());
        let kaarrot_bin = tmp.path().join("kaarrot");
        std::fs::write(&kaarrot_bin, b"#!fake").unwrap();
        let base = dirs.data.join("php").join("php-8.4");
        std::fs::create_dir_all(base.join("bin")).unwrap();
        std::fs::create_dir_all(base.join("sbin")).unwrap();
        std::fs::write(base.join("bin").join("php"), b"cli").unwrap();
        std::fs::write(base.join("sbin").join("php-fpm"), b"fpm").unwrap();

        reconcile_shims(&dirs, &kaarrot_bin).unwrap();

        assert_eq!(
            std::fs::read_link(shim_dir(&dirs).join("php")).unwrap(),
            kaarrot_bin
        );
        assert!(shim_dir(&dirs).join("php8.4cover").exists());
    }
}
