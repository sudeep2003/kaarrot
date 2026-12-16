use std::path::{Path, PathBuf};

use anyhow::{anyhow, Result};
use sqlx::{Row, SqlitePool};

use kaarrot_db::sqlite::settings;
use kaarrot_platform::find_in_tree;

pub use kaarrot_core::NodeVersion;

const ACTIVE_NODE_KEY: &str = "active_node_version";

pub fn version_label(binary_name: &str) -> Option<String> {
    binary_name.strip_prefix("node-").map(str::to_string)
}

pub fn binary_name(version: &str) -> String {
    format!("node-{version}")
}

fn node_binary_path(install_root: &str) -> Result<String> {
    let root = PathBuf::from(install_root);
    let exe = if cfg!(target_os = "windows") {
        find_in_tree(&root, "node.exe", 4)
    } else {
        find_in_tree(&root, "node", 4)
    };
    exe.ok_or_else(|| anyhow!("node binary not found under {install_root}"))
        .map(|p| p.display().to_string())
}

pub async fn sync_from_binaries(db: &SqlitePool) -> Result<()> {
    let rows =
        sqlx::query("SELECT name, install_path, installed_at FROM binaries WHERE name LIKE 'node-%'")
            .fetch_all(db)
            .await?;

    for row in rows {
        let name: String = row.get("name");
        let install_path: String = row.get("install_path");
        let installed_at: String = row.get("installed_at");
        let Some(version) = version_label(&name) else {
            continue;
        };
        let binary_path = node_binary_path(&install_path).unwrap_or(install_path.clone());
        sqlx::query(
            "INSERT INTO node_versions (version, binary_path, installed_at, is_active)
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

    if settings::get(db, ACTIVE_NODE_KEY).await?.is_none() {
        if let Some(row) =
            sqlx::query("SELECT version FROM node_versions ORDER BY installed_at DESC LIMIT 1")
                .fetch_optional(db)
                .await?
        {
            let version: String = row.get("version");
            set_active(db, &version).await?;
        }
    } else if let Some(active) = settings::get(db, ACTIVE_NODE_KEY).await? {
        set_active(db, &active).await?;
    }

    Ok(())
}

async fn set_active(db: &SqlitePool, version: &str) -> Result<()> {
    sqlx::query("UPDATE node_versions SET is_active = 0")
        .execute(db)
        .await?;
    sqlx::query("UPDATE node_versions SET is_active = 1 WHERE version = ?")
        .bind(version)
        .execute(db)
        .await?;
    settings::set(db, ACTIVE_NODE_KEY, version).await?;
    Ok(())
}

pub async fn list_versions(db: &SqlitePool) -> Result<Vec<NodeVersion>> {
    sync_from_binaries(db).await?;
    let rows = sqlx::query(
        "SELECT version, binary_path, is_active, installed_at FROM node_versions ORDER BY version DESC",
    )
    .fetch_all(db)
    .await?;

    Ok(rows
        .into_iter()
        .map(|r| NodeVersion {
            version: r.get("version"),
            binary_path: r.get("binary_path"),
            is_active: r.get::<i64, _>("is_active") != 0,
            installed_at: r.get("installed_at"),
        })
        .collect())
}

pub async fn forget_version(db: &SqlitePool, version: &str) -> Result<Option<String>> {
    sqlx::query("DELETE FROM node_versions WHERE version = ?")
        .bind(version)
        .execute(db)
        .await?;
    if settings::get(db, ACTIVE_NODE_KEY).await?.as_deref() == Some(version) {
        sqlx::query("DELETE FROM settings WHERE key = ?")
            .bind(ACTIVE_NODE_KEY)
            .execute(db)
            .await?;
    }
    sync_from_binaries(db).await?;
    settings::get(db, ACTIVE_NODE_KEY).await
}

pub async fn use_version(db: &SqlitePool, version: &str, project_id: Option<&str>) -> Result<()> {
    sync_from_binaries(db).await?;
    let installed = sqlx::query("SELECT 1 FROM node_versions WHERE version = ?")
        .bind(version)
        .fetch_optional(db)
        .await?;
    if installed.is_none() {
        return Err(anyhow!(
            "Node {version} is not installed — install it from the Node screen"
        ));
    }
    if let Some(id) = project_id {
        let done = sqlx::query("UPDATE projects SET node_version = ? WHERE id = ?")
            .bind(version)
            .bind(id)
            .execute(db)
            .await?;
        if done.rows_affected() == 0 {
            return Err(anyhow!("project not found: {id}"));
        }
        return Ok(());
    }
    set_active(db, version).await
}

pub async fn bin_dir_for(db: &SqlitePool, version: &str) -> Result<Option<PathBuf>> {
    sync_from_binaries(db).await?;
    let row = sqlx::query("SELECT binary_path FROM node_versions WHERE version = ?")
        .bind(version)
        .fetch_optional(db)
        .await?;
    Ok(row.and_then(|r| {
        let bin: String = r.get("binary_path");
        PathBuf::from(bin).parent().map(Path::to_path_buf)
    }))
}

pub async fn bin_dir_for_project(db: &SqlitePool, project_id: &str) -> Result<Option<PathBuf>> {
    let pinned = sqlx::query("SELECT node_version FROM projects WHERE id = ?")
        .bind(project_id)
        .fetch_optional(db)
        .await?
        .and_then(|r| r.get::<Option<String>, _>("node_version"));
    match pinned {
        Some(version) => bin_dir_for(db, &version).await?.map(Some).ok_or_else(|| {
            anyhow!(
                "this project is pinned to Node {version}, which is not installed — install                  node-{version} or change the project's Node version"
            )
        }),
        None => active_bin_dir(db).await,
    }
}

pub async fn bun_bin_dir(db: &SqlitePool) -> Result<Option<PathBuf>> {
    let row = sqlx::query("SELECT install_path FROM binaries WHERE name = 'bun'")
        .fetch_optional(db)
        .await?;
    Ok(row.and_then(|r| {
        let root = PathBuf::from(r.get::<String, _>("install_path"));
        let exe = if cfg!(target_os = "windows") { "bun.exe" } else { "bun" };
        find_in_tree(&root, exe, 4).and_then(|p| p.parent().map(Path::to_path_buf))
    }))
}

pub async fn active_bin_dir(db: &SqlitePool) -> Result<Option<PathBuf>> {
    let row = sqlx::query("SELECT binary_path FROM node_versions WHERE is_active = 1 LIMIT 1")
        .fetch_optional(db)
        .await?;
    Ok(row.and_then(|r| {
        let bin: String = r.get("binary_path");
        PathBuf::from(bin).parent().map(|p| p.to_path_buf())
    }))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn version_label_and_binary_name_round_trip() {
        assert_eq!(version_label("node-20").as_deref(), Some("20"));
        assert_eq!(version_label("node-22.11.0").as_deref(), Some("22.11.0"));
        assert_eq!(version_label("php-8.3"), None);
        assert_eq!(binary_name("20"), "node-20");
    }

    async fn store(dir: &Path) -> SqlitePool {
        let db = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        for ddl in [
            "CREATE TABLE binaries (name TEXT PRIMARY KEY, version TEXT NOT NULL, install_path TEXT NOT NULL, installed_at TEXT NOT NULL)",
            "CREATE TABLE node_versions (version TEXT PRIMARY KEY, binary_path TEXT NOT NULL, installed_at TEXT NOT NULL, is_active INTEGER NOT NULL DEFAULT 0)",
            "CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL, updated_at TEXT NOT NULL)",
            "CREATE TABLE projects (id TEXT PRIMARY KEY, root_path TEXT NOT NULL, node_version TEXT)",
        ] {
            sqlx::query(ddl).execute(&db).await.unwrap();
        }
        let exe = if cfg!(windows) { "node.exe" } else { "node" };
        for (major, at) in [("22", "2026-01-01"), ("24", "2026-02-01")] {
            let bin = dir.join(format!("node-{major}")).join("v").join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            std::fs::write(bin.join(exe), "x").unwrap();
            sqlx::query("INSERT INTO binaries VALUES (?, ?, ?, ?)")
                .bind(format!("node-{major}"))
                .bind(format!("{major}.0.0"))
                .bind(dir.join(format!("node-{major}")).display().to_string())
                .bind(at)
                .execute(&db)
                .await
                .unwrap();
        }
        sqlx::query("INSERT INTO projects VALUES ('pinned', 'x', '22'), ('plain', 'y', NULL), ('ghost', 'z', '18')")
            .execute(&db)
            .await
            .unwrap();
        db
    }

    #[tokio::test]
    async fn a_projects_pin_is_used_before_the_global_version() {
        let tmp = tempfile::tempdir().unwrap();
        let db = store(tmp.path()).await;
        use_version(&db, "24", None).await.unwrap();

        let pinned = bin_dir_for_project(&db, "pinned").await.unwrap().unwrap();
        assert!(pinned.starts_with(tmp.path().join("node-22")), "{}", pinned.display());
        let plain = bin_dir_for_project(&db, "plain").await.unwrap().unwrap();
        assert!(plain.starts_with(tmp.path().join("node-24")), "{}", plain.display());
        let err = bin_dir_for_project(&db, "ghost").await.unwrap_err().to_string();
        assert!(err.contains("Node 18"), "{err}");
    }

    #[tokio::test]
    async fn forgetting_the_active_version_makes_the_newest_remaining_one_active() {
        let tmp = tempfile::tempdir().unwrap();
        let db = store(tmp.path()).await;
        use_version(&db, "24", None).await.unwrap();
        sqlx::query("DELETE FROM binaries WHERE name = 'node-24'").execute(&db).await.unwrap();
        assert_eq!(forget_version(&db, "24").await.unwrap().as_deref(), Some("22"));
        let left: Vec<String> = list_versions(&db).await.unwrap().into_iter().map(|v| v.version).collect();
        assert_eq!(left, ["22"]);
    }

    #[tokio::test]
    async fn a_project_id_pins_that_project() {
        let tmp = tempfile::tempdir().unwrap();
        let db = store(tmp.path()).await;
        use_version(&db, "24", Some("plain")).await.unwrap();
        let pinned = bin_dir_for_project(&db, "plain").await.unwrap().unwrap();
        assert!(pinned.starts_with(tmp.path().join("node-24")));
        assert!(use_version(&db, "18", Some("plain")).await.is_err(), "not installed");
    }
}
