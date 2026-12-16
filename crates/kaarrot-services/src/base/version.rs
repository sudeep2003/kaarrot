use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;

use kaarrot_platform::PlatformDirs;

use crate::base::error::ServiceError;
use crate::base::service::{DatadirScope, ServiceRegistry};

pub const VERSION_MARKER: &str = ".kaarrot-version";

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ServiceVersion(String);

impl Ord for ServiceVersion {
    fn cmp(&self, other: &Self) -> Ordering {
        compare_version_labels(&self.0, &other.0).then_with(|| self.0.cmp(&other.0))
    }
}

impl PartialOrd for ServiceVersion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn compare_version_labels(a: &str, b: &str) -> Ordering {
    let mut a_parts = a.split('.');
    let mut b_parts = b.split('.');
    loop {
        match (a_parts.next(), b_parts.next()) {
            (None, None) => return Ordering::Equal,
            (a_comp, b_comp) => {
                let ord = compare_component(a_comp.unwrap_or("0"), b_comp.unwrap_or("0"));
                if ord != Ordering::Equal {
                    return ord;
                }
            }
        }
    }
}

fn compare_component(a: &str, b: &str) -> Ordering {
    let (a_num, a_rest) = split_numeric_prefix(a);
    let (b_num, b_rest) = split_numeric_prefix(b);
    a_num
        .cmp(&b_num)
        .then_with(|| compare_suffix(a_rest, b_rest))
}

fn compare_suffix(a: &str, b: &str) -> Ordering {
    match (a.is_empty(), b.is_empty()) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        (false, false) => a.cmp(b),
    }
}

fn split_numeric_prefix(s: &str) -> (u64, &str) {
    let end = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    let (digits, rest) = s.split_at(end);
    (digits.parse().unwrap_or(0), rest)
}

impl ServiceVersion {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn major(&self) -> &str {
        self.0.split(['.', '-']).next().unwrap_or(&self.0)
    }

    #[must_use]
    pub fn has_variant(&self) -> bool {
        self.0.contains('-')
    }

    fn is_valid(s: &str) -> bool {
        s.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    }
}

impl FromStr for ServiceVersion {
    type Err = ServiceError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if Self::is_valid(s) {
            Ok(ServiceVersion(s.to_owned()))
        } else {
            Err(ServiceError::UnsupportedPlatform {
                detail: format!("invalid service version label {s:?}"),
            })
        }
    }
}

impl fmt::Display for ServiceVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[must_use]
pub fn services_root(dirs: &PlatformDirs) -> PathBuf {
    dirs.data.join("services")
}

#[must_use]
pub fn service_root(dirs: &PlatformDirs, service_id: &str) -> PathBuf {
    services_root(dirs).join(service_id)
}

#[must_use]
pub fn install_dir(dirs: &PlatformDirs, service_id: &str, version: &ServiceVersion) -> PathBuf {
    service_root(dirs, service_id).join(version.as_str())
}

#[must_use]
pub fn server_path(
    dirs: &PlatformDirs,
    service_id: &str,
    server_binary: &str,
    version: &ServiceVersion,
) -> PathBuf {
    install_dir(dirs, service_id, version)
        .join("bin")
        .join(server_binary)
}

#[must_use]
pub fn datadir(
    dirs: &PlatformDirs,
    service_id: &str,
    scope: DatadirScope,
    version: &ServiceVersion,
) -> PathBuf {
    let root = service_root(dirs, service_id);
    match scope {
        DatadirScope::Shared => root.join("data"),
        DatadirScope::Major => root.join(format!("data-{}", version.major())),
        DatadirScope::Version => root.join(format!("data-{}", version.as_str())),
    }
}

#[must_use]
pub fn config_path(dirs: &PlatformDirs, service_id: &str) -> PathBuf {
    dirs.state
        .join("services")
        .join(service_id)
        .join(format!("{service_id}.conf"))
}

#[must_use]
pub fn confd_dir(dirs: &PlatformDirs, service_id: &str) -> PathBuf {
    dirs.state.join("services").join(service_id).join("conf.d")
}

#[must_use]
pub fn managed_override_path(dirs: &PlatformDirs, service_id: &str, ext: &str) -> PathBuf {
    confd_dir(dirs, service_id).join(format!("10-kaarrot.{ext}"))
}

#[must_use]
pub fn local_override_path(dirs: &PlatformDirs, service_id: &str, ext: &str) -> PathBuf {
    confd_dir(dirs, service_id).join(format!("50-local.{ext}"))
}

#[must_use]
pub fn init_file_path(dirs: &PlatformDirs, service_id: &str) -> PathBuf {
    dirs.state
        .join("services")
        .join(service_id)
        .join(format!("{service_id}-init.sql"))
}

#[must_use]
pub fn log_path(dirs: &PlatformDirs, service_id: &str) -> PathBuf {
    dirs.state
        .join("services")
        .join(service_id)
        .join(format!("{service_id}.log"))
}

