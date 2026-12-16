use std::path::{Path, PathBuf};
use std::process::Stdio;

use anyhow::{anyhow, Context, Result};
use kaarrot_ipc::Event;
use sqlx::Row;
use tokio::io::AsyncWriteExt as _;
use tokio::process::Command;

use kaarrot_binaries::installer::http_client;
use kaarrot_platform::ctx::Ctx;
use kaarrot_platform::find_in_tree;

use super::registry::{AppSpec, InstallMethod};

pub use kaarrot_core::AppInstallProgress;

const COMPOSER_URL: &str = "https://getcomposer.org/download/latest-stable/composer.phar";
const WORDPRESS_LATEST_URL: &str = "https://wordpress.org/latest.zip";

#[derive(Default, Clone, Copy)]
pub struct TemplateOptions<'a> {
    pub wordpress: Option<&'a kaarrot_core::WordPressSetupOptions>,
    pub laravel: Option<&'a kaarrot_core::LaravelSetupOptions>,
}

pub async fn write_blank_starter(root_path: &Path, project_name: &str) -> Result<()> {
    let index = root_path.join("index.php");
    if !index.exists() {
        let body = format!(
            "<?php\nphpinfo();\n// {project_name} — created by Kaarrot\n",
            project_name = project_name
        );
        tokio::fs::write(&index, body).await?;
    }
    Ok(())
}

pub async fn install(
    ctx: &Ctx,
    db: &sqlx::SqlitePool,
    php_version: &str,
    spec: &AppSpec,
    root_path: &Path,
    project_name: &str,
    options: TemplateOptions<'_>,
) -> Result<()> {
    emit_progress(ctx, spec.id, "Starting install…", 5);
    match &spec.method {
        InstallMethod::Blank => write_blank_starter(root_path, project_name).await?,
        InstallMethod::WordPressArchive => {
            let core_version = options.wordpress.and_then(|w| w.core_version.as_deref());
            install_wordpress(ctx, root_path, core_version).await?;
        }
        InstallMethod::ComposerCreate {
            package,
            post_artisan,
        } => {
            let php_exe = resolve_php_cli(db, php_version).await?;
            match options.laravel.filter(|_| spec.id == "laravel") {
                Some(laravel) => {
                    install_laravel_via_installer(ctx, &php_exe, root_path, laravel).await?;
                }
                None => {
                    install_composer_project(
                        ctx,
                        &php_exe,
                        spec.id,
                        root_path,
                        package,
                        *post_artisan,
                    )
                    .await?;
                }
            }
        }
    }
    emit_progress(ctx, spec.id, "Done", 100);
    Ok(())
}

pub fn wordpress_zip_url(core_version: Option<&str>) -> Result<String> {
    let Some(version) = core_version.map(str::trim).filter(|v| !v.is_empty()) else {
        return Ok(WORDPRESS_LATEST_URL.to_string());
    };
    let shaped = version.len() <= 16
        && version.starts_with(|c: char| c.is_ascii_digit())
        && version.ends_with(|c: char| c.is_ascii_digit())
        && version.chars().all(|c| c.is_ascii_digit() || c == '.')
        && !version.contains("..");
    if !shaped {
        return Err(anyhow!(
            "`{version}` is not a WordPress version number (expected something like 6.5.2)"
        ));
    }
    Ok(format!("https://wordpress.org/wordpress-{version}.zip"))
}

async fn install_wordpress(
    ctx: &Ctx,
    root_path: &Path,
    core_version: Option<&str>,
) -> Result<()> {
    let url = wordpress_zip_url(core_version)?;
    ensure_no_files(root_path).await?;
    let label = core_version.unwrap_or("latest");
    emit_progress(ctx, "wordpress", &format!("Downloading WordPress {label}…"), 20);
    let cache = ctx.app_data_dir()?.join("cache");
    tokio::fs::create_dir_all(&cache).await?;
    let zip_path = cache.join(format!("wordpress-{label}.zip"));

    let bytes = download_verified(&url, &format!("{url}.sha1"), Published::Sha1, "WordPress").await?;
    tokio::fs::write(&zip_path, &bytes).await?;

    emit_progress(ctx, "wordpress", "Extracting…", 50);
    let temp = cache.join(format!("wp-extract-{}", uuid::Uuid::new_v4()));
    tokio::fs::create_dir_all(&temp).await?;
    extract_zip(&zip_path, &temp).await?;

    let inner = temp.join("wordpress");
    let source = if inner.is_dir() { inner } else { temp.clone() };
    copy_dir_contents(&source, root_path).await?;
    let _ = tokio::fs::remove_dir_all(&temp).await;
    let _ = tokio::fs::remove_file(&zip_path).await;
    Ok(())
}

