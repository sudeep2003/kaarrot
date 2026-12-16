use std::io;
use std::path::PathBuf;

use thiserror::Error;

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum DaemonError {
    #[error("config: {0}")]
    Config(#[from] kaarrot_config::ConfigError),
    #[error("core: {0}")]
    Core(#[from] kaarrot_core::domain::DomainError),
    #[error("platform: {0}")]
    Platform(#[from] kaarrot_platform::PlatformError),
    #[error("tls: {0}")]
    Tls(#[from] kaarrot_tls::TlsError),
    #[error("dns: {0}")]
    Dns(#[from] kaarrot_dns::DnsError),
    #[error("proxy: {0}")]
    Proxy(#[from] kaarrot_proxy::ProxyError),

    #[error("client tls: {0}")]
    ClientTls(#[from] rustls::Error),
    #[error("php: {0}")]
    Php(#[from] kaarrot_php::base::PhpError),
    #[error("ipc: {0}")]
    Ipc(#[from] kaarrot_ipc::base::IpcError),
    #[error("another kaarrotd is already running (lock held at {})", path.display())]
    AlreadyRunning {
        path: PathBuf,
    },
    #[error("io at {}: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

#[must_use]
pub fn exit_code(e: &DaemonError) -> u8 {
    match e {
        DaemonError::AlreadyRunning { .. } => 75,
        DaemonError::Config(_) | DaemonError::Core(_) => 78,
        DaemonError::Io { .. } => 74,
        DaemonError::Platform(_) | DaemonError::Tls(_) | DaemonError::ClientTls(_) => 71,
        _ => 70,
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

    fn io_err() -> io::Error {
        io::Error::from(io::ErrorKind::AddrInUse)
    }

    #[test]
    fn exit_codes_pinned() {
        assert_eq!(
            exit_code(&DaemonError::AlreadyRunning {
                path: PathBuf::from("/tmp/x")
            }),
            75
        );
        assert_eq!(
            exit_code(&DaemonError::Io {
                path: PathBuf::from("/tmp/x"),
                source: io_err(),
            }),
            74
        );
        let cfg_err: kaarrot_config::ConfigError = kaarrot_config::ConfigError::Io {
            path: PathBuf::from("/tmp/x"),
            source: io_err(),
        };
        assert_eq!(exit_code(&DaemonError::from(cfg_err)), 78);
    }

    #[test]
    fn already_running_display_includes_path() {
        let e = DaemonError::AlreadyRunning {
            path: PathBuf::from("/tmp/kaarrot.lock"),
        };
        let s = e.to_string();
        assert!(s.contains("already running"));
        assert!(s.contains("/tmp/kaarrot.lock"));
    }
}
