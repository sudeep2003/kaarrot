use std::sync::Arc;

use sqlx::Row;

use kaarrot_core::{
    BinarySpec,
    InstalledBinary,
};

use kaarrot_binaries::{install as install_binary_impl, reinstall as reinstall_binary_impl};
use kaarrot_ipc::rpc::{JobStarted, JobState};
use kaarrot_ipc::Event;
use kaarrot_php as php;
use kaarrot_platform::ctx::Ctx;

use crate::jobs::{self, JobScope};
use crate::state::AppState;

pub async fn list_available_binaries(ctx: &Ctx) -> Vec<BinarySpec> {
    kaarrot_binaries::resolve_all(ctx).await
}

pub async fn get_binaries(state: &AppState) -> Result<Vec<InstalledBinary>, String> {
    let rows = sqlx::query("SELECT name, version, install_path, installed_at FROM binaries")
        .fetch_all(&state.db)
        .await
        .map_err(|e| e.to_string())?;

    Ok(rows
        .into_iter()
        .map(|r| InstalledBinary {
            name: r.get::<String, _>("name"),
            version: r.get::<String, _>("version"),
            install_path: r.get::<String, _>("install_path"),
            installed_at: r.get::<String, _>("installed_at"),
        })
        .collect())
}

pub async fn install_binary(
    ctx: &Ctx,
    state: &AppState,
    name: String,
) -> Result<InstalledBinary, String> {
    let installed = install_binary_impl(ctx, &name).await.map_err(|e| e.to_string())?;

    sqlx::query(
        "INSERT OR REPLACE INTO binaries (name, version, install_path, installed_at)
         VALUES (?, ?, ?, ?)",
    )
    .bind(&installed.name)
    .bind(&installed.version)
    .bind(&installed.install_path)
    .bind(&installed.installed_at)
    .execute(&state.db)
    .await
    .map_err(|e| e.to_string())?;

    state
        .orchestrator
        .register_install(&installed.name, &installed.install_path)
        .await;

    if installed.name == "phpmyadmin" {
        let _ = state.orchestrator.apache.prepare_phpmyadmin().await;
        let _ = state.orchestrator.reload_if_running(ctx, "apache").await;
    }

    if installed.name.starts_with("php-") {
        let _ = php::sync_from_binaries(&state.db).await;
        let _ = crate::handlers::php::apply_active_version(state).await;
    }

    if installed.name == "redis" || installed.name.starts_with("php-") {
        crate::handlers::php::ensure_redis_client(ctx, state).await;
    }

    Ok(installed)
}

pub async fn reinstall_binary(
    ctx: &Ctx,
    state: &AppState,
    name: String,
) -> Result<InstalledBinary, String> {
    let service = kaarrot_binaries::remove::service_for(&name)
        .filter(|s| !matches!(*s, "tunnel") && name != "phpmyadmin");
    let was_running = match service {
        Some(s) => state
            .orchestrator
            .status_all()
            .await
            .map_err(|e| e.to_string())?
            .iter()
            .any(|st| st.name == s && st.running),
        None => false,
    };
    if let (Some(s), true) = (service, was_running) {
        state
            .orchestrator
            .stop(s)
            .await
            .map_err(|e| format!("could not stop {s} before reinstalling {name}: {e}"))?;
    }

    let result = reinstall_binary_impl(ctx, &name).await.map_err(|e| e.to_string());
    if let (Some(s), true) = (service, was_running) {
        if let Err(e) = state.orchestrator.start(ctx, s).await {
            tracing::warn!("{s} did not come back after reinstalling {name}: {e}");
        }
    }
    let installed = result?;

    sqlx::query(
        "INSERT OR REPLACE INTO binaries (name, version, install_path, installed_at)
         VALUES (?, ?, ?, ?)",
    )
    .bind(&installed.name)
    .bind(&installed.version)
    .bind(&installed.install_path)
    .bind(&installed.installed_at)
    .execute(&state.db)
    .await
    .map_err(|e| e.to_string())?;

    state
        .orchestrator
        .register_install(&installed.name, &installed.install_path)
        .await;

    if installed.name == "phpmyadmin" {
        let _ = state.orchestrator.apache.prepare_phpmyadmin().await;
        let _ = state.orchestrator.reload_if_running(ctx, "apache").await;
    }

    if installed.name.starts_with("php-") {
        let _ = php::sync_from_binaries(&state.db).await;
        let _ = crate::handlers::php::apply_active_version(state).await;
    }

    if installed.name == "redis" || installed.name.starts_with("php-") {
        crate::handlers::php::ensure_redis_client(ctx, state).await;
    }

    Ok(installed)
}

