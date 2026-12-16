use std::path::PathBuf;

use anyhow::{anyhow, Result};
use sqlx::{Row, SqlitePool};

use kaarrot_db::sqlite::settings;
use kaarrot_platform::find_in_tree;

const ACTIVE_PHP_KEY: &str = "active_php_version";

pub use kaarrot_core::PhpVersion;

pub fn version_label(binary_name: &str) -> Option<String> {
    binary_name.strip_prefix("php-").map(str::to_string)
}

pub fn binary_name(version: &str) -> String {
    format!("php-{version}")
}

pub fn php_port(version: &str) -> u16 {
    let mut parts = version.split('.');
    let major: u16 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(8);
    let minor: u16 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    9000 + major * 10 + minor
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::php_port;

    #[test]
    fn php_port_is_distinct_per_version_and_never_9000() {
        assert_eq!(php_port("8.3"), 9083);
        assert_eq!(php_port("8.1"), 9081);
        assert_eq!(php_port("7.4"), 9074);
        assert_eq!(php_port("8.0"), 9080);
        let ports = ["8.1", "8.2", "8.3", "8.4", "7.4"].map(php_port);
        assert!(ports.iter().all(|&p| p != 9000));
        let mut sorted = ports.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), ports.len(), "ports must be unique");
    }
}

fn php_binary_path(install_root: &str) -> Result<String> {
    let root = PathBuf::from(install_root);
    let cgi = if cfg!(target_os = "windows") {
        find_in_tree(&root, "php-cgi.exe", 4)
    } else {
        find_in_tree(&root, "php-fpm", 4).or_else(|| find_in_tree(&root, "php", 4))
    };
    cgi.ok_or_else(|| anyhow!("PHP binary not found under {install_root}"))
        .map(|p| p.display().to_string())
}

pub async fn sync_from_binaries(db: &SqlitePool) -> Result<()> {
    let rows = sqlx::query(
        "SELECT name, install_path, installed_at FROM binaries WHERE name LIKE 'php-%'",
    )
    .fetch_all(db)
    .await?;

    for row in rows {
        let name: String = row.get("name");
        let install_path: String = row.get("install_path");
        let installed_at: String = row.get("installed_at");
        let Some(version) = version_label(&name) else {
            continue;
        };
        let binary_path = php_binary_path(&install_path).unwrap_or(install_path.clone());
        sqlx::query(
            "INSERT INTO php_versions (version, binary_path, installed_at, is_active)
             VALUES (?, ?, ?, 0)
             ON CONFLICT(version) DO UPDATE SET
               binary_path = excluded.binary_path,
               installed_at = excluded.installed_at",
        )
        .bind(&version)
        .bind(&binary_path)
        .bind(&installed_at)
        .execute(db)
        .await?;
    }

    if settings::get(db, ACTIVE_PHP_KEY).await?.is_none() {
        if let Some(row) =
            sqlx::query("SELECT version FROM php_versions ORDER BY installed_at DESC LIMIT 1")
                .fetch_optional(db)
                .await?
        {
            let version: String = row.get("version");
            set_active(db, &version).await?;
        }
    } else if let Some(active) = settings::get(db, ACTIVE_PHP_KEY).await? {
        set_active(db, &active).await?;
    }

    Ok(())
}

async fn set_active(db: &SqlitePool, version: &str) -> Result<()> {
    sqlx::query("UPDATE php_versions SET is_active = 0")
        .execute(db)
        .await?;
    sqlx::query("UPDATE php_versions SET is_active = 1 WHERE version = ?")
        .bind(version)
        .execute(db)
        .await?;
    settings::set(db, ACTIVE_PHP_KEY, version).await?;
    Ok(())
}

pub async fn list_versions(db: &SqlitePool) -> Result<Vec<PhpVersion>> {
    sync_from_binaries(db).await?;
    let rows = sqlx::query(
        "SELECT version, binary_path, is_active, installed_at FROM php_versions ORDER BY version DESC",
    )
    .fetch_all(db)
    .await?;

    Ok(rows
        .into_iter()
        .map(|r| PhpVersion {
            version: r.get("version"),
            binary_path: r.get("binary_path"),
            is_active: r.get::<i64, _>("is_active") != 0,
            installed_at: r.get("installed_at"),
        })
        .collect())
}

pub async fn forget_version(db: &SqlitePool, version: &str) -> Result<Option<String>> {
    sqlx::query("DELETE FROM php_versions WHERE version = ?")
        .bind(version)
        .execute(db)
        .await?;
    if settings::get(db, ACTIVE_PHP_KEY).await?.as_deref() == Some(version) {
        sqlx::query("DELETE FROM settings WHERE key = ?")
            .bind(ACTIVE_PHP_KEY)
            .execute(db)
            .await?;
    }
    sync_from_binaries(db).await?;
    settings::get(db, ACTIVE_PHP_KEY).await
}

pub async fn set_global_version(db: &SqlitePool, version: &str) -> Result<PathBuf> {
    let bin_name = binary_name(version);
    let row = sqlx::query("SELECT install_path FROM binaries WHERE name = ?")
        .bind(&bin_name)
        .fetch_optional(db)
        .await?;

    let install_path: String = row
        .ok_or_else(|| anyhow!("PHP {version} is not installed — install it from the PHP screen"))?
        .get("install_path");

    set_active(db, version).await?;
    Ok(PathBuf::from(install_path))
}

pub async fn installed_roots(db: &SqlitePool) -> Result<Vec<(String, PathBuf)>> {
    let rows = sqlx::query("SELECT name, install_path FROM binaries WHERE name LIKE 'php-%'")
        .fetch_all(db)
        .await?;
    let mut roots: Vec<(String, PathBuf)> = rows
        .into_iter()
        .filter_map(|r| {
            let version = version_label(&r.get::<String, _>("name"))?;
            Some((version, PathBuf::from(r.get::<String, _>("install_path"))))
        })
        .collect();
    roots.sort_by(|a, b| b.0.cmp(&a.0));
    Ok(roots)
}

pub async fn active_install_root(db: &SqlitePool) -> Result<Option<PathBuf>> {
    sync_from_binaries(db).await?;
    let Some(version) = settings::get(db, ACTIVE_PHP_KEY).await? else {
        return Ok(None);
    };
    let bin_name = binary_name(&version);
    let row = sqlx::query("SELECT install_path FROM binaries WHERE name = ?")
        .bind(&bin_name)
        .fetch_optional(db)
        .await?;
    Ok(row.map(|r| PathBuf::from(r.get::<String, _>("install_path"))))
}
