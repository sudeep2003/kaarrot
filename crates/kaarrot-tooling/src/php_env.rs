use std::path::{Path, PathBuf};

use anyhow::{anyhow, Result};
use sqlx::{Row, SqlitePool};

use kaarrot_db::sqlite::settings;
use kaarrot_platform::ctx::Ctx;

const ACTIVE_PHP_KEY: &str = "active_php_version";

#[must_use]
pub fn is_php_tool(program: &str) -> bool {
    matches!(program, "php" | "composer")
}

#[must_use]
pub fn php_exe_name() -> String {
    format!("php{}", std::env::consts::EXE_SUFFIX)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhpSource {
    Site,
    Default,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhpSelection {
    pub version: String,
    pub install_root: PathBuf,
    pub php_bin: PathBuf,
    pub source: PhpSource,
}

fn missing_php_message(version: &str) -> String {
    format!(
        "this site is pinned to PHP {version}, which is not installed — \
         install it from the PHP screen (or `kaarrot binary install php-{version}`)"
    )
}

async fn install_root(db: &SqlitePool, version: &str) -> Result<Option<PathBuf>> {
    let row = sqlx::query("SELECT install_path FROM binaries WHERE name = ?")
        .bind(format!("php-{version}"))
        .fetch_optional(db)
        .await?;
    Ok(row.map(|r| PathBuf::from(r.get::<String, _>("install_path"))))
}

#[must_use]
pub fn cli_binary(install_root: &Path) -> Option<PathBuf> {
    let php_root = kaarrot_vhost::php::find_php_root(install_root)?;
    let exe = php_root.join(php_exe_name());
    exe.is_file().then_some(exe)
}

pub async fn cli_phprc(ctx: &Ctx, install_root: &Path) -> Option<PathBuf> {
    let php_root = kaarrot_vhost::php::find_php_root(install_root)?;
    let ini = php_root.join("php.ini");
    if ini.is_file() {
        return Some(ini);
    }
    match kaarrot_vhost::php::ensure_php_ini(ctx, install_root).await {
        Ok(generated) => Some(generated),
        Err(e) => {
            tracing::warn!(
                root = %install_root.display(),
                error = %e,
                "could not generate a php.ini for this version — running the tool without PHPRC"
            );
            None
        }
    }
}

#[must_use]
pub fn highest_version(versions: &[String]) -> Option<&str> {
    versions
        .iter()
        .filter_map(|v| parse_minor(v).map(|key| (key, v.as_str())))
        .max_by_key(|(key, _)| *key)
        .map(|(_, v)| v)
}

fn parse_minor(version: &str) -> Option<(u32, u32)> {
    let (major, minor) = version.split_once('.')?;
    Some((major.parse().ok()?, minor.parse().ok()?))
}

async fn resolve_default(db: &SqlitePool) -> Result<Option<(String, PathBuf)>> {
    if let Some(active) = settings::get(db, ACTIVE_PHP_KEY).await? {
        if let Some(root) = install_root(db, &active).await? {
            return Ok(Some((active, root)));
        }
    }
    let rows = sqlx::query("SELECT version FROM php_versions")
        .fetch_all(db)
        .await?;
    let versions: Vec<String> = rows.into_iter().map(|r| r.get("version")).collect();
    let Some(best) = highest_version(&versions) else {
        return Ok(None);
    };
    let best = best.to_owned();
    Ok(install_root(db, &best).await?.map(|root| (best, root)))
}

pub async fn select_for_project(db: &SqlitePool, project_id: &str) -> Result<PhpSelection> {
    let row = sqlx::query("SELECT php_version FROM projects WHERE id = ?")
        .bind(project_id)
        .fetch_optional(db)
        .await?
        .ok_or_else(|| anyhow!("project not found: {project_id}"))?;
    let pinned: String = row.get("php_version");
    let pinned = pinned.trim();

    let (version, root, source) = if pinned.is_empty() {
        let (version, root) = resolve_default(db).await?.ok_or_else(|| {
            anyhow!("no PHP is installed — install one from the PHP screen first")
        })?;
        (version, root, PhpSource::Default)
    } else {
        let root = install_root(db, pinned)
            .await?
            .ok_or_else(|| anyhow!("{}", missing_php_message(pinned)))?;
        (pinned.to_owned(), root, PhpSource::Site)
    };

    let php_bin = cli_binary(&root).ok_or_else(|| {
        anyhow!(
            "PHP {version} is registered at {} but has no {} — reinstall it from the PHP screen",
            root.display(),
            php_exe_name()
        )
    })?;

    Ok(PhpSelection {
        version,
        install_root: root,
        php_bin,
        source,
    })
}

pub fn composer_phar(ctx: &Ctx) -> Result<PathBuf> {
    Ok(ctx.app_data_dir()?.join("composer").join("composer.phar"))
}

const INI_SCAN_SEP: &str = if cfg!(windows) { ";" } else { ":" };

#[must_use]
pub fn ini_scan_dir_value(conf_d: &Path) -> String {
    format!("{INI_SCAN_SEP}{}", conf_d.display())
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

    fn v(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn php_tools_are_php_and_composer_only() {
        assert!(is_php_tool("php"));
        assert!(is_php_tool("composer"));
        assert!(!is_php_tool("npm"));
        assert!(!is_php_tool("git"));
    }

    #[test]
    fn php_exe_name_carries_the_platform_suffix() {
        assert_eq!(php_exe_name(), format!("php{}", std::env::consts::EXE_SUFFIX));
        if cfg!(windows) {
            assert_eq!(php_exe_name(), "php.exe");
        } else {
            assert_eq!(php_exe_name(), "php");
        }
    }

    #[test]
    fn highest_version_orders_numerically_not_lexically() {
        assert_eq!(highest_version(&v(&["8.9", "8.10"])), Some("8.10"));
        assert_eq!(highest_version(&v(&["8.2", "8.4", "8.3"])), Some("8.4"));
        assert_eq!(highest_version(&v(&["7.4", "8.0"])), Some("8.0"));
    }

    #[test]
    fn highest_version_skips_unparsable_rows() {
        assert_eq!(highest_version(&v(&["nightly", "8.3"])), Some("8.3"));
        assert_eq!(highest_version(&v(&["nightly"])), None);
        assert_eq!(highest_version(&[]), None);
    }

    #[test]
    fn active_php_key_matches_the_writer() {
        assert_eq!(ACTIVE_PHP_KEY, "active_php_version");
    }

    #[test]
    fn ini_scan_dir_uses_the_platform_list_separator() {
        let rendered = ini_scan_dir_value(Path::new("C:/data/php/conf.d"));
        if cfg!(windows) {
            assert!(rendered.starts_with(';'), "got: {rendered}");
            assert!(!rendered.starts_with(':'), "got: {rendered}");
        } else {
            assert!(rendered.starts_with(':'), "got: {rendered}");
        }
        assert!(rendered.ends_with("conf.d"), "got: {rendered}");
    }

    #[test]
    fn ini_scan_dir_keeps_an_empty_leading_element() {
        let rendered = ini_scan_dir_value(Path::new("/d/conf.d"));
        let first = rendered.split(INI_SCAN_SEP).next().unwrap();
        assert_eq!(first, "", "the first element must be empty");
    }

    #[test]
    fn cli_binary_finds_php_under_a_versioned_install_root() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("php-8.3");
        let versioned = root.join("8.3.33");
        std::fs::create_dir_all(versioned.join("ext")).unwrap();
        assert_eq!(cli_binary(&root), None, "no interpreter yet");

        let exe = versioned.join(php_exe_name());
        std::fs::write(&exe, b"x").unwrap();
        assert_eq!(cli_binary(&root), Some(exe));
    }

    #[test]
    fn cli_binary_does_not_accept_php_cgi() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("php-8.3");
        std::fs::create_dir_all(root.join("ext")).unwrap();
        std::fs::write(
            root.join(format!("php-cgi{}", std::env::consts::EXE_SUFFIX)),
            b"x",
        )
        .unwrap();
        assert_eq!(cli_binary(&root), None);
    }

    #[test]
    fn missing_php_message_names_the_version_and_a_fix() {
        let msg = missing_php_message("8.1");
        assert!(msg.contains("pinned to PHP 8.1"), "got: {msg}");
        assert!(msg.contains("php-8.1"), "got: {msg}");
    }

    #[test]
    fn composer_phar_matches_the_writers_layout() {
        let tmp = tempfile::tempdir().unwrap();
        let ctx = Ctx::with_dirs(
            tmp.path().to_path_buf(),
            None,
            std::sync::Arc::new(kaarrot_platform::ctx::NullSink),
        );
        assert_eq!(
            composer_phar(&ctx).unwrap(),
            tmp.path().join("composer").join("composer.phar")
        );
    }
}
