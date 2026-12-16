use std::path::PathBuf;

use thiserror::Error;

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum PlatformError {
    #[error("operation requires helper invocation: {operation}")]
    NeedsHelper {
        operation: &'static str,
    },

    #[error("operation not supported on this OS: {operation}")]
    Unsupported {
        operation: &'static str,
    },

    #[error("HOME directory could not be resolved")]
    MissingHomeDir,

    #[error("trust store: {reason}")]
    TrustStore {
        reason: TrustStoreErrorReason,
    },

    #[error("resolver: {reason}")]
    Resolver {
        reason: ResolverErrorReason,
    },

    #[error("port {port} could not be bound: {source}")]
    Bind {
        port: u16,
        #[source]
        source: std::io::Error,
    },

    #[error("port-pair bind failed: {reason:?}")]
    BindPair {
        reason: BindPairErrorReason,
    },

    #[error("LAN IP discovery failed: {source}")]
    LanIpDiscovery {
        #[source]
        source: std::io::Error,
    },

    #[error("I/O at {path}: {source}", path = path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("user PATH ({operation}): {source}")]
    UserPath {
        operation: &'static str,
        #[source]
        source: std::io::Error,
    },

    #[error("required external command missing: {tool}{}", display_install_hint(*install_hint))]
    MissingTool {
        tool: &'static str,
        install_hint: Option<&'static str>,
    },

    #[error("terminal: {reason}")]
    Terminal {
        reason: TerminalErrorReason,
    },

    #[error("IDE: {reason}")]
    Ide {
        reason: IdeErrorReason,
    },

    #[error("system opener: {reason}")]
    SystemOpen {
        reason: OpenErrorReason,
    },
}

