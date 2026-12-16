use std::path::{Path, PathBuf};
use std::process::Stdio;

use kaarrot_core::domain::PhpVersion;
use kaarrot_ipc::base::{ErrorCode, Response, WordPressAdminUser};

use crate::base::state::DaemonState;

pub async fn admin_users(site: &str, state: &DaemonState) -> Response {
    let (served_root, php) = {
        let guard = state.router.read().await;
        match guard.get(site) {
            Some(s) => (s.served_root(), s.php()),
            None => {
                return Response::Error {
                    code: ErrorCode::NotFound,
                    message: format!("no site named \"{site}\""),
                }
            }
        }
    };
    let is_wordpress = state
        .wordpress_sites
        .read()
        .await
        .get(site)
        .copied()
        .unwrap_or(false);
    if !is_wordpress {
        return Response::Error {
            code: ErrorCode::NotFound,
            message: format!("\"{site}\" is not a WordPress site"),
        };
    }

    let boot_fs = crate::base::tools::wp_cli::boot_path(&state.dirs);
    if !boot_fs.is_file() {
        return Response::Error {
            code: ErrorCode::Internal,
            message: "WP-CLI is not installed".into(),
        };
    }
    let php_cli = crate::base::php_install::cli_binary_path(&state.dirs, php);
    if !php_cli.is_file() {
        return Response::Error {
            code: ErrorCode::Internal,
            message: format!("PHP {php} is not installed"),
        };
    }

    match run_user_list(&php_cli, php, &boot_fs, &served_root, &state.dirs).await {
        Ok(users) => Response::WordpressAdminUsers { users },
        Err(e) => Response::Error {
            code: ErrorCode::Internal,
            message: format!("couldn't list WordPress admin users: {e}"),
        },
    }
}

fn user_list_invocation(
    boot_fs: &Path,
    served_root: &Path,
) -> Option<(PathBuf, PathBuf, Vec<String>)> {
    let boot_dir = boot_fs.parent()?.to_path_buf();
    let boot_name = PathBuf::from(boot_fs.file_name()?);
    let args = vec![
        "user".to_owned(),
        "list".to_owned(),
        "--role=administrator".to_owned(),
        "--format=json".to_owned(),
        "--fields=user_login,display_name".to_owned(),
        format!("--path={}", served_root.display()),
    ];
    Some((boot_dir, boot_name, args))
}

#[derive(serde::Deserialize)]
struct WpCliUser {
    user_login: String,
    display_name: String,
}

async fn run_user_list(
    php_cli: &Path,
    php: PhpVersion,
    boot_fs: &Path,
    served_root: &Path,
    dirs: &kaarrot_platform::PlatformDirs,
) -> Result<Vec<WordPressAdminUser>, String> {
    let Some((boot_dir, boot_name, args)) = user_list_invocation(boot_fs, served_root) else {
        return Err(format!("{}: not a valid file path", boot_fs.display()));
    };
    let mut cmd = tokio::process::Command::new(php_cli);
    cmd.args(crate::base::tools::wp_cli::QUIET_DEPRECATIONS)
        .args(["-d", "display_errors=stderr"])
        .arg(&boot_name)
        .args(&args)
        .current_dir(&boot_dir)
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .kill_on_drop(true);
    if let Some(phprc) = crate::base::php_install::cli_phprc(dirs, php) {
        cmd.env("PHPRC", phprc);
    }
    if let Ok(dir) = crate::base::tools::wp_cli::ensure_quiet_deprecations_scan_dir(dirs) {
        cmd.env(
            "PHP_INI_SCAN_DIR",
            crate::base::tools::wp_cli::quiet_deprecations_scan_dir_env(&dir),
        );
    }
    let output = tokio::time::timeout(crate::base::tools::wp_cli::HELPER_TIMEOUT, cmd.output())
        .await
        .map_err(|_| "wp user list timed out".to_owned())?
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    parse_user_list(&output.stdout)
}

