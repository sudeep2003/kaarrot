use std::ffi::OsString;
use std::io::Write as _;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use kaarrot_core::domain::{php_settings, PhpVersion};
use kaarrot_platform::{ActivePaths, Paths, PlatformDirs};

use crate::base::shim::{cli_binary, fail, resolve_default_php};

enum CoverSpec {
    Default,
    Version(u8, u8),
}

#[must_use]
pub fn dispatch() -> Option<ExitCode> {
    let arg0 = std::env::args_os().next()?;
    let name = Path::new(&arg0).file_name()?.to_str()?;
    let spec = parse_cover_name(name)?;
    let forward: Vec<OsString> = std::env::args_os().skip(1).collect();
    Some(run(&spec, &forward))
}

#[must_use]
pub fn run_coverage(args: &[OsString]) -> ExitCode {
    run(&CoverSpec::Default, args)
}

fn parse_cover_name(name: &str) -> Option<CoverSpec> {
    let rest = name.strip_prefix("php")?;
    let rest = rest.strip_suffix("cover")?;
    if rest.is_empty() {
        return Some(CoverSpec::Default);
    }
    let (maj, min) = rest.split_once('.')?;
    if maj.is_empty() || min.is_empty() {
        return None;
    }
    let major: u8 = maj.parse().ok()?;
    let minor: u8 = min.parse().ok()?;
    Some(CoverSpec::Version(major, minor))
}

fn run(spec: &CoverSpec, forward: &[OsString]) -> ExitCode {
    let dirs = match ActivePaths::new().resolve() {
        Ok(d) => d,
        Err(e) => return fail(format!("cannot resolve kaarrot directories: {e}")),
    };
    let (php_bin, minor) = match resolve_target(&dirs, spec) {
        Ok(t) => t,
        Err(msg) => return fail(msg),
    };
    let cover_ini_path = match prepare_cover_ini(&dirs, &minor) {
        Ok(p) => p,
        Err(msg) => return fail(msg),
    };

    let err = Command::new(&php_bin)
        .env("PHPRC", &cover_ini_path)
        .env("KAARROT_COVER", "1")
        .args(forward)
        .exec();
    if err.kind() == std::io::ErrorKind::NotFound {
        return fail(format!(
            "PHP binary not found at {} ({err}) — reinstall with `kaarrot install php {minor}`",
            php_bin.display()
        ));
    }
    fail(format!("failed to exec {}: {err}", php_bin.display()))
}

pub(crate) fn prepare_cover_ini(dirs: &PlatformDirs, minor: &str) -> Result<PathBuf, String> {
    let ext_dir = dirs.data.join("php-ext").join(format!("php-{minor}"));
    let pcov = ext_dir.join("pcov.so");
    if !pcov.is_file() {
        return Err(if crate::base::shim::minor_is_legacy(minor) {
            format!(
                "pcov is not built for out-of-support legacy PHP {minor} (< 8.2), so coverage is \
                 never available there"
            )
        } else {
            format!(
                "pcov not installed for PHP {minor} — reinstall PHP or wait for the background fetch"
            )
        });
    }

    let base = match crate::base::shim::cli_phprc(dirs, minor) {
        Some(ini) => match std::fs::read_to_string(&ini) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(format!("cannot read Kaarrot's CLI php.ini: {e}")),
        },
        None => String::new(),
    };
    let Some(cover_ini) = php_settings::render_cover_ini(&base, &pcov) else {
        return Err(format!(
            "cannot enable pcov: {} isn't safe to use as an ini value (no control characters, `;`, or `#`, and it must be valid UTF-8) - move Kaarrot's data directory to a path without those",
            pcov.display()
        ));
    };
    let cover_ini_path = ext_dir.join("cover.ini");
    if let Err(e) = atomic_write(&cover_ini_path, cover_ini.as_bytes()) {
        return Err(format!("cannot write {}: {e}", cover_ini_path.display()));
    }
    Ok(cover_ini_path)
}

fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let parent = path.parent().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "path has no parent")
    })?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    tmp.write_all(bytes)?;
    tmp.flush()?;
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

fn resolve_target(dirs: &PlatformDirs, spec: &CoverSpec) -> Result<(PathBuf, String), String> {
    match spec {
        CoverSpec::Version(maj, min) => {
            if PhpVersion::new(*maj, *min).is_legacy() {
                return Err(format!(
                    "code coverage is not available for PHP {maj}.{min}: pcov is not built for \
                     out-of-support legacy versions (< 8.2). Use a supported PHP version."
                ));
            }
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
        CoverSpec::Default => {
            resolve_default_php(dirs).ok_or_else(|| crate::base::shim::no_default_php_message(dirs))
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn parses_default_and_versioned_cover_names() {
        assert!(matches!(
            parse_cover_name("phpcover"),
            Some(CoverSpec::Default)
        ));
        assert!(matches!(
            parse_cover_name("php8.4cover"),
            Some(CoverSpec::Version(8, 4))
        ));
    }

    #[test]
    fn ignores_non_cover_names() {
        assert!(parse_cover_name("php").is_none());
        assert!(parse_cover_name("php8.4").is_none());
        assert!(parse_cover_name("phpunit").is_none());
        assert!(parse_cover_name("php8.cover").is_none());
        assert!(parse_cover_name("phpx.4cover").is_none());
    }

    fn dirs_at(tmp: &Path) -> PlatformDirs {
        PlatformDirs {
            config: tmp.join("c"),
            data: tmp.join("d"),
            state: tmp.join("s"),
            cache: tmp.join("ca"),
            runtime: tmp.join("r"),
        }
    }

    #[test]
    fn missing_pcov_message_distinguishes_legacy_from_not_yet_fetched() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = dirs_at(tmp.path());

        let legacy = prepare_cover_ini(&dirs, "8.1").unwrap_err();
        assert!(legacy.contains("legacy"), "got {legacy}");
        assert!(
            !legacy.contains("background fetch"),
            "legacy must not promise a fetch, got {legacy}"
        );

        let supported = prepare_cover_ini(&dirs, "8.4").unwrap_err();
        assert!(supported.contains("background fetch"), "got {supported}");
    }

    #[test]
    fn resolve_target_rejects_legacy_before_checking_install() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = dirs_at(tmp.path());
        match resolve_target(&dirs, &CoverSpec::Version(7, 4)) {
            Err(msg) => {
                assert!(msg.contains("pcov"), "got {msg}");
                assert!(msg.contains("legacy"), "got {msg}");
            }
            Ok(_) => panic!("expected legacy rejection"),
        }
    }
}
