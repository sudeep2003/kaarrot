use std::path::Path;

use anyhow::Result;
use sqlx::SqlitePool;

use kaarrot_platform::ctx::Ctx;

use super::drupal;
use super::util::{set_env_var, write_restricted};
use crate::installer;

pub struct UrlSync<'a> {
    pub engine: &'a Ctx,
    pub db: &'a SqlitePool,
    pub app_type: &'a str,
    pub project_root: &'a Path,
    pub doc_root: &'a Path,
    pub php_version: &'a str,
    pub domain: &'a str,
    pub ssl_enabled: bool,
}

impl UrlSync<'_> {
    fn base_url(&self) -> String {
        base_url(self.domain, self.ssl_enabled)
    }
}

fn base_url(domain: &str, ssl_enabled: bool) -> String {
    let scheme = if ssl_enabled { "https" } else { "http" };
    format!("{scheme}://{domain}")
}

pub async fn sync_site_urls(sync: &UrlSync<'_>) -> Result<()> {
    match sync.app_type {
        "laravel" => sync_laravel_app_url(sync.project_root, &sync.base_url()).await,
        "drupal" => sync_drupal_trusted_hosts(sync.project_root, sync.domain).await,
        "wordpress" => sync_wordpress_site_urls(sync).await,
        _ => Ok(()),
    }
}

async fn sync_laravel_app_url(project_root: &Path, base_url: &str) -> Result<()> {
    let env_path = project_root.join(".env");
    if !env_path.exists() {
        return Ok(());
    }
    let content = tokio::fs::read_to_string(&env_path).await?;
    let updated = set_env_var(&content, "APP_URL", base_url);
    write_restricted(&env_path, &updated).await
}

async fn sync_drupal_trusted_hosts(project_root: &Path, domain: &str) -> Result<()> {
    let settings = project_root.join("sites/default/settings.php");
    if !settings.exists() {
        return Ok(());
    }
    let content = tokio::fs::read_to_string(&settings).await?;
    let updated = drupal::replace_trusted_hosts(&content, domain);
    if updated != content {
        write_restricted(&settings, &updated).await?;
    }
    Ok(())
}

async fn sync_wordpress_site_urls(sync: &UrlSync<'_>) -> Result<()> {
    let base_url = sync.base_url();
    sync_wordpress_config_defines(sync.project_root, &base_url).await?;

    if !crate::wordpress_detect::is_wordpress(sync.doc_root) {
        return Ok(());
    }

    for option in ["siteurl", "home"] {
        let args = option_update_args(option, &base_url);
        installer::run_wp_cli(
            sync.engine,
            sync.db,
            sync.php_version,
            sync.doc_root,
            &args,
        )
        .await?;
    }
    Ok(())
}

fn option_update_args<'a>(option: &'a str, base_url: &'a str) -> [&'a str; 4] {
    ["option", "update", option, base_url]
}

async fn sync_wordpress_config_defines(project_root: &Path, base_url: &str) -> Result<()> {
    let config_path = project_root.join("wp-config.php");
    if !config_path.exists() {
        return Ok(());
    }
    let content = tokio::fs::read_to_string(&config_path).await?;
    let home = format!("define('WP_HOME', '{base_url}');");
    let siteurl = format!("define('WP_SITEURL', '{base_url}');");
    let mut updated = replace_define_line(&content, "WP_HOME", &home);
    updated = replace_define_line(&updated, "WP_SITEURL", &siteurl);
    if updated != content {
        write_restricted(&config_path, &updated).await?;
    }
    Ok(())
}

fn replace_define_line(content: &str, key: &str, line: &str) -> String {
    let prefix = format!("define('{key}',");
    content
        .lines()
        .map(|l| {
            if l.trim_start().starts_with(&prefix) {
                line.to_string()
            } else {
                l.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        + if content.ends_with('\n') { "\n" } else { "" }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn base_url_reflects_the_secure_flag() {
        assert_eq!(base_url("blog.test", false), "http://blog.test");
        assert_eq!(base_url("blog.test", true), "https://blog.test");
    }

    #[test]
    fn option_update_args_names_the_option_and_the_url() {
        assert_eq!(
            option_update_args("siteurl", "https://blog.test"),
            ["option", "update", "siteurl", "https://blog.test"]
        );
        assert_eq!(
            option_update_args("home", "http://blog.test"),
            ["option", "update", "home", "http://blog.test"]
        );
    }

    #[tokio::test]
    async fn a_stock_config_is_left_untouched_by_the_define_pass() {
        let tmp = tempfile::tempdir().unwrap();
        let config = tmp.path().join("wp-config.php");
        let stock = "<?php\ndefine( 'DB_NAME', 'wp' );\ndefine( 'DB_HOST', '127.0.0.1' );\n\
                     $table_prefix = 'wp_';\nrequire_once ABSPATH . 'wp-settings.php';\n";
        tokio::fs::write(&config, stock).await.unwrap();

        sync_wordpress_config_defines(tmp.path(), "https://renamed.test")
            .await
            .unwrap();

        assert_eq!(tokio::fs::read_to_string(&config).await.unwrap(), stock);
    }

    #[tokio::test]
    async fn pinned_defines_are_rewritten() {
        let tmp = tempfile::tempdir().unwrap();
        let config = tmp.path().join("wp-config.php");
        tokio::fs::write(
            &config,
            "<?php\ndefine('WP_HOME', 'http://old.test');\n\
             define('WP_SITEURL', 'http://old.test');\ndefine( 'DB_NAME', 'wp' );\n",
        )
        .await
        .unwrap();

        sync_wordpress_config_defines(tmp.path(), "https://new.test")
            .await
            .unwrap();

        let out = tokio::fs::read_to_string(&config).await.unwrap();
        assert!(out.contains("define('WP_HOME', 'https://new.test');"));
        assert!(out.contains("define('WP_SITEURL', 'https://new.test');"));
        assert!(!out.contains("old.test"));
        assert!(out.contains("define( 'DB_NAME', 'wp' );"));
    }

    #[tokio::test]
    async fn a_missing_config_is_not_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        sync_wordpress_config_defines(tmp.path(), "https://new.test")
            .await
            .unwrap();
    }
}
