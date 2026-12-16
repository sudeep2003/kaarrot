#[cfg(windows)]
use std::net::Ipv4Addr;
#[cfg(windows)]
use std::net::SocketAddr;

use kaarrot_core::domain::PhpVersion;
use kaarrot_platform::{PlatformDirs, PortBinder};

use crate::base::error::PhpError;

pub use crate::base::supervise::Listen;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AllocatedListen {
    pub listen: Listen,
}

impl AllocatedListen {
    pub fn plan(
        version: PhpVersion,
        dirs: &PlatformDirs,
        instance_id: u32,
        binder: &impl PortBinder,
    ) -> Result<Self, PhpError> {
        #[cfg(unix)]
        {
            let _ = binder;
            let path = dirs
                .runtime
                .join(format!("fpm-{version}-{instance_id}.sock"));
            Ok(Self {
                listen: Listen::UnixSocket(path),
            })
        }
        #[cfg(windows)]
        {
            let _ = (version, dirs, instance_id);
            let bound = binder.bind(0).map_err(|source| PhpError::Bind { source })?;
            let port = bound.port().map_err(|source| PhpError::Bind {
                source: kaarrot_platform::PlatformError::Bind { port: 0, source },
            })?;
            drop(bound);
            Ok(Self {
                listen: Listen::TcpLoopback(SocketAddr::new(Ipv4Addr::LOCALHOST.into(), port)),
            })
        }
    }
}

#[cfg(all(test, unix))]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[cfg(unix)]
    #[test]
    fn plan_unix_uses_runtime_dir_and_instance_id() {
        struct StubBinder;
        impl PortBinder for StubBinder {
            fn bind(
                &self,
                _port: u16,
            ) -> Result<kaarrot_platform::BoundPort, kaarrot_platform::PlatformError> {
                panic!("plan() must not call bind() on Unix")
            }
            fn bind_pair(
                &self,
                _: bool,
                _: (u16, u16),
                _: (u16, u16),
            ) -> Result<kaarrot_platform::PortPair, kaarrot_platform::PlatformError> {
                panic!("plan() must not call bind_pair() on Unix")
            }
        }

        let dirs = PlatformDirs {
            config: PathBuf::from("/c"),
            data: PathBuf::from("/d"),
            state: PathBuf::from("/s"),
            cache: PathBuf::from("/cache"),
            runtime: PathBuf::from("/run"),
        };
        let v = PhpVersion::new(8, 3);
        let plan = AllocatedListen::plan(v, &dirs, 4242, &StubBinder).unwrap();
        match plan.listen {
            Listen::UnixSocket(p) => {
                assert_eq!(p, PathBuf::from("/run/fpm-8.3-4242.sock"));
            }
            other @ Listen::TcpLoopback(_) => panic!("expected UnixSocket, got {other:?}"),
        }
    }
}
