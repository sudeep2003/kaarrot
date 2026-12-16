use std::fmt;
use std::net::SocketAddr;
use std::path::PathBuf;

#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Backend {
    PhpFpm {
        socket: PathBuf,
    },
    PhpFpmTcp {
        addr: SocketAddr,
    },
    FrankenPhp {
        addr: SocketAddr,
    },
}

impl fmt::Display for Backend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PhpFpm { socket } => write!(f, "fpm-unix:{}", socket.display()),
            Self::PhpFpmTcp { addr } => write!(f, "fpm-tcp:{addr}"),
            Self::FrankenPhp { addr } => write!(f, "franken:{addr}"),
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
    fn display_per_variant() {
        let unix = Backend::PhpFpm {
            socket: PathBuf::from("/run/fpm.sock"),
        };
        assert_eq!(unix.to_string(), "fpm-unix:/run/fpm.sock");

        let tcp = Backend::PhpFpmTcp {
            addr: "127.0.0.1:9000".parse().unwrap(),
        };
        assert_eq!(tcp.to_string(), "fpm-tcp:127.0.0.1:9000");

        let franken = Backend::FrankenPhp {
            addr: "127.0.0.1:8080".parse().unwrap(),
        };
        assert_eq!(franken.to_string(), "franken:127.0.0.1:8080");
    }
}
