use std::time::Duration;

use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::SqlitePool;

use kaarrot_platform::ctx::Ctx;

pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

pub async fn initialize(ctx: &Ctx) -> anyhow::Result<SqlitePool> {
    let data_dir = ctx.app_data_dir()?;
    tokio::fs::create_dir_all(&data_dir).await?;

    let db_path = data_dir.join("kaarrot.db");

    let options = SqliteConnectOptions::new()
        .filename(&db_path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .busy_timeout(Duration::from_secs(5));

    let pool = SqlitePoolOptions::new()
        .max_connections(4)
        .acquire_timeout(Duration::from_secs(5))
        .connect_with(options)
        .await?;

    back_up_before_migrating(&pool, &data_dir).await;
    MIGRATOR.run(&pool).await.map_err(explain_migration_error)?;

    tracing::info!("Database ready at {}", db_path.display());
    Ok(pool)
}

pub const PRE_UPDATE_COPY: &str = "kaarrot.db.before-update.bak";

async fn back_up_before_migrating(pool: &SqlitePool, data_dir: &std::path::Path) {
    match pending_migrations(pool).await {
        Ok(0) => {}
        Ok(pending) => {
            let target = data_dir.join(PRE_UPDATE_COPY);
            match copy_store(pool, &target).await {
                Ok(()) => tracing::info!(
                    "{pending} database update(s) to apply; the store as it was is kept at {}",
                    target.display()
                ),
                Err(e) => tracing::warn!(
                    "{pending} database update(s) to apply, but no copy of the store could be kept: {e:#}"
                ),
            }
        }
        Err(e) => tracing::warn!("could not tell whether the database needs an update: {e}"),
    }
}

async fn pending_migrations(pool: &SqlitePool) -> sqlx::Result<usize> {
    let has_table: Option<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name = '_sqlx_migrations'",
    )
    .fetch_optional(pool)
    .await?;
    if has_table.is_none() {
        return Ok(0);
    }
    let applied: Vec<i64> =
        sqlx::query_scalar("SELECT version FROM _sqlx_migrations WHERE success = 1")
            .fetch_all(pool)
            .await?;
    if applied.is_empty() {
        return Ok(0);
    }
    Ok(MIGRATOR
        .iter()
        .filter(|m| m.migration_type.is_up_migration() && !applied.contains(&m.version))
        .count())
}

