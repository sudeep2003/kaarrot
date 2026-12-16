pub mod detect;
pub mod error;
pub mod helper;
pub mod ide;
pub mod lan_ip;
pub mod metrics;
pub mod nss_exec;
pub mod opener;
pub mod paths;
pub mod port_binder;
pub mod port_redirect;
pub mod pure;
pub mod resolver;
pub mod terminal;
pub mod trust_store;
pub mod user_path;

mod os;

pub use detect::{gather_project_signals, FsSignalSource, ProjectSignalSource};
pub use error::{
    BindPairErrorReason, IdeErrorReason, OpenErrorReason, PlatformError, ResolverErrorReason,
    TerminalErrorReason, TrustStoreErrorReason,
};
pub use helper::{ArgvParseError, HelperInvocation};
pub use ide::{DetectedIde, FakeIdeLauncher, IdeLauncher, LaunchTarget};
pub use lan_ip::{ActiveLanIpProvider, FakeLanIpProvider, LanIpProvider};
pub use metrics::SystemMetrics;
pub use opener::{FakeSystemOpener, SystemOpener};
pub use paths::{Paths, PlatformDirs};
pub use port_binder::{BoundPort, PortBinder, PortPair};
pub use port_redirect::PortRedirector;
pub use resolver::ResolverInstaller;
pub use terminal::TerminalLauncher;
pub use trust_store::{
    BrowserCaTrust, CaFingerprint, FingerprintParseError, NssFailure, NssOutcome, TrustStore,
};
pub use user_path::{PathChange, UserPath, UserPathValue};

pub use os::active::{
    ActiveIdeLauncher, ActivePaths, ActivePortBinder, ActivePortRedirector,
    ActiveResolverInstaller, ActiveSystemMetrics, ActiveSystemOpener, ActiveTerminalLauncher,
    ActiveTrustStore, ActiveUserPath,
};
