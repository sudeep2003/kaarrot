use std::path::{Path, PathBuf};
use std::process::ExitCode;

use kaarrot_core::domain::PhpVersion;
use kaarrot_platform::PlatformDirs;

pub(crate) fn minor_is_legacy(minor: &str) -> bool {
    minor.parse::<PhpVersion>().is_ok_and(PhpVersion::is_legacy)
}

#[must_use]
pub(crate) fn cli_binary(dirs: &PlatformDirs, minor: &str) -> PathBuf {
    dirs.data
        .join("php")
        .join(format!("php-{minor}"))
        .join("bin")
        .join("php")
}

#[must_use]
pub(crate) fn default_from_shim(dirs: &PlatformDirs) -> Option<(PathBuf, String)> {
    let target = std::fs::read_link(dirs.data.join("bin").join("php")).ok()?;
    let minor = minor_from_php_path(&target)?;
    if minor_is_legacy(&minor) {
        return None;
    }
    let php = cli_binary(dirs, &minor);
    php.is_file().then_some((php, minor))
}

#[must_use]
pub(crate) fn default_from_config(dirs: &PlatformDirs) -> Option<(PathBuf, String)> {
    let cfg = kaarrot_config::Config::load(&dirs.config.join("kaarrot.toml")).ok()?;
    let v = cfg.php.default;
    if v.is_legacy() {
        return None;
    }
    let minor = format!("{}.{}", v.major, v.minor);
    let php = cli_binary(dirs, &minor);
    php.is_file().then_some((php, minor))
}

#[must_use]
pub(crate) fn composer_phar(dirs: &PlatformDirs) -> PathBuf {
    dirs.data
        .join("tools")
        .join("composer")
        .join("composer.phar")
}

#[must_use]
pub(crate) fn composer_missing_message() -> String {
    "Composer is not installed — install it from the Tooling page \
     (or run `kaarrot install tool composer`)"
        .to_owned()
}

#[must_use]
pub(crate) fn cli_ini_path(dirs: &PlatformDirs, minor: &str) -> PathBuf {
    dirs.data.join(format!("php-cli-{minor}.ini"))
}

#[must_use]
pub(crate) fn cli_phprc(dirs: &PlatformDirs, minor: &str) -> Option<PathBuf> {
    let per_version = cli_ini_path(dirs, minor);
    if per_version.is_file() {
        return Some(per_version);
    }
    let base = dirs.data.join("php-cli.ini");
    base.is_file().then_some(base)
}

#[must_use]
pub(crate) fn minor_from_php_path(p: &Path) -> Option<String> {
    p.components().find_map(|c| {
        let rest = c.as_os_str().to_str()?.strip_prefix("php-")?;
        let (maj, min) = rest.split_once('.')?;
        let ok = !maj.is_empty()
            && !min.is_empty()
            && maj.bytes().all(|b| b.is_ascii_digit())
            && min.bytes().all(|b| b.is_ascii_digit());
        ok.then(|| rest.to_owned())
    })
}

#[must_use]
pub(crate) fn any_installed(dirs: &PlatformDirs) -> bool {
    let root = dirs.data.join("php");
    let Ok(entries) = std::fs::read_dir(&root) else {
        return false;
    };
    for entry in entries.flatten() {
        let fname = entry.file_name();
        let Some(name) = fname.to_str() else { continue };
        let Some(rest) = name.strip_prefix("php-") else {
            continue;
        };
        if cli_binary(dirs, rest).is_file() {
            return true;
        }
    }
    false
}

#[must_use]
pub(crate) fn no_default_php_message(dirs: &PlatformDirs) -> String {
    if any_installed(dirs) {
        "No supported default PHP version. Legacy versions (7.4 / 8.0 / 8.1) can't be the \
         default - install a supported version (e.g. `kaarrot install php 8.4`), or invoke a \
         legacy version explicitly, e.g. `php7.4`."
            .to_owned()
    } else {
        "no PHP installed - run `kaarrot install php <version>`".to_owned()
    }
}

