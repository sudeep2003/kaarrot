use std::process::ExitCode;

use crate::base::cli::PathAction;

#[cfg(unix)]
pub fn run(action: PathAction) -> ExitCode {
    unix::run(action)
}

#[cfg(not(unix))]
pub fn run(_action: PathAction) -> ExitCode {
    use kaarrot_platform::{ActivePaths, Paths};
    let hint = ActivePaths::new()
        .resolve()
        .map(|d| d.data.join("bin").display().to_string())
        .unwrap_or_else(|_| "kaarrot's bin directory".to_owned());
    eprintln!(
        "kaarrot: `kaarrot path` is not yet supported on this platform — add {hint} to PATH manually"
    );
    ExitCode::FAILURE
}

#[cfg(unix)]
pub fn ensure_installed_after_tool(quiet: bool) {
    unix::ensure_installed_after_tool(quiet);
}

#[cfg(not(unix))]
pub fn ensure_installed_after_tool(_quiet: bool) {}

#[cfg(unix)]
pub fn remove_block_for_user(
    home: &std::path::Path,
    shell_basename: &str,
) -> Vec<std::path::PathBuf> {
    unix::remove_block_for_user(home, shell_basename)
}

#[cfg(unix)]
mod unix {
    use std::path::{Path, PathBuf};
    use std::process::ExitCode;

    use kaarrot_platform::pure::shell_profile::{
        self, detect_shell, rc_relpaths, render_block, HostOs, Shell,
    };
    use kaarrot_platform::{ActivePaths, Paths};

    use crate::base::cli::PathAction;

    pub fn run(action: PathAction) -> ExitCode {
        let bin_dir = match ActivePaths::new().resolve() {
            Ok(d) => d.data.join("bin"),
            Err(e) => return fail(format!("cannot resolve kaarrot directories: {e}")),
        };

        let shell = detect_shell(&shell_basename());
        if matches!(action, PathAction::Print) {
            print!("{}", render_block(shell.unwrap_or(Shell::Posix), &bin_dir));
            return ExitCode::SUCCESS;
        }

        let Some(shell) = shell else {
            eprintln!(
                "kaarrot: could not detect your shell from $SHELL. Add this to your shell's startup file:\n\n{}",
                render_block(Shell::Posix, &bin_dir)
            );
            return ExitCode::FAILURE;
        };

        let home = match std::env::var_os("HOME") {
            Some(h) if !h.is_empty() => PathBuf::from(h),
            _ => return fail("$HOME is not set".to_owned()),
        };

        let install = matches!(action, PathAction::Install);
        let mut touched = Vec::new();
        let mut any_err = false;
        for rel in rc_relpaths(shell, host_os()) {
            let rc = home.join(&rel);
            if !install && !rc.exists() {
                continue;
            }
            match edit_one(&rc, shell, &bin_dir, install) {
                Ok(true) => touched.push(rc),
                Ok(false) => {}
                Err(e) => {
                    eprintln!("kaarrot: {}: {e}", rc.display());
                    any_err = true;
                }
            }
        }

        report(&touched, install, &bin_dir, any_err);
        if any_err {
            ExitCode::FAILURE
        } else {
            ExitCode::SUCCESS
        }
    }

    pub fn ensure_installed_after_tool(quiet: bool) {
        let Ok(d) = ActivePaths::new().resolve() else {
            return;
        };
        let bin_dir = d.data.join("bin");
        let Some(shell) = detect_shell(&shell_basename()) else {
            return;
        };
        let Some(home) = std::env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .map(PathBuf::from)
        else {
            return;
        };
        let mut added = false;
        for rel in rc_relpaths(shell, host_os()) {
            if let Ok(true) = edit_one(&home.join(&rel), shell, &bin_dir, true) {
                added = true;
            }
        }
        if added && !quiet {
            println!(
                "\nkaarrot: added {} to your PATH. Open a new terminal to use installed tools.",
                bin_dir.display()
            );
        }
    }

