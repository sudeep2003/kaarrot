use anyhow::{anyhow, Result};
use kaarrot_ipc::event::ProjectWarning;
use kaarrot_ipc::Event;

use super::context::{SetupContext, SetupResult};
use super::options::WordPressSetupOptions;
use super::salts::generate_wp_salt;
use super::util::{append_gitignore_entry, write_restricted};
use crate::installer::{self, AppInstallProgress};

const SALT_PLACEHOLDER: &str = "'put your unique phrase here'";

pub async fn setup(ctx: &SetupContext<'_>) -> Result<SetupResult> {
    let db_name = ctx
        .created_database
        .ok_or_else(|| anyhow!("WordPress requires a database — start MySQL and try again"))?;

    let sample_path = ctx.project_root.join("wp-config-sample.php");
    let config_path = ctx.project_root.join("wp-config.php");
    if config_path.exists() {
        return Err(anyhow!("wp-config.php already exists — refusing to overwrite"));
    }
    if !sample_path.exists() {
        return Err(anyhow!(
            "wp-config-sample.php not found in {}",
            ctx.project_root.display()
        ));
    }

    let sample = tokio::fs::read_to_string(&sample_path).await?;
    let content = substitute_credentials(&sample, db_name);
    write_restricted(&config_path, &content).await?;
    append_gitignore_entry(ctx.project_root, "wp-config.php").await?;

    let wp_opts = ctx.wordpress.cloned().unwrap_or_default();
    if wp_opts.uses_wpcli() {
        wp_opts.validate_wpcli().map_err(|e| anyhow!(e))?;
        return match run_wpcli_install(ctx, &wp_opts).await {
            Ok(result) => Ok(result),
            Err(e) => {
                rollback_failed_install(ctx).await;
                Err(e)
            }
        };
    }

    let scheme = if ctx.ssl_enabled { "https" } else { "http" };
    Ok(SetupResult {
        message: Some(format!(
            "WordPress is ready. Visit {scheme}://{} to finish the install (site title + admin user).",
            ctx.domain
        )),
        install_status: Some("configured".into()),
        ..Default::default()
    })
}

struct WpInstall {
    site_url: String,
    site_title: String,
    admin_user: String,
    admin_password: String,
    admin_email: String,
    locale: String,
    blog_public: bool,
}

fn resolve_install(ctx: &SetupContext<'_>, opts: &WordPressSetupOptions) -> WpInstall {
    let scheme = if ctx.ssl_enabled { "https" } else { "http" };
    WpInstall {
        site_url: format!("{scheme}://{}", ctx.domain),
        site_title: opts.site_title.as_ref().map(|s| s.trim()).unwrap_or_default().to_string(),
        admin_user: opts.admin_user.as_ref().map(|s| s.trim()).unwrap_or_default().to_string(),
        admin_password: opts
            .admin_password
            .clone()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(generate_wp_salt),
        admin_email: opts.admin_email.as_ref().map(|s| s.trim()).unwrap_or_default().to_string(),
        locale: opts.locale.clone().unwrap_or_else(|| "en_US".into()),
        blog_public: opts.blog_public.unwrap_or(false),
    }
}

fn install_args(install: &WpInstall) -> Vec<String> {
    vec![
        "core".to_string(),
        "install".to_string(),
        format!("--url={}", install.site_url),
        format!("--title={}", install.site_title),
        format!("--admin_user={}", install.admin_user),
        format!("--admin_email={}", install.admin_email),
        "--prompt=admin_password".to_string(),
        format!("--locale={}", install.locale),
        "--skip-email".to_string(),
    ]
}

async fn run_wpcli_install(ctx: &SetupContext<'_>, opts: &WordPressSetupOptions) -> Result<SetupResult> {
    let install = resolve_install(ctx, opts);

    ctx.engine.emit(Event::AppInstall(AppInstallProgress {
        app_type: "wordpress".into(),
        message: "Running WordPress install (WP-CLI)…".into(),
        progress_pct: 90,
    }));

    let args = install_args(&install);
    let argv: Vec<&str> = args.iter().map(String::as_str).collect();
    installer::run_wp_cli_with_stdin(
        &ctx.engine,
        ctx.db,
        ctx.php_version,
        ctx.project_root,
        &argv,
        Some(&install.admin_password),
    )
    .await?;

    let public_flag = if install.blog_public { "1" } else { "0" };
    installer::run_wp_cli(
        &ctx.engine,
        ctx.db,
        ctx.php_version,
        ctx.project_root,
        &["option", "update", "blog_public", public_flag],
    )
    .await?;

    if opts.wants_pretty_permalinks() {
        apply_permalink_structure(ctx).await;
    }

    Ok(SetupResult {
        message: Some(format!(
            "WordPress installed at {} — log in as {}",
            install.site_url, install.admin_user
        )),
        install_status: Some("installed".into()),
        admin_username: Some(install.admin_user),
        admin_password: Some(install.admin_password),
    })
}

fn permalink_structure_args() -> Vec<&'static str> {
    vec!["rewrite", "structure", "/%postname%/"]
}

