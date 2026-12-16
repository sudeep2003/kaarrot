use std::net::{Ipv4Addr, SocketAddr, UdpSocket};

use crate::osal::PlatformError;

pub trait LanIpProvider {
    fn lan_ipv4(&self) -> Result<Ipv4Addr, PlatformError>;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct ActiveLanIpProvider;

impl ActiveLanIpProvider {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

const PROBE_TARGET: SocketAddr =
    SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)), 1);

impl LanIpProvider for ActiveLanIpProvider {
    fn lan_ipv4(&self) -> Result<Ipv4Addr, PlatformError> {
        let socket = UdpSocket::bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0)))
            .map_err(|source| PlatformError::LanIpDiscovery { source })?;
        socket
            .connect(PROBE_TARGET)
            .map_err(|source| PlatformError::LanIpDiscovery { source })?;
        let local = socket
            .local_addr()
            .map_err(|source| PlatformError::LanIpDiscovery { source })?;
        match local.ip() {
            std::net::IpAddr::V4(v4) if !v4.is_unspecified() && !v4.is_loopback() => Ok(v4),
            _ => Err(PlatformError::LanIpDiscovery {
                source: std::io::Error::new(
                    std::io::ErrorKind::AddrNotAvailable,
                    "no routable LAN IPv4",
                ),
            }),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct FakeLanIpProvider {
    pub ip: Option<Ipv4Addr>,
}

impl FakeLanIpProvider {
    #[must_use]
    pub const fn new(ip: Ipv4Addr) -> Self {
        Self { ip: Some(ip) }
    }

    #[must_use]
    pub const fn failing() -> Self {
        Self { ip: None }
    }
}

impl LanIpProvider for FakeLanIpProvider {
    fn lan_ipv4(&self) -> Result<Ipv4Addr, PlatformError> {
        self.ip.ok_or_else(|| PlatformError::LanIpDiscovery {
            source: std::io::Error::new(std::io::ErrorKind::AddrNotAvailable, "fake failure"),
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn fake_returns_configured_ip() {
        let p = FakeLanIpProvider::new(Ipv4Addr::new(192, 168, 1, 42));
        assert_eq!(p.lan_ipv4().unwrap(), Ipv4Addr::new(192, 168, 1, 42));
    }

    #[test]
    fn fake_failing_yields_discovery_error() {
        let p = FakeLanIpProvider::failing();
        assert!(matches!(
            p.lan_ipv4(),
            Err(PlatformError::LanIpDiscovery { .. })
        ));
    }

    #[test]
    fn active_returns_non_loopback_or_fails_closed() {
        match ActiveLanIpProvider::new().lan_ipv4() {
            Ok(ip) => {
                assert!(!ip.is_loopback());
                assert!(!ip.is_unspecified());
            }
            Err(PlatformError::LanIpDiscovery { .. }) => {}
            Err(other) => panic!("unexpected error: {other}"),
        }
    }
}
