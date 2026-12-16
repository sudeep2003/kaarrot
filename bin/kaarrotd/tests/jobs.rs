#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::sync::Arc;
use std::time::Duration;

use kaarrot_ipc::rpc::{JobProgress, JobStarted, JobState};
use kaarrot_ipc::Request;
use kaarrot_platform::ctx::{Ctx, NullSink};
use kaarrotd::state::AppState;

const UNKNOWN_BINARY: &str = "not-a-real-binary-xyzzy";

async fn fixture(tag: &str) -> (Ctx, Arc<AppState>, std::path::PathBuf) {
    let tmp = std::env::temp_dir().join(format!("kaarrot-jobs-test-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let ctx = Ctx::with_dirs(tmp.clone(), Some(tmp.clone()), Arc::new(NullSink));
    let state = Arc::new(
        kaarrotd::startup::bootstrap(&ctx)
            .await
            .expect("bootstrap should succeed on a fresh data dir"),
    );
    (ctx, state, tmp)
}

async fn call(req: Request, ctx: &Ctx, state: &Arc<AppState>) -> Result<serde_json::Value, String> {
    kaarrotd::dispatch::dispatch(req, ctx, state).await
}

async fn start_job(req: Request, ctx: &Ctx, state: &Arc<AppState>) -> String {
    let v = call(req, ctx, state)
        .await
        .expect("a *Job request should return a job id, not an error");
    let started: JobStarted = serde_json::from_value(v).expect("reply decodes as JobStarted");
    started.job_id
}

async fn drain(
    job_id: &str,
    ctx: &Ctx,
    state: &Arc<AppState>,
) -> (JobProgress, Vec<String>, u32) {
    let mut cursor = 0u64;
    let mut log = Vec::new();
    let mut polls = 0u32;
    for _ in 0..400 {
        let v = call(
            Request::JobStatus {
                job_id: job_id.to_owned(),
                cursor,
            },
            ctx,
            state,
        )
        .await
        .expect("polling a live job id must succeed");
        let p: JobProgress = serde_json::from_value(v).expect("reply decodes as JobProgress");
        polls += 1;
        assert_eq!(p.job_id, job_id, "the poll must echo the id it was given");
        assert!(
            p.next_cursor >= cursor,
            "a cursor must never move backwards: {cursor} -> {}",
            p.next_cursor
        );
        cursor = p.next_cursor;
        log.extend(p.log.iter().cloned());
        if p.state.is_terminal() {
            return (p, log, polls);
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("job {job_id} never reached a terminal state");
}

#[tokio::test]
async fn install_binary_job_returns_a_job_id_then_reports_failure_through_polling() {
    let (ctx, state, tmp) = fixture("install").await;

    let job_id = start_job(
        Request::InstallBinaryJob {
            name: UNKNOWN_BINARY.into(),
        },
        &ctx,
        &state,
    )
    .await;
    assert!(job_id.starts_with("job-"), "unexpected id {job_id}");

    let (final_state, log, _) = drain(&job_id, &ctx, &state).await;
    assert_eq!(final_state.state, JobState::Failed);
    assert_eq!(final_state.phase, "Failed");
    let message = final_state.error.expect("a failed job carries its error");
    assert!(
        message.contains(UNKNOWN_BINARY),
        "error should name the binary, got {message:?}"
    );
    assert!(
        log.iter().any(|l| l.contains("Installing")),
        "missing the opening line: {log:?}"
    );
    assert!(
        log.iter().any(|l| l.contains(UNKNOWN_BINARY)),
        "missing the failure line: {log:?}"
    );

    drop(state);
    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn a_terminal_poll_leaves_nothing_behind() {
    let (ctx, state, tmp) = fixture("terminal").await;

    let job_id = start_job(
        Request::ReinstallBinaryJob {
            name: UNKNOWN_BINARY.into(),
        },
        &ctx,
        &state,
    )
    .await;
    let (final_state, _, _) = drain(&job_id, &ctx, &state).await;
    assert_eq!(final_state.state, JobState::Failed);

    let v = call(
        Request::JobStatus {
            job_id: job_id.clone(),
            cursor: final_state.next_cursor,
        },
        &ctx,
        &state,
    )
    .await
    .unwrap();
    let again: JobProgress = serde_json::from_value(v).unwrap();
    assert!(again.log.is_empty(), "leftover lines: {:?}", again.log);
    assert_eq!(again.next_cursor, final_state.next_cursor);
    assert_eq!(again.state, JobState::Failed);

    drop(state);
    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn switch_php_job_reports_an_unknown_version_as_a_failed_job() {
    let (ctx, state, tmp) = fixture("switch").await;

    let job_id = start_job(
        Request::SwitchPhpJob {
            version: "9.9".into(),
            project_id: None,
        },
        &ctx,
        &state,
    )
    .await;
    let (final_state, _, _) = drain(&job_id, &ctx, &state).await;
    assert_eq!(final_state.state, JobState::Failed);
    assert!(final_state.error.is_some());

    drop(state);
    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn install_php_job_rejects_an_unknown_version_up_front() {
    let (ctx, state, tmp) = fixture("php-unknown").await;

    let err = call(
        Request::InstallPhpJob {
            version: "1.0".into(),
        },
        &ctx,
        &state,
    )
    .await
    .expect_err("an unknown PHP version must not start a job");
    assert!(err.contains("php-1.0"), "unhelpful error: {err}");

    drop(state);
    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn the_one_shot_install_rpc_is_unchanged() {
    let (ctx, state, tmp) = fixture("oneshot").await;

    let err = call(
        Request::InstallBinary {
            name: UNKNOWN_BINARY.into(),
        },
        &ctx,
        &state,
    )
    .await
    .expect_err("installing an unknown binary must still fail inline");
    assert!(err.contains(UNKNOWN_BINARY), "unexpected error: {err}");

    drop(state);
    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn unknown_job_ids_are_errors_on_both_poll_and_cancel() {
    let (ctx, state, tmp) = fixture("unknown").await;

    let err = call(
        Request::JobStatus {
            job_id: "job-does-not-exist".into(),
            cursor: 0,
        },
        &ctx,
        &state,
    )
    .await
    .expect_err("polling an unknown id must error, not hang the client");
    assert!(err.contains("job-does-not-exist"), "unexpected: {err}");

    let err = call(
        Request::JobCancel {
            job_id: "job-does-not-exist".into(),
        },
        &ctx,
        &state,
    )
    .await
    .expect_err("cancelling an unknown id must error");
    assert!(err.contains("job-does-not-exist"), "unexpected: {err}");

    drop(state);
    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn cancelling_a_finished_job_is_accepted() {
    let (ctx, state, tmp) = fixture("late-cancel").await;

    let job_id = start_job(
        Request::InstallBinaryJob {
            name: UNKNOWN_BINARY.into(),
        },
        &ctx,
        &state,
    )
    .await;
    let (final_state, _, _) = drain(&job_id, &ctx, &state).await;
    assert!(final_state.state.is_terminal());

    call(
        Request::JobCancel {
            job_id: job_id.clone(),
        },
        &ctx,
        &state,
    )
    .await
    .expect("a late cancel on a retained job is a no-op, not an error");

    drop(state);
    let _ = std::fs::remove_dir_all(&tmp);
}
