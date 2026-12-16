use std::sync::Arc;

use kaarrot_binaries::extensions;
use kaarrot_core::PhpVersion;
use kaarrot_ipc::event::XdebugChanged;
use kaarrot_ipc::rpc::{JobStarted, JobState, XdebugInfo};
use kaarrot_ipc::Event;

use kaarrot_php as php;
use kaarrot_platform::ctx::Ctx;

use crate::jobs::{self, JobScope};
use crate::state::AppState;

pub async fn get_php_versions(state: &AppState) -> Result<Vec<PhpVersion>, String> {
    php::list_versions(&state.db).await.map_err(|e| e.to_string())
}

pub async fn switch_php(
    ctx: &Ctx,
    state: &AppState,
    version: String,
    project_id: Option<String>,
) -> Result<(), String> {
    if let Some(pid) = project_id {
        let installed = php::list_versions(&state.db).await.map_err(|e| e.to_string())?;
        if !installed.iter().any(|v| v.version == version) {
            return Err(format!("PHP {version} is not installed — install it from the PHP screen"));
        }
        crate::handlers::projects::update_project(
            ctx,
            state,
            kaarrot_core::UpdateProjectInput {
                id: pid.clone(),
                name: None,
                php_version: Some(version.clone()),
                ssl_enabled: None,
                extra_domains: None,
                node_version: None,
            },
        )
        .await?;
        ctx.emit(Event::PhpSwitched(kaarrot_ipc::event::PhpSwitched {
            version,
            project_id: Some(pid),
        }));
        return Ok(());
    }

    let install_root = php::set_global_version(&state.db, &version)
        .await
        .map_err(|e| e.to_string())?;

    state
        .orchestrator
        .php
        .set_install_root(install_root)
        .await;
    restart_php_if_running(ctx, state).await?;

    ctx.emit(Event::PhpSwitched(kaarrot_ipc::event::PhpSwitched {
        version,
        project_id: None,
    }));
    Ok(())
}

