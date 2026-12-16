mod create;
mod dump;
mod error;
mod frame;
mod message;
mod request;
mod response;
mod status;
mod update;

#[cfg(feature = "transport")]
mod transport;

pub const PROTOCOL_VERSION: u32 = 1;

pub use create::{
    AuthProvider, CreateSiteSpec, Database, Framework, JobId, JobState, JsRuntime, LaravelOptions,
    StarterKit, Testing, WordPressDatabase, WordPressDbEngine, WordPressOptions,
};
pub use dump::{DumpCategory, DumpCounts, DumpEvent, DumpExtStatus};
pub use error::{FrameError, IpcError, IpcErrorKind};
pub use frame::{encode_frame, FrameDecoder, DEFAULT_MAX_FRAME};
pub use message::{decode_message, encode_message};
pub use request::Request;
pub use response::{
    ErrorCode, PhpExtInfo, PhpUpdate, ProxyEntry, ProxyRuleEntry, Response, RouteRuleEntry,
    SiteEntry, WordPressAdminUser,
};
pub use status::{
    AddableServiceType, BrowserTrust, CaStatus, CloudflaredSource, CloudflaredStatus,
    DatabaseSummary, Diagnosis, DiagnosisCode, DomainShadow, FixReport, FixResult, MailAttachment,
    MailDetail, MailHeader, MailStatus, MailSummary, NamedTunnelMeta, PhpPoolStatus, PoolRunState,
    PortRedirectTargets, PortStatus, ServiceAvailability, ServiceRunState, ServiceStatus, Severity,
    SiteCounts, SiteHostname, StatusReport, ToolStatus, TunnelInfo, TunnelKind, TunnelRunState,
    UnboundWeb, WordPressVersionInfo,
};
pub use update::{Channel, StagedArtifact, UpdateSource};

pub mod types {
    pub use kaarrot_core::domain::{PhpVersion, Site, SiteKind};
}

#[cfg(feature = "transport")]
pub use transport::{read_frame, read_message, write_message};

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
    fn protocol_version_pinned() {
        assert_eq!(PROTOCOL_VERSION, 1);
    }
}
