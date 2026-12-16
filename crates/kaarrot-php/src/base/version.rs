use std::path::PathBuf;
use std::str::FromStr;

use kaarrot_core::domain::PhpVersion;
use kaarrot_platform::PlatformDirs;

use crate::base::error::PhpError;

#[cfg(unix)]
const FPM_BINARY_PATH: &[&str] = &["sbin", "php-fpm"];
#[cfg(not(unix))]
const FPM_BINARY_PATH: &[&str] = &["php-fpm.exe"];

pub fn discover_bundled(dirs: &PlatformDirs) -> Result<Vec<(PhpVersion, PathBuf)>, PhpError> {
    let root = dirs.data.join("php");
    let entries = match std::fs::read_dir(&root) {
        Ok(it) => it,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => return Err(PhpError::DiscoveryIo { dir: root, source }),
    };

    let mut out: Vec<(PhpVersion, PathBuf)> = Vec::new();
    for entry in entries {
        let Ok(entry) = entry else {
            continue;
        };
        let Some(version) = parse_php_dirname(&entry.file_name().to_string_lossy()) else {
            continue;
        };
        let mut binary = entry.path();
        for segment in FPM_BINARY_PATH {
            binary.push(segment);
        }
        if !binary.exists() {
            continue;
        }
        out.push((version, binary));
    }
    out.sort_by_key(|(v, _)| *v);
    Ok(out)
}

fn parse_php_dirname(name: &str) -> Option<PhpVersion> {
    let rest = name
        .strip_prefix("php-")
        .or_else(|| name.strip_prefix("PHP-"))?;
    PhpVersion::from_str(rest).ok()
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn parse_php_dirname_accepts_canonical_lowercase() {
        assert_eq!(parse_php_dirname("php-8.3"), Some(PhpVersion::new(8, 3)));
    }

    #[test]
    fn parse_php_dirname_accepts_uppercase_prefix() {
        assert_eq!(parse_php_dirname("PHP-7.4"), Some(PhpVersion::new(7, 4)));
    }

    #[test]
    fn parse_php_dirname_rejects_non_matching() {
        assert_eq!(parse_php_dirname("php8.3"), None);
        assert_eq!(parse_php_dirname("notphp"), None);
        assert_eq!(parse_php_dirname("php-system"), None);
    }

    fn make_dirs(tmp: &Path) -> PlatformDirs {
        PlatformDirs {
            config: tmp.join("cfg"),
            data: tmp.to_path_buf(),
            state: tmp.join("state"),
            cache: tmp.join("cache"),
            runtime: tmp.join("run"),
        }
    }

    fn plant_fpm(dirs: &PlatformDirs, version: &str) {
        let mut binary = dirs.data.join("php").join(format!("php-{version}"));
        for segment in FPM_BINARY_PATH {
            binary.push(segment);
        }
        if let Some(parent) = binary.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&binary, b"#!/bin/sh\n").unwrap();
    }

    #[test]
    fn discover_bundled_finds_versions_and_sorts() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = make_dirs(tmp.path());

        plant_fpm(&dirs, "8.3");
        plant_fpm(&dirs, "7.4");

        let bogus = dirs.data.join("php").join("php-bogus");
        std::fs::create_dir_all(bogus).unwrap();
        std::fs::create_dir_all(dirs.data.join("php").join("php-9.0")).unwrap();

        let out = discover_bundled(&dirs).unwrap();
        let versions: Vec<PhpVersion> = out.iter().map(|(v, _)| *v).collect();
        assert_eq!(versions, vec![PhpVersion::new(7, 4), PhpVersion::new(8, 3)]);
    }

    #[test]
    fn discover_bundled_missing_root_returns_empty_ok() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = make_dirs(tmp.path());
        let out = discover_bundled(&dirs).unwrap();
        assert!(out.is_empty());
    }
}