#[must_use]
pub fn instance_log_path(dirs: &PlatformDirs, wire_id: &str) -> PathBuf {
    match wire_id.split_once(':') {
        Some((ty, site)) => dirs
            .state
            .join("services")
            .join(ty)
            .join(format!("{site}.log")),
        None => log_path(dirs, wire_id),
    }
}

#[must_use]
pub fn socket_path(dirs: &PlatformDirs, service_id: &str) -> PathBuf {
    dirs.runtime
        .join("services")
        .join(service_id)
        .join(format!("{service_id}.sock"))
}

pub fn discover_installed(
    dirs: &PlatformDirs,
    registry: &ServiceRegistry,
) -> Result<BTreeMap<String, Vec<ServiceVersion>>, ServiceError> {
    let mut out: BTreeMap<String, Vec<ServiceVersion>> = BTreeMap::new();
    for def in registry.iter() {
        if !def.requires_version() {
            continue;
        }
        let Some(server_binary) = def.server_binary() else {
            continue;
        };
        let id = def.id();
        let root = service_root(dirs, id);
        let entries = match std::fs::read_dir(&root) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(source) => return Err(ServiceError::DiscoveryIo { dir: root, source }),
        };
        let mut versions = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|source| ServiceError::DiscoveryIo {
                dir: root.clone(),
                source,
            })?;
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let Ok(version) = ServiceVersion::from_str(&name) else {
                continue;
            };
            if server_path(dirs, id, server_binary, &version).is_file() {
                versions.push(version);
            }
        }
        if !versions.is_empty() {
            versions.sort();
            out.insert(id.to_owned(), versions);
        }
    }
    Ok(out)
}

