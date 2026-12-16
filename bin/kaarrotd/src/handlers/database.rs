use std::path::PathBuf;

use kaarrot_core::{DbEngine, ExternalClientStatus};

use kaarrot_db::mysql::{self as db_mysql, MyServer};
use kaarrot_ipc::event::DatabaseChanged;
use kaarrot_ipc::Event;
use kaarrot_platform::ctx::Ctx;
use kaarrot_platform::external_clients;

use crate::state::AppState;

fn my_server(engine: DbEngine) -> Option<MyServer> {
    match engine {
        DbEngine::Mysql => Some(MyServer::MySql),
        DbEngine::Mariadb => Some(MyServer::MariaDb),
        DbEngine::Postgres => None,
    }
}

fn port(state: &AppState, engine: DbEngine) -> u16 {
    state.orchestrator.db_port(engine)
}

async fn list(state: &AppState, engine: DbEngine) -> anyhow::Result<Vec<String>> {
    match my_server(engine) {
        Some(server) => db_mysql::list_databases_on(server, port(state, engine)).await,
        None => state.orchestrator.postgres.list_databases().await,
    }
}

pub async fn db_list(state: &AppState, engine: DbEngine) -> Result<Vec<String>, String> {
    list(state, engine).await.map_err(|e| format!("{e:#}"))
}

pub async fn db_create(
    ctx: &Ctx,
    state: &AppState,
    name: String,
    engine: DbEngine,
) -> Result<(), String> {
    let created = match my_server(engine) {
        Some(server) => db_mysql::create_database_on(server, port(state, engine), &name)
            .await
            .map_err(|e| (db_mysql::is_database_exists_error(&e), e)),
        None => state
            .orchestrator
            .postgres
            .create_database(&name)
            .await
            .map_err(|e| (kaarrot_services::postgres::is_database_exists_error(&e), e)),
    };
    created.map_err(|(exists, e)| {
        if exists {
            format!("A database named `{name}` already exists on {}", engine.label())
        } else {
            format!("{e:#}")
        }
    })?;
    ctx.emit(Event::DatabaseCreated(DatabaseChanged { name, engine }));
    Ok(())
}

pub async fn db_drop(
    ctx: &Ctx,
    state: &AppState,
    name: String,
    engine: DbEngine,
) -> Result<(), String> {
    match my_server(engine) {
        Some(server) => db_mysql::drop_database_on(server, port(state, engine), &name).await,
        None => state.orchestrator.postgres.drop_database(&name).await,
    }
    .map_err(|e| format!("{e:#}"))?;
    ctx.emit(Event::DatabaseDropped(DatabaseChanged { name, engine }));
    Ok(())
}

async fn dump_tool(state: &AppState, engine: DbEngine) -> Result<PathBuf, String> {
    let o = &state.orchestrator;
    let (tool, found) = match engine {
        DbEngine::Mysql => ("mysqldump", o.mysql.tool_path("mysqldump").await),
        DbEngine::Mariadb => ("mariadb-dump", o.mariadb.tool_path("mariadb-dump").await),
        DbEngine::Postgres => ("pg_dump", o.postgres.tool_path("pg_dump").await),
    };
    found.ok_or_else(|| format!("{tool} not found — is {} installed?", engine.label()))
}

pub async fn db_backup_now(
    ctx: &Ctx,
    state: &AppState,
    folder: String,
    keep: u32,
    engine: DbEngine,
) -> Result<String, String> {
    let tool = dump_tool(state, engine).await?;
    let out_dir = backup_dir(ctx, &folder)?;
    let databases = list(state, engine)
        .await
        .map_err(|e| format!("could not list the databases to back up: {e:#}"))?;
    let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S").to_string();
    let path = kaarrot_db::backup::run_backup_for(
        engine,
        port(state, engine),
        &tool,
        &out_dir,
        &databases,
        keep.max(1) as usize,
        &stamp,
    )
    .await
    .map_err(|e| e.to_string())?;
    Ok(path.to_string_lossy().to_string())
}

fn backup_dir(ctx: &Ctx, folder: &str) -> Result<PathBuf, String> {
    let f = folder.trim();
    if f.is_empty() {
        return Ok(ctx.app_data_dir().map_err(|e| e.to_string())?.join("backups"));
    }
    if let Some(rest) = f.strip_prefix("~/").or_else(|| f.strip_prefix("~\\")) {
        if let Some(home) = directories::BaseDirs::new().map(|b| b.home_dir().to_path_buf()) {
            return Ok(home.join(rest));
        }
    }
    Ok(PathBuf::from(f))
}

pub fn list_external_clients() -> Vec<ExternalClientStatus> {
    external_clients::list_clients()
}

pub fn detect_external_client(name: String) -> Result<ExternalClientStatus, String> {
    external_clients::detect_client(&name).map_err(|e| e.to_string())
}

pub fn launch_external_client(state: &AppState, name: String, engine: DbEngine) -> Result<(), String> {
    external_clients::launch_client(&name, engine, port(state, engine)).map_err(|e| e.to_string())
}

pub fn open_external_client_download(name: String) -> Result<(), String> {
    external_clients::open_vendor_page(&name).map_err(|e| e.to_string())
}

pub fn open_url(url: String) -> Result<(), String> {
    external_clients::open_url(&url).map_err(|e| e.to_string())
}
