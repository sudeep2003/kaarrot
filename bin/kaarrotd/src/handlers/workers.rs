use std::sync::Arc;

use kaarrot_core::{LogLine, WorkerInfo, WorkerKind};
use kaarrot_platform::ctx::Ctx;

use crate::state::AppState;

pub async fn list_workers(state: &AppState, project_id: String) -> Result<Vec<WorkerInfo>, String> {
    state.workers.list(&state.db, &project_id).await
}

pub async fn set_worker_enabled(
    ctx: &Ctx,
    state: &AppState,
    project_id: String,
    kind: WorkerKind,
    enabled: bool,
) -> Result<Vec<WorkerInfo>, String> {
    state
        .workers
        .set_enabled(ctx, &state.db, &project_id, kind, enabled)
        .await
}

pub async fn set_worker_args(
    ctx: &Ctx,
    state: &AppState,
    project_id: String,
    kind: WorkerKind,
    extra_args: String,
) -> Result<WorkerInfo, String> {
    state
        .workers
        .set_extra_args(ctx, &state.db, &project_id, kind, &extra_args)
        .await
}

pub async fn start_worker(
    ctx: &Ctx,
    state: &AppState,
    project_id: String,
    kind: WorkerKind,
) -> Result<WorkerInfo, String> {
    state.workers.start(ctx, &state.db, &project_id, kind).await
}

pub async fn stop_worker(
    ctx: &Ctx,
    state: &AppState,
    project_id: String,
    kind: WorkerKind,
) -> Result<WorkerInfo, String> {
    state.workers.stop(ctx, &state.db, &project_id, kind).await
}

pub async fn restart_worker(
    ctx: &Ctx,
    state: &AppState,
    project_id: String,
    kind: WorkerKind,
) -> Result<WorkerInfo, String> {
    state.workers.restart(ctx, &state.db, &project_id, kind).await
}

pub async fn tail_worker_log(
    ctx: &Ctx,
    state: &AppState,
    project_id: String,
    kind: WorkerKind,
    lines: u32,
) -> Result<Vec<LogLine>, String> {
    state.workers.tail(ctx, &project_id, kind, lines).await
}

pub fn start_enabled(ctx: &Ctx, state: &Arc<AppState>) {
    let ctx = ctx.clone();
    let state = Arc::clone(state);
    tokio::spawn(async move {
        state.workers.start_enabled(&ctx, &state.db).await;
    });
}
