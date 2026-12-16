#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::sync::Arc;

use kaarrot_ipc::Request;
use kaarrot_platform::ctx::{Ctx, NullSink};

#[tokio::test]
async fn get_log_dir_returns_a_real_directory_under_the_active_data_root() {
    let tmp = std::env::temp_dir().join(format!("kaarrot-logdir-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    std::env::set_var("KAARROT_HOME", &tmp);

    let ctx = Ctx::new(Arc::new(NullSink)).expect("Ctx resolves under KAARROT_HOME");
    let state = Arc::new(
        kaarrotd::startup::bootstrap(&ctx)
            .await
            .expect("bootstrap should succeed on a fresh data dir"),
    );

    let encoded = serde_json::to_string(&Request::GetLogDir).unwrap();
    assert_eq!(encoded, r#"{"method":"get_log_dir"}"#);

    let value = kaarrotd::dispatch::dispatch(Request::GetLogDir, &ctx, &state)
        .await
        .expect("get_log_dir should succeed once the data root resolves");

    let reported = value.as_str().expect("the log dir is a JSON string");
    let path = std::path::PathBuf::from(reported);
    assert!(
        path.is_dir(),
        "reported log dir {reported} should exist on disk"
    );
    assert!(
        path.starts_with(&tmp),
        "reported log dir {reported} should sit under the redirected root {}",
        tmp.display()
    );
    assert_eq!(
        path.file_name().and_then(|n| n.to_str()),
        Some("logs"),
        "unexpected log dir name in {reported}"
    );

    let pong = kaarrotd::dispatch::dispatch(Request::Ping, &ctx, &state)
        .await
        .expect("ping still works");
    assert_eq!(pong, serde_json::json!("pong"));

    drop(state);
    std::env::remove_var("KAARROT_HOME");
    let _ = std::fs::remove_dir_all(&tmp);
}
