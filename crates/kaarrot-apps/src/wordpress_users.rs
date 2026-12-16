use std::path::Path;

use anyhow::{anyhow, Result};
use sqlx::SqlitePool;

use kaarrot_core::WordPressAdminUser;
use kaarrot_platform::ctx::Ctx;

use crate::installer;

pub async fn admin_users(
    ctx: &Ctx,
    db: &SqlitePool,
    php_version: &str,
    doc_root: &Path,
) -> Result<Vec<WordPressAdminUser>> {
    if !crate::wordpress_detect::is_wordpress(doc_root) {
        return Err(anyhow!(
            "{} does not hold a WordPress install",
            doc_root.display()
        ));
    }
    let stdout =
        installer::run_wp_cli_capture(ctx, db, php_version, doc_root, &user_list_args()).await?;
    parse_user_list(&stdout)
}

fn user_list_args() -> [&'static str; 5] {
    [
        "user",
        "list",
        "--role=administrator",
        "--format=json",
        "--fields=user_login,display_name",
    ]
}

#[derive(serde::Deserialize)]
struct WpCliUser {
    user_login: String,
    display_name: String,
}

fn parse_user_list(stdout: &str) -> Result<Vec<WordPressAdminUser>> {
    let body = stdout.trim();
    let rows: Vec<WpCliUser> = serde_json::from_str(body)
        .map_err(|e| anyhow!("could not read WP-CLI's user list ({e}): {body:.200}"))?;
    Ok(rows
        .into_iter()
        .map(|row| WordPressAdminUser {
            login: row.user_login,
            display_name: row.display_name,
        })
        .collect())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn user_list_args_ask_for_administrators_as_json() {
        let args = user_list_args();
        assert_eq!(args[0], "user");
        assert_eq!(args[1], "list");
        assert!(args.contains(&"--role=administrator"));
        assert!(args.contains(&"--format=json"));
        assert!(args.contains(&"--fields=user_login,display_name"));
        assert_eq!(args.len(), 5, "{args:?}");
    }

    #[test]
    fn parse_user_list_maps_fields() {
        let stdout = r#"[{"user_login":"admin","display_name":"Admin"},
                         {"user_login":"editor","display_name":"Editor Person"}]"#;
        let users = parse_user_list(stdout).unwrap();
        assert_eq!(users.len(), 2);
        assert_eq!(users[0].login, "admin");
        assert_eq!(users[0].display_name, "Admin");
        assert_eq!(users[1].login, "editor");
        assert_eq!(users[1].display_name, "Editor Person");
    }

    #[test]
    fn parse_user_list_tolerates_trailing_newlines() {
        let users =
            parse_user_list("[{\"user_login\":\"admin\",\"display_name\":\"Admin\"}]\r\n").unwrap();
        assert_eq!(users.len(), 1);
        assert_eq!(users[0].login, "admin");
    }

    #[test]
    fn parse_user_list_empty_array() {
        assert!(parse_user_list("[]").unwrap().is_empty());
    }

    #[test]
    fn parse_user_list_rejects_malformed_json() {
        assert!(parse_user_list("not json").is_err());
        assert!(parse_user_list("").is_err());
    }

    #[test]
    fn a_parse_failure_quotes_what_it_read() {
        let err = parse_user_list("PHP Warning:  something\n[]")
            .unwrap_err()
            .to_string();
        assert!(err.contains("PHP Warning"), "{err}");
    }

    #[tokio::test]
    async fn a_directory_without_wordpress_is_refused_before_spawning_anything() {
        let tmp = tempfile::tempdir().unwrap();
        let ctx = Ctx::with_dirs(
            tmp.path().to_path_buf(),
            None,
            std::sync::Arc::new(kaarrot_platform::ctx::NullSink),
        );
        let db = SqlitePool::connect("sqlite::memory:").await.unwrap();
        let err = admin_users(&ctx, &db, "8.4", tmp.path()).await.unwrap_err();
        assert!(err.to_string().contains("WordPress"), "{err}");
    }
}