pub(crate) async fn running_services(state: &AppState) -> Vec<String> {
    let mut running: Vec<String> = state
        .orchestrator
        .status_all()
        .await
        .map(|all| all.into_iter().filter(|s| s.running).map(|s| s.name).collect())
        .unwrap_or_default();
    if state.tunnels.any_running().await {
        running.push("tunnel".to_owned());
    }
    running
}

pub async fn remove_binary(
    ctx: &Ctx,
    state: &AppState,
    name: String,
) -> Result<InstalledBinary, String> {
    let usage = kaarrot_binaries::read_usage(&state.db, running_services(state).await)
        .await
        .map_err(|e| e.to_string())?;

    if let Some(version) = php::version_label(&name) {
        if kaarrot_binaries::removal_blockers(&name, &usage).is_empty() {
            state.orchestrator.php.stop_version(&version).await;
        }
    }

    let removed = kaarrot_binaries::remove(ctx, &state.db, &name, &usage)
        .await
        .map_err(|e| e.to_string())?;

    state.orchestrator.unregister_install(&removed.name).await;

    if let Some(version) = php::version_label(&removed.name) {
        match php::forget_version(&state.db, &version).await {
            Ok(_) => {
                let _ = crate::handlers::php::apply_active_version(state).await;
            }
            Err(e) => tracing::warn!("could not forget PHP {version}: {e}"),
        }
        if let Err(e) = php::extensions::forget(ctx, &version).await {
            tracing::warn!("could not drop the extension choices for PHP {version}: {e}");
        }
    }
    if let Some(version) = kaarrot_tooling::node::version_label(&removed.name) {
        if let Err(e) = kaarrot_tooling::node::forget_version(&state.db, &version).await {
            tracing::warn!("could not forget Node {version}: {e}");
        }
    }

    ctx.emit(Event::BinaryRemoved(kaarrot_ipc::event::BinaryRemoved {
        name: removed.name.clone(),
        version: removed.version.clone(),
    }));
    Ok(removed)
}

pub async fn install_binary_job(
    ctx: &Ctx,
    state: &Arc<AppState>,
    name: String,
    reinstall: bool,
) -> Result<JobStarted, String> {
    let (scope, mut cancel) = JobScope::start(jobs::registry().clone()).await;
    let job_id = scope.id().to_owned();

    let base_ctx = ctx.clone();
    let state = state.clone();
    tokio::spawn(async move {
        let verb = if reinstall { "Reinstalling" } else { "Installing" };
        scope.phase(format!("{verb} {name}"));
        scope.log(format!("{verb} {name}"));

        let outcome = {
            let job_ctx = scope.ctx(&base_ctx);
            let work = async {
                if reinstall {
                    reinstall_binary(&job_ctx, &state, name.clone()).await
                } else {
                    install_binary(&job_ctx, &state, name.clone()).await
                }
            };
            tokio::select! {
                biased;
                () = jobs::cancelled(&mut cancel) => Err(None),
                r = work => r.map_err(Some),
            }
        };

        match outcome {
            Ok(installed) => {
                scope.phase("Done");
                scope.log(format!("{} {} ready", installed.name, installed.version));
                scope.log(format!("Installed at {}", installed.install_path));
                scope.finish(JobState::Succeeded, None).await;
            }
            Err(None) => {
                scope.phase("Cancelled");
                scope.log(format!("{name}: cancelled at the client's request"));
                scope.finish(JobState::Cancelled, None).await;
            }
            Err(Some(message)) => {
                scope.phase("Failed");
                scope.log(format!("{name}: {message}"));
                scope.finish(JobState::Failed, Some(message)).await;
            }
        }
    });

    Ok(JobStarted { job_id })
}
