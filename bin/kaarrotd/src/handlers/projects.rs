use std::path::Path;

use kaarrot_core::{
    CreateProjectInput, Project, UpdateProjectInput, WordPressAdminUser, WordPressRelease,
};
use kaarrot_platform::ctx::Ctx;

use crate::state::AppState;

pub async fn get_projects(state: &AppState) -> Result<Vec<Project>, String> {
    kaarrot_projects::get_projects(&state.projects()).await
}

pub async fn create_project(
    ctx: &Ctx,
    state: &AppState,
    input: CreateProjectInput,
) -> Result<Project, String> {
    kaarrot_projects::create_project(ctx, &state.projects(), input).await
}

pub async fn update_project(
    ctx: &Ctx,
    state: &AppState,
    input: UpdateProjectInput,
) -> Result<Project, String> {
    let id = input.id.clone();
    let before = domain_of(state, &id).await;
    let updated = kaarrot_projects::update_project(ctx, &state.projects(), input).await?;
    if before.as_deref().is_some_and(|d| d != updated.domain) {
        crate::handlers::tunnels::stop_tunnel(ctx, state, id).await?;
    }
    Ok(updated)
}

async fn domain_of(state: &AppState, id: &str) -> Option<String> {
    kaarrot_projects::get_projects(&state.projects())
        .await
        .ok()?
        .into_iter()
        .find(|p| p.id == id)
        .map(|p| p.domain)
}

pub async fn check_project_php(
    state: &AppState,
    id: String,
    php_version: String,
) -> Result<kaarrot_core::PhpCompatibility, String> {
    kaarrot_projects::check_php_compatibility(&state.projects(), &id, &php_version).await
}

pub async fn delete_project(ctx: &Ctx, state: &AppState, id: String) -> Result<(), String> {
    crate::handlers::tunnels::stop_tunnel(ctx, state, id.clone()).await?;
    kaarrot_projects::delete_project(ctx, &state.projects(), id).await
}

pub async fn wordpress_login_capable(ctx: &Ctx, state: &AppState) -> Result<Vec<String>, String> {
    if !login_available(ctx) {
        return Ok(Vec::new());
    }
    let projects = kaarrot_projects::get_projects(&state.projects()).await?;
    let mut capable = Vec::new();
    for p in projects {
        if crate::wp_login::is_wordpress(Path::new(&p.root_path), p.public_dir.as_deref()).await
            && vhost_has_autologin(ctx, &p.domain).await
        {
            capable.push(p.id);
        }
    }
    Ok(capable)
}

async fn vhost_has_autologin(ctx: &Ctx, domain: &str) -> bool {
    let Ok(dir) = kaarrot_vhost::apache::vhosts_dir(ctx) else {
        return false;
    };
    tokio::fs::read_to_string(dir.join(format!("{domain}.conf")))
        .await
        .is_ok_and(|conf| conf.contains(kaarrot_vhost::pure::apache_conf::AUTOLOGIN_URL_PATH))
}

pub async fn wordpress_login_url(
    ctx: &Ctx,
    state: &AppState,
    id: String,
) -> Result<String, String> {
    if !login_available(ctx) {
        return Err(
            "One-click WordPress login is unavailable — the daemon could not set it up this run."
                .into(),
        );
    }

    let projects = kaarrot_projects::get_projects(&state.projects()).await?;
    let project = projects
        .into_iter()
        .find(|p| p.id == id)
        .ok_or_else(|| format!("No project with id {id}"))?;

    if !crate::wp_login::is_wordpress(Path::new(&project.root_path), project.public_dir.as_deref())
        .await
    {
        return Err(format!("{} is not a WordPress site.", project.name));
    }
    if !vhost_has_autologin(ctx, &project.domain).await {
        return Err(format!(
            "{}'s web-server config predates one-click login. Save its settings once to \
             regenerate the vhost, then restart Apache.",
            project.name
        ));
    }

    let target = first_administrator(ctx, state, &project).await;
    let token = state.wp_login.mint(&project.domain, target.as_deref());
    Ok(crate::wp_login::login_url(
        &project.domain,
        project.ssl_enabled,
        &token,
    ))
}

async fn first_administrator(ctx: &Ctx, state: &AppState, project: &Project) -> Option<String> {
    match admin_users(ctx, state, project).await {
        Ok(users) => users.into_iter().next().map(|u| u.login),
        Err(e) => {
            tracing::debug!(
                "could not resolve an administrator for {}: {e}",
                project.domain
            );
            None
        }
    }
}

pub async fn wordpress_admin_users(
    ctx: &Ctx,
    state: &AppState,
    id: String,
) -> Result<Vec<WordPressAdminUser>, String> {
    let projects = kaarrot_projects::get_projects(&state.projects()).await?;
    let project = projects
        .into_iter()
        .find(|p| p.id == id)
        .ok_or_else(|| format!("No project with id {id}"))?;
    admin_users(ctx, state, &project).await
}

async fn admin_users(
    ctx: &Ctx,
    state: &AppState,
    project: &Project,
) -> Result<Vec<WordPressAdminUser>, String> {
    let doc_root = kaarrot_apps::document_root(
        Path::new(&project.root_path),
        project.public_dir.as_deref(),
    );
    kaarrot_apps::wordpress_admin_users(ctx, &state.db, &project.php_version, &doc_root)
        .await
        .map_err(|e| e.to_string())
}

pub async fn available_wordpress_versions() -> Result<Vec<WordPressRelease>, String> {
    kaarrot_apps::wordpress_available_versions()
        .await
        .map_err(|e| e.to_string())
}

fn login_available(ctx: &Ctx) -> bool {
    kaarrot_vhost::apache::autologin_endpoint_file(ctx)
        .map(|p| p.is_file())
        .unwrap_or(false)
}
