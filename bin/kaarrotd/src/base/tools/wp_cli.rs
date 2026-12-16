use std::path::{Path, PathBuf};
use std::process::Stdio;

use kaarrot_platform::PlatformDirs;

use super::{drain, move_dir_contents, stage_and_swap, tool_dir, ProgressTx, Tool, ToolError};
use crate::base::ext_install::installed_versions;

const PACKAGE: &str = "wp-cli/wp-cli-bundle";

pub(crate) const HELPER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

pub(crate) const QUIET_DEPRECATIONS: [&str; 2] = ["-d", "error_reporting=E_ALL & ~E_DEPRECATED"];

pub(crate) fn ensure_quiet_deprecations_scan_dir(dirs: &PlatformDirs) -> std::io::Result<PathBuf> {
    let dir = dirs.data.join("wp-cli-quiet.d");
    std::fs::create_dir_all(&dir)?;
    std::fs::write(
        dir.join("quiet-deprecations.ini"),
        "error_reporting = E_ALL & ~E_DEPRECATED\ndisplay_errors = stderr\n",
    )?;
    Ok(dir)
}

pub(crate) fn quiet_deprecations_scan_dir_env(dir: &Path) -> String {
    format!(":{}", dir.display())
}

#[must_use]
pub fn boot_path(dirs: &PlatformDirs) -> PathBuf {
    tool_dir(dirs, Tool::WpCli)
        .join("vendor")
        .join("wp-cli")
        .join("wp-cli")
        .join("php")
        .join("boot-fs.php")
}

pub async fn install(dirs: &PlatformDirs, progress: Option<&ProgressTx>) -> Result<(), ToolError> {
    let Some(php_version) = installed_versions(dirs)
        .into_iter()
        .max_by_key(|v| (v.major, v.minor))
    else {
        return Err(ToolError::UnsupportedHost(
            "WP-CLI (requires an installed PHP)",
        ));
    };
    let php = crate::base::php_install::cli_binary_path(dirs, php_version);
    let phar = super::composer::phar_path(dirs);
    if !phar.is_file() {
        return Err(ToolError::UnsupportedHost(
            "WP-CLI (install Composer first)",
        ));
    }

    let home = super::laravel::composer_home(dirs);
    std::fs::create_dir_all(&home)
        .map_err(|e| ToolError::Io(format!("{}: {e}", home.display())))?;

    let tools_root = dirs.data.join("tools");
    std::fs::create_dir_all(&tools_root)
        .map_err(|e| ToolError::Io(format!("{}: {e}", tools_root.display())))?;
    let build = tools_root.join(format!(".wp-cli-build-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&build);

    let mut child = tokio::process::Command::new(&php)
        .arg(&phar)
        .arg("create-project")
        .arg("--prefer-dist")
        .arg("--no-interaction")
        .arg("--no-dev")
        .arg(PACKAGE)
        .arg(&build)
        .env("COMPOSER_HOME", &home)
        .env("COMPOSER_NO_INTERACTION", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| ToolError::Io(format!("spawn composer: {e}")))?;

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let joined = tokio::time::timeout(std::time::Duration::from_secs(600), async {
        tokio::join!(
            drain(stdout, progress.cloned()),
            drain(stderr, progress.cloned()),
            child.wait(),
        )
    })
    .await;
    let Ok(((), (), status)) = joined else {
        let _ = std::fs::remove_dir_all(&build);
        return Err(ToolError::Download(format!(
            "composer create-project {PACKAGE} timed out"
        )));
    };
    let status = status.map_err(|e| ToolError::Io(format!("await composer: {e}")))?;
    if !status.success() {
        let _ = std::fs::remove_dir_all(&build);
        return Err(ToolError::Download(format!(
            "composer create-project {PACKAGE} failed (exit {status})"
        )));
    }

    let version = read_wp_cli_version(&build).unwrap_or_else(|| "installed".to_owned());
    let swapped = stage_and_swap(dirs, Tool::WpCli, &version, |staging| {
        move_dir_contents(&build, staging)
    });
    let _ = std::fs::remove_dir_all(&build);
    swapped?;
    tracing::info!(version = %version, "installed WP-CLI");
    Ok(())
}

fn read_wp_cli_version(build: &Path) -> Option<String> {
    let text = std::fs::read_to_string(build.join("composer.lock")).ok()?;
    let lock: serde_json::Value = serde_json::from_str(&text).ok()?;
    for pkg in lock.get("packages")?.as_array()? {
        if pkg.get("name").and_then(serde_json::Value::as_str) == Some("wp-cli/wp-cli") {
            return pkg
                .get("version")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned);
        }
    }
    None
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn quiet_deprecations_scan_dir_env_prefixes_the_default_scan_separator() {
        let dir = Path::new("/data/wp-cli-quiet.d");
        assert_eq!(
            quiet_deprecations_scan_dir_env(dir),
            ":/data/wp-cli-quiet.d"
        );
    }

    #[test]
    fn ensure_quiet_deprecations_scan_dir_writes_a_suppressing_ini() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = PlatformDirs {
            config: tmp.path().join("c"),
            data: tmp.path().join("d"),
            state: tmp.path().join("s"),
            cache: tmp.path().join("ca"),
            runtime: tmp.path().join("r"),
        };
        let dir = ensure_quiet_deprecations_scan_dir(&dirs).unwrap();
        let ini = std::fs::read_to_string(dir.join("quiet-deprecations.ini")).unwrap();
        assert!(ini.contains("error_reporting"));
        assert!(ini.contains("~E_DEPRECATED"));
        assert!(ini.contains("display_errors = stderr"));

        assert!(ensure_quiet_deprecations_scan_dir(&dirs).is_ok());
    }

    #[test]
    fn read_wp_cli_version_parses_lock() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("composer.lock"),
            r#"{"packages":[
                {"name":"wp-cli/wp-cli-bundle","version":"dev-main"},
                {"name":"wp-cli/wp-cli","version":"v2.12.0"}
            ]}"#,
        )
        .unwrap();
        assert_eq!(read_wp_cli_version(tmp.path()).as_deref(), Some("v2.12.0"));
    }

    #[test]
    fn read_wp_cli_version_absent_is_none() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(read_wp_cli_version(tmp.path()), None);
    }
}
