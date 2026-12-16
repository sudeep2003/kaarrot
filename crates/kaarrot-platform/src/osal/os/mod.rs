#[cfg(not(target_os = "windows"))]
mod unsupported;
#[cfg(target_os = "windows")]
mod windows;

pub(crate) mod active {

    #[cfg(target_os = "windows")]
    pub use super::windows::{
        WindowsIdeLauncher as ActiveIdeLauncher, WindowsPaths as ActivePaths,
        WindowsPortBinder as ActivePortBinder, WindowsPortRedirector as ActivePortRedirector,
        WindowsResolverInstaller as ActiveResolverInstaller,
        WindowsSystemMetrics as ActiveSystemMetrics, WindowsSystemOpener as ActiveSystemOpener,
        WindowsTerminalLauncher as ActiveTerminalLauncher, WindowsTrustStore as ActiveTrustStore,
        WindowsUserPath as ActiveUserPath,
    };

    #[cfg(not(target_os = "windows"))]
    pub use super::unsupported::{
        UnsupportedIdeLauncher as ActiveIdeLauncher, UnsupportedPaths as ActivePaths,
        UnsupportedPortBinder as ActivePortBinder,
        UnsupportedPortRedirector as ActivePortRedirector,
        UnsupportedResolverInstaller as ActiveResolverInstaller,
        UnsupportedSystemMetrics as ActiveSystemMetrics,
        UnsupportedSystemOpener as ActiveSystemOpener,
        UnsupportedTerminalLauncher as ActiveTerminalLauncher,
        UnsupportedTrustStore as ActiveTrustStore, UnsupportedUserPath as ActiveUserPath,
    };
}
