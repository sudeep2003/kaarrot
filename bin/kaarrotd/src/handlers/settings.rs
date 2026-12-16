use std::path::{Path, PathBuf};
use std::sync::Arc;

use sqlx::Row;

use kaarrot_core::{
    AppTemplate, SystemMetrics,
};

use kaarrot_apps as apps;
use kaarrot_db::sqlite::settings;
use kaarrot_platform::ctx::Ctx;
use kaarrot_vhost::{apache as vhost_apache, nginx as vhost_nginx};

use crate::state::AppState;

pub async fn get_setting(state: &AppState, key: String) -> Result<Option<String>, String> {
    settings::get(&state.db, &key).await.map_err(|e| e.to_string())
}

pub async fn set_setting(state: &AppState, key: String, value: String) -> Result<(), String> {
    settings::check_user_setting(&key, &value)?;
    settings::set(&state.db, &key, &value)
        .await
        .map_err(|e| e.to_string())
}

async fn write_with_backup(path: &Path, content: &str) -> Result<(), String> {
    if path.exists() {
        let ts = chrono::Utc::now().format("%Y%m%d-%H%M%S");
        let mut name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file")
            .to_string();
        name.push_str(&format!(".bak-{ts}"));
        let backup = path.with_file_name(name);
        tokio::fs::copy(path, &backup)
            .await
            .map_err(|e| format!("Backup failed: {e}"))?;
    }
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| e.to_string())?;
    }
    tokio::fs::write(path, content)
        .await
        .map_err(|e| e.to_string())
}

async fn project_env_path(db: &sqlx::SqlitePool, id: &str) -> Result<PathBuf, String> {
    let row = sqlx::query("SELECT root_path, app_type FROM projects WHERE id = ?")
        .bind(id)
        .fetch_optional(db)
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "Project not found".to_string())?;
    let root: String = row.get("root_path");
    let app_type: String = row.get("app_type");
    let file = if app_type == "symfony" { ".env.local" } else { ".env" };
    Ok(PathBuf::from(root).join(file))
}

pub async fn read_project_env(state: &AppState, id: String) -> Result<String, String> {
    let path = project_env_path(&state.db, &id).await?;
    if !path.exists() {
        return Ok(String::new());
    }
    tokio::fs::read_to_string(&path).await.map_err(|e| e.to_string())
}

pub async fn write_project_env(
    state: &AppState,
    id: String,
    content: String,
) -> Result<(), String> {
    let path = project_env_path(&state.db, &id).await?;
    write_with_backup(&path, &content).await
}

pub async fn read_php_user_ini(ctx: &Ctx) -> Result<String, String> {
    read_php_overrides(ctx).await
}

pub async fn write_php_user_ini(ctx: &Ctx, state: &AppState, content: String) -> Result<(), String> {
    write_php_overrides(ctx, state, &content).await
}

async fn read_php_overrides(ctx: &Ctx) -> Result<String, String> {
    let path = kaarrot_vhost::php::overrides_ini_path(ctx).map_err(|e| e.to_string())?;
    match tokio::fs::read_to_string(&path).await {
        Ok(content) => Ok(content),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(format!("could not read {}: {e}", path.display())),
    }
}

async fn write_php_overrides(ctx: &Ctx, state: &AppState, content: &str) -> Result<(), String> {
    kaarrot_vhost::php::check_overrides(content)?;
    let root = crate::handlers::php::active_php_root(state).await?;
    let php_exe = kaarrot_binaries::extensions::php_exe(&root);
    kaarrot_vhost::php::check_overrides_with_php(ctx, &php_exe, content).await?;
    let path = kaarrot_vhost::php::overrides_ini_path(ctx).map_err(|e| e.to_string())?;
    write_with_backup(&path, content).await
}

fn service_user_config_path(ctx: &Ctx, service: &str) -> Result<PathBuf, String> {
    match service {
        "apache" => vhost_apache::user_config_path(ctx),
        "nginx" => vhost_nginx::user_config_path(ctx),
        "php" => kaarrot_vhost::php::overrides_ini_path(ctx),
        other => return Err(format!("No editable config for service `{other}`")),
    }
    .map_err(|e| e.to_string())
}

pub async fn read_service_config(ctx: &Ctx, service: String) -> Result<String, String> {
    if service == "php" {
        return read_php_overrides(ctx).await;
    }
    let user = service_user_config_path(ctx, &service)?;
    if user.exists() {
        let content = tokio::fs::read_to_string(&user)
            .await
            .map_err(|e| e.to_string())?;
        if !content.trim().is_empty() {
            return Ok(content);
        }
    }
    read_service_default_config(ctx, service).await
}

