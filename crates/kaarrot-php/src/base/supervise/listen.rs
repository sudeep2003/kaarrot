use std::fmt;
use std::net::SocketAddr;
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Listen {
    UnixSocket(PathBuf),
    TcpLoopback(SocketAddr),
}

impl fmt::Display for Listen {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnixSocket(p) => f.write_str(&p.display().to_string()),
            Self::TcpLoopback(a) => write!(f, "{a}"),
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
    fn display_unix_socket() {
        let l = Listen::UnixSocket(PathBuf::from("/tmp/fpm-8.3-1234.sock"));
        assert_eq!(l.to_string(), "/tmp/fpm-8.3-1234.sock");
    }

    #[test]
    fn display_tcp_loopback() {
        let l = Listen::TcpLoopback("127.0.0.1:9000".parse().unwrap());
        assert_eq!(l.to_string(), "127.0.0.1:9000");
    }
}