#[must_use]
pub(crate) fn highest_installed(dirs: &PlatformDirs) -> Option<(PathBuf, String)> {
    let root = dirs.data.join("php");
    let mut best: Option<(u8, u8)> = None;
    for entry in std::fs::read_dir(&root).ok()?.flatten() {
        let fname = entry.file_name();
        let Some(name) = fname.to_str() else { continue };
        let Some(rest) = name.strip_prefix("php-") else {
            continue;
        };
        let Some((maj, min)) = rest.split_once('.') else {
            continue;
        };
        let (Ok(maj), Ok(min)) = (maj.parse::<u8>(), min.parse::<u8>()) else {
            continue;
        };
        if PhpVersion::new(maj, min).is_legacy() {
            continue;
        }
        if !cli_binary(dirs, rest).is_file() {
            continue;
        }
        if best.map_or(true, |b| (maj, min) > b) {
            best = Some((maj, min));
        }
    }
    let (maj, min) = best?;
    let minor = format!("{maj}.{min}");
    Some((cli_binary(dirs, &minor), minor))
}

#[must_use]
pub(crate) fn resolve_default_php(dirs: &PlatformDirs) -> Option<(PathBuf, String)> {
    default_from_config(dirs)
        .or_else(|| default_from_shim(dirs))
        .or_else(|| highest_installed(dirs))
}

pub(crate) fn fail(msg: String) -> ExitCode {
    eprintln!("kaarrot: {msg}");
    ExitCode::FAILURE
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn dirs_at(tmp: &Path) -> PlatformDirs {
        PlatformDirs {
            config: tmp.join("c"),
            data: tmp.join("d"),
            state: tmp.join("s"),
            cache: tmp.join("ca"),
            runtime: tmp.join("r"),
        }
    }

    fn fake_cli(dirs: &PlatformDirs, minor: &str) {
        let base = dirs
            .data
            .join("php")
            .join(format!("php-{minor}"))
            .join("bin");
        std::fs::create_dir_all(&base).unwrap();
        std::fs::write(base.join("php"), b"x").unwrap();
    }

    #[test]
    fn highest_installed_skips_legacy_versions() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = dirs_at(tmp.path());
        fake_cli(&dirs, "8.0");
        fake_cli(&dirs, "8.2");
        assert_eq!(
            highest_installed(&dirs).map(|(_, m)| m),
            Some("8.2".to_owned()),
            "legacy 8.0 is skipped; 8.2 wins"
        );
    }

    #[test]
    fn highest_installed_none_when_only_legacy() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = dirs_at(tmp.path());
        fake_cli(&dirs, "7.4");
        assert_eq!(highest_installed(&dirs), None);
        assert!(any_installed(&dirs), "7.4 is still installed");
    }

    #[test]
    fn no_default_message_distinguishes_legacy_only_from_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = dirs_at(tmp.path());
        std::fs::create_dir_all(dirs.data.join("php")).unwrap();
        assert!(no_default_php_message(&dirs).contains("no PHP installed"));
        fake_cli(&dirs, "7.4");
        let msg = no_default_php_message(&dirs);
        assert!(msg.contains("supported"));
        assert!(msg.contains("php7.4"));
    }

    #[test]
    fn minor_is_legacy_splits_at_floor() {
        assert!(minor_is_legacy("7.4"));
        assert!(minor_is_legacy("8.1"));
        assert!(!minor_is_legacy("8.2"));
        assert!(!minor_is_legacy("8.5"));
        assert!(!minor_is_legacy("garbage"));
    }

    #[test]
    fn minor_from_php_path_extracts_dotted_minor() {
        assert_eq!(
            minor_from_php_path(Path::new("/d/php/php-8.4/bin/php")).as_deref(),
            Some("8.4")
        );
        assert_eq!(minor_from_php_path(Path::new("/d/bin/php")), None);
    }

    #[test]
    fn cli_phprc_prefers_per_version_then_base_then_none() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = PlatformDirs {
            config: tmp.path().join("c"),
            data: tmp.path().join("d"),
            state: tmp.path().join("s"),
            cache: tmp.path().join("ca"),
            runtime: tmp.path().join("r"),
        };
        std::fs::create_dir_all(&dirs.data).unwrap();

        assert_eq!(cli_phprc(&dirs, "8.4"), None);

        let base = dirs.data.join("php-cli.ini");
        std::fs::write(&base, "; base\n").unwrap();
        assert_eq!(cli_phprc(&dirs, "8.4"), Some(base.clone()));

        let per_version = dirs.data.join("php-cli-8.4.ini");
        std::fs::write(&per_version, "; per-version\n").unwrap();
        assert_eq!(cli_phprc(&dirs, "8.4"), Some(per_version));
    }
}