pub async fn reset_service_config(ctx: &Ctx, service: String) -> Result<(), String> {
    let user = service_user_config_path(ctx, &service)?;
    if user.exists() {
        tokio::fs::remove_file(&user)
            .await
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub async fn write_service_config(
    ctx: &Ctx,
    state: &AppState,
    service: String,
    content: String,
) -> Result<(), String> {
    if service == "php" {
        return write_php_overrides(ctx, state, &content).await;
    }
    let path = service_user_config_path(ctx, &service)?;
    let previous = tokio::fs::read(&path).await.ok();
    write_with_backup(&path, &content).await?;
    if let Err(e) = state.orchestrator.check_web_config(ctx, &service).await {
        let undone = match previous {
            Some(old) => tokio::fs::write(&path, old).await,
            None => tokio::fs::remove_file(&path).await,
        };
        if let Err(undo) = undone {
            tracing::warn!("could not put the previous {service} config back: {undo}");
        }
        let _ = state.orchestrator.check_web_config(ctx, &service).await;
        return Err(format!("{service} rejected this config: {e}"));
    }
    Ok(())
}

fn service_managed_config_path(ctx: &Ctx, service: &str) -> Result<PathBuf, String> {
    match service {
        "apache" => vhost_apache::default_config_path(ctx),
        "nginx" => vhost_nginx::default_config_path(ctx),
        "php" => kaarrot_vhost::php::ini_path(ctx),
        other => return Err(format!("No config for service `{other}`")),
    }
    .map_err(|e| e.to_string())
}

pub async fn read_service_default_config(ctx: &Ctx, service: String) -> Result<String, String> {
    let path = service_managed_config_path(ctx, &service)?;
    if !path.exists() {
        return Ok(String::new());
    }
    tokio::fs::read_to_string(&path).await.map_err(|e| e.to_string())
}

pub async fn get_watcher(state: &AppState) -> Result<kaarrot_ipc::types::WatcherConfig, String> {
    kaarrot_watcher::get_config(&state.db)
        .await
        .map_err(|e| e.to_string())
}

pub async fn set_watcher(
    ctx: &Ctx,
    state: &Arc<AppState>,
    config: kaarrot_ipc::types::WatcherConfig,
) -> Result<(), String> {
    kaarrot_watcher::set_config(&state.db, &config)
        .await
        .map_err(|e| e.to_string())?;
    state
        .watcher
        .apply(state.db.clone(), provisioner(ctx, state), &config)
        .await;
    Ok(())
}

pub fn provisioner(ctx: &Ctx, state: &Arc<AppState>) -> kaarrot_watcher::Provisioner {
    let ctx = ctx.clone();
    let state = state.clone();
    Arc::new(move |input| {
        let ctx = ctx.clone();
        let state = state.clone();
        Box::pin(async move {
            let folder = input.root_path.clone().unwrap_or_default();
            let name = input.name.clone();
            let result = crate::handlers::projects::create_project(&ctx, &state, input).await;
            if let Err(e) = &result {
                ctx.emit(kaarrot_ipc::Event::ProjectWarning(kaarrot_ipc::event::ProjectWarning {
                    domain: name,
                    message: format!(
                        "No site was created for the new folder {folder}: {e}. Create it from \
                         Projects, or rename the folder to try again."
                    ),
                }));
            }
            result
        })
    })
}

pub fn list_app_templates() -> Vec<AppTemplate> {
    apps::list_templates()
}

const MKCERT_EXPLAINER_KEY: &str = "mkcert_explainer_acknowledged";

pub async fn should_show_mkcert_explainer(state: &AppState) -> Result<bool, String> {
    let seen = settings::get(&state.db, MKCERT_EXPLAINER_KEY)
        .await
        .map_err(|e| e.to_string())?;
    Ok(seen.is_none())
}

pub async fn acknowledge_mkcert_explainer(state: &AppState) -> Result<(), String> {
    settings::set(&state.db, MKCERT_EXPLAINER_KEY, "true")
        .await
        .map_err(|e| e.to_string())
}

pub async fn get_system_metrics() -> Result<SystemMetrics, String> {
    Ok(kaarrot_platform::sysmetrics::sample_once().await)
}