fn parse_user_list(stdout: &[u8]) -> Result<Vec<WordPressAdminUser>, String> {
    let rows: Vec<WpCliUser> = serde_json::from_slice(stdout).map_err(|e| e.to_string())?;
    Ok(rows
        .into_iter()
        .map(|row| WordPressAdminUser {
            login: row.user_login,
            display_name: row.display_name,
        })
        .collect())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use kaarrot_core::domain::{PhpVersion, Site};

    fn state_in(tmp: &Path) -> DaemonState {
        let mut state = crate::base::test_support::state_in(tmp);
        state.wordpress_login_prepend_script = Some(PathBuf::from("/opt/kaarrot/prepend.php"));
        state
    }

    async fn insert_wordpress_site(state: &DaemonState, name: &str) {
        let site = Site::linked(name, "/srv/www/blog", PhpVersion::new(8, 3)).unwrap();
        state.router.write().await.insert(site).unwrap();
        state
            .wordpress_sites
            .write()
            .await
            .insert(name.to_owned(), true);
    }

    #[tokio::test]
    async fn admin_users_not_found_for_unknown_site() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        let resp = admin_users("blog", &state).await;
        assert!(matches!(
            resp,
            Response::Error {
                code: ErrorCode::NotFound,
                ..
            }
        ));
    }

    #[tokio::test]
    async fn admin_users_not_found_when_not_wordpress() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        let site = Site::linked("blog", "/srv/www/blog", PhpVersion::new(8, 3)).unwrap();
        state.router.write().await.insert(site).unwrap();

        let resp = admin_users("blog", &state).await;
        assert!(matches!(
            resp,
            Response::Error {
                code: ErrorCode::NotFound,
                ..
            }
        ));
    }

    #[tokio::test]
    async fn admin_users_internal_error_when_wp_cli_not_installed() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        insert_wordpress_site(&state, "blog").await;

        let resp = admin_users("blog", &state).await;
        assert!(matches!(
            resp,
            Response::Error {
                code: ErrorCode::Internal,
                ..
            }
        ));
    }

    #[test]
    fn user_list_invocation_splits_boot_fs_and_builds_args() {
        let boot_fs = Path::new("/Users/x/Library/Application Support/io.kaarrot.Kaarrot/boot-fs.php");
        let served_root = Path::new("/Users/x/Kaarrot/blog");
        let (boot_dir, boot_name, args) = user_list_invocation(boot_fs, served_root).unwrap();
        assert_eq!(
            boot_dir,
            Path::new("/Users/x/Library/Application Support/io.kaarrot.Kaarrot")
        );
        assert_eq!(boot_name, Path::new("boot-fs.php"));
        assert_eq!(
            args,
            vec![
                "user",
                "list",
                "--role=administrator",
                "--format=json",
                "--fields=user_login,display_name",
                "--path=/Users/x/Kaarrot/blog",
            ]
        );
    }

    #[test]
    fn user_list_invocation_none_for_rootless_boot_fs() {
        assert!(user_list_invocation(Path::new("/"), Path::new("/x")).is_none());
    }

    #[test]
    fn parse_user_list_maps_fields() {
        let stdout = br#"[{"user_login":"admin","display_name":"Admin"},{"user_login":"editor","display_name":"Editor Person"}]"#;
        let users = parse_user_list(stdout).unwrap();
        assert_eq!(users.len(), 2);
        assert_eq!(users[0].login, "admin");
        assert_eq!(users[0].display_name, "Admin");
        assert_eq!(users[1].login, "editor");
        assert_eq!(users[1].display_name, "Editor Person");
    }

    #[test]
    fn parse_user_list_empty_array() {
        assert!(parse_user_list(b"[]").unwrap().is_empty());
    }

    #[test]
    fn parse_user_list_rejects_malformed_json() {
        assert!(parse_user_list(b"not json").is_err());
    }
}