#[must_use]
pub fn installed_marker(
    dirs: &PlatformDirs,
    service_id: &str,
    version: &ServiceVersion,
) -> Option<String> {
    let marker = install_dir(dirs, service_id, version).join(VERSION_MARKER);
    let v = std::fs::read_to_string(marker).ok()?;
    let v = v.trim().to_owned();
    if v.is_empty() {
        None
    } else {
        Some(v)
    }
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

    fn dirs_in(tmp: &std::path::Path) -> PlatformDirs {
        PlatformDirs {
            config: tmp.join("c"),
            data: tmp.join("d"),
            state: tmp.join("s"),
            cache: tmp.join("ca"),
            runtime: tmp.join("r"),
        }
    }

    #[test]
    fn version_validation() {
        assert!(ServiceVersion::from_str("8").is_ok());
        assert!(ServiceVersion::from_str("8.4").is_ok());
        assert!(ServiceVersion::from_str("16-beta_1").is_ok());
        assert!(ServiceVersion::from_str("").is_err());
        assert!(ServiceVersion::from_str("..").is_err());
        assert!(ServiceVersion::from_str("a/b").is_err());
        assert!(ServiceVersion::from_str("a b").is_err());
        assert!(ServiceVersion::from_str("-full").is_err());
        assert!(ServiceVersion::from_str(".17").is_err());
    }

    #[test]
    fn ordering_is_numeric_not_lexicographic() {
        let v = |s: &str| ServiceVersion::from_str(s).unwrap();

        assert!(v("10.11") > v("8.4"));
        assert!(v("16") > v("9"));
        assert!(v("8.4") > v("8.0"));
        assert!(v("11.4") > v("10.11"));
        assert_eq!(v("8").cmp(&v("8.0")), Ordering::Less);
        assert!(v("8.0") > v("8"));
    }

    #[test]
    fn plain_build_outranks_suffixed_at_same_number() {
        let v = |s: &str| ServiceVersion::from_str(s).unwrap();

        assert!(v("16.10") > v("16.10-full"));
        assert!(v("16.10") > v("16.10-slim"));
        assert!(v("16.11") > v("16.10-full"));
        assert!(v("16.10-full") > v("16.10-alpha"));

        let mut vs: Vec<ServiceVersion> = ["16.10-full", "16.10", "16.9"]
            .iter()
            .map(|s| v(s))
            .collect();
        vs.sort();
        assert_eq!(vs.last().map(ServiceVersion::as_str), Some("16.10"));
    }

    #[test]
    fn sort_puts_newest_last() {
        let mut vs: Vec<ServiceVersion> = ["8.4", "10.11", "10.5", "11.4"]
            .iter()
            .map(|s| ServiceVersion::from_str(s).unwrap())
            .collect();
        vs.sort();
        let labels: Vec<&str> = vs.iter().map(ServiceVersion::as_str).collect();
        assert_eq!(labels, ["8.4", "10.5", "10.11", "11.4"]);
        assert_eq!(vs.last().map(ServiceVersion::as_str), Some("11.4"));
    }

    #[test]
    fn major_component() {
        assert_eq!(ServiceVersion::from_str("8").unwrap().major(), "8");
        assert_eq!(ServiceVersion::from_str("8.4.1").unwrap().major(), "8");
        assert_eq!(ServiceVersion::from_str("16").unwrap().major(), "16");
    }

    #[test]
    fn major_ignores_variant_suffix() {
        assert_eq!(ServiceVersion::from_str("17-full").unwrap().major(), "17");
        assert_eq!(
            ServiceVersion::from_str("17.10-full").unwrap().major(),
            "17"
        );
        assert_eq!(ServiceVersion::from_str("17-foo").unwrap().major(), "17");
    }

    #[test]
    fn has_variant_keys_on_a_hyphen() {
        assert!(ServiceVersion::from_str("17-full").unwrap().has_variant());
        assert!(ServiceVersion::from_str("16.10-full")
            .unwrap()
            .has_variant());
        assert!(!ServiceVersion::from_str("17").unwrap().has_variant());
        assert!(!ServiceVersion::from_str("8.4").unwrap().has_variant());
        assert!(!ServiceVersion::from_str("full").unwrap().has_variant());
    }

    #[test]
    fn datadir_pins_postgres_to_major_only() {
        let dirs = dirs_in(std::path::Path::new("/tmp/x"));
        let v = ServiceVersion::from_str("16.2").unwrap();
        assert_eq!(
            datadir(&dirs, "postgres", DatadirScope::Major, &v),
            PathBuf::from("/tmp/x/d/services/postgres/data-16")
        );
        let v8 = ServiceVersion::from_str("8.4").unwrap();
        assert_eq!(
            datadir(&dirs, "mysql", DatadirScope::Shared, &v8),
            PathBuf::from("/tmp/x/d/services/mysql/data")
        );
        assert_eq!(
            datadir(&dirs, "meilisearch", DatadirScope::Version, &v),
            PathBuf::from("/tmp/x/d/services/meilisearch/data-16.2")
        );
    }

    #[test]
    fn datadir_is_shared_across_base_and_variant() {
        let dirs = dirs_in(std::path::Path::new("/tmp/x"));
        let shared = PathBuf::from("/tmp/x/d/services/postgres/data-17");
        for label in ["17", "17.10", "17.10-full", "17-full"] {
            let v = ServiceVersion::from_str(label).unwrap();
            assert_eq!(
                datadir(&dirs, "postgres", DatadirScope::Major, &v),
                shared,
                "label {label}"
            );
        }
    }

    #[test]
    fn server_path_layout() {
        let dirs = dirs_in(std::path::Path::new("/tmp/x"));
        let v = ServiceVersion::from_str("8").unwrap();
        assert_eq!(
            server_path(&dirs, "redis", "valkey-server", &v),
            PathBuf::from("/tmp/x/d/services/redis/8/bin/valkey-server")
        );
    }

    #[test]
    fn override_sidecar_path_layout() {
        let dirs = dirs_in(std::path::Path::new("/tmp/x"));
        assert_eq!(
            confd_dir(&dirs, "mysql"),
            PathBuf::from("/tmp/x/s/services/mysql/conf.d")
        );
        assert_eq!(
            managed_override_path(&dirs, "mysql", "cnf"),
            PathBuf::from("/tmp/x/s/services/mysql/conf.d/10-kaarrot.cnf")
        );
        assert_eq!(
            local_override_path(&dirs, "mysql", "cnf"),
            PathBuf::from("/tmp/x/s/services/mysql/conf.d/50-local.cnf")
        );
        assert_eq!(
            managed_override_path(&dirs, "redis", "conf"),
            PathBuf::from("/tmp/x/s/services/redis/conf.d/10-kaarrot.conf")
        );
        assert_eq!(
            local_override_path(&dirs, "postgres", "conf"),
            PathBuf::from("/tmp/x/s/services/postgres/conf.d/50-local.conf")
        );
    }

    #[test]
    fn sidecar_sits_beside_the_config_and_sorts_before_the_local_file() {
        let dirs = dirs_in(std::path::Path::new("/tmp/x"));
        assert_eq!(
            confd_dir(&dirs, "mysql").parent(),
            config_path(&dirs, "mysql").parent()
        );
        assert!(
            managed_override_path(&dirs, "mysql", "cnf")
                < local_override_path(&dirs, "mysql", "cnf")
        );
    }

    #[test]
    fn discover_finds_installed_versions_only() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = dirs_in(tmp.path());
        let reg = ServiceRegistry::builtin();
        let v = ServiceVersion::from_str("8").unwrap();

        assert!(discover_installed(&dirs, &reg).unwrap().is_empty());

        std::fs::create_dir_all(install_dir(&dirs, "redis", &v).join("bin")).unwrap();
        assert!(discover_installed(&dirs, &reg).unwrap().is_empty());

        std::fs::write(
            server_path(&dirs, "redis", "valkey-server", &v),
            b"#!/bin/sh\n",
        )
        .unwrap();
        let found = discover_installed(&dirs, &reg).unwrap();
        assert_eq!(found.get("redis"), Some(&vec![v]));
    }
}