async fn install_laravel_via_installer(
    ctx: &Ctx,
    php_exe: &Path,
    root_path: &Path,
    options: &kaarrot_core::LaravelSetupOptions,
) -> Result<()> {
    let composer = ensure_composer(ctx).await?;

    emit_progress(ctx, "laravel", "Preparing the Laravel installer…", 20);
    emit_progress(ctx, "laravel", "Running laravel new…", 40);
    crate::laravel_new::scaffold(ctx, php_exe, &composer, root_path, options).await?;

    emit_progress(ctx, "laravel", "Generating app key…", 85);
    generate_app_key(php_exe, root_path).await;
    Ok(())
}

async fn generate_app_key(php_exe: &Path, root_path: &Path) {
    let artisan = root_path.join("artisan");
    if !artisan.exists() {
        return;
    }
    match Command::new(php_exe)
        .arg(artisan)
        .args(["key:generate", "--force"])
        .current_dir(root_path)
        .output()
        .await
    {
        Ok(out) if !out.status.success() => {
            tracing::warn!(
                "php artisan key:generate failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Err(e) => tracing::warn!("php artisan key:generate spawn failed: {e}"),
        _ => {}
    }
}

async fn install_composer_project(
    ctx: &Ctx,
    php_exe: &Path,
    app_type: &str,
    root_path: &Path,
    package: &str,
    post_artisan: bool,
) -> Result<()> {
    let composer = ensure_composer(ctx).await?;

    emit_progress(ctx, app_type, "Running composer create-project…", 30);
    let output = Command::new(php_exe)
        .arg(&composer)
        .args([
            "create-project",
            "--no-interaction",
            "--prefer-dist",
            package,
            ".",
        ])
        .current_dir(root_path)
        .output()
        .await
        .map_err(|e| anyhow!("Failed to run composer: {e}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let detail = if !stderr.trim().is_empty() {
            stderr.trim()
        } else {
            stdout.trim()
        };
        return Err(anyhow!(
            "composer create-project {package} failed (exit {:?}): {detail}",
            output.status.code()
        ));
    }

    if post_artisan {
        emit_progress(ctx, app_type, "Generating app key…", 85);
        generate_app_key(php_exe, root_path).await;
    }
    Ok(())
}

async fn ensure_composer(ctx: &Ctx) -> Result<PathBuf> {
    let dir = ctx.app_data_dir()?.join("composer");
    tokio::fs::create_dir_all(&dir).await?;
    let phar = dir.join("composer.phar");
    if !phar.exists() {
        let checksum = format!("{COMPOSER_URL}.sha256");
        let bytes = download_verified(COMPOSER_URL, &checksum, Published::Sha256, "Composer").await?;
        write_atomically(&phar, &bytes).await?;
    }
    Ok(phar)
}

pub async fn resolve_php_cli(db: &sqlx::SqlitePool, version: &str) -> Result<PathBuf> {
    let bin_name = format!("php-{version}");
    let row = sqlx::query("SELECT install_path FROM binaries WHERE name = ?")
        .bind(&bin_name)
        .fetch_optional(db)
        .await?;
    let install_path: String = row
        .ok_or_else(|| anyhow!("PHP {version} is not installed — install it from the PHP screen"))?
        .get("install_path");
    find_php_cli(&PathBuf::from(install_path))
}

async fn ensure_wp_cli(ctx: &Ctx) -> Result<PathBuf> {
    const WP_CLI_URL: &str =
        "https://raw.githubusercontent.com/wp-cli/builds/gh-pages/phar/wp-cli.phar";
    let dir = ctx.app_data_dir()?.join("wp-cli");
    tokio::fs::create_dir_all(&dir).await?;
    let phar = dir.join("wp-cli.phar");
    if !phar.exists() {
        let checksum = format!("{WP_CLI_URL}.sha512");
        let bytes = download_verified(WP_CLI_URL, &checksum, Published::Sha512, "WP-CLI").await?;
        write_atomically(&phar, &bytes).await?;
        tracing::info!("WP-CLI phar downloaded to {}", phar.display());
    }
    Ok(phar)
}

#[derive(Clone, Copy, Debug)]
enum Published {
    Sha1,
    Sha256,
    Sha512,
}

impl Published {
    fn hex_len(self) -> usize {
        match self {
            Self::Sha1 => 40,
            Self::Sha256 => 64,
            Self::Sha512 => 128,
        }
    }

    fn of(self, bytes: &[u8]) -> String {
        use sha2::Digest as _;
        match self {
            Self::Sha1 => hex::encode(sha1::Sha1::digest(bytes)),
            Self::Sha256 => hex::encode(sha2::Sha256::digest(bytes)),
            Self::Sha512 => hex::encode(sha2::Sha512::digest(bytes)),
        }
    }
}

fn parse_published(body: &str, kind: Published) -> Option<String> {
    let first = body.split_whitespace().next()?.to_ascii_lowercase();
    (first.len() == kind.hex_len() && first.bytes().all(|b| b.is_ascii_hexdigit()))
        .then_some(first)
}

async fn download_verified(
    url: &str,
    checksum_url: &str,
    kind: Published,
    what: &str,
) -> Result<Vec<u8>> {
    let client = http_client()?;
    let published = client
        .get(checksum_url)
        .send()
        .await
        .with_context(|| format!("{what} checksum download failed"))?
        .error_for_status()
        .with_context(|| format!("{what} checksum download HTTP error"))?
        .text()
        .await?;
    let expected = parse_published(&published, kind).ok_or_else(|| {
        anyhow!("{what}'s published checksum ({checksum_url}) is not a {kind:?} digest")
    })?;
    let bytes = client
        .get(url)
        .send()
        .await
        .with_context(|| format!("{what} download failed"))?
        .error_for_status()
        .with_context(|| format!("{what} download HTTP error"))?
        .bytes()
        .await?;
    let actual = kind.of(&bytes);
    if actual != expected {
        return Err(anyhow!(
            "the {what} download does not match its published checksum (expected {expected}, \
             got {actual}), so it was not used — try again"
        ));
    }
    Ok(bytes.to_vec())
}

async fn write_atomically(path: &Path, bytes: &[u8]) -> Result<()> {
    let partial = path.with_extension("download");
    tokio::fs::write(&partial, bytes).await?;
    if let Err(e) = tokio::fs::rename(&partial, path).await {
        let _ = tokio::fs::remove_file(&partial).await;
        return Err(e.into());
    }
    Ok(())
}

const WP_CLI_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(180);

const QUIET_DEPRECATIONS: [&str; 2] = ["-d", "error_reporting=E_ALL & ~E_DEPRECATED"];

const INI_SCAN_DIR_SEPARATOR: &str = if cfg!(windows) { ";" } else { ":" };

async fn ensure_wp_cli_ini_dir(ctx: &Ctx) -> Result<PathBuf> {
    let dir = ctx.app_data_dir()?.join("wp-cli-quiet.d");
    tokio::fs::create_dir_all(&dir).await?;
    tokio::fs::write(
        dir.join("quiet-deprecations.ini"),
        "error_reporting = E_ALL & ~E_DEPRECATED\ndisplay_errors = stderr\n",
    )
    .await?;
    Ok(dir)
}

pub async fn run_wp_cli(
    ctx: &Ctx,
    db: &sqlx::SqlitePool,
    php_version: &str,
    project_root: &Path,
    args: &[&str],
) -> Result<()> {
    run_wp_cli_inner(ctx, db, php_version, project_root, args, None)
        .await
        .map(|_| ())
}

pub async fn run_wp_cli_with_stdin(
    ctx: &Ctx,
    db: &sqlx::SqlitePool,
    php_version: &str,
    project_root: &Path,
    args: &[&str],
    stdin_data: Option<&str>,
) -> Result<()> {
    run_wp_cli_inner(ctx, db, php_version, project_root, args, stdin_data)
        .await
        .map(|_| ())
}

pub async fn run_wp_cli_capture(
    ctx: &Ctx,
    db: &sqlx::SqlitePool,
    php_version: &str,
    project_root: &Path,
    args: &[&str],
) -> Result<String> {
    run_wp_cli_inner(ctx, db, php_version, project_root, args, None).await
}

pub async fn wp_cli_plan(
    ctx: &Ctx,
    db: &sqlx::SqlitePool,
    php_version: &str,
    project_root: &Path,
    args: &[String],
) -> Result<kaarrot_core::ToolPlan> {
    let php_exe = resolve_php_cli(db, php_version).await?;
    let wp = ensure_wp_cli(ctx).await?;
    let mut env = Vec::new();
    if let Ok(dir) = ensure_wp_cli_ini_dir(ctx).await {
        env.push((
            "PHP_INI_SCAN_DIR".to_owned(),
            format!("{INI_SCAN_DIR_SEPARATOR}{}", dir.display()),
        ));
    }
    Ok(kaarrot_core::ToolPlan {
        program: php_exe.display().to_string(),
        args: QUIET_DEPRECATIONS
            .iter()
            .map(|a| (*a).to_owned())
            .chain(std::iter::once(wp.display().to_string()))
            .chain(args.iter().cloned())
            .collect(),
        cwd: project_root.display().to_string(),
        env,
        path_prefix: Vec::new(),
        search_path: false,
    })
}

const ARTISAN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(300);

pub async fn run_artisan(
    db: &sqlx::SqlitePool,
    php_version: &str,
    project_root: &Path,
    args: &[&str],
) -> Result<String> {
    let php_exe = resolve_php_cli(db, php_version).await?;
    let mut cmd = Command::new(&php_exe);
    cmd.args(QUIET_DEPRECATIONS)
        .arg("artisan")
        .args(args)
        .current_dir(project_root)
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let child = cmd
        .spawn()
        .map_err(|e| anyhow!("Failed to run php artisan: {e}"))?;
    let output = tokio::time::timeout(ARTISAN_TIMEOUT, child.wait_with_output())
        .await
        .map_err(|_| {
            anyhow!(
                "php artisan {} timed out after {}s",
                args.join(" "),
                ARTISAN_TIMEOUT.as_secs()
            )
        })?
        .map_err(|e| anyhow!("Failed to run php artisan: {e}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = if stderr.trim().is_empty() { stdout.trim() } else { stderr.trim() };
        return Err(anyhow!(
            "php artisan {} failed (exit {:?}): {detail}",
            args.join(" "),
            output.status.code()
        ));
    }
    Ok(stdout)
}

async fn run_wp_cli_inner(
    ctx: &Ctx,
    db: &sqlx::SqlitePool,
    php_version: &str,
    project_root: &Path,
    args: &[&str],
    stdin_data: Option<&str>,
) -> Result<String> {
    let php_exe = resolve_php_cli(db, php_version).await?;
    let wp = ensure_wp_cli(ctx).await?;
    let mut cmd = Command::new(&php_exe);
    cmd.args(QUIET_DEPRECATIONS)
        .arg(&wp)
        .args(args)
        .current_dir(project_root)
        .env("NO_COLOR", "1")
        .stdin(if stdin_data.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Ok(dir) = ensure_wp_cli_ini_dir(ctx).await {
        cmd.env(
            "PHP_INI_SCAN_DIR",
            format!("{INI_SCAN_DIR_SEPARATOR}{}", dir.display()),
        );
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| anyhow!("Failed to run WP-CLI: {e}"))?;

    if let (Some(data), Some(mut stdin)) = (stdin_data, child.stdin.take()) {
        let _ = stdin.write_all(data.as_bytes()).await;
        let _ = stdin.write_all(b"\n").await;
        let _ = stdin.shutdown().await;
        drop(stdin);
    }

    let output = tokio::time::timeout(WP_CLI_TIMEOUT, child.wait_with_output())
        .await
        .map_err(|_| {
            anyhow!(
                "WP-CLI timed out after {}s: wp {}",
                WP_CLI_TIMEOUT.as_secs(),
                args.join(" ")
            )
        })?
        .map_err(|e| anyhow!("Failed to run WP-CLI: {e}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = if !stderr.trim().is_empty() {
            stderr.trim()
        } else {
            stdout.trim()
        };
        return Err(anyhow!("WP-CLI failed (exit {:?}): {detail}", output.status.code()));
    }
    Ok(stdout)
}

fn find_php_cli(install_root: &Path) -> Result<PathBuf> {
    if cfg!(target_os = "windows") {
        find_in_tree(install_root, "php.exe", 4)
            .ok_or_else(|| anyhow!("php.exe not found under {}", install_root.display()))
    } else {
        find_in_tree(install_root, "php", 4)
            .ok_or_else(|| anyhow!("php binary not found under {}", install_root.display()))
    }
}

async fn extract_zip(archive: &Path, target: &Path) -> Result<()> {
    let archive = archive.to_path_buf();
    let target = target.to_path_buf();
    tokio::task::spawn_blocking(move || -> Result<()> {
        let file = std::fs::File::open(&archive)?;
        let mut zip = zip::ZipArchive::new(file)?;
        zip.extract(&target)?;
        Ok(())
    })
    .await??;
    Ok(())
}

async fn ensure_no_files(root_path: &Path) -> Result<()> {
    let mut entries = match tokio::fs::read_dir(root_path).await {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(anyhow!("Cannot read {}: {e}", root_path.display())),
    };
    if entries.next_entry().await?.is_some() {
        return Err(anyhow!(
            "{} is not empty — WordPress is only installed into an empty folder, so none of \
             your files are overwritten. To serve a site that is already there, create it as a \
             Blank project.",
            root_path.display()
        ));
    }
    Ok(())
}

async fn copy_dir_contents(from: &Path, to: &Path) -> Result<()> {
    let mut stack = vec![from.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let mut entries = tokio::fs::read_dir(&dir).await?;
        while let Some(entry) = entries.next_entry().await? {
            let path = entry.path();
            let rel = path
                .strip_prefix(from)
                .map_err(|_| anyhow!("Invalid path while copying"))?;
            let dest = to.join(rel);
            if path.is_dir() {
                tokio::fs::create_dir_all(&dest).await?;
                stack.push(path);
            } else {
                if let Some(parent) = dest.parent() {
                    tokio::fs::create_dir_all(parent).await?;
                }
                tokio::fs::copy(&path, &dest).await?;
            }
        }
    }
    Ok(())
}

fn emit_progress(ctx: &Ctx, app_type: &str, message: &str, pct: u8) {
    ctx.emit(Event::AppInstall(AppInstallProgress {
        app_type: app_type.into(),
        message: message.into(),
        progress_pct: pct,
    }));
}

pub fn php_version_meets(installed: &str, required: &str) -> bool {
    fn parse(v: &str) -> Option<(u32, u32)> {
        let mut parts = v.split('.');
        Some((
            parts.next()?.parse().ok()?,
            parts.next()?.parse().ok()?,
        ))
    }
    match (parse(installed), parse(required)) {
        (Some(a), Some(b)) => a >= b,
        _ => true,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {

    #[tokio::test]
    async fn wordpress_is_never_installed_over_existing_files() {
        let tmp = tempfile::tempdir().unwrap();
        let site = tmp.path().join("site");
        std::fs::create_dir_all(&site).unwrap();
        std::fs::write(site.join("index.php"), b"<?php // mine").unwrap();
        let ctx = Ctx::with_dirs(
            tmp.path().join("data"),
            None,
            std::sync::Arc::new(kaarrot_platform::ctx::NullSink),
        );

        let err = install_wordpress(&ctx, &site, None).await.unwrap_err();
        assert!(err.to_string().contains("not empty"), "{err}");
        assert_eq!(std::fs::read(site.join("index.php")).unwrap(), b"<?php // mine");
    }

    #[tokio::test]
    async fn an_empty_or_missing_folder_takes_wordpress() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(ensure_no_files(tmp.path()).await.is_ok());
        assert!(ensure_no_files(&tmp.path().join("not-yet")).await.is_ok());
    }
    use super::*;

    #[test]
    fn the_digests_are_the_standard_ones() {
        assert_eq!(Published::Sha1.of(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(
            Published::Sha256.of(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            Published::Sha512.of(b"abc"),
            "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a\
             2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f"
        );
    }

    #[test]
    fn a_published_checksum_is_read_as_its_first_word() {
        let sha = Published::Sha256.of(b"abc");
        assert_eq!(parse_published(&format!("{sha}\n"), Published::Sha256), Some(sha.clone()));
        let upper = format!("{}  composer.phar\n", sha.to_ascii_uppercase());
        assert_eq!(parse_published(&upper, Published::Sha256), Some(sha.clone()));
        assert_eq!(parse_published(&sha, Published::Sha512), None);
        assert_eq!(parse_published("<!doctype html><title>404</title>", Published::Sha1), None);
        assert_eq!(parse_published("", Published::Sha1), None);
    }

    async fn serve(routes: Vec<(&'static str, Vec<u8>)>) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let routes = routes.clone();
                tokio::spawn(async move {
                    let mut request = vec![0u8; 4096];
                    let n = socket.read(&mut request).await.unwrap_or(0);
                    let request = String::from_utf8_lossy(&request[..n]).into_owned();
                    let path = request.split_whitespace().nth(1).unwrap_or("/").to_owned();
                    let (status, body) = routes
                        .iter()
                        .find(|(p, _)| *p == path)
                        .map_or(("404 Not Found", Vec::new()), |(_, b)| ("200 OK", b.clone()));
                    let head = format!(
                        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = socket.write_all(head.as_bytes()).await;
                    let _ = socket.write_all(&body).await;
                });
            }
        });
        base
    }

    #[tokio::test]
    async fn a_download_is_used_only_when_it_matches_its_published_checksum() {
        let phar = b"<?php the real phar".to_vec();
        let right = Published::Sha256.of(&phar).into_bytes();
        let wrong = Published::Sha256.of(b"<?php half a ph").into_bytes();
        let base = serve(vec![
            ("/good.phar", phar.clone()),
            ("/good.phar.sha256", right),
            ("/tampered.phar", b"<?php half a ph".to_vec()),
            ("/tampered.phar.sha256", Published::Sha256.of(&phar).into_bytes()),
            ("/stale.phar", phar.clone()),
            ("/stale.phar.sha256", wrong),
            ("/html.phar", phar.clone()),
            ("/html.phar.sha256", b"<!doctype html>".to_vec()),
        ])
        .await;
        let get = |name: &str| {
            let url = format!("{base}/{name}");
            async move {
                download_verified(&url, &format!("{url}.sha256"), Published::Sha256, "Test")
                    .await
            }
        };

        assert_eq!(get("good.phar").await.unwrap(), phar);
        for name in ["tampered.phar", "stale.phar"] {
            let err = get(name).await.unwrap_err().to_string();
            assert!(err.contains("does not match its published checksum"), "{name}: {err}");
        }
        let err = get("html.phar").await.unwrap_err().to_string();
        assert!(err.contains("is not a Sha256 digest"), "{err}");
        let err = get("missing.phar").await.unwrap_err().to_string();
        assert!(err.contains("checksum download HTTP error"), "{err}");
    }

    #[tokio::test]
    async fn a_file_is_written_whole_or_not_at_all() {
        let tmp = tempfile::tempdir().unwrap();
        let phar = tmp.path().join("composer.phar");
        write_atomically(&phar, b"whole").await.unwrap();
        assert_eq!(std::fs::read(&phar).unwrap(), b"whole");
        assert!(!tmp.path().join("composer.download").exists(), "the temporary file stayed");
    }

    #[test]
    fn no_core_version_downloads_the_latest_release() {
        assert_eq!(wordpress_zip_url(None).unwrap(), WORDPRESS_LATEST_URL);
        assert_eq!(wordpress_zip_url(Some("  ")).unwrap(), WORDPRESS_LATEST_URL);
    }

    #[test]
    fn a_pinned_core_version_downloads_that_archive() {
        assert_eq!(
            wordpress_zip_url(Some("6.5.2")).unwrap(),
            "https://wordpress.org/wordpress-6.5.2.zip"
        );
        assert_eq!(
            wordpress_zip_url(Some(" 6.4 ")).unwrap(),
            "https://wordpress.org/wordpress-6.4.zip"
        );
    }

    #[test]
    fn a_version_that_could_retarget_the_download_is_refused() {
        for bad in [
            "../../evil",
            "6.5.2/../../x",
            "latest.zip?x=1",
            "6.5.2 6.4",
            "https://evil.test/wp",
            "6..5",
            ".6.5",
            "6.5.",
            "v6.5.2",
            "6.5.2-beta1",
            "1.2.3.4.5.6.7.8.9.10.11",
        ] {
            assert!(
                wordpress_zip_url(Some(bad)).is_err(),
                "{bad:?} should have been rejected"
            );
        }
    }
}