pub(crate) async fn restart_php_if_running(ctx: &Ctx, state: &AppState) -> Result<(), String> {
    let status = state
        .orchestrator
        .php
        .status()
        .await
        .map_err(|e| e.to_string())?;
    if status.running {
        let _ = state.orchestrator.stop("php").await;
        state
            .orchestrator
            .start(ctx, "php")
            .await
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn php_binary_name(version: &str) -> String {
    if version.starts_with("php-") {
        version.to_owned()
    } else {
        php::binary_name(version)
    }
}

pub async fn install_php_job(
    ctx: &Ctx,
    state: &Arc<AppState>,
    version: String,
) -> Result<JobStarted, String> {
    let name = php_binary_name(&version);
    if kaarrot_binaries::resolve(ctx, &name).await.is_none() {
        return Err(format!(
            "unknown PHP version `{version}` (no registry entry `{name}`)"
        ));
    }
    crate::handlers::binaries::install_binary_job(ctx, state, name, false).await
}

pub async fn switch_php_job(
    ctx: &Ctx,
    state: &Arc<AppState>,
    version: String,
    project_id: Option<String>,
) -> Result<JobStarted, String> {
    let (scope, mut cancel) = JobScope::start(jobs::registry().clone()).await;
    let job_id = scope.id().to_owned();

    let base_ctx = ctx.clone();
    let state = state.clone();
    tokio::spawn(async move {
        match project_id.as_deref() {
            Some(pid) => scope.phase(format!("Pinning project {pid} to PHP {version}")),
            None => scope.phase(format!("Switching to PHP {version}")),
        }

        let outcome = {
            let job_ctx = scope.ctx(&base_ctx);
            let work = switch_php(&job_ctx, &state, version.clone(), project_id.clone());
            tokio::select! {
                biased;
                () = jobs::cancelled(&mut cancel) => Err(None),
                r = work => r.map_err(Some),
            }
        };

        match outcome {
            Ok(()) => {
                scope.phase("Done");
                scope.log(format!("PHP {version} is active"));
                scope.finish(JobState::Succeeded, None).await;
            }
            Err(None) => {
                scope.phase("Cancelled");
                scope.log("Switch cancelled at the client's request");
                scope.finish(JobState::Cancelled, None).await;
            }
            Err(Some(message)) => {
                scope.phase("Failed");
                scope.log(format!("PHP {version}: {message}"));
                scope.finish(JobState::Failed, Some(message)).await;
            }
        }
    });

    Ok(JobStarted { job_id })
}

async fn installed_root(state: &AppState, version: &str) -> Result<(String, std::path::PathBuf), String> {
    let label = version.strip_prefix("php-").unwrap_or(version).to_owned();
    php::installed_roots(&state.db)
        .await
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|(v, _)| *v == label)
        .ok_or_else(|| format!("PHP {label} is not installed (see `kaarrot php ls`)"))
}

pub async fn list_php_extensions(
    ctx: &Ctx,
    state: &AppState,
    version: String,
) -> Result<Vec<kaarrot_core::PhpExtension>, String> {
    let (label, root) = installed_root(state, &version).await?;
    php::extensions::list(ctx, &label, &root)
        .await
        .map_err(|e| e.to_string())
}

pub async fn set_php_extension(
    ctx: &Ctx,
    state: &AppState,
    version: String,
    name: String,
    enabled: bool,
) -> Result<Vec<kaarrot_core::PhpExtension>, String> {
    let (label, root) = installed_root(state, &version).await?;
    php::extensions::set(ctx, &label, &root, &name, enabled)
        .await
        .map_err(|e| e.to_string())?;
    state
        .orchestrator
        .php
        .reload_version(ctx, &label)
        .await
        .map_err(|e| format!("the choice is saved, but PHP {label} did not restart: {e}"))?;
    let extensions = php::extensions::list(ctx, &label, &root)
        .await
        .map_err(|e| e.to_string())?;
    ctx.emit(Event::PhpExtensionsChanged(kaarrot_ipc::event::PhpExtensionsChanged {
        version: label,
        extensions: extensions.clone(),
    }));
    Ok(extensions)
}

pub async fn apply_active_version(state: &AppState) -> Result<(), String> {
    if let Some(root) = php::active_install_root(&state.db)
        .await
        .map_err(|e| e.to_string())?
    {
        state.orchestrator.php.set_install_root(root).await;
    }
    Ok(())
}

pub async fn get_xdebug(ctx: &Ctx) -> Result<bool, String> {
    Ok(kaarrot_vhost::php::xdebug_is_enabled(ctx))
}

pub(crate) async fn active_php_root(state: &AppState) -> Result<std::path::PathBuf, String> {
    let install_root = php::active_install_root(&state.db)
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| {
            "no active PHP version — install one from the PHP screen or with \
             `kaarrot binary install php-8.4` first"
                .to_owned()
        })?;
    kaarrot_vhost::php::find_php_root(&install_root).ok_or_else(|| {
        format!(
            "could not locate a PHP distribution (an `ext/` directory) under {}",
            install_root.display()
        )
    })
}

async fn other_php_roots(
    state: &AppState,
    active: &std::path::Path,
) -> Vec<(String, std::path::PathBuf)> {
    let installed = match php::installed_roots(&state.db).await {
        Ok(installed) => installed,
        Err(e) => {
            tracing::warn!("could not list installed PHP versions: {e}");
            return Vec::new();
        }
    };
    installed
        .into_iter()
        .filter_map(|(version, install_root)| {
            let root = kaarrot_vhost::php::find_php_root(&install_root)?;
            (root != active).then_some((version, root))
        })
        .collect()
}

pub async fn xdebug_status(ctx: &Ctx, state: &AppState) -> Result<XdebugInfo, String> {
    let root = active_php_root(state).await?;
    let mut info = extensions::xdebug_status(&root)
        .await
        .map_err(|e| e.to_string())?;
    info.enabled = kaarrot_vhost::php::xdebug_is_enabled(ctx);
    Ok(info)
}

pub async fn install_xdebug(ctx: &Ctx, state: &AppState) -> Result<XdebugInfo, String> {
    let root = active_php_root(state).await?;
    let mut info = extensions::ensure_xdebug(&root)
        .await
        .map_err(|e| e.to_string())?;
    info.enabled = kaarrot_vhost::php::xdebug_is_enabled(ctx);
    if info.enabled {
        restart_php_if_running(ctx, state).await?;
    }
    Ok(info)
}

