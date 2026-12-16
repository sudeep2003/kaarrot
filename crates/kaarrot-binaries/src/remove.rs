use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context, Result};
use sqlx::{Row, SqlitePool};
use tokio::fs;

use kaarrot_platform::ctx::Ctx;

use super::InstalledBinary;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Usage {
    pub installed: Vec<String>,
    pub running_services: Vec<String>,
    pub pinned_php: Vec<(String, String)>,
    pub pinned_node: Vec<(String, String)>,
    pub active_php: Option<String>,
    pub active_node: Option<String>,
}

#[must_use]
pub fn service_for(name: &str) -> Option<&'static str> {
    match name {
        "apache" | "phpmyadmin" => Some("apache"),
        "nginx" => Some("nginx"),
        "mysql" => Some("mysql"),
        "mariadb" => Some("mariadb"),
        "postgres" => Some("postgres"),
        "redis" => Some("redis"),
        "cloudflared" | "ngrok" => Some("tunnel"),
        n if n.starts_with("php-") => Some("php"),
        _ => None,
    }
}

fn service_label(service: &str) -> &str {
    match service {
        "apache" => "Apache",
        "nginx" => "Nginx",
        "mysql" => "MySQL",
        "mariadb" => "MariaDB",
        "postgres" => "PostgreSQL",
        "redis" => "Redis",
        "php" => "PHP",
        "tunnel" => "A public tunnel",
        other => other,
    }
}

fn names(list: &[&str]) -> String {
    match list {
        [] => String::new(),
        [one] => format!("`{one}`"),
        [init @ .., last] => format!(
            "{} and `{last}`",
            init.iter().map(|n| format!("`{n}`")).collect::<Vec<_>>().join(", ")
        ),
    }
}

#[must_use]
pub fn blockers(name: &str, usage: &Usage) -> Vec<String> {
    let mut out = Vec::new();

    if let Some(service) = service_for(name) {
        let runs_it = usage.running_services.iter().any(|s| s == service);
        let applies = match name.strip_prefix("php-") {
            Some(version) => usage.active_php.as_deref() == Some(version),
            None => true,
        };
        if runs_it && applies {
            out.push(match service {
                "tunnel" => format!("{} is using {name} — stop it first.", service_label(service)),
                _ if name == "phpmyadmin" => {
                    "Apache is running and serves phpMyAdmin — stop Apache first.".to_owned()
                }
                _ => format!("{} is running from this install — stop it first.", service_label(service)),
            });
        }
    }

    if let Some(version) = name.strip_prefix("php-") {
        let pinned: Vec<&str> = usage
            .pinned_php
            .iter()
            .filter(|(_, v)| v == version)
            .map(|(p, _)| p.as_str())
            .collect();
        if !pinned.is_empty() {
            out.push(format!(
                "PHP {version} is used by {} — switch {} to another PHP version first.",
                names(&pinned),
                if pinned.len() == 1 { "it" } else { "them" }
            ));
        }
        let others = usage
            .installed
            .iter()
            .any(|n| n.starts_with("php-") && n != name);
        if usage.active_php.as_deref() == Some(version) && others {
            out.push(format!(
                "PHP {version} is the active version — make another version active first."
            ));
        }
    }

    if let Some(version) = name.strip_prefix("node-") {
        let pinned: Vec<&str> = usage
            .pinned_node
            .iter()
            .filter(|(_, v)| v == version)
            .map(|(p, _)| p.as_str())
            .collect();
        if !pinned.is_empty() {
            out.push(format!(
                "Node {version} is used by {} — switch {} to another Node version first.",
                names(&pinned),
                if pinned.len() == 1 { "it" } else { "them" }
            ));
        }
        let others = usage
            .installed
            .iter()
            .any(|n| n.starts_with("node-") && n != name);
        if usage.active_node.as_deref() == Some(version) && others {
            out.push(format!(
                "Node {version} is the active version — make another version active first."
            ));
        }
    }

    out
}

async fn setting(db: &SqlitePool, key: &str) -> Result<Option<String>> {
    Ok(sqlx::query("SELECT value FROM settings WHERE key = ?")
        .bind(key)
        .fetch_optional(db)
        .await?
        .map(|r| r.get::<String, _>("value")))
}

async fn has_node_column(db: &SqlitePool) -> Result<bool> {
    Ok(sqlx::query("SELECT 1 FROM pragma_table_info('projects') WHERE name = 'node_version'")
        .fetch_optional(db)
        .await?
        .is_some())
}

