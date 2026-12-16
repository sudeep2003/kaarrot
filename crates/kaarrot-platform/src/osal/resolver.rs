use std::net::SocketAddr;

use crate::osal::PlatformError;

pub trait ResolverInstaller {
    fn install(&self, tld: &str, addr: SocketAddr) -> Result<(), PlatformError>;

    fn uninstall(&self, tld: &str) -> Result<(), PlatformError>;

    fn is_installed(&self, tld: &str, addr: SocketAddr) -> Result<bool, PlatformError>;
}
