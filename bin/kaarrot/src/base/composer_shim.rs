use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, ExitCode};

use kaarrot_platform::{ActivePaths, Paths};

use crate::base::shim::{fail, resolve_default_php};

#[must_use]
pub fn dispatch() -> Option<ExitCode> {
    let arg0 = std::env::args_os().next()?;
    let name = Path::new(&arg0).file_name()?.to_str()?;
    if name != "composer" {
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

    let phar = crate::base::shim::composer_phar(&dirs);
    if !phar.is_file() {
        return fail(crate::base::shim::composer_missing_message());
    }

    let err = Command::new(&php_bin)
        .arg(&phar)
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

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn dispatch_ignores_non_composer_argv0() {
        assert_eq!(Path::new("/x/composer").file_name().unwrap(), "composer");
        assert_ne!(Path::new("/x/composer2").file_name().unwrap(), "composer");
    }
}
