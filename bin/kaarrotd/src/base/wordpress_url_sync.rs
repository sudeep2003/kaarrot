use std::path::{Path, PathBuf};
use std::process::Stdio;

use kaarrot_core::domain::{PhpVersion, Site};

use crate::base::state::DaemonState;

pub async fn sync_site_url(site: &Site, state: &DaemonState) {
    let served_root = site.served_root();
    let is_wordpress = state
        .wordpress_sites
        .read()
        .await
        .get(site.name())
        .copied()
        .unwrap_or(false);
    if !is_wordpress {
        return;
    }

    let boot_fs = crate::base::tools::wp_cli::boot_path(&state.dirs);
    if !boot_fs.is_file() {
        return;
    }
    let php_cli = crate::base::php_install::cli_binary_path(&state.dirs, site.php());
    if !php_cli.is_file() {
        return;
    }

    let host = state.router.read().await.primary_fqdn(site.name());
    let url = target_url(&host, site.secure());

    for option in ["siteurl", "home"] {
        if let Err(e) = run_option_update(
            &php_cli,
            site.php(),
            &boot_fs,
            &served_root,
            option,
            &url,
            &state.dirs,
        )
        .await
        {
            tracing::warn!(
                site = %site.name(),
                option,
                error = %e,
                "couldn't sync WordPress site URL after toggling secure"
            );
            return;
        }
    }
}

fn target_url(host: &str, secure: bool) -> String {
    let scheme = if secure { "https" } else { "http" };
    format!("{scheme}://{host}")
}

fn option_update_invocation(
    boot_fs: &Path,
    served_root: &Path,
    option: &str,
    url: &str,
) -> Option<(PathBuf, PathBuf, Vec<String>)> {
    let boot_dir = boot_fs.parent()?.to_path_buf();
    let boot_name = PathBuf::from(boot_fs.file_name()?);
    let args = vec![
        "option".to_owned(),
        "update".to_owned(),
        option.to_owned(),
        url.to_owned(),
        format!("--path={}", served_root.display()),
    ];
    Some((boot_dir, boot_name, args))
}

async fn run_option_update(
    php_cli: &Path,
    php: PhpVersion,
    boot_fs: &Path,
    served_root: &Path,
    option: &str,
    url: &str,
    dirs: &kaarrot_platform::PlatformDirs,
) -> Result<(), String> {
    let Some((boot_dir, boot_name, args)) =
        option_update_invocation(boot_fs, served_root, option, url)
    else {
        return Err(format!("{}: not a valid file path", boot_fs.display()));
    };
    let mut cmd = tokio::process::Command::new(php_cli);
    cmd.args(crate::base::tools::wp_cli::QUIET_DEPRECATIONS)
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
        .map_err(|_| format!("wp {option} timed out"))?
        .map_err(|e| e.to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn target_url_uses_primary_host() {
        assert_eq!(target_url("blog.dev.local", true), "https://blog.dev.local");
        assert_eq!(target_url("corp.test", true), "https://corp.test");
    }

    #[test]
    fn target_url_reflects_secure_flag() {
        assert_eq!(target_url("blog.test", false), "http://blog.test");
        assert_eq!(target_url("blog.test", true), "https://blog.test");
    }

    #[test]
    fn option_update_invocation_splits_boot_fs_and_builds_args() {
        let boot_fs = Path::new("/Users/x/Library/Application Support/io.kaarrot.Kaarrot/boot-fs.php");
        let served_root = Path::new("/Users/x/Kaarrot/blog");
        let (boot_dir, boot_name, args) =
            option_update_invocation(boot_fs, served_root, "siteurl", "https://blog.test").unwrap();
        assert_eq!(
            boot_dir,
            Path::new("/Users/x/Library/Application Support/io.kaarrot.Kaarrot")
        );
        assert_eq!(boot_name, Path::new("boot-fs.php"));
        assert_eq!(
            args,
            vec![
                "option",
                "update",
                "siteurl",
                "https://blog.test",
                "--path=/Users/x/Kaarrot/blog",
            ]
        );
    }

    #[test]
    fn option_update_invocation_none_for_rootless_boot_fs() {
        assert!(
            option_update_invocation(Path::new("/"), Path::new("/x"), "home", "http://x.test")
                .is_none()
        );
    }
}
