use std::path::{Path, PathBuf};
use std::process::Stdio;

use kaarrot_platform::PlatformDirs;

use super::{drain, move_dir_contents, stage_and_swap, tool_dir, ProgressTx, Tool, ToolError};
use crate::base::ext_install::installed_versions;

const PACKAGE: &str = "laravel/installer";

#[must_use]
pub fn installer_bin(dirs: &PlatformDirs) -> PathBuf {
    tool_dir(dirs, Tool::Laravel).join("bin").join("laravel")
}

#[must_use]
pub fn composer_home(dirs: &PlatformDirs) -> PathBuf {
    dirs.cache.join("composer")
}

pub async fn install(dirs: &PlatformDirs, progress: Option<&ProgressTx>) -> Result<(), ToolError> {
    let Some(php_version) = installed_versions(dirs)
        .into_iter()
        .max_by_key(|v| (v.major, v.minor))
    else {
        return Err(ToolError::UnsupportedHost(
            "Laravel installer (requires an installed PHP)",
        ));
    };
    let php = crate::base::php_install::cli_binary_path(dirs, php_version);
    let phar = super::composer::phar_path(dirs);
    if !phar.is_file() {
        return Err(ToolError::UnsupportedHost(
            "Laravel installer (install Composer first)",
        ));
    }

    let home = composer_home(dirs);
    std::fs::create_dir_all(&home)
        .map_err(|e| ToolError::Io(format!("{}: {e}", home.display())))?;

    let tools_root = dirs.data.join("tools");
    std::fs::create_dir_all(&tools_root)
        .map_err(|e| ToolError::Io(format!("{}: {e}", tools_root.display())))?;
    let build = tools_root.join(format!(".laravel-build-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&build);

    let mut child = tokio::process::Command::new(&php)
        .arg(&phar)
        .arg("create-project")
        .arg("--prefer-dist")
        .arg("--no-interaction")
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

    let version = read_installer_version(&build).unwrap_or_else(|| "installed".to_owned());
    let swapped = stage_and_swap(dirs, Tool::Laravel, &version, |staging| {
        move_dir_contents(&build, staging)
    });
    let _ = std::fs::remove_dir_all(&build);
    swapped?;
    tracing::info!(version = %version, "installed Laravel installer");
    Ok(())
}

fn read_installer_version(build: &Path) -> Option<String> {
    let text = std::fs::read_to_string(build.join("composer.lock")).ok()?;
    let lock: serde_json::Value = serde_json::from_str(&text).ok()?;
    for pkg in lock.get("packages")?.as_array()? {
        if pkg.get("name").and_then(serde_json::Value::as_str) == Some(PACKAGE) {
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
    fn read_installer_version_parses_lock() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("composer.lock"),
            r#"{"packages":[{"name":"laravel/installer","version":"v5.6.1"}]}"#,
        )
        .unwrap();
        assert_eq!(
            read_installer_version(tmp.path()).as_deref(),
            Some("v5.6.1")
        );
    }

    #[test]
    fn read_installer_version_absent_is_none() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(read_installer_version(tmp.path()), None);
    }
}
