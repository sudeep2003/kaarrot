use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::ExitCode;

use kaarrot_platform::{ActivePaths, Paths, PlatformDirs};

use crate::base::shim::{cli_binary, cli_phprc, fail, resolve_default_php};

enum CliSpec {
    Default,
    Version(u8, u8),
}

#[must_use]
pub fn dispatch() -> Option<ExitCode> {
    let arg0 = std::env::args_os().next()?;
    let name = Path::new(&arg0).file_name()?.to_str()?;
    let spec = parse_cli_name(name)?;
    Some(run(&spec))
}

fn parse_cli_name(name: &str) -> Option<CliSpec> {
    let rest = name.strip_prefix("php")?;
    if rest.ends_with("cover") {
        return None;
    }
    if rest.is_empty() {
        return Some(CliSpec::Default);
    }
    let (maj, min) = rest.split_once('.')?;
    if maj.is_empty() || min.is_empty() {
        return None;
    }
    let major: u8 = maj.parse().ok()?;
    let minor: u8 = min.parse().ok()?;
    Some(CliSpec::Version(major, minor))
}

fn cover_env_enabled(value: Option<&std::ffi::OsStr>) -> bool {
    value.is_some_and(|v| v == "1")
}

fn run(spec: &CliSpec) -> ExitCode {
    let dirs = match ActivePaths::new().resolve() {
        Ok(d) => d,
        Err(e) => return fail(format!("cannot resolve kaarrot directories: {e}")),
    };
    let (php_bin, minor) = match resolve_target(&dirs, spec) {
        Ok(t) => t,
        Err(msg) => return fail(msg),
    };

    let mut cmd = std::process::Command::new(&php_bin);
    let cover_ini = if cover_env_enabled(std::env::var_os("KAARROT_COVER").as_deref()) {
        match crate::base::cover_shim::prepare_cover_ini(&dirs, &minor) {
            Ok(path) => Some(path),
            Err(msg) => {
                eprintln!("kaarrot: KAARROT_COVER=1 ignored ({msg}); running without coverage");
                None
            }
        }
    } else {
        None
    };
    if let Some(phprc) = cover_ini.or_else(|| cli_phprc(&dirs, &minor)) {
        cmd.env("PHPRC", phprc);
    }
    let err = cmd.args(std::env::args_os().skip(1)).exec();
    if err.kind() == std::io::ErrorKind::NotFound {
        return fail(format!(
            "PHP binary not found at {} ({err}) — reinstall with `kaarrot install php {minor}`",
            php_bin.display()
        ));
    }
    fail(format!("failed to exec {}: {err}", php_bin.display()))
}

fn resolve_target(
    dirs: &PlatformDirs,
    spec: &CliSpec,
) -> Result<(std::path::PathBuf, String), String> {
    match spec {
        CliSpec::Version(maj, min) => {
            let minor = format!("{maj}.{min}");
            let php = cli_binary(dirs, &minor);
            if php.is_file() {
                Ok((php, minor))
            } else {
                Err(format!(
                    "PHP {minor} is not installed — run `kaarrot install php {minor}`"
                ))
            }
        }
        CliSpec::Default => {
            resolve_default_php(dirs).ok_or_else(|| crate::base::shim::no_default_php_message(dirs))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_plain_and_versioned_php_names() {
        assert!(matches!(parse_cli_name("php"), Some(CliSpec::Default)));
        assert!(matches!(
            parse_cli_name("php8.5"),
            Some(CliSpec::Version(8, 5))
        ));
    }

    #[test]
    fn rejects_cover_kaarrot_and_malformed_names() {
        assert!(parse_cli_name("phpcover").is_none());
        assert!(parse_cli_name("php8.5cover").is_none());
        assert!(parse_cli_name("kaarrot").is_none());
        assert!(parse_cli_name("composer").is_none());
        assert!(parse_cli_name("php8").is_none());
        assert!(parse_cli_name("php8.").is_none());
        assert!(parse_cli_name("php.5").is_none());
    }

    #[test]
    fn cover_env_enabled_only_for_exactly_one() {
        for (value, want) in [
            (None, false),
            (Some(""), false),
            (Some("0"), false),
            (Some("true"), false),
            (Some("1 "), false),
            (Some("1"), true),
        ] {
            let got = cover_env_enabled(value.map(std::ffi::OsStr::new));
            assert_eq!(got, want, "KAARROT_COVER={value:?}");
        }
    }
}
