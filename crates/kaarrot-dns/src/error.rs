use std::net::SocketAddr;

use thiserror::Error;

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum DnsError {
    #[error("bind {proto} {addr}: {source}")]
    Bind {
        proto: BindProto,
        addr: SocketAddr,
        #[source]
        source: std::io::Error,
    },

    #[error(
        "port pair mismatch: udp bound at {udp_addr}, tcp bind failed after {attempts} attempts: {source}"
    )]
    PortPairMismatch {
        udp_addr: SocketAddr,
        attempts: usize,
        #[source]
        source: std::io::Error,
    },

    #[error("hickory server task failed: {source}")]
    ServerTask {
        #[source]
        source: hickory_proto::error::ProtoError,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindProto {
    Udp,
    Tcp,
}

impl std::fmt::Display for BindProto {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Udp => "UDP",
            Self::Tcp => "TCP",
        })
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
    fn bind_proto_display() {
        assert_eq!(BindProto::Udp.to_string(), "UDP");
        assert_eq!(BindProto::Tcp.to_string(), "TCP");
    }

    #[test]
    fn dns_error_display_pins_per_variant() {
        let addr: SocketAddr = "127.0.0.1:5300".parse().unwrap();
        let io = || std::io::Error::from(std::io::ErrorKind::AddrInUse);

        let bind_udp = DnsError::Bind {
            proto: BindProto::Udp,
            addr,
            source: io(),
        };
        let s = bind_udp.to_string();
        assert!(s.contains("UDP"), "got: {s}");
        assert!(s.contains("127.0.0.1:5300"), "got: {s}");

        let bind_tcp = DnsError::Bind {
            proto: BindProto::Tcp,
            addr,
            source: io(),
        };
        assert!(bind_tcp.to_string().contains("TCP"));

        let mismatch = DnsError::PortPairMismatch {
            udp_addr: addr,
            attempts: crate::RETRY_BUDGET,
            source: io(),
        };
        let s = mismatch.to_string();
        assert!(s.contains("port pair mismatch"), "got: {s}");
        assert!(
            s.contains(&crate::RETRY_BUDGET.to_string()),
            "missing attempt count: {s}"
        );

        let proto = hickory_proto::error::ProtoError::from(io());
        let task = DnsError::ServerTask { source: proto };
        assert!(task.to_string().contains("hickory server task failed"));
    }
}