pub async fn read_usage(db: &SqlitePool, running_services: Vec<String>) -> Result<Usage> {
    let installed = sqlx::query("SELECT name FROM binaries")
        .fetch_all(db)
        .await?
        .into_iter()
        .map(|r| r.get::<String, _>("name"))
        .collect();

    let pinned_php = sqlx::query("SELECT name, php_version FROM projects")
        .fetch_all(db)
        .await?
        .into_iter()
        .map(|r| (r.get::<String, _>("name"), r.get::<String, _>("php_version")))
        .collect();

    let pinned_node = if has_node_column(db).await? {
        sqlx::query("SELECT name, node_version FROM projects WHERE node_version IS NOT NULL")
            .fetch_all(db)
            .await?
            .into_iter()
            .map(|r| (r.get::<String, _>("name"), r.get::<String, _>("node_version")))
            .collect()
    } else {
        Vec::new()
    };

    Ok(Usage {
        installed,
        running_services,
        pinned_php,
        pinned_node,
        active_php: setting(db, "active_php_version").await?,
        active_node: setting(db, "active_node_version").await?,
    })
}

fn is_safe_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('_')
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_'))
        && !name.contains("..")
}

pub async fn remove(ctx: &Ctx, db: &SqlitePool, name: &str, usage: &Usage) -> Result<InstalledBinary> {
    if !is_safe_name(name) {
        return Err(anyhow!("`{name}` is not a binary name"));
    }
    let row = sqlx::query("SELECT name, version, install_path, installed_at FROM binaries WHERE name = ?")
        .bind(name)
        .fetch_optional(db)
        .await?
        .ok_or_else(|| anyhow!("{name} is not installed (see `kaarrot binary ls`)"))?;
    let removed = InstalledBinary {
        name: row.get("name"),
        version: row.get("version"),
        install_path: row.get("install_path"),
        installed_at: row.get("installed_at"),
    };

    let reasons = blockers(name, usage);
    if !reasons.is_empty() {
        return Err(anyhow!("Kaarrot can't remove {name} yet. {}", reasons.join(" ")));
    }

    let root = ctx.app_data_dir()?.join("binaries");
    delete_install(&root, &removed).await?;

    sqlx::query("DELETE FROM binaries WHERE name = ?")
        .bind(name)
        .execute(db)
        .await?;

    tracing::info!("Removed {} {}", removed.name, removed.version);
    Ok(removed)
}

async fn delete_install(root: &Path, binary: &InstalledBinary) -> Result<()> {
    let name_dir = root.join(&binary.name);
    let mut targets: Vec<PathBuf> = Vec::new();
    if is_safe_name(&binary.version) {
        targets.push(name_dir.join(&binary.version));
    }
    let stored = PathBuf::from(&binary.install_path);
    if inside(root, &stored) && !targets.contains(&stored) {
        targets.push(stored);
    }

    for target in &targets {
        if fs::try_exists(target).await.unwrap_or(false) {
            fs::remove_dir_all(target).await.with_context(|| {
                format!(
                    "could not delete {} — a program may still have a file in it open",
                    target.display()
                )
            })?;
        }
    }

    if let Ok(mut entries) = fs::read_dir(&name_dir).await {
        if matches!(entries.next_entry().await, Ok(None)) {
            let _ = fs::remove_dir(&name_dir).await;
        }
    }

    let downloads = root.join("_downloads");
    let prefix = format!("{}-{}.", binary.name, binary.version);
    if let Ok(mut entries) = fs::read_dir(&downloads).await {
        while let Ok(Some(entry)) = entries.next_entry().await {
            if entry.file_name().to_string_lossy().starts_with(&prefix) {
                let _ = fs::remove_file(entry.path()).await;
            }
        }
    }
    Ok(())
}

