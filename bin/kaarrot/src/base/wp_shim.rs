use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use kaarrot_platform::{ActivePaths, Paths, PlatformDirs};

use crate::base::shim::{cli_phprc, fail, resolve_default_php};
use crate::base::site_scope::{site_scope, ScopeResolution};

const QUIET_DEPRECATIONS: [&str; 2] = ["-d", "error_reporting=E_ALL & ~E_DEPRECATED"];

fn ensure_quiet_deprecations_scan_dir(dirs: &PlatformDirs) -> std::io::Result<PathBuf> {
    let dir = dirs.data.join("wp-cli-quiet.d");
    std::fs::create_dir_all(&dir)?;
    std::fs::write(
        dir.join("quiet-deprecations.ini"),
        "error_reporting = E_ALL & ~E_DEPRECATED\ndisplay_errors = stderr\n",
    )?;
    Ok(dir)
}

fn quiet_deprecations_scan_dir_env(dir: &Path) -> String {
    format!(":{}", dir.display())
}

#[must_use]
pub fn dispatch() -> Option<ExitCode> {
    let arg0 = std::env::args_os().next()?;
    let name = Path::new(&arg0).file_name()?.to_str()?;
    if name != "wp" {
        return None;
    }
    Some(run())
}

fn run() -> ExitCode {
    let dirs = match ActivePaths::new().resolve() {
        Ok(d) => d,
        Err(e) => return fail(format!("cannot resolve kaarrot directories: {e}")),
    };
    let cwd = std::env::current_dir()
        .ok()
        .and_then(|cwd| std::fs::canonicalize(cwd).ok());

    let resolution = match &cwd {
        Some(cwd) => site_scope(&dirs, cwd),
        None => ScopeResolution::NoScope {
            daemon_unavailable: false,
        },
    };
    let scoped = match resolution {
        ScopeResolution::Scoped(s) => s.served_root.is_some().then_some(s),
        ScopeResolution::MatchedPhpMissing { php_version } => {
            return fail(format!(
                "this site is pinned to PHP {php_version}, which is not installed — run \
                 `kaarrot install php {php_version}`"
            ));
        }
        ScopeResolution::NoScope { .. } => None,
    };
    let (php_bin, minor, scope) = match scoped {
        Some(s) => (s.php_bin.clone(), s.php_minor.clone(), Some(s)),
        None => match resolve_default_php(&dirs) {
            Some((php, minor)) => (php, minor, None),
            None => return fail(crate::base::shim::no_default_php_message(&dirs)),
        },
    };

    let boot_fs = dirs
        .data
        .join("tools")
        .join("wp-cli")
        .join("vendor")
        .join("wp-cli")
        .join("wp-cli")
        .join("php")
        .join("boot-fs.php");
    if !boot_fs.is_file() {
        return fail(
            "WP-CLI is not installed — install it from the Tooling page \
             (or run `kaarrot install tool wp-cli`)"
                .to_owned(),
        );
    }
    let Some((boot_dir, boot_name)) = split_boot_fs(&boot_fs) else {
        return fail(format!("{}: not a valid file path", boot_fs.display()));
    };

    let mut cmd = Command::new(&php_bin);
    cmd.args(QUIET_DEPRECATIONS)
        .arg(boot_name)
        .args(std::env::args_os().skip(1))
        .current_dir(boot_dir);
    if let Ok(dir) = ensure_quiet_deprecations_scan_dir(&dirs) {
        cmd.env("PHP_INI_SCAN_DIR", quiet_deprecations_scan_dir_env(&dir));
    }
    if let Some(phprc) = cli_phprc(&dirs, &minor) {
        cmd.env("PHPRC", phprc);
    }
    if let Some(served_root) = scope.as_ref().and_then(|s| s.served_root.as_ref()) {
        cmd.arg(format!("--path={}", served_root.display()));
    }

    let err = cmd.exec();
    if err.kind() == std::io::ErrorKind::NotFound {
        return fail(format!(
            "PHP binary not found at {} ({err}) — reinstall with `kaarrot install php`",
            php_bin.display()
        ));
    }
    fail(format!("failed to exec {}: {err}", php_bin.display()))
}

#[must_use]
fn split_boot_fs(boot_fs: &Path) -> Option<(&Path, &std::ffi::OsStr)> {
    Some((boot_fs.parent()?, boot_fs.file_name()?))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use kaarrot_platform::PlatformDirs;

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
    fn split_boot_fs_splits_absolute_space_containing_path() {
        let boot_fs = Path::new("/Users/x/Library/Application Support/io.kaarrot.Kaarrot/boot-fs.php");
        let (boot_dir, boot_name) = split_boot_fs(boot_fs).unwrap();
        assert_eq!(
            boot_dir,
            Path::new("/Users/x/Library/Application Support/io.kaarrot.Kaarrot")
        );
        assert_eq!(boot_name, "boot-fs.php");
    }

    #[test]
    fn split_boot_fs_none_for_rootless_path() {
        assert!(split_boot_fs(Path::new("/")).is_none());
    }

    #[test]
    fn dispatch_ignores_non_wp_argv0() {
        assert_eq!(Path::new("/x/wp").file_name().unwrap(), "wp");
        assert_ne!(Path::new("/x/wpcli").file_name().unwrap(), "wp");
    }
}
