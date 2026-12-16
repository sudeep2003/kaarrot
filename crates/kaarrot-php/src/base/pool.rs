use std::path::PathBuf;

use kaarrot_core::domain::PhpVersion;
use kaarrot_platform::PlatformDirs;

use crate::base::listen::Listen;

#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolConfig {
    pub version: PhpVersion,
    pub listen: Listen,
    pub pid_file: PathBuf,
    pub error_log: PathBuf,
    pub config_path: PathBuf,
    pub pm: ProcessManagerMode,
    pub max_children: u32,
    pub ini: Vec<(String, String)>,
    pub directives: Vec<(String, String)>,
    pub extension: Option<PathBuf>,
    pub ini_defines: Vec<(String, String)>,
    pub user_extensions: Vec<ExtLoad>,
    pub ca_bundle: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtLoad {
    pub path: PathBuf,
    pub zend: bool,
}

#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessManagerMode {
    Static,
    Dynamic,
    OnDemand,
}

impl PoolConfig {
    #[must_use]
    pub fn dev_defaults(
        version: PhpVersion,
        listen: Listen,
        dirs: &PlatformDirs,
        instance_id: u32,
    ) -> Self {
        Self {
            version,
            listen,
            pid_file: dirs.state.join(format!("fpm-{version}-{instance_id}.pid")),
            error_log: dirs.state.join(format!("fpm-{version}-{instance_id}.log")),
            config_path: dirs
                .config
                .join(format!("php-fpm-{version}-{instance_id}.conf")),
            pm: ProcessManagerMode::OnDemand,
            max_children: kaarrot_core::domain::php_pool::DEFAULT_MAX_CHILDREN,
            ini: Vec::new(),
            directives: Vec::new(),
            extension: None,
            ini_defines: Vec::new(),
            user_extensions: Vec::new(),
            ca_bundle: None,
        }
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

    #[test]
    fn dev_defaults_embeds_version_and_instance() {
        let dirs = PlatformDirs {
            config: PathBuf::from("/cfg"),
            data: PathBuf::from("/data"),
            state: PathBuf::from("/state"),
            cache: PathBuf::from("/cache"),
            runtime: PathBuf::from("/run"),
        };
        let v = PhpVersion::new(8, 3);
        let listen = Listen::UnixSocket(PathBuf::from("/run/x.sock"));
        let cfg = PoolConfig::dev_defaults(v, listen, &dirs, 4242);
        assert_eq!(cfg.pid_file, PathBuf::from("/state/fpm-8.3-4242.pid"));
        assert_eq!(cfg.error_log, PathBuf::from("/state/fpm-8.3-4242.log"));
        assert_eq!(cfg.config_path, PathBuf::from("/cfg/php-fpm-8.3-4242.conf"));
        assert_eq!(cfg.pm, ProcessManagerMode::OnDemand);
        assert_eq!(cfg.max_children, 16);
    }
}
