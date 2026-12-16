use std::io;
use std::path::PathBuf;

use kaarrot_core::domain::PhpVersion;
use thiserror::Error;

pub use crate::base::supervise::{DownloadError, ExitReason, SpawnFailureReason};

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum PhpError {
    #[error("PHP version {version} is not installed")]
    VersionNotInstalled {
        version: PhpVersion,
    },

    #[error("scan {} for bundled PHP: {source}", dir.display())]
    DiscoveryIo {
        dir: PathBuf,
        #[source]
        source: io::Error,
    },

    #[error("spawn FPM for {version} ({reason:?}): {source}")]
    Spawn {
        version: PhpVersion,
        reason: SpawnFailureReason,
        #[source]
        source: io::Error,
    },

    #[error("write FPM config to {}: {source}", path.display())]
    ConfigWrite {
        path: PathBuf,
        #[source]
        source: io::Error,
    },

    #[error("health check for {version} timed out after {attempts} attempts")]
    HealthCheckTimedOut {
        version: PhpVersion,
        attempts: u32,
    },

    #[error("FPM for {version} crashed repeatedly (last exit: {reason})")]
    PermanentFailure {
        version: PhpVersion,
        reason: ExitReason,
    },

    #[error("allocate listen port: {source}")]
    Bind {
        #[source]
        source: kaarrot_platform::PlatformError,
    },

    #[error("kill FPM for {version}: {source}")]
    Kill {
        version: PhpVersion,
        #[source]
        source: io::Error,
    },

    #[error("unsupported platform: {detail}")]
    UnsupportedPlatform {
        detail: String,
    },

    #[error("no prebuilt PHP {version} found for this platform in the listing")]
    VersionUnavailable {
        version: PhpVersion,
    },

    #[error("parse php.json listing: {detail}")]
    ListingParse {
        detail: String,
    },

    #[error("unsupported php.json schema {found} (this build understands {supported})")]
    UnsupportedListingSchema {
        found: u32,
        supported: u32,
    },

    #[error("php.json listing failed signature verification")]
    ListingUntrusted,

    #[error("sha256 mismatch for {file}")]
    ShaMismatch {
        file: String,
    },

    #[error(transparent)]
    Download(#[from] DownloadError),

    #[error("extract {what}: {detail}")]
    Extract {
        what: String,
        detail: String,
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
        io::Error::from(io::ErrorKind::AddrInUse)
    }

    #[test]
    fn php_error_display_pins_per_variant() {
        let v = PhpVersion::new(8, 3);

        let e = PhpError::VersionNotInstalled { version: v };
        let s = e.to_string();
        assert!(s.contains("not installed"), "got: {s}");
        assert!(s.contains("8.3"), "got: {s}");

        let e = PhpError::DiscoveryIo {
            dir: PathBuf::from("/tmp/missing"),
            source: io_err(),
        };
        let s = e.to_string();
        assert!(s.contains("scan"), "got: {s}");
        assert!(s.contains("/tmp/missing"), "got: {s}");

        let e = PhpError::Spawn {
            version: v,
            reason: SpawnFailureReason::BinaryNotFound,
            source: io_err(),
        };
        let s = e.to_string();
        assert!(s.contains("spawn FPM"), "got: {s}");
        assert!(s.contains("BinaryNotFound"), "got: {s}");

        let e = PhpError::ConfigWrite {
            path: PathBuf::from("/etc/php-fpm.conf"),
            source: io_err(),
        };
        assert!(e.to_string().contains("write FPM config"));

        let e = PhpError::HealthCheckTimedOut {
            version: v,
            attempts: 3,
        };
        let s = e.to_string();
        assert!(s.contains("health check"), "got: {s}");
        assert!(s.contains("3 attempts"), "got: {s}");

        let e = PhpError::PermanentFailure {
            version: v,
            reason: ExitReason::Code(1),
        };
        let s = e.to_string();
        assert!(s.contains("crashed repeatedly"), "got: {s}");
        assert!(s.contains("exit 1"), "got: {s}");

        let e = PhpError::Kill {
            version: v,
            source: io_err(),
        };
        assert!(e.to_string().contains("kill FPM"));
    }
}
