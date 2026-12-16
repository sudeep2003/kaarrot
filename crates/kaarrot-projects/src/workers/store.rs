use std::collections::BTreeMap;

use sqlx::{Row, SqliteConnection, SqlitePool};

use kaarrot_core::WorkerKind;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Saved {
    pub enabled: bool,
    pub extra_args: String,
}

pub(crate) async fn load(
    db: &SqlitePool,
    project_id: &str,
) -> Result<BTreeMap<WorkerKind, Saved>, String> {
    let rows = sqlx::query(
        "SELECT kind, enabled, extra_args FROM project_workers WHERE project_id = ?",
    )
    .bind(project_id)
    .fetch_all(db)
    .await
    .map_err(|e| e.to_string())?;
    Ok(rows
        .into_iter()
        .filter_map(|r| {
            let kind: WorkerKind = r.get::<String, _>("kind").parse().ok()?;
            Some((
                kind,
                Saved {
                    enabled: r.get::<i64, _>("enabled") != 0,
                    extra_args: r.get("extra_args"),
                },
            ))
        })
        .collect())
}

pub(crate) async fn save_enabled(
    db: &SqlitePool,
    project_id: &str,
    kind: WorkerKind,
    enabled: bool,
) -> Result<(), String> {
    sqlx::query(
        "INSERT INTO project_workers (project_id, kind, enabled) VALUES (?, ?, ?)
         ON CONFLICT (project_id, kind) DO UPDATE SET enabled = excluded.enabled",
    )
    .bind(project_id)
    .bind(kind.as_str())
    .bind(i64::from(enabled))
    .execute(db)
    .await
    .map_err(|e| e.to_string())?;
    Ok(())
}

pub(crate) async fn save_extra_args(
    db: &SqlitePool,
    project_id: &str,
    kind: WorkerKind,
    extra_args: &str,
) -> Result<(), String> {
    sqlx::query(
        "INSERT INTO project_workers (project_id, kind, extra_args) VALUES (?, ?, ?)
         ON CONFLICT (project_id, kind) DO UPDATE SET extra_args = excluded.extra_args",
    )
    .bind(project_id)
    .bind(kind.as_str())
    .bind(extra_args)
    .execute(db)
    .await
    .map_err(|e| e.to_string())?;
    Ok(())
}

pub(crate) async fn enabled_everywhere(db: &SqlitePool) -> Result<Vec<(String, WorkerKind)>, String> {
    let rows = sqlx::query(
        "SELECT w.project_id, w.kind FROM project_workers w
         JOIN projects p ON p.id = w.project_id
         WHERE w.enabled = 1 AND lower(trim(p.app_type)) = 'laravel'
         ORDER BY p.created_at, w.project_id, w.kind",
    )
    .fetch_all(db)
    .await
    .map_err(|e| e.to_string())?;
    Ok(rows
        .into_iter()
        .filter_map(|r| {
            let kind: WorkerKind = r.get::<String, _>("kind").parse().ok()?;
            Some((r.get("project_id"), kind))
        })
        .collect())
}

pub(crate) async fn forget_project(
    conn: &mut SqliteConnection,
    project_id: &str,
) -> Result<(), String> {
    sqlx::query("DELETE FROM project_workers WHERE project_id = ?")
        .bind(project_id)
        .execute(conn)
        .await
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    async fn memory_db() -> SqlitePool {
        let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
        kaarrot_db::sqlite::MIGRATOR.run(&pool).await.unwrap();
        pool
    }

    async fn seed(db: &SqlitePool, id: &str, name: &str, app_type: &str) {
        sqlx::query(
            "INSERT INTO projects (id, name, domain, php_version, root_path, app_type, created_at, updated_at)
             VALUES (?, ?, ?, '8.3', ?, ?, '2026-10-20', '2026-10-20')",
        )
        .bind(id)
        .bind(name)
        .bind(format!("{name}.test"))
        .bind(format!("D:/sites/{name}"))
        .bind(app_type)
        .execute(db)
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn settings_round_trip_and_each_write_keeps_the_other_field() {
        let db = memory_db().await;
        seed(&db, "p1", "shop", "laravel").await;
        assert!(load(&db, "p1").await.unwrap().is_empty());

        save_extra_args(&db, "p1", WorkerKind::Queue, "--queue=emails").await.unwrap();
        save_enabled(&db, "p1", WorkerKind::Queue, true).await.unwrap();
        save_enabled(&db, "p1", WorkerKind::Schedule, true).await.unwrap();
        save_enabled(&db, "p1", WorkerKind::Schedule, false).await.unwrap();

        let saved = load(&db, "p1").await.unwrap();
        assert_eq!(
            saved.get(&WorkerKind::Queue),
            Some(&Saved { enabled: true, extra_args: "--queue=emails".into() })
        );
        assert_eq!(saved.get(&WorkerKind::Schedule), Some(&Saved::default()));
        assert_eq!(saved.get(&WorkerKind::Horizon), None);
    }

    #[tokio::test]
    async fn only_enabled_workers_of_laravel_projects_start_with_the_daemon() {
        let db = memory_db().await;
        seed(&db, "p1", "shop", "laravel").await;
        seed(&db, "p2", "blog", "wordpress").await;
        save_enabled(&db, "p1", WorkerKind::Schedule, true).await.unwrap();
        save_enabled(&db, "p1", WorkerKind::Queue, false).await.unwrap();
        save_enabled(&db, "p2", WorkerKind::Queue, true).await.unwrap();
        save_enabled(&db, "gone", WorkerKind::Queue, true).await.unwrap();

        assert_eq!(
            enabled_everywhere(&db).await.unwrap(),
            vec![("p1".to_owned(), WorkerKind::Schedule)]
        );

        let mut conn = db.acquire().await.unwrap();
        forget_project(&mut conn, "p1").await.unwrap();
        drop(conn);
        assert!(load(&db, "p1").await.unwrap().is_empty());
    }
}
