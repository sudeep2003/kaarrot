use std::path::{Path, PathBuf};

use anyhow::{anyhow, Result};

use super::context::{SetupContext, SetupResult};
use super::util::{copy_if_missing, resolve_db_name, write_restricted};

const MARKER: &str = "// --- Kaarrot managed configuration (do not edit this block) ---";

const DOCROOT: &str = "web";

#[must_use]
pub fn sites_default_dir(project_root: &Path) -> Option<PathBuf> {
    [project_root.join(DOCROOT), project_root.to_path_buf()]
        .into_iter()
        .map(|root| root.join("sites").join("default"))
        .find(|dir| dir.join("default.settings.php").is_file() || dir.join("settings.php").is_file())
}

pub async fn setup(ctx: &SetupContext<'_>) -> Result<SetupResult> {
    let Some(sites_default) = sites_default_dir(ctx.project_root) else {
        return Err(anyhow!(
            "{DOCROOT}/sites/default/default.settings.php not found under {} — cannot configure Drupal",
            ctx.project_root.display()
        ));
    };
    let default_settings = sites_default.join("default.settings.php");
    let settings = sites_default.join("settings.php");
    if !settings.exists() {
        copy_if_missing(&default_settings, &settings).await?;
    }

    let db_name = resolve_db_name(ctx.created_database, ctx.project_slug);

    let content = tokio::fs::read_to_string(&settings).await?;
    let updated = ensure_managed_block(&content, &db_name, ctx.domain);
    if updated != content {
        write_restricted(&settings, &updated).await?;
    }

    let scheme = if ctx.ssl_enabled { "https" } else { "http" };
    Ok(SetupResult {
        message: Some(format!(
            "Drupal is ready at {scheme}://{} — finish setup via Drupal's install wizard",
            ctx.domain
        )),
        ..Default::default()
    })
}

fn ensure_managed_block(content: &str, db_name: &str, domain: &str) -> String {
    if content.contains(MARKER) {
        return replace_trusted_hosts(content, domain);
    }
    let block = managed_block(db_name, domain);
    let mut out = content.to_string();
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out.push('\n');
    out.push_str(&block);
    out
}

fn managed_block(db_name: &str, domain: &str) -> String {
    let escaped = regex_escape(domain);
    format!(
        r"{MARKER}
$databases['default']['default'] = [
  'database' => '{db_name}',
  'username' => 'root',
  'password' => '',
  'prefix' => '',
  'host' => '127.0.0.1',
  'port' => '3306',
  'driver' => 'mysql',
  'namespace' => 'Drupal\\mysql\\Driver\\Database\\mysql',
  'autoload' => 'core/modules/mysql/src/Driver/Database/mysql/',
];
$settings['trusted_host_patterns'] = ['^{escaped}$'];
$settings['file_private_path'] = 'sites/default/files-private';
"
    )
}

pub fn replace_trusted_hosts(content: &str, domain: &str) -> String {
    let escaped = regex_escape(domain);
    let replacement = format!("$settings['trusted_host_patterns'] = ['^{escaped}$'];");
    let mut replaced = false;
    let joined = content
        .lines()
        .map(|line| {
            if line
                .trim_start()
                .starts_with("$settings['trusted_host_patterns']")
            {
                replaced = true;
                replacement.clone()
            } else {
                line.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    let mut out = if content.ends_with('\n') {
        format!("{joined}\n")
    } else {
        joined
    };
    if !replaced {
        if !out.ends_with('\n') {
            out.push('\n');
        }
        out.push('\n');
        out.push_str(&replacement);
        out.push('\n');
    }
    out
}

fn regex_escape(domain: &str) -> String {
    domain
        .chars()
        .map(|c| {
            if ".^$|()[]{}*+?\\".contains(c) {
                format!("\\{c}")
            } else {
                c.to_string()
            }
        })
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"<?php
// Example from Drupal's default.settings.php (a comment, must be ignored):
# $databases['default']['default'] = [
#   'database' => 'databasename',
# ];
# $settings['trusted_host_patterns'] = ['^www\.example\.com$'];
$settings['config_sync_directory'] = '../config/sync';
"#;

    #[test]
    fn the_settings_folder_is_found_under_the_web_docroot() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        assert_eq!(sites_default_dir(root), None, "an empty folder is not Drupal");

        let web = root.join("web").join("sites").join("default");
        std::fs::create_dir_all(&web).unwrap();
        std::fs::write(web.join("default.settings.php"), "<?php\n").unwrap();
        assert_eq!(sites_default_dir(root), Some(web.clone()));

        let flat = tmp.path().join("flat").join("sites").join("default");
        std::fs::create_dir_all(&flat).unwrap();
        std::fs::write(flat.join("settings.php"), "<?php\n").unwrap();
        assert_eq!(sites_default_dir(&tmp.path().join("flat")), Some(flat));
    }

    #[test]
    fn the_template_serves_the_web_folder() {
        let spec = crate::registry::find("drupal").unwrap();
        assert_eq!(spec.public_dir, Some(DOCROOT));
    }

    #[test]
    fn injects_block_without_touching_comments() {
        let out = ensure_managed_block(SAMPLE, "my_app", "my-app.test");
        assert!(out.contains(MARKER));
        assert!(out.contains(r"Drupal\\mysql\\Driver\\Database\\mysql"));
        assert!(out.contains("'database' => 'my_app'"));
        assert!(out.contains(r"$settings['trusted_host_patterns'] = ['^my-app\.test$'];"));
        assert!(out.contains("# $databases['default']['default'] = ["));
    }

    #[test]
    fn injection_is_idempotent() {
        let once = ensure_managed_block(SAMPLE, "my_app", "my-app.test");
        let twice = ensure_managed_block(&once, "my_app", "my-app.test");
        assert_eq!(once.matches(MARKER).count(), 1);
        assert_eq!(twice.matches(MARKER).count(), 1);
    }

    #[test]
    fn rename_updates_active_trusted_host_only() {
        let once = ensure_managed_block(SAMPLE, "my_app", "my-app.test");
        let renamed = replace_trusted_hosts(&once, "new-name.test");
        assert!(renamed.contains(r"$settings['trusted_host_patterns'] = ['^new-name\.test$'];"));
        assert!(!renamed.contains(r"'^my-app\.test$'"));
        assert!(renamed.contains(r"# $settings['trusted_host_patterns'] = ['^www\.example\.com$'];"));
    }

    #[test]
    fn digit_leading_slug_yields_a_valid_settings_database() {
        use kaarrot_db::mysql::validate_db_name;

        let db_name = resolve_db_name(None, "3d-shop");
        assert!(validate_db_name(&db_name).is_ok(), "{db_name} is not a creatable database name");

        let out = ensure_managed_block(SAMPLE, &db_name, "3d-shop.test");
        assert!(out.contains(&format!("'database' => '{db_name}'")), "{out}");
        assert!(!out.contains("'database' => '3d_shop'"), "{out}");
    }

    #[test]
    fn a_provisioned_database_name_is_used_verbatim() {
        let out = ensure_managed_block(
            SAMPLE,
            &resolve_db_name(Some("db_3d_shop"), "3d-shop"),
            "3d-shop.test",
        );
        assert!(out.contains("'database' => 'db_3d_shop'"), "{out}");
    }
}
