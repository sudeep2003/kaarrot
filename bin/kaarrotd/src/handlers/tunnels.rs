use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use sqlx::Row;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use kaarrot_core::{TunnelInfo, TunnelOverview, TunnelProvider};
use kaarrot_ipc::event::TunnelStopped;
use kaarrot_ipc::Event;
use kaarrot_platform::ctx::Ctx;
use kaarrot_tunnel::share;

use crate::state::AppState;

const MONITOR_SECS: u64 = 3;

const FORWARDED_ENV: &[&str] = &[
    "SystemRoot",
    "SystemDrive",
    "windir",
    "ComSpec",
    "PATHEXT",
    "PATH",
    "TEMP",
    "TMP",
    "NUMBER_OF_PROCESSORS",
    "PROCESSOR_ARCHITECTURE",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "ALL_PROXY",
];

fn forwarded_env() -> Vec<(OsString, OsString)> {
    std::env::vars_os()
        .filter(|(k, _)| {
            FORWARDED_ENV
                .iter()
                .any(|allowed| k.to_string_lossy().eq_ignore_ascii_case(allowed))
        })
        .collect()
}

fn work_dir(ctx: &Ctx) -> Result<PathBuf, String> {
    Ok(ctx.app_data_dir().map_err(|e| e.to_string())?.join("tunnels"))
}

async fn installed_binary(state: &AppState, provider: TunnelProvider) -> Result<Option<PathBuf>, String> {
    let row = sqlx::query("SELECT install_path FROM binaries WHERE name = ?")
        .bind(provider.binary())
        .fetch_optional(&state.db)
        .await
        .map_err(|e| e.to_string())?;
    Ok(row.and_then(|r| {
        let root = PathBuf::from(r.get::<String, _>("install_path"));
        let exe = format!("{}{}", provider.binary(), std::env::consts::EXE_SUFFIX);
        kaarrot_platform::find_in_tree(&root, &exe, 3)
    }))
}

async fn origin_port(state: &AppState) -> Result<u16, String> {
    let statuses = state.orchestrator.status_all().await.map_err(|e| e.to_string())?;
    for name in ["apache", "nginx"] {
        if let Some(s) = statuses.iter().find(|s| s.name == name && s.running) {
            if let Some(port) = s.port {
                return Ok(port);
            }
        }
    }
    Err("no web server is running — start Apache or Nginx first, so the tunnel has a site to forward to".to_owned())
}

pub async fn start_tunnel(
    ctx: &Ctx,
    state: &AppState,
    project_id: String,
    provider: TunnelProvider,
) -> Result<TunnelInfo, String> {
    let project = kaarrot_projects::get_projects(&state.projects())
        .await?
        .into_iter()
        .find(|p| p.id == project_id)
        .ok_or_else(|| format!("No project with id {project_id}"))?;
    let origin_port = origin_port(state).await?;

    let binary = match installed_binary(state, provider).await? {
        Some(path) => path,
        None => {
            tracing::info!("installing {} for a tunnel", provider.binary());
            crate::handlers::binaries::install_binary(ctx, state, provider.binary().to_owned())
                .await
                .map_err(|e| format!("could not install {}: {e}", provider.binary()))?;
            installed_binary(state, provider)
                .await?
                .ok_or_else(|| format!("{} installed, but its executable was not found", provider.binary()))?
        }
    };

    let info = state
        .tunnels
        .start(share::ShareSpec {
            key: project.id.clone(),
            domain: project.domain.clone(),
            provider,
            origin_port,
            binary,
            work_dir: work_dir(ctx)?,
            env: forwarded_env(),
        })
        .await?;
    tracing::info!(
        "tunnel for {} via {} is up at {}",
        info.domain,
        provider.as_str(),
        info.url.as_deref().unwrap_or("(no URL)")
    );
    ctx.emit(Event::TunnelStarted(info.clone()));
    Ok(info)
}

pub async fn stop_tunnel(ctx: &Ctx, state: &AppState, project_id: String) -> Result<Option<TunnelInfo>, String> {
    let stopped = state.tunnels.stop(&project_id).await?;
    if stopped.is_some() {
        ctx.emit(Event::TunnelStopped(TunnelStopped { project_id, reason: None }));
    }
    Ok(stopped)
}

pub async fn list_tunnels(ctx: &Ctx, state: &AppState) -> Result<TunnelOverview, String> {
    let work = work_dir(ctx)?;
    Ok(TunnelOverview {
        tunnels: state.tunnels.list().await,
        cloudflared_installed: installed_binary(state, TunnelProvider::Cloudflare).await?.is_some(),
        ngrok_installed: installed_binary(state, TunnelProvider::Ngrok).await?.is_some(),
        ngrok_token_saved: share::ngrok_token_saved(&work),
    })
}

pub async fn set_ngrok_token(ctx: &Ctx, state: &AppState, token: String) -> Result<TunnelOverview, String> {
    share::save_ngrok_token(&work_dir(ctx)?, &token)?;
    let overview = list_tunnels(ctx, state).await?;
    ctx.emit(Event::TunnelProviders(overview.clone()));
    Ok(overview)
}

pub fn start_monitor(ctx: Ctx, state: Arc<AppState>, mut shutdown: watch::Receiver<bool>) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(MONITOR_SECS));
        loop {
            tokio::select! {
                _ = tick.tick() => {}
                () = crate::signals::shutdown_requested(&mut shutdown) => return,
            }
            for (tunnel, reason) in state.tunnels.reap().await {
                tracing::warn!("the tunnel for {} stopped: {reason}", tunnel.domain);
                ctx.emit(Event::TunnelStopped(TunnelStopped {
                    project_id: tunnel.project_id,
                    reason: Some(reason),
                }));
            }
        }
    })
}