    pub fn remove_block_for_user(home: &Path, shell_basename: &str) -> Vec<PathBuf> {
        let Some(shell) = detect_shell(shell_basename) else {
            return Vec::new();
        };
        let placeholder_bin = Path::new("");
        let mut touched = Vec::new();
        for rel in rc_relpaths(shell, host_os()) {
            let rc = home.join(&rel);
            if !rc.exists() {
                continue;
            }
            if let Ok(true) = edit_one(&rc, shell, placeholder_bin, false) {
                touched.push(rc);
            }
        }
        touched
    }

    fn edit_one(rc: &Path, shell: Shell, bin_dir: &Path, install: bool) -> std::io::Result<bool> {
        let real = resolve_symlink(rc)?;

        let existing = match std::fs::read_to_string(&real) {
            Ok(s) => s,
            Err(ref e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e),
        };

        let updated = if install {
            shell_profile::upsert_block(&existing, shell, bin_dir)
        } else {
            shell_profile::remove_block(&existing)
        };
        if updated == existing {
            return Ok(false);
        }

        if real.exists() {
            let bak = backup_path(&real);
            if !bak.exists() {
                let _ = std::fs::copy(&real, &bak);
            }
        }

        write_atomic(&real, &existing, &updated)?;
        Ok(true)
    }

    fn resolve_symlink(rc: &Path) -> std::io::Result<PathBuf> {
        match std::fs::symlink_metadata(rc) {
            Ok(m) if m.file_type().is_symlink() => match std::fs::canonicalize(rc) {
                Ok(real) => Ok(real),
                Err(ref e) if e.kind() == std::io::ErrorKind::NotFound => Ok(rc.to_path_buf()),
                Err(e) => Err(e),
            },
            Ok(_) => Ok(rc.to_path_buf()),
            Err(ref e) if e.kind() == std::io::ErrorKind::NotFound => Ok(rc.to_path_buf()),
            Err(e) => Err(e),
        }
    }

    fn backup_path(real: &Path) -> PathBuf {
        let mut name = real.file_name().unwrap_or_default().to_os_string();
        name.push(".kaarrot.bak");
        real.with_file_name(name)
    }

