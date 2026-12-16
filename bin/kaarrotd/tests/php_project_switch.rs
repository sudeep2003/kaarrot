#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::sync::Arc;

use kaarrot_ipc::Request;
use kaarrot_platform::ctx::{Ctx, NullSink};
use kaarrotd::state::AppState;

const ID: &str = "p-php-switch";
const DOMAIN: &str = "phpswitch.test";

async fn fixture(tag: &str) -> (Ctx, Arc<AppState>, std::path::PathBuf) {
    let tmp = std::env::temp_dir().join(format!("kaarrot-phpswitch-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let ctx = Ctx::with_dirs(tmp.clone(), Some(tmp.clone()), Arc::new(NullSink));
    let state = Arc::new(kaarrotd::startup::bootstrap(&ctx).await.expect("bootstrap"));

    for v in ["8.3", "8.4"] {
        let dir = tmp.join(format!("fake-php-{v}"));
        std::fs::create_dir_all(&dir).unwrap();
        sqlx::query("INSERT INTO binaries (name, version, install_path, installed_at) VALUES (?, ?, ?, ?)")
            .bind(format!("php-{v}"))
            .bind(v)
            .bind(dir.display().to_string())
            .bind("2026-01-01T00:00:00Z")
            .execute(&state.db)
            .await
            .unwrap();
    }
    let root = tmp.join("site");
    std::fs::create_dir_all(&root).unwrap();
    sqlx::query(
        "INSERT INTO projects (id, name, domain, php_version, root_path, ssl_enabled, created_at, updated_at)
         VALUES (?, 'phpswitch', ?, '8.4', ?, 0, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
    )
    .bind(ID)
    .bind(DOMAIN)
    .bind(root.display().to_string())
    .execute(&state.db)
    .await
    .unwrap();
    (ctx, state, tmp)
}

async fn row_version(state: &AppState) -> String {
    sqlx::query_scalar("SELECT php_version FROM projects WHERE id = ?")
        .bind(ID)
        .fetch_one(&state.db)
        .await
        .unwrap()
}

fn switch(version: &str) -> Request {
    Request::SwitchPhp { version: version.into(), project_id: Some(ID.into()) }
}

#[tokio::test]
async fn a_project_switch_rewrites_the_vhost_not_just_the_row() {
    let (ctx, state, tmp) = fixture("vhost").await;

    kaarrotd::dispatch::dispatch(switch("8.3"), &ctx, &state)
        .await
        .expect("switch to an installed version");

    assert_eq!(row_version(&state).await, "8.3");
    let conf = std::fs::read_to_string(
        kaarrot_vhost::apache::vhosts_dir(&ctx).unwrap().join(format!("{DOMAIN}.conf")),
    )
    .expect("the switch wrote the project's vhost");
    let port = kaarrot_php::php_port("8.3");
    assert!(conf.contains(&format!("127.0.0.1:{port}")), "vhost not on PHP 8.3:\n{conf}");
    assert!(!conf.contains(&format!("127.0.0.1:{}", kaarrot_php::php_port("8.4"))), "{conf}");
    let _ = std::fs::remove_dir_all(tmp);
}

#[tokio::test]
async fn a_project_switch_to_an_uninstalled_version_is_refused() {
    let (ctx, state, tmp) = fixture("missing").await;

    let err = kaarrotd::dispatch::dispatch(switch("9.9"), &ctx, &state)
        .await
        .expect_err("9.9 is not installed");

    assert!(err.contains("not installed"), "{err}");
    assert_eq!(row_version(&state).await, "8.4", "the row changed anyway");
    let _ = std::fs::remove_dir_all(tmp);
}