fn inside(root: &Path, path: &Path) -> bool {
    use std::path::Component;
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return false;
    }
    let lower = |p: &Path| p.to_string_lossy().replace('\\', "/").to_lowercase();
    let (root, path) = (lower(root), lower(path));
    let root = root.trim_end_matches('/');
    path.len() > root.len() + 1 && path.starts_with(root) && path.as_bytes().get(root.len()) == Some(&b'/')
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn usage() -> Usage {
        Usage {
            installed: vec![
                "php-8.4".into(),
                "php-8.3".into(),
                "node-22".into(),
                "node-24".into(),
                "apache".into(),
                "phpmyadmin".into(),
            ],
            running_services: vec![],
            pinned_php: vec![("shop".into(), "8.3".into())],
            pinned_node: vec![],
            active_php: Some("8.4".into()),
            active_node: Some("24".into()),
        }
    }

    #[test]
    fn an_unused_version_may_go() {
        let mut u = usage();
        u.pinned_php.clear();
        assert!(blockers("php-8.3", &u).is_empty());
        assert!(blockers("node-22", &u).is_empty());
        assert!(blockers("bun", &u).is_empty());
    }

    #[test]
    fn a_pinned_php_version_is_refused_with_the_projects_named() {
        let mut u = usage();
        u.pinned_php.push(("blog".into(), "8.3".into()));
        let why = blockers("php-8.3", &u);
        assert_eq!(why.len(), 1, "{why:?}");
        assert!(why[0].contains("`shop` and `blog`"), "{}", why[0]);
        assert!(why[0].contains("switch them"), "{}", why[0]);
    }

    #[test]
    fn the_active_version_is_refused_while_another_could_take_over() {
        let u = usage();
        let php = blockers("php-8.4", &u);
        assert!(php.iter().any(|w| w.contains("active version")), "{php:?}");
        let node = blockers("node-24", &u);
        assert!(node.iter().any(|w| w.contains("active version")), "{node:?}");
    }

    #[test]
    fn the_last_version_may_go_once_nothing_uses_it() {
        let u = Usage {
            installed: vec!["node-24".into()],
            active_node: Some("24".into()),
            ..Usage::default()
        };
        assert!(blockers("node-24", &u).is_empty());
    }

    #[test]
    fn a_running_service_blocks_its_own_binary_only() {
        let mut u = usage();
        u.running_services = vec!["apache".into(), "php".into()];
        assert!(blockers("apache", &u)[0].contains("Apache is running"));
        assert!(blockers("phpmyadmin", &u)[0].contains("serves phpMyAdmin"));
        u.pinned_php.clear();
        assert!(blockers("php-8.3", &u).is_empty());
        assert!(blockers("php-8.4", &u).iter().any(|w| w.contains("PHP is running")));
        assert!(blockers("nginx", &u).is_empty());
    }

    #[test]
    fn a_running_tunnel_blocks_its_client() {
        let u = Usage {
            installed: vec!["cloudflared".into()],
            running_services: vec!["tunnel".into()],
            ..Usage::default()
        };
        assert!(blockers("cloudflared", &u)[0].contains("tunnel"));
    }

    #[test]
    fn a_node_version_a_project_pins_is_refused() {
        let mut u = usage();
        u.pinned_node.push(("shop".into(), "22".into()));
        assert!(blockers("node-22", &u)[0].contains("`shop`"));
    }

    #[test]
    fn names_that_could_escape_the_install_folder_are_refused() {
        for bad in ["", "..", "../x", "a/b", r"a\b", "_downloads", ".hidden", "a..b"] {
            assert!(!is_safe_name(bad), "{bad:?}");
        }
        for good in ["php-8.4", "node-22", "apache", "cloudflared"] {
            assert!(is_safe_name(good), "{good:?}");
        }
    }

    #[test]
    fn only_paths_inside_the_root_count_as_inside() {
        let root = Path::new(r"D:\k\data\binaries");
        assert!(inside(root, Path::new(r"D:\k\data\binaries\php-8.4\8.4.26")));
        assert!(inside(root, Path::new("d:/k/data/binaries/php-8.4")));
        assert!(!inside(root, Path::new(r"D:\k\data\binaries")));
        assert!(!inside(root, Path::new(r"D:\k\data\binaries-other\x")));
        assert!(!inside(root, Path::new(r"D:\k\data\binaries\..\db")));
        assert!(!inside(root, Path::new(r"C:\Windows")));
    }

    #[tokio::test]
    async fn deleting_an_install_takes_its_folder_and_cached_download() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("binaries");
        let install = root.join("node-22").join("22.23.3");
        std::fs::create_dir_all(install.join("node-v22")).unwrap();
        std::fs::write(install.join(".kaarrot-installed"), "x").unwrap();
        std::fs::create_dir_all(root.join("_downloads")).unwrap();
        std::fs::write(root.join("_downloads").join("node-22-22.23.3.zip"), "x").unwrap();
        std::fs::write(root.join("_downloads").join("node-24-24.1.0.zip"), "x").unwrap();
        let other = root.join("php-8.4").join("8.4.26");
        std::fs::create_dir_all(&other).unwrap();

        let binary = InstalledBinary {
            name: "node-22".into(),
            version: "22.23.3".into(),
            install_path: install.display().to_string(),
            installed_at: String::new(),
        };
        delete_install(&root, &binary).await.unwrap();

        assert!(!root.join("node-22").exists(), "the emptied name folder goes too");
        assert!(!root.join("_downloads").join("node-22-22.23.3.zip").exists());
        assert!(root.join("_downloads").join("node-24-24.1.0.zip").exists(), "other caches stay");
        assert!(other.exists(), "other installs stay");
    }

    #[tokio::test]
    async fn a_stored_path_outside_the_root_is_never_deleted() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("binaries");
        std::fs::create_dir_all(&root).unwrap();
        let outside = tmp.path().join("precious");
        std::fs::create_dir_all(&outside).unwrap();
        let binary = InstalledBinary {
            name: "redis".into(),
            version: "8.10.2".into(),
            install_path: outside.display().to_string(),
            installed_at: String::new(),
        };
        delete_install(&root, &binary).await.unwrap();
        assert!(outside.exists());
    }

    #[derive(Default)]
    struct Recorder(std::sync::Mutex<Vec<String>>);

    impl kaarrot_platform::ctx::EventSink for Recorder {
        fn emit(&self, event: kaarrot_ipc::Event) {
            if let Ok(mut seen) = self.0.lock() {
                seen.push(event.tauri_name().to_owned());
            }
        }
    }

    async fn store() -> SqlitePool {
        let db = SqlitePool::connect("sqlite::memory:").await.unwrap();
        for ddl in [
            "CREATE TABLE binaries (name TEXT PRIMARY KEY, version TEXT NOT NULL, install_path TEXT NOT NULL, installed_at TEXT NOT NULL)",
            "CREATE TABLE projects (id TEXT PRIMARY KEY, name TEXT NOT NULL, php_version TEXT NOT NULL, node_version TEXT)",
            "CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL, updated_at TEXT NOT NULL)",
        ] {
            sqlx::query(ddl).execute(&db).await.unwrap();
        }
        db
    }

    #[tokio::test]
    async fn remove_refuses_while_used_and_then_deletes_row_and_files() {
        let tmp = tempfile::tempdir().unwrap();
        let sink = std::sync::Arc::new(Recorder::default());
        let ctx = Ctx::with_dirs(tmp.path().to_path_buf(), None, sink.clone());
        let db = store().await;

        let install = tmp.path().join("binaries").join("php-8.3").join("8.3.35");
        std::fs::create_dir_all(&install).unwrap();
        sqlx::query("INSERT INTO binaries VALUES ('php-8.3', '8.3.35', ?, 't'), ('php-8.4', '8.4.26', 'x', 't')")
            .bind(install.display().to_string())
            .execute(&db)
            .await
            .unwrap();
        sqlx::query("INSERT INTO projects VALUES ('p1', 'shop', '8.3', NULL)")
            .execute(&db)
            .await
            .unwrap();
        sqlx::query("INSERT INTO settings VALUES ('active_php_version', '8.4', 't')")
            .execute(&db)
            .await
            .unwrap();

        let usage = read_usage(&db, vec![]).await.unwrap();
        assert_eq!(usage.active_php.as_deref(), Some("8.4"));
        let err = remove(&ctx, &db, "php-8.3", &usage).await.unwrap_err().to_string();
        assert!(err.contains("`shop`"), "{err}");
        assert!(install.exists(), "a refusal touches nothing");

        sqlx::query("UPDATE projects SET php_version = '8.4'").execute(&db).await.unwrap();
        let usage = read_usage(&db, vec![]).await.unwrap();
        let removed = remove(&ctx, &db, "php-8.3", &usage).await.unwrap();
        assert_eq!(removed.version, "8.3.35");
        assert!(!install.exists());
        let left: Vec<String> = sqlx::query("SELECT name FROM binaries")
            .fetch_all(&db)
            .await
            .unwrap()
            .into_iter()
            .map(|r| r.get("name"))
            .collect();
        assert_eq!(left, ["php-8.4"]);
        assert!(
            sink.0.lock().unwrap().is_empty(),
            "the engine announces nothing — the daemon does, after the version tables are settled"
        );

        let again = remove(&ctx, &db, "php-8.3", &usage).await.unwrap_err().to_string();
        assert!(again.contains("not installed"), "{again}");
    }
}