pub async fn set_xdebug(ctx: &Ctx, state: &AppState, enabled: bool) -> Result<XdebugInfo, String> {
    let root = active_php_root(state).await?;

    let mut info = if enabled {
        let mut info = extensions::ensure_xdebug(&root)
            .await
            .map_err(|e| format!("could not install the Xdebug extension: {e}"))?;
        for (version, root) in other_php_roots(state, &root).await {
            if let Err(e) = extensions::ensure_xdebug(&root).await {
                tracing::warn!("Xdebug is not available for PHP {version}: {e:#}");
                info.unavailable_for.push(version);
            }
        }
        info
    } else {
        extensions::xdebug_status(&root)
            .await
            .map_err(|e| e.to_string())?
    };

    kaarrot_vhost::php::write_xdebug_ini(ctx, enabled)
        .await
        .map_err(|e| e.to_string())?;
    info.enabled = enabled;

    restart_php_if_running(ctx, state).await?;
    announce(ctx, &info);
    Ok(info)
}

fn announce(ctx: &Ctx, info: &XdebugInfo) {
    ctx.emit(Event::XdebugChanged(XdebugChanged {
        enabled: info.enabled,
        installed: info.installed,
        unavailable_for: info.unavailable_for.clone(),
    }));
}

pub async fn set_xdebug_job(
    ctx: &Ctx,
    state: &Arc<AppState>,
    enabled: bool,
) -> Result<JobStarted, String> {
    let (scope, _cancel) = JobScope::start(jobs::registry().clone()).await;
    let job_id = scope.id().to_owned();

    let base_ctx = ctx.clone();
    let state = state.clone();
    tokio::spawn(async move {
        scope.phase(if enabled {
            "Installing Xdebug"
        } else {
            "Turning Xdebug off"
        });
        scope.log(if enabled {
            "Installing the Xdebug extension for every installed PHP version"
        } else {
            "Removing the managed xdebug.ini and reloading PHP"
        });

        let outcome = set_xdebug(&base_ctx, &state, enabled).await;

        match outcome {
            Ok(info) => {
                scope.phase("Done");
                scope.log(format!(
                    "Xdebug {} is {}",
                    info.xdebug_version,
                    if info.enabled { "on" } else { "off" }
                ));
                for version in &info.unavailable_for {
                    scope.log(format!("Xdebug is not available for PHP {version}"));
                }
                scope.finish(JobState::Succeeded, None).await;
            }
            Err(message) => {
                scope.phase("Failed");
                scope.log(format!("Xdebug: {message}"));
                scope.finish(JobState::Failed, Some(message)).await;
            }
        }
    });

    Ok(JobStarted { job_id })
}

pub async fn remove_xdebug(ctx: &Ctx, state: &AppState) -> Result<XdebugInfo, String> {
    let root = active_php_root(state).await?;
    kaarrot_vhost::php::write_xdebug_ini(ctx, false)
        .await
        .map_err(|e| e.to_string())?;
    extensions::remove_xdebug(&root)
        .await
        .map_err(|e| e.to_string())?;
    for (version, root) in other_php_roots(state, &root).await {
        if let Err(e) = extensions::remove_xdebug(&root).await {
            tracing::warn!("could not remove Xdebug from PHP {version}: {e:#}");
        }
    }
    let mut info = extensions::xdebug_status(&root)
        .await
        .map_err(|e| e.to_string())?;
    info.enabled = false;
    restart_php_if_running(ctx, state).await?;
    announce(ctx, &info);
    Ok(info)
}

pub async fn ensure_redis_client(ctx: &Ctx, state: &AppState) {
    if !state.orchestrator.redis.is_installed().await {
        return;
    }
    let installed = match php::installed_roots(&state.db).await {
        Ok(installed) => installed,
        Err(e) => {
            tracing::warn!("could not list installed PHP versions: {e}");
            return;
        }
    };

    let mut placed = false;
    for (version, install_root) in installed {
        let Some(root) = kaarrot_vhost::php::find_php_root(&install_root) else {
            continue;
        };
        match kaarrot_binaries::phpredis::ensure_phpredis(&root).await {
            Ok(false) => {}
            Ok(true) => {
                placed = true;
                tracing::info!("added the Redis client extension to PHP {version}");
                if let Err(e) = kaarrot_vhost::php::ensure_php_ini(ctx, &install_root).await {
                    tracing::warn!("could not refresh php.ini for PHP {version}: {e:#}");
                }
            }
            Err(e) => {
                tracing::warn!("the Redis client extension is not available for PHP {version}: {e:#}");
            }
        }
    }

    if placed {
        if let Err(e) = restart_php_if_running(ctx, state).await {
            tracing::warn!("PHP did not restart after adding the Redis client: {e}");
        }
    }
}