async fn copy_store(pool: &SqlitePool, target: &std::path::Path) -> anyhow::Result<()> {
    match tokio::fs::remove_file(target).await {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    sqlx::query("VACUUM INTO ?")
        .bind(target.to_string_lossy().into_owned())
        .execute(pool)
        .await?;
    Ok(())
}

fn explain_migration_error(e: sqlx::migrate::MigrateError) -> anyhow::Error {
    match e {
        sqlx::migrate::MigrateError::VersionMissing(version) => anyhow::anyhow!(
            "this Kaarrot is older than its data: the database was last updated by a newer \
             Kaarrot (database update {version}, which this version does not know), so it \
             cannot be opened safely. Install the newer Kaarrot again; nothing was changed."
        ),
        other => other.into(),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod migration_tests {
    use super::*;
    use std::sync::Arc;

    fn ctx_in(dir: &std::path::Path) -> Ctx {
        Ctx::with_dirs(dir.to_path_buf(), None, Arc::new(kaarrot_platform::ctx::NullSink))
    }

    #[tokio::test]
    async fn an_update_keeps_a_copy_of_the_store_as_it_was() {
        let tmp = tempfile::tempdir().unwrap();
        let ctx = ctx_in(tmp.path());
        let copy = tmp.path().join(PRE_UPDATE_COPY);

        let fresh = tempfile::tempdir().unwrap();
        initialize(&ctx_in(fresh.path())).await.unwrap().close().await;
        assert!(
            !fresh.path().join(PRE_UPDATE_COPY).exists(),
            "a brand-new store was copied"
        );

        let mut versions: Vec<i64> = MIGRATOR.iter().map(|m| m.version).collect();
        versions.sort_unstable();
        let latest = *versions.last().unwrap();
        let previous = *versions.iter().rev().nth(1).unwrap();
        let pool = SqlitePoolOptions::new()
            .connect_with(
                SqliteConnectOptions::new()
                    .filename(tmp.path().join("kaarrot.db"))
                    .create_if_missing(true),
            )
            .await
            .unwrap();
        MIGRATOR.run_to(previous, &pool).await.unwrap();
        sqlx::query("INSERT INTO settings (key, value, updated_at) VALUES ('theme', 'light', '2026-10-07')")
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;

        let pool = initialize(&ctx).await.unwrap();
        assert!(copy.exists(), "no copy was kept before the update");
        let applied: Vec<i64> = sqlx::query_scalar("SELECT version FROM _sqlx_migrations")
            .fetch_all(&pool)
            .await
            .unwrap();
        assert!(applied.contains(&latest), "the update did not run");
        pool.close().await;

        let old = SqlitePoolOptions::new()
            .connect_with(SqliteConnectOptions::new().filename(&copy))
            .await
            .unwrap();
        let theme: String = sqlx::query_scalar("SELECT value FROM settings WHERE key = 'theme'")
            .fetch_one(&old)
            .await
            .unwrap();
        assert_eq!(theme, "light");
        let had_latest: Option<i64> =
            sqlx::query_scalar("SELECT version FROM _sqlx_migrations WHERE version = ?")
                .bind(latest)
                .fetch_optional(&old)
                .await
                .unwrap();
        assert_eq!(had_latest, None);
    }

    #[tokio::test]
    async fn a_store_from_a_newer_kaarrot_is_refused_in_words() {
        let tmp = tempfile::tempdir().unwrap();
        let ctx = ctx_in(tmp.path());
        let pool = initialize(&ctx).await.unwrap();
        sqlx::query(
            "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time) \
             VALUES (999, 'from a newer kaarrot', 1, x'00', 0)",
        )
        .execute(&pool)
        .await
        .unwrap();
        pool.close().await;

        let err = initialize(&ctx).await.unwrap_err().to_string();
        assert!(err.contains("older than its data") && err.contains("999"), "{err}");
        assert!(!tmp.path().join(PRE_UPDATE_COPY).exists());
    }
}

pub mod settings {
    use anyhow::Result;
    use chrono::Utc;
    use kaarrot_core::DbEngine;
    use sqlx::{Row, SqlitePool};

    pub async fn get(db: &SqlitePool, key: &str) -> Result<Option<String>> {
        let row = sqlx::query("SELECT value FROM settings WHERE key = ?")
            .bind(key)
            .fetch_optional(db)
            .await?;
        Ok(row.map(|r| r.get::<String, _>("value")))
    }

    pub async fn set(db: &SqlitePool, key: &str, value: &str) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        sqlx::query(
            "INSERT INTO settings (key, value, updated_at) VALUES (?, ?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
        )
        .bind(key)
        .bind(value)
        .bind(&now)
        .execute(db)
        .await?;
        Ok(())
    }

    #[must_use]
    pub const fn db_port_key(engine: DbEngine) -> Option<&'static str> {
        match engine {
            DbEngine::Mysql => None,
            DbEngine::Mariadb => Some("mariadb_port"),
            DbEngine::Postgres => Some("postgres_port"),
        }
    }

    pub async fn db_port(db: &SqlitePool, engine: DbEngine) -> Result<Option<u16>> {
        let Some(key) = db_port_key(engine) else {
            return Ok(None);
        };
        let stored = get(db, key).await?;
        let port = stored.as_deref().and_then(|v| v.trim().parse::<u16>().ok()).filter(|p| *p != 0);
        if port.is_none() {
            if let Some(bad) = stored {
                tracing::warn!("ignoring `{key}` = {bad:?}: not a port");
            }
        }
        Ok(port)
    }

    pub async fn set_db_port(db: &SqlitePool, engine: DbEngine, port: u16) -> Result<()> {
        match db_port_key(engine) {
            Some(key) => set(db, key, &port.to_string()).await,
            None => Ok(()),
        }
    }

    const ON_OFF: &[&str] = &["true", "false"];

    pub const USER_SETTINGS: &[(&str, Accepts)] = &[
        ("theme", Accepts::OneOf(&["dark", "light"])),
        ("boot_on_startup", Accepts::OneOf(ON_OFF)),
        ("notifications", Accepts::OneOf(ON_OFF)),
        ("auto_update", Accepts::OneOf(ON_OFF)),
        ("crash_guard", Accepts::OneOf(ON_OFF)),
        ("auto_create_database", Accepts::OneOf(ON_OFF)),
        ("php_pool_manager", Accepts::OneOf(&["builtin", "kaarrot-pool"])),
        ("backup_folder", Accepts::Folder),
        ("backup_keep", Accepts::Count { min: 1, max: 1000 }),
    ];

    pub enum Accepts {
        OneOf(&'static [&'static str]),
        Count { min: u32, max: u32 },
        Folder,
    }

    pub fn check_user_setting(key: &str, value: &str) -> std::result::Result<(), String> {
        let Some((_, accepts)) = USER_SETTINGS.iter().find(|(name, _)| *name == key) else {
            let owner = match key {
                "active_php_version" => " — it is changed with `kaarrot php use <version>`",
                "active_node_version" => " — it is changed with `kaarrot node use <version>`",
                "watcher_config" => " — it is changed with `kaarrot watcher on` / `off`",
                "update_channel" => " — it is changed with `kaarrot update channel <stable|edge>`",
                "mariadb_port" | "postgres_port" => {
                    " — Kaarrot picks it at the server's first start, moving off a port another program holds"
                }
                _ => "",
            };
            let names: Vec<&str> = USER_SETTINGS.iter().map(|(name, _)| *name).collect();
            return Err(format!(
                "`{key}` is not a setting that can be changed here{owner}. Settings: {}",
                names.join(", ")
            ));
        };
        match accepts {
            Accepts::OneOf(allowed) if allowed.contains(&value) => Ok(()),
            Accepts::OneOf(allowed) => Err(format!(
                "`{value}` is not a value for `{key}` — use one of: {}",
                allowed.join(", ")
            )),
            Accepts::Count { min, max } => match value.parse::<u32>() {
                Ok(n) if (*min..=*max).contains(&n) => Ok(()),
                _ => Err(format!(
                    "`{value}` is not a value for `{key}` — use a whole number from {min} to {max}"
                )),
            },
            Accepts::Folder if value.chars().any(char::is_control) => Err(format!(
                "`{key}` must be a folder path on one line, without control characters"
            )),
            Accepts::Folder => Ok(()),
        }
    }

    #[cfg(test)]
    #[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    mod tests {
        use super::check_user_setting;

        #[test]
        fn known_settings_take_their_own_values_only() {
            assert!(check_user_setting("theme", "light").is_ok());
            assert!(check_user_setting("auto_create_database", "false").is_ok());
            assert!(check_user_setting("php_pool_manager", "builtin").is_ok());
            let err = check_user_setting("theme", "purple").unwrap_err();
            assert!(err.contains("dark, light"), "{err}");
            assert!(check_user_setting("notifications", "yes").is_err());
        }

        #[test]
        fn backup_settings_take_a_folder_and_a_bounded_count() {
            assert!(check_user_setting("backup_folder", "").is_ok());
            assert!(check_user_setting("backup_folder", "D:/backups/mysql").is_ok());
            assert!(check_user_setting("backup_folder", "~/Kaarrot backups").is_ok());
            assert!(check_user_setting("backup_folder", "D:/a\nb").is_err());
            assert!(check_user_setting("backup_keep", "1").is_ok());
            assert!(check_user_setting("backup_keep", "1000").is_ok());
            for bad in ["0", "1001", "-3", "7.5", "seven", ""] {
                let err = check_user_setting("backup_keep", bad).unwrap_err();
                assert!(err.contains("from 1 to 1000"), "{bad}: {err}");
            }
        }

        #[test]
        fn unknown_and_engine_owned_keys_are_refused() {
            let typo = check_user_setting("them", "dark").unwrap_err();
            assert!(typo.contains("not a setting") && typo.contains("theme"), "{typo}");
            let owned = check_user_setting("active_php_version", "banana").unwrap_err();
            assert!(owned.contains("kaarrot php use"), "{owned}");
            assert!(check_user_setting("mkcert_root_ca_installed", "true").is_err());
        }

        #[test]
        fn database_ports_are_not_user_settings() {
            for key in ["mariadb_port", "postgres_port"] {
                let err = check_user_setting(key, "5433").unwrap_err();
                assert!(err.contains("first start"), "{key}: {err}");
            }
        }

        mod db_port {
            use super::super::{db_port, db_port_key, set, set_db_port};
            use kaarrot_core::DbEngine;
            use sqlx::SqlitePool;

            async fn store() -> SqlitePool {
                let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
                crate::sqlite::MIGRATOR.run(&pool).await.unwrap();
                pool
            }

            #[tokio::test]
            async fn unset_until_a_first_start_remembers_one() {
                let db = store().await;
                for engine in DbEngine::ALL {
                    assert_eq!(db_port(&db, engine).await.unwrap(), None, "{engine:?}");
                }
                set_db_port(&db, DbEngine::Postgres, 5433).await.unwrap();
                set_db_port(&db, DbEngine::Mariadb, 3307).await.unwrap();
                assert_eq!(db_port(&db, DbEngine::Postgres).await.unwrap(), Some(5433));
                assert_eq!(db_port(&db, DbEngine::Mariadb).await.unwrap(), Some(3307));
            }

            #[tokio::test]
            async fn mysql_has_no_stored_port() {
                let db = store().await;
                assert_eq!(db_port_key(DbEngine::Mysql), None);
                set_db_port(&db, DbEngine::Mysql, 3310).await.unwrap();
                assert_eq!(db_port(&db, DbEngine::Mysql).await.unwrap(), None);
            }

            #[tokio::test]
            async fn a_value_that_is_not_a_port_reads_as_unset() {
                let db = store().await;
                for bad in ["", "0", "65536", "-1", "five"] {
                    set(&db, "postgres_port", bad).await.unwrap();
                    assert_eq!(db_port(&db, DbEngine::Postgres).await.unwrap(), None, "{bad:?}");
                }
            }
        }
    }
}