    fn write_atomic(dest: &Path, prev: &str, contents: &str) -> std::io::Result<()> {
        use std::os::unix::fs::PermissionsExt;
        use std::sync::atomic::{AtomicU64, Ordering};

        static SEQ: AtomicU64 = AtomicU64::new(0);

        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mode = std::fs::metadata(dest).map(|m| m.permissions().mode()).ok();

        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let mut name = dest.file_name().unwrap_or_default().to_os_string();
        name.push(format!(".kaarrot-tmp-{}-{seq}", std::process::id()));
        let tmp = dest.with_file_name(name);
        let _ = std::fs::remove_file(&tmp);

        if let Ok(current) = std::fs::read_to_string(dest) {
            if current != prev {
                return Err(std::io::Error::other(
                    "file changed on disk since it was read",
                ));
            }
        }

        std::fs::write(&tmp, contents)?;
        let m = mode.unwrap_or(0o644);
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(m))?;
        std::fs::rename(&tmp, dest)
    }

    fn report(touched: &[PathBuf], install: bool, bin_dir: &Path, had_errors: bool) {
        if touched.is_empty() {
            if had_errors {
                return;
            }
            if install {
                println!("kaarrot: PATH already configured — nothing to do.");
            } else {
                println!("kaarrot: no kaarrot PATH block found — nothing to remove.");
            }
            return;
        }
        let verb = if install { "Added to" } else { "Removed from" };
        for f in touched {
            println!("{verb} {}", f.display());
        }
        if install {
            let first = touched
                .first()
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            println!(
                "\n{} is now on PATH for new shells. Open a new terminal, or run:\n  source {first}",
                bin_dir.display(),
            );
        } else {
            println!("\nOpen a new terminal for the change to take effect.");
        }
    }

    fn shell_basename() -> String {
        std::env::var_os("SHELL")
            .map(PathBuf::from)
            .as_deref()
            .and_then(basename)
            .filter(|s| !s.is_empty())
            .or_else(login_shell_basename)
            .unwrap_or_default()
    }

    fn login_shell_basename() -> Option<String> {
        let user = nix::unistd::User::from_uid(nix::unistd::Uid::current())
            .ok()
            .flatten()?;
        basename(&user.shell).filter(|s| !s.is_empty())
    }

    fn basename(p: &Path) -> Option<String> {
        p.file_name().map(|s| s.to_string_lossy().into_owned())
    }

    fn host_os() -> HostOs {
        if cfg!(target_os = "macos") {
            HostOs::MacOs
        } else {
            HostOs::Linux
        }
    }

    fn fail(msg: String) -> ExitCode {
        eprintln!("kaarrot: {msg}");
        ExitCode::FAILURE
    }

    #[cfg(test)]
    #[allow(clippy::unwrap_used, clippy::panic, clippy::indexing_slicing)]
    mod tests {
        use super::*;
        use std::fs;

        fn block_for(shell: Shell, bin: &Path) -> String {
            render_block(shell, bin)
        }

        #[test]
        fn remove_block_for_user_removes_zsh_block_and_reports_file() {
            let home = tempfile::tempdir().unwrap();
            let rc = home.path().join(".zshrc");
            let bin = Path::new("/data/io.kaarrot.Kaarrot/bin");
            let original = format!("# my zshrc\nexport FOO=1\n\n{}", block_for(Shell::Zsh, bin));
            fs::write(&rc, &original).unwrap();

            let touched = remove_block_for_user(home.path(), "zsh");

            assert_eq!(touched, vec![rc.clone()]);
            let after = fs::read_to_string(&rc).unwrap();
            assert!(
                !shell_profile::contains_block(&after),
                "block remained: {after}"
            );
            assert!(after.contains("export FOO=1"));
            assert_eq!(after, "# my zshrc\nexport FOO=1\n");
        }

        #[test]
        fn remove_block_for_user_no_block_present_returns_empty() {
            let home = tempfile::tempdir().unwrap();
            let rc = home.path().join(".zshrc");
            fs::write(&rc, "export FOO=1\n").unwrap();

            let touched = remove_block_for_user(home.path(), "zsh");
            assert!(touched.is_empty());
            assert_eq!(fs::read_to_string(&rc).unwrap(), "export FOO=1\n");
        }

        #[test]
        fn remove_block_for_user_unknown_shell_is_noop() {
            let home = tempfile::tempdir().unwrap();
            assert!(remove_block_for_user(home.path(), "nushell").is_empty());
            assert!(remove_block_for_user(home.path(), "").is_empty());
        }

        #[test]
        fn remove_block_for_user_missing_rc_file_is_skipped() {
            let home = tempfile::tempdir().unwrap();
            assert!(remove_block_for_user(home.path(), "zsh").is_empty());
        }

        #[test]
        fn remove_block_for_user_bash_touches_only_files_with_the_block() {
            let home = tempfile::tempdir().unwrap();
            let bin = Path::new("/data/io.kaarrot.Kaarrot/bin");
            let bashrc = home.path().join(".bashrc");
            let bash_profile = home.path().join(".bash_profile");
            fs::write(&bashrc, block_for(Shell::Bash, bin)).unwrap();
            fs::write(&bash_profile, "export EDITOR=vim\n").unwrap();

            let touched = remove_block_for_user(home.path(), "bash");

            assert_eq!(touched, vec![bashrc.clone()]);
            assert_eq!(fs::read_to_string(&bashrc).unwrap(), "");
            assert_eq!(
                fs::read_to_string(&bash_profile).unwrap(),
                "export EDITOR=vim\n"
            );
        }

        #[test]
        fn remove_block_for_user_follows_symlinked_rc() {
            let home = tempfile::tempdir().unwrap();
            let store = tempfile::tempdir().unwrap();
            let real = store.path().join("zshrc");
            let bin = Path::new("/data/io.kaarrot.Kaarrot/bin");
            fs::write(
                &real,
                format!("export KEEP=1\n\n{}", block_for(Shell::Zsh, bin)),
            )
            .unwrap();
            let link = home.path().join(".zshrc");
            std::os::unix::fs::symlink(&real, &link).unwrap();

            let touched = remove_block_for_user(home.path(), "zsh");
            assert_eq!(touched.len(), 1);
            assert!(fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink());
            let after = fs::read_to_string(&real).unwrap();
            assert!(!shell_profile::contains_block(&after));
            assert!(after.contains("export KEEP=1"));
        }
    }
}
