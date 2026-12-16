use anyhow::{anyhow, Result};

use super::context::{SetupContext, SetupResult};
use super::util::{copy_if_missing, resolve_db_name, write_restricted};

pub async fn setup(ctx: &SetupContext<'_>) -> Result<SetupResult> {
    let example = ctx.project_root.join("config/app_local.example.php");
    let local = ctx.project_root.join("config/app_local.php");
    if !local.exists() {
        copy_if_missing(&example, &local).await?;
    }
    if !local.exists() {
        return Err(anyhow!(
            "config/app_local.example.php not found — cannot configure CakePHP"
        ));
    }

    let db_name = resolve_db_name(ctx.created_database, ctx.project_slug);

    let mut content = tokio::fs::read_to_string(&local).await?;
    content = substitute_datasource(&content, &db_name);
    write_restricted(&local, &content).await?;

    let scheme = if ctx.ssl_enabled { "https" } else { "http" };
    Ok(SetupResult {
        message: Some(format!("CakePHP is ready at {scheme}://{}", ctx.domain)),
        ..Default::default()
    })
}

fn substitute_datasource(content: &str, db_name: &str) -> String {
    let test_db = format!("{db_name}_test");
    content
        .replace("'host' => 'localhost'", "'host' => '127.0.0.1'")
        .replace("'host' => \"localhost\"", "'host' => '127.0.0.1'")
        .replace("'username' => 'my_app'", "'username' => 'root'")
        .replace("'username' => \"my_app\"", "'username' => 'root'")
        .replace("'password' => 'secret'", "'password' => ''")
        .replace("'password' => \"secret\"", "'password' => ''")
        .replace("'database' => 'my_app'", &format!("'database' => '{db_name}'"))
        .replace("'database' => \"my_app\"", &format!("'database' => '{db_name}'"))
        .replace(
            "'database' => 'test_myapp'",
            &format!("'database' => '{test_db}'"),
        )
        .replace(
            "'database' => \"test_myapp\"",
            &format!("'database' => '{test_db}'"),
        )
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use kaarrot_db::mysql::validate_db_name;

    const APP_LOCAL: &str = r"<?php
return [
    'Datasources' => [
        'default' => [
            'host' => 'localhost',
            'username' => 'my_app',
            'password' => 'secret',
            'database' => 'my_app',
        ],
        'test' => [
            'database' => 'test_myapp',
        ],
    ],
];
";

    #[test]
    fn digit_leading_slug_yields_a_valid_datasource_database() {
        let db_name = resolve_db_name(None, "3d-shop");
        assert!(validate_db_name(&db_name).is_ok(), "{db_name} is not a creatable database name");
        let test_db = format!("{db_name}_test");
        assert!(validate_db_name(&test_db).is_ok(), "{test_db} is not a creatable database name");

        let out = substitute_datasource(APP_LOCAL, &db_name);
        assert!(out.contains(&format!("'database' => '{db_name}'")), "{out}");
        assert!(out.contains(&format!("'database' => '{test_db}'")), "{out}");
        assert!(!out.contains("'database' => '3d_shop'"), "{out}");
    }

    #[test]
    fn a_provisioned_database_name_is_used_verbatim() {
        let out = substitute_datasource(APP_LOCAL, &resolve_db_name(Some("db_3d_shop"), "3d-shop"));
        assert!(out.contains("'database' => 'db_3d_shop'"), "{out}");
    }
}
