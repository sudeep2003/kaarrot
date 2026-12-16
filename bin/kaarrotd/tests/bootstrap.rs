#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::sync::Arc;

use kaarrot_platform::ctx::{Ctx, NullSink};

#[tokio::test]
async fn bootstrap_on_fresh_data_dir_succeeds() {
    let tmp = std::env::temp_dir().join(format!("kaarrot-bootstrap-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);

    let ctx = Ctx::with_dirs(tmp.clone(), Some(tmp.clone()), Arc::new(NullSink));

    let state = kaarrotd::startup::bootstrap(&ctx)
        .await
        .expect("bootstrap should succeed on a fresh data dir");

    let missing = kaarrot_db::sqlite::settings::get(&state.db, "does_not_exist")
        .await
        .expect("settings query works after migrations");
    assert!(missing.is_none());

    assert!(tmp.join("kaarrot.db").exists(), "kaarrot.db should exist");

    drop(state);
    let _ = std::fs::remove_dir_all(&tmp);
}
