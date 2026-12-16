use std::net::SocketAddr;
use std::path::Path;

use crate::osal::error::ops;
use crate::osal::ide::{DetectedIde, IdeLauncher};
use crate::osal::metrics::SystemMetrics;
use crate::osal::opener::SystemOpener;
use crate::osal::paths::{Paths, PlatformDirs};
use crate::osal::port_binder::{BoundPort, PortBinder, PortPair};
use crate::osal::port_redirect::PortRedirector;
use crate::osal::resolver::ResolverInstaller;
use crate::osal::terminal::TerminalLauncher;
use crate::osal::trust_store::{CaFingerprint, NssOutcome, TrustStore};
use crate::osal::user_path::{UserPath, UserPathValue};
use crate::osal::PlatformError;

#[derive(Debug, Default, Clone, Copy)]
pub struct UnsupportedTerminalLauncher;

impl UnsupportedTerminalLauncher {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl TerminalLauncher for UnsupportedTerminalLauncher {
    fn open_terminal(&self, _: &Path) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported {
            operation: ops::OPEN_TERMINAL,
        })
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct UnsupportedIdeLauncher;

impl UnsupportedIdeLauncher {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl IdeLauncher for UnsupportedIdeLauncher {
    fn detect(&self) -> Vec<DetectedIde> {
        Vec::new()
    }

    fn launch(&self, _: &DetectedIde, _: &Path) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported {
            operation: ops::OPEN_IDE,
        })
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct UnsupportedSystemOpener;

impl UnsupportedSystemOpener {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl SystemOpener for UnsupportedSystemOpener {
    fn open_path(&self, _: &Path) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported {
            operation: ops::OPEN_DEFAULT,
        })
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct UnsupportedPaths;

impl UnsupportedPaths {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl Paths for UnsupportedPaths {
    fn resolve(&self) -> Result<PlatformDirs, PlatformError> {
        Err(PlatformError::Unsupported {
            operation: ops::PATHS_RESOLVE,
        })
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct UnsupportedTrustStore;

impl UnsupportedTrustStore {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl TrustStore for UnsupportedTrustStore {
    fn install_system(&self, _: &str, _: &CaFingerprint) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported {
            operation: ops::INSTALL_CA,
        })
    }

    fn uninstall_system(&self, _: &CaFingerprint) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported {
            operation: ops::UNINSTALL_CA,
        })
    }

    fn is_present_system(&self, _: &CaFingerprint) -> Result<bool, PlatformError> {
        Err(PlatformError::Unsupported {
            operation: ops::IS_PRESENT_SYSTEM,
        })
    }

    fn install_firefox_nss(&self, _: &Path) -> Result<NssOutcome, PlatformError> {
        Err(PlatformError::Unsupported {
            operation: ops::INSTALL_FIREFOX_NSS,
        })
    }

    fn uninstall_firefox_nss(&self) -> Result<NssOutcome, PlatformError> {
        Err(PlatformError::Unsupported {
            operation: ops::UNINSTALL_FIREFOX_NSS,
        })
    }

    fn system_root_bundle(&self) -> Result<Option<String>, PlatformError> {
        Ok(None)
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct UnsupportedResolverInstaller;

impl UnsupportedResolverInstaller {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl ResolverInstaller for UnsupportedResolverInstaller {
    fn install(&self, _: &str, _: SocketAddr) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported {
            operation: ops::INSTALL_RESOLVER,
        })
    }

    fn uninstall(&self, _: &str) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported {
            operation: ops::UNINSTALL_RESOLVER,
        })
    }

    fn is_installed(&self, _: &str, _: SocketAddr) -> Result<bool, PlatformError> {
        Err(PlatformError::Unsupported {
            operation: ops::IS_INSTALLED_RESOLVER,
        })
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct UnsupportedPortBinder;

impl UnsupportedPortBinder {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl PortBinder for UnsupportedPortBinder {
    fn bind(&self, _: u16) -> Result<BoundPort, PlatformError> {
        Err(PlatformError::Unsupported {
            operation: ops::BIND,
        })
    }

    fn bind_pair(&self, _: bool, _: (u16, u16), _: (u16, u16)) -> Result<PortPair, PlatformError> {
        Err(PlatformError::Unsupported {
            operation: ops::BIND_PAIR,
        })
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct UnsupportedSystemMetrics;

impl UnsupportedSystemMetrics {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl SystemMetrics for UnsupportedSystemMetrics {
    fn rss_bytes(&self, _: u32) -> Option<u64> {
        None
    }

    fn load_average(&self) -> Option<[f64; 3]> {
        None
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct UnsupportedPortRedirector;

impl UnsupportedPortRedirector {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl PortRedirector for UnsupportedPortRedirector {
    fn is_active(&self) -> Option<bool> {
        None
    }

    fn foreign_web_listener(&self) -> Option<bool> {
        None
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct UnsupportedUserPath;

impl UnsupportedUserPath {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl UserPath for UnsupportedUserPath {
    fn read(&self) -> Result<Option<UserPathValue>, PlatformError> {
        Err(PlatformError::Unsupported {
            operation: ops::USER_PATH_READ,
        })
    }

    fn write(&self, _: &UserPathValue) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported {
            operation: ops::USER_PATH_WRITE,
        })
    }
}
