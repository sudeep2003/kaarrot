#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::sync::Arc;
use std::time::Duration;

use kaarrot_platform::ctx::{Ctx, NullSink};
use kaarrot_services::Orchestrator;

const STOP_BUDGET: Duration = Duration::from_secs(2);

#[tokio::test]
async fn the_shutdown_broadcast_stops_the_metrics_monitor_without_waiting_for_a_tick() {
    let tmp = std::env::temp_dir().join(format!("kaarrot-shutdown-test-{}", std::process::id()));
    let ctx = Ctx::with_dirs(tmp.clone(), None, Arc::new(NullSink));
    let orchestrator = Arc::new(Orchestrator::new());

    let (tx, rx) = kaarrotd::signals::channel();
    let handle = kaarrotd::monitor::start_monitor(ctx, orchestrator, rx.clone());

    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!handle.is_finished(), "monitor exited before being asked to");

    tx.send_replace(true);

    tokio::time::timeout(STOP_BUDGET, handle)
        .await
        .expect("the monitor should stop on the broadcast, not on its next 5s tick")
        .expect("the monitor task should not panic");

    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn a_task_spawned_after_shutdown_stops_immediately() {
    let tmp = std::env::temp_dir().join(format!("kaarrot-shutdown-late-{}", std::process::id()));
    let ctx = Ctx::with_dirs(tmp.clone(), None, Arc::new(NullSink));
    let orchestrator = Arc::new(Orchestrator::new());

    let (tx, rx) = kaarrotd::signals::channel();
    tx.send_replace(true);

    let handle = kaarrotd::monitor::start_monitor(ctx, orchestrator, rx);
    tokio::time::timeout(STOP_BUDGET, handle)
        .await
        .expect("a monitor started after shutdown should exit at once")
        .expect("the monitor task should not panic");

    let _ = std::fs::remove_dir_all(&tmp);
}
