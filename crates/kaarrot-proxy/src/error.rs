use std::io;

use thiserror::Error;

use crate::pure::fcgi_codec::FcgiError;

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ProxyError {
    #[error("accept failed: {source}")]
    Accept {
        #[source]
        source: io::Error,
    },

    #[error("backend resolver failed for site {host}: {source}")]
    BackendResolver {
        host: String,
        #[source]
        source: Box<dyn std::error::Error + Send + Sync + 'static>,
    },

    #[error("connect to backend {backend}: {source}")]
    BackendConnect {
        backend: String,
        #[source]
        source: io::Error,
    },

    #[error("backend protocol: {source}")]
    BackendProtocol {
        #[source]
        source: io::Error,
    },

    #[error("upgrade tunnel failed: {source}")]
    Upgrade {
        #[source]
        source: io::Error,
    },

    #[error("FastCGI codec error: {source}")]
    Fcgi {
        #[from]
        source: FcgiError,
    },

    #[error("hyper error: {source}")]
    Hyper {
        #[source]
        source: hyper::Error,
    },

    #[error("TLS error: {source}")]
    Tls {
        #[source]
        source: rustls::Error,
    },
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
        io::Error::from(io::ErrorKind::ConnectionRefused)
    }

    #[test]
    fn display_pins_per_variant() {
        let e = ProxyError::Accept { source: io_err() };
        assert!(e.to_string().contains("accept failed"));

        let e = ProxyError::BackendResolver {
            host: "app.test".into(),
            source: Box::new(io_err()),
        };
        let s = e.to_string();
        assert!(s.contains("backend resolver failed"));
        assert!(s.contains("app.test"));

        let e = ProxyError::BackendConnect {
            backend: "fpm-unix:/x.sock".into(),
            source: io_err(),
        };
        assert!(e.to_string().contains("fpm-unix:/x.sock"));

        let e = ProxyError::BackendProtocol { source: io_err() };
        assert!(e.to_string().contains("backend protocol"));

        let e = ProxyError::Upgrade { source: io_err() };
        assert!(e.to_string().contains("upgrade tunnel"));

        let e = ProxyError::Fcgi {
            source: FcgiError::BadVersion(7),
        };
        let s = e.to_string();
        assert!(s.contains("FastCGI codec error"));
        assert!(s.contains("version 7"));
    }
}
