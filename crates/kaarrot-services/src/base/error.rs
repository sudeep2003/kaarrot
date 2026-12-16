use std::io;
use std::path::PathBuf;

use thiserror::Error;
use crate::supervise::{DownloadError, ExitReason, SpawnFailureReason};

use crate::base::version::ServiceVersion;

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ServiceError {
    #[error("{service} is not supported yet: {detail}")]
    Unsupported {
        service: String,
        detail: String,
    },

    #[error("{service} {version} is not installed")]
    VersionNotInstalled {
        service: String,
        version: ServiceVersion,
    },

    #[error("scan {} for installed services: {source}", dir.display())]
    DiscoveryIo {
        dir: PathBuf,
        #[source]
        source: io::Error,
    },

    #[error("initialise {service} datadir at {}: {detail}", datadir.display())]
    Init {
        service: String,
        datadir: PathBuf,
        detail: String,
    },

    #[error("spawn {service} ({reason:?}): {source}")]
    Spawn {
        service: String,
        reason: SpawnFailureReason,
        #[source]
        source: io::Error,
    },

    #[error("write {service} config to {}: {source}", path.display())]
    ConfigWrite {
        path: PathBuf,
        service: String,
        #[source]
        source: io::Error,
    },

    #[error("{service} health check timed out after {attempts} attempts")]
    HealthCheckTimedOut {
        service: String,
        attempts: u32,
    },

    #[error("{service} crashed repeatedly (last exit: {reason})")]
    PermanentFailure {
        service: String,
        reason: ExitReason,
    },

    #[error("{service} port {port} is already in use")]
    PortInUse {
        service: String,
        port: u16,
    },

    #[error("bind {service} port {port}: {source}")]
    Bind {
        service: String,
        port: u16,
        #[source]
        source: kaarrot_platform::PlatformError,
    },

    #[error("kill {service}: {source}")]
    Kill {
        service: String,
        #[source]
        source: io::Error,
    },

    #[error("no prebuilt {service} {version} found for this platform")]
    VersionUnavailable {
        service: String,
        version: ServiceVersion,
    },

    #[error("unsupported platform: {detail}")]
    UnsupportedPlatform {
        detail: String,
    },

    #[error("parse services listing: {detail}")]
    ListingParse {
        detail: String,
    },

    #[error("services listing schema {found} is unsupported (this build understands {supported})")]
    UnsupportedListingSchema {
        found: u32,
        supported: u32,
    },

    #[error(transparent)]
    Download(#[from] DownloadError),

    #[error("extract {what}: {detail}")]
    Extract {
        what: String,
        detail: String,
    },
}
