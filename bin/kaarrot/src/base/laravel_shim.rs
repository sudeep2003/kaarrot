use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, ExitCode};

use kaarrot_platform::{ActivePaths, Paths};

use crate::base::shim::{fail, resolve_default_php};

#[must_use]
pub fn dispatch() -> Option<ExitCode> {
    let arg0 = std::env::args_os().next()?;
    let name = Path::new(&arg0).file_name()?.to_str()?;
    if name != "laravel" {
        return None;
    }
    Some(run())
}

fn run() -> ExitCode {
    let dirs = match ActivePaths::new().resolve() {
        Ok(d) => d,
        Err(e) => return fail(format!("cannot resolve kaarrot directories: {e}")),
    };

    let Some((php_bin, _minor)) = resolve_default_php(&dirs) else {
        return fail(crate::base::shim::no_default_php_message(&dirs));
    };

    let installer = dirs
        .data
        .join("tools")
        .join("laravel")
        .join("bin")
        .join("laravel");
    if !installer.is_file() {
        return fail(
            "the Laravel installer is not installed — install it from the Tooling page \
             (or run `kaarrot install tool laravel`)"
                .to_owned(),
        );
    }

    let err = Command::new(&php_bin)
        .arg(&installer)
        .args(std::env::args_os().skip(1))
        .exec();
    if err.kind() == std::io::ErrorKind::NotFound {
        return fail(format!(
            "PHP binary not found at {} ({err}) — reinstall with `kaarrot install php`",
            php_bin.display()
        ));
    }
    fail(format!("failed to exec {}: {err}", php_bin.display()))
}