fn display_install_hint(hint: Option<&'static str>) -> String {
    match hint {
        Some(h) => format!(" (install via: {h})"),
        None => String::new(),
    }
}

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum TrustStoreErrorReason {
    #[error("anchor directory missing: {}", .0.display())]
    AnchorDirMissing(PathBuf),

    #[error("could not enumerate anchor dir: {0}")]
    AnchorEnumerate(#[source] std::io::Error),

    #[error("could not read anchor file: {}", .0.display())]
    AnchorRead(PathBuf),

    #[error("PEM parse failed in anchor file: {}", .0.display())]
    AnchorPemInvalid(PathBuf),

    #[error("system trust API failed: {0}")]
    SystemApi(String),

    #[error("NSS certutil failed (exit {0})")]
    NssCertutilFailed(i32),
}

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ResolverErrorReason {
    #[error("tld empty")]
    TldEmpty,

    #[error("systemd-resolved not active")]
    ResolvedNotActive,

    #[error("could not read resolv.conf")]
    ResolvConfUnreadable,

    #[error("drop-in path not writable: {}", .0.display())]
    DropInNotWritable(PathBuf),
}

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum TerminalErrorReason {
    #[error("could not open terminal: {0}")]
    OpenTerminal(#[source] std::io::Error),

    #[error("no supported terminal emulator was found")]
    NoSupportedTerminal,
}

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum IdeErrorReason {
    #[error("{0} is not installed")]
    NotInstalled(String),

    #[error("could not open {ide}: {source}")]
    Launch {
        ide: String,
        #[source]
        source: std::io::Error,
    },
}

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum OpenErrorReason {
    #[error("no supported desktop opener was found")]
    NoSupportedOpener,

    #[error("could not start {program}: {source}")]
    Launch {
        program: String,
        #[source]
        source: std::io::Error,
    },
}

#[derive(Debug)]
#[non_exhaustive]
pub enum BindPairErrorReason {
    BothPairsFailed {
        desired_http: std::io::ErrorKind,
        desired_https: std::io::ErrorKind,
        fallback_http: std::io::ErrorKind,
        fallback_https: std::io::ErrorKind,
    },
}

pub mod ops {
    pub const PATHS_RESOLVE: &str = "paths-resolve";
    pub const INSTALL_CA: &str = "install-ca";
    pub const UNINSTALL_CA: &str = "uninstall-ca";
    pub const INSTALL_FIREFOX_NSS: &str = "install-firefox-nss";
    pub const UNINSTALL_FIREFOX_NSS: &str = "uninstall-firefox-nss";
    pub const BROWSER_CA_TRUST: &str = "browser-ca-trust";
    pub const IS_PRESENT_SYSTEM: &str = "is-present-system";
    pub const IS_TRUSTED: &str = "is-trusted";
    pub const INSTALL_RESOLVER: &str = "install-resolver";
    pub const UNINSTALL_RESOLVER: &str = "uninstall-resolver";
    pub const IS_INSTALLED_RESOLVER: &str = "is-installed-resolver";
    pub const BIND: &str = "bind";
    pub const BIND_PAIR: &str = "bind-pair";
    pub const SETCAP: &str = "setcap";
    pub const INSTALL_PORT_REDIRECT: &str = "install-port-redirect";
    pub const UNINSTALL_PORT_REDIRECT: &str = "uninstall-port-redirect";
    pub const INSTALL_LAN_PORT_REDIRECT: &str = "install-lan-port-redirect";
    pub const UNINSTALL_LAN_PORT_REDIRECT: &str = "uninstall-lan-port-redirect";
    pub const OPEN_TERMINAL: &str = "open-terminal";
    pub const OPEN_IDE: &str = "open-ide";
    pub const OPEN_DEFAULT: &str = "open-default";
    pub const USER_PATH_READ: &str = "user-path-read";
    pub const USER_PATH_WRITE: &str = "user-path-write";
    pub const USER_PATH_NOTIFY: &str = "user-path-notify";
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
    fn display_needs_helper_contains_operation() {
        let e = PlatformError::NeedsHelper {
            operation: ops::INSTALL_CA,
        };
        assert!(e.to_string().contains("install-ca"));
    }

    #[test]
    fn display_unsupported_contains_operation() {
        let e = PlatformError::Unsupported {
            operation: ops::PATHS_RESOLVE,
        };
        assert!(e.to_string().contains("paths-resolve"));
    }

    #[test]
    fn display_missing_home_dir() {
        assert!(PlatformError::MissingHomeDir.to_string().contains("HOME"));
    }

    #[test]
    fn display_bind_carries_port_and_source() {
        let e = PlatformError::Bind {
            port: 443,
            source: std::io::Error::from(std::io::ErrorKind::PermissionDenied),
        };
        let s = e.to_string();
        assert!(s.contains("443"));
        assert!(s.contains("denied"));
    }

    #[test]
    fn display_io_carries_path() {
        let e = PlatformError::Io {
            path: PathBuf::from("/tmp/foo"),
            source: std::io::Error::from(std::io::ErrorKind::NotFound),
        };
        assert!(e.to_string().contains("/tmp/foo"));
    }

    #[test]
    fn display_missing_tool_with_hint() {
        let e = PlatformError::MissingTool {
            tool: "certutil",
            install_hint: Some("install nss"),
        };
        let s = e.to_string();
        assert!(s.contains("certutil"));
        assert!(s.contains("install nss"));
    }

    #[test]
    fn display_missing_tool_without_hint() {
        let e = PlatformError::MissingTool {
            tool: "certutil",
            install_hint: None,
        };
        let s = e.to_string();
        assert!(s.contains("certutil"));
        assert!(!s.contains("install via"));
    }

    #[test]
    fn display_trust_store_carries_reason() {
        let e = PlatformError::TrustStore {
            reason: TrustStoreErrorReason::NssCertutilFailed(2),
        };
        assert!(e.to_string().contains("exit 2"));
    }

    #[test]
    fn display_resolver_carries_reason() {
        let e = PlatformError::Resolver {
            reason: ResolverErrorReason::TldEmpty,
        };
        assert!(e.to_string().contains("tld"));
    }

    #[test]
    fn display_bind_pair_includes_all_four_kinds() {
        let e = PlatformError::BindPair {
            reason: BindPairErrorReason::BothPairsFailed {
                desired_http: std::io::ErrorKind::PermissionDenied,
                desired_https: std::io::ErrorKind::PermissionDenied,
                fallback_http: std::io::ErrorKind::AddrInUse,
                fallback_https: std::io::ErrorKind::AddrInUse,
            },
        };
        let s = e.to_string();
        assert!(s.contains("PermissionDenied"));
        assert!(s.contains("AddrInUse"));
    }

    #[test]
    fn trust_store_reason_anchor_dir_missing() {
        let r = TrustStoreErrorReason::AnchorDirMissing(PathBuf::from("/etc/pki/ca-trust"));
        assert!(r.to_string().contains("/etc/pki/ca-trust"));
    }

    #[test]
    fn trust_store_reason_anchor_enumerate() {
        let r = TrustStoreErrorReason::AnchorEnumerate(std::io::Error::from(
            std::io::ErrorKind::PermissionDenied,
        ));
        assert!(r.to_string().contains("enumerate"));
    }

    #[test]
    fn trust_store_reason_anchor_read_and_pem() {
        let p = PathBuf::from("/etc/ca/anchor.crt");
        let r1 = TrustStoreErrorReason::AnchorRead(p.clone());
        let r2 = TrustStoreErrorReason::AnchorPemInvalid(p.clone());
        assert!(r1.to_string().contains("anchor.crt"));
        assert!(r2.to_string().contains("anchor.crt"));
    }

    #[test]
    fn trust_store_reason_system_api() {
        let r = TrustStoreErrorReason::SystemApi("kSecTrustErr".to_string());
        assert!(r.to_string().contains("kSecTrustErr"));
    }

    #[test]
    fn resolver_reason_all_variants_display() {
        for r in [
            ResolverErrorReason::TldEmpty,
            ResolverErrorReason::ResolvedNotActive,
            ResolverErrorReason::ResolvConfUnreadable,
            ResolverErrorReason::DropInNotWritable(PathBuf::from("/etc/systemd/resolved.conf.d")),
        ] {
            assert!(!r.to_string().is_empty());
        }
    }

    #[test]
    fn display_ide_not_installed_uses_the_display_name() {
        let reason = IdeErrorReason::NotInstalled("PhpStorm".to_owned());
        assert_eq!(reason.to_string(), "PhpStorm is not installed");
        assert_eq!(
            PlatformError::Ide { reason }.to_string(),
            "IDE: PhpStorm is not installed"
        );
    }

    #[test]
    fn construct_every_variant() {
        let _ = PlatformError::NeedsHelper { operation: "x" };
        let _ = PlatformError::Unsupported { operation: "x" };
        let _ = PlatformError::MissingHomeDir;
        let _ = PlatformError::TrustStore {
            reason: TrustStoreErrorReason::NssCertutilFailed(1),
        };
        let _ = PlatformError::Resolver {
            reason: ResolverErrorReason::TldEmpty,
        };
        let _ = PlatformError::Bind {
            port: 0,
            source: std::io::Error::from(std::io::ErrorKind::Other),
        };
        let _ = PlatformError::BindPair {
            reason: BindPairErrorReason::BothPairsFailed {
                desired_http: std::io::ErrorKind::Other,
                desired_https: std::io::ErrorKind::Other,
                fallback_http: std::io::ErrorKind::Other,
                fallback_https: std::io::ErrorKind::Other,
            },
        };
        let _ = PlatformError::Io {
            path: PathBuf::new(),
            source: std::io::Error::from(std::io::ErrorKind::Other),
        };
        let _ = PlatformError::LanIpDiscovery {
            source: std::io::Error::from(std::io::ErrorKind::Other),
        };
        let _ = PlatformError::MissingTool {
            tool: "x",
            install_hint: None,
        };
        let _ = PlatformError::MissingTool {
            tool: "x",
            install_hint: Some("y"),
        };
        for reason in [
            TerminalErrorReason::OpenTerminal(std::io::Error::from(std::io::ErrorKind::Other)),
            TerminalErrorReason::NoSupportedTerminal,
        ] {
            let _ = PlatformError::Terminal { reason };
        }
        let _ = PlatformError::Ide {
            reason: IdeErrorReason::NotInstalled("VS Code".to_owned()),
        };
        let _ = PlatformError::Ide {
            reason: IdeErrorReason::Launch {
                ide: "VS Code".to_owned(),
                source: std::io::Error::from(std::io::ErrorKind::Other),
            },
        };
        let _ = PlatformError::SystemOpen {
            reason: OpenErrorReason::NoSupportedOpener,
        };
        let _ = PlatformError::SystemOpen {
            reason: OpenErrorReason::Launch {
                program: "xdg-open".to_owned(),
                source: std::io::Error::from(std::io::ErrorKind::Other),
            },
        };
    }

    #[test]
    fn op_tags_are_non_empty() {
        for op in [
            ops::PATHS_RESOLVE,
            ops::INSTALL_CA,
            ops::UNINSTALL_CA,
            ops::INSTALL_FIREFOX_NSS,
            ops::IS_PRESENT_SYSTEM,
            ops::IS_TRUSTED,
            ops::INSTALL_RESOLVER,
            ops::UNINSTALL_RESOLVER,
            ops::IS_INSTALLED_RESOLVER,
            ops::BIND,
            ops::BIND_PAIR,
            ops::SETCAP,
            ops::INSTALL_PORT_REDIRECT,
            ops::UNINSTALL_PORT_REDIRECT,
            ops::INSTALL_LAN_PORT_REDIRECT,
            ops::UNINSTALL_LAN_PORT_REDIRECT,
            ops::UNINSTALL_FIREFOX_NSS,
            ops::BROWSER_CA_TRUST,
            ops::OPEN_TERMINAL,
            ops::OPEN_IDE,
            ops::OPEN_DEFAULT,
        ] {
            assert!(!op.is_empty());
        }
    }
}
