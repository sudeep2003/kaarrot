use kaarrot_core::{
    BulkResult, ServiceError, ServiceStatus,
};
use kaarrot_ipc::Event;

use kaarrot_platform::ctx::Ctx;

use crate::state::AppState;

pub async fn get_status(state: &AppState) -> Result<Vec<ServiceStatus>, String> {
    state.orchestrator.status_all().await.map_err(|e| e.to_string())
}

pub async fn start_service(
    ctx: &Ctx,
    state: &AppState,
    name: String,
) -> Result<ServiceStatus, String> {
    let status = state
        .orchestrator
        .start_service(ctx, &name)
        .await
        .map_err(|e| e.to_string())?;
    ctx.emit(Event::ServiceStarted(status.clone()));
    Ok(status)
}

pub async fn stop_service(
    ctx: &Ctx,
    state: &AppState,
    name: String,
) -> Result<ServiceStatus, String> {
    let status = state
        .orchestrator
        .stop_service(ctx, &name)
        .await
        .map_err(|e| e.to_string())?;
    ctx.emit(Event::ServiceStopped(status.clone()));
    Ok(status)
}

pub async fn restart_service(
    ctx: &Ctx,
    state: &AppState,
    name: String,
) -> Result<ServiceStatus, String> {
    let status = state
        .orchestrator
        .restart_service(ctx, &name)
        .await
        .map_err(|e| e.to_string())?;
    if status.running {
        ctx.emit(Event::ServiceStarted(status.clone()));
    } else {
        ctx.emit(Event::ServiceStopped(status.clone()));
    }
    Ok(status)
}

pub async fn start_all(ctx: &Ctx, state: &AppState) -> Result<BulkResult, String> {
    let (statuses, failures) = state.orchestrator.start_all(ctx).await;
    let errors = failures
        .into_iter()
        .map(|(name, message)| {
            tracing::warn!("Service `{name}` did not start: {message}");
            ServiceError { name, message }
        })
        .collect();
    Ok(BulkResult { statuses, errors })
}

pub async fn stop_all(ctx: &Ctx, state: &AppState) -> Result<BulkResult, String> {
    let (statuses, failures) = state.orchestrator.stop_all(ctx).await;
    let errors = failures
        .into_iter()
        .map(|(name, message)| {
            tracing::warn!("Service `{name}` did not stop cleanly: {message}");
            ServiceError { name, message }
        })
        .collect();
    Ok(BulkResult { statuses, errors })
}
