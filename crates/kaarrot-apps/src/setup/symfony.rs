use anyhow::{anyhow, Result};

use kaarrot_services::manifest::{mailpit_manifest, mysql_manifest};

use super::context::{SetupContext, SetupResult};
use super::env_wiring::{wire_dsn, wire_mailpit_symfony};
use super::util::{copy_if_missing, resolve_db_name, write_restricted};

pub async fn setup(ctx: &SetupContext<'_>) -> Result<SetupResult> {
    let env = ctx.project_root.join(".env");
    let local = ctx.project_root.join(".env.local");
    if !local.exists() {
        copy_if_missing(&env, &local).await?;
    }
    if !local.exists() {
        return Err(anyhow!(".env not found — cannot configure Symfony"));
    }

    let db_name = resolve_db_name(ctx.created_database, ctx.project_slug);

    let port = mysql_manifest().default_port;
    let database_url = symfony_database_url(port, &db_name);

    let content = tokio::fs::read_to_string(&local).await?;
    let mut updated = wire_dsn(
        &content,
        "DATABASE_URL",
        &database_url,
        &["mysql"],
        ctx.created_database.is_some(),
    );

    if ctx.orchestrator.mailpit.is_installed().await {
        let port = mailpit_manifest().default_port;
        updated = wire_mailpit_symfony(&updated, "127.0.0.1", port);
    }

    if updated != content {
        write_restricted(&local, &updated).await?;
    }

    let scheme = if ctx.ssl_enabled { "https" } else { "http" };
    Ok(SetupResult {
        message: Some(format!("Symfony is ready at {scheme}://{}", ctx.domain)),
        ..Default::default()
    })
}

fn symfony_database_url(port: u16, db_name: &str) -> String {
    let server_version = kaarrot_binaries::available_binaries()
        .into_iter()
        .find(|b| b.name == "mysql")
        .map(|b| format!("serverVersion={}&", b.version))
        .unwrap_or_default();
    format!("mysql://root@127.0.0.1:{port}/{db_name}?{server_version}charset=utf8mb4")
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use kaarrot_db::mysql::validate_db_name;

    #[test]
    fn digit_leading_slug_yields_a_valid_dsn_database() {
        let db_name = resolve_db_name(None, "3d-shop");
        assert!(validate_db_name(&db_name).is_ok(), "{db_name} is not a creatable database name");
        let url = symfony_database_url(3306, &db_name);
        assert!(url.contains(&format!("/{db_name}?")), "{url}");
        assert!(!url.contains("/3d_shop?"), "{url}");
    }

    #[test]
    fn a_provisioned_database_name_is_used_verbatim() {
        let url = symfony_database_url(3306, &resolve_db_name(Some("db_3d_shop"), "3d-shop"));
        assert!(url.contains("/db_3d_shop?"), "{url}");
    }

    #[test]
    fn the_server_version_is_the_mysql_kaarrot_installs() {
        let url = symfony_database_url(3306, "shop");
        match kaarrot_binaries::available_binaries().into_iter().find(|b| b.name == "mysql") {
            Some(mysql) => assert!(url.contains(&format!("serverVersion={}&", mysql.version)), "{url}"),
            None => assert!(!url.contains("serverVersion"), "{url}"),
        }
    }
}