async fn apply_permalink_structure(ctx: &SetupContext<'_>) {
    if let Err(e) = installer::run_wp_cli(
        &ctx.engine,
        ctx.db,
        ctx.php_version,
        ctx.project_root,
        &permalink_structure_args(),
    )
    .await
    {
        tracing::warn!("Could not set pretty permalinks for {}: {e}", ctx.domain);
        ctx.engine.emit(Event::ProjectWarning(ProjectWarning {
            domain: ctx.domain.to_string(),
            message: format!(
                "The site was installed, but pretty permalinks could not be enabled: {e}. \
                 Set them under Settings → Permalinks."
            ),
        }));
    }
}

async fn rollback_failed_install(ctx: &SetupContext<'_>) {
    let config_path = ctx.project_root.join("wp-config.php");
    if let Err(e) = tokio::fs::remove_file(&config_path).await {
        if e.kind() != std::io::ErrorKind::NotFound {
            tracing::warn!("Rollback could not remove {}: {e}", config_path.display());
        }
    }
    if let Some(db_name) = ctx.created_database {
        if let Err(e) = kaarrot_db::mysql::drop_database(db_name).await {
            tracing::warn!("Rollback could not drop database `{db_name}`: {e}");
            ctx.engine.emit(Event::ProjectWarning(ProjectWarning {
                domain: ctx.domain.to_string(),
                message: format!(
                    "The WordPress install failed and the database `{db_name}` could not be \
                     dropped: {e}. Drop it manually before retrying with the same name."
                ),
            }));
        }
    }
}

pub fn substitute_credentials(sample: &str, db_name: &str) -> String {
    let mut content = sample
        .replace("database_name_here", db_name)
        .replace("username_here", "root")
        .replace("password_here", "")
        .replace("'localhost'", "'127.0.0.1'");

    while content.contains(SALT_PLACEHOLDER) {
        let salt = format!("'{}'", generate_wp_salt());
        content = content.replacen(SALT_PLACEHOLDER, &salt, 1);
    }
    content
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn substitute_credentials_replaces_db_and_host() {
        let sample = r"define( 'DB_NAME', 'database_name_here' );
define( 'DB_USER', 'username_here' );
define( 'DB_PASSWORD', 'password_here' );
define( 'DB_HOST', 'localhost' );
define( 'AUTH_KEY',         'put your unique phrase here' );";
        let out = substitute_credentials(sample, "my_project");
        assert!(out.contains("'my_project'"));
        assert!(out.contains("'root'"));
        assert!(out.contains("'127.0.0.1'"));
        assert!(!out.contains("database_name_here"));
        assert!(!out.contains("put your unique phrase here"));
    }

    const TEST_PASSWORD: &str = "hunter2hunter2";

    fn install_fixture() -> WpInstall {
        WpInstall {
            site_url: "https://blog.test".into(),
            site_title: "My Blog".into(),
            admin_user: "admin".into(),
            admin_password: TEST_PASSWORD.into(),
            admin_email: "admin@blog.test".into(),
            locale: "en_GB".into(),
            blog_public: false,
        }
    }

    #[test]
    fn install_args_never_put_the_password_in_argv() {
        let args = install_args(&install_fixture());
        assert!(
            !args.iter().any(|a| a.contains(TEST_PASSWORD)),
            "the admin password must never appear in argv: {args:?}"
        );
        assert!(
            !args.iter().any(|a| a.starts_with("--admin_password")),
            "there must be no --admin_password argument at all: {args:?}"
        );
        assert!(args.contains(&"--prompt=admin_password".to_string()));
    }

    #[test]
    fn install_args_never_leak_an_awkward_password() {
        let mut install = install_fixture();
        install.admin_password = "p@ss w0rd\" '$(whoami)' --admin_email=evil@x.test".into();
        let args = install_args(&install);
        assert!(
            !args.iter().any(|a| a.contains("whoami")),
            "argv leaked the password: {args:?}"
        );
        assert!(args.contains(&"--admin_email=admin@blog.test".to_string()));
    }

    #[test]
    fn install_args_carry_the_rest_of_the_install_inputs() {
        let args = install_args(&install_fixture());
        assert_eq!(args[0], "core");
        assert_eq!(args[1], "install");
        assert!(args.contains(&"--url=https://blog.test".to_string()));
        assert!(args.contains(&"--title=My Blog".to_string()));
        assert!(args.contains(&"--admin_user=admin".to_string()));
        assert!(args.contains(&"--admin_email=admin@blog.test".to_string()));
        assert!(args.contains(&"--locale=en_GB".to_string()));
        assert!(args.contains(&"--skip-email".to_string()));
        assert_eq!(args.len(), 9, "{args:?}");
    }

    #[test]
    fn permalink_structure_args_sets_postname_structure() {
        assert_eq!(
            permalink_structure_args(),
            vec!["rewrite", "structure", "/%postname%/"]
        );
    }

    #[test]
    fn pretty_permalinks_default_to_on() {
        assert!(WordPressSetupOptions::default().wants_pretty_permalinks());
        let off = WordPressSetupOptions {
            pretty_permalinks: Some(false),
            ..Default::default()
        };
        assert!(!off.wants_pretty_permalinks());
        let on = WordPressSetupOptions {
            pretty_permalinks: Some(true),
            ..Default::default()
        };
        assert!(on.wants_pretty_permalinks());
    }
}
