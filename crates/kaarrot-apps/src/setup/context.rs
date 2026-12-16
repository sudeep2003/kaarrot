use std::path::Path;

use sqlx::SqlitePool;

use kaarrot_services::Orchestrator;

use super::options::WordPressSetupOptions;

pub struct SetupContext<'a> {
    pub engine: kaarrot_platform::ctx::Ctx,
    pub db: &'a SqlitePool,
    pub orchestrator: &'a Orchestrator,
    pub project_root: &'a Path,
    pub project_slug: &'a str,
    pub domain: &'a str,
    pub php_version: &'a str,
    pub ssl_enabled: bool,
    pub created_database: Option<&'a str>,
    pub database_engine: kaarrot_core::DbEngine,
    pub wordpress: Option<&'a WordPressSetupOptions>,
}

#[derive(Default)]
pub struct SetupResult {
    pub message: Option<String>,
    pub install_status: Option<String>,
    pub admin_username: Option<String>,
    pub admin_password: Option<String>,
}
