use std::path::Path;

use kaarrot_core::{CommandOutput, ToolPlan};
use kaarrot_platform::ctx::Ctx;

use crate::state::AppState;

const WP_CLI: &str = "wp";

pub async fn run_tool(
    ctx: &Ctx,
    state: &AppState,
    project_id: String,
    program: String,
    args: Vec<String>,
) -> Result<CommandOutput, String> {
    if program == WP_CLI {
        return run_wp(ctx, state, &project_id, &args).await;
    }
    kaarrot_tooling::run::run(ctx, &state.db, &project_id, &program, &args)
        .await
        .map_err(|e| e.to_string())
}

pub async fn prepare_tool(
    ctx: &Ctx,
    state: &AppState,
    project_id: String,
    program: String,
    args: Vec<String>,
) -> Result<ToolPlan, String> {
    if program == WP_CLI {
        let projects = kaarrot_projects::get_projects(&state.projects()).await?;
        let project = projects
            .into_iter()
            .find(|p| p.id == project_id)
            .ok_or_else(|| format!("No project with id {project_id}"))?;
        let doc_root = kaarrot_apps::document_root(
            Path::new(&project.root_path),
            project.public_dir.as_deref(),
        );
        return kaarrot_apps::installer::wp_cli_plan(
            ctx,
            &state.db,
            &project.php_version,
            &doc_root,
            &args,
        )
        .await
        .map_err(|e| format!("{e:#}"));
    }
    kaarrot_tooling::run::plan(ctx, &state.db, &project_id, &program, &args)
        .await
        .map_err(|e| e.to_string())
}

async fn run_wp(
    ctx: &Ctx,
    state: &AppState,
    project_id: &str,
    args: &[String],
) -> Result<CommandOutput, String> {
    let projects = kaarrot_projects::get_projects(&state.projects()).await?;
    let project = projects
        .into_iter()
        .find(|p| p.id == project_id)
        .ok_or_else(|| format!("No project with id {project_id}"))?;
    let doc_root =
        kaarrot_apps::document_root(Path::new(&project.root_path), project.public_dir.as_deref());
    let argv: Vec<&str> = args.iter().map(String::as_str).collect();

    match kaarrot_apps::installer::run_wp_cli_capture(
        ctx,
        &state.db,
        &project.php_version,
        &doc_root,
        &argv,
    )
    .await
    {
        Ok(stdout) => Ok(CommandOutput {
            code: 0,
            stdout,
            stderr: String::new(),
        }),
        Err(e) => Ok(CommandOutput {
            code: 1,
            stdout: String::new(),
            stderr: format!("{e:#}\n"),
        }),
    }
}

pub async fn node_list(state: &AppState) -> Result<Vec<kaarrot_ipc::types::NodeVersion>, String> {
    kaarrot_tooling::node::list_versions(&state.db)
        .await
        .map_err(|e| e.to_string())
}

pub async fn node_use(
    ctx: &Ctx,
    state: &AppState,
    version: String,
    project_id: Option<String>,
) -> Result<(), String> {
    if let Some(id) = project_id {
        return kaarrot_projects::set_node_version(ctx, &state.projects(), &id, &version)
            .await
            .map(|_| ());
    }
    kaarrot_tooling::node::use_version(&state.db, &version, None)
        .await
        .map_err(|e| e.to_string())
}

pub async fn detect_project_node(
    ctx: &Ctx,
    state: &AppState,
    id: String,
) -> Result<kaarrot_core::NodeDetection, String> {
    kaarrot_projects::detect_node(ctx, &state.projects(), &id).await
}
