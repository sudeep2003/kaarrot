use std::fmt;
use std::path::PathBuf;

use thiserror::Error;

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ConfigError {
    #[error("could not parse TOML: {0}")]
    Parse(#[from] toml::de::Error),

    #[error("could not serialise TOML: {0}")]
    Serialize(#[from] toml::ser::Error),

    #[error("config failed validation: {reason}")]
    Validate {
        reason: ValidateErrorReason,
    },

    #[error("invalid domain value in config: {0}")]
    Core(#[from] kaarrot_core::domain::DomainError),

    #[error("config schema version {found} is incompatible with supported version {current}")]
    UnsupportedVersion {
        found: u32,
        current: u32,
    },

    #[error("migration failed: {reason}")]
    Migration {
        reason: MigrationErrorReason,
    },

    #[error("config I/O failed at {}: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ValidateErrorReason {
    DuplicateLinkedSite,
    HttpHttpsPortsEqual,
    HttpPortZero,
    HttpsPortZero,
    MailPortZero,
    DumpsPortZero,
    UnknownService,
    ParkedPathEmpty,
    OverridePathEmpty,
    InvalidPhpSetting,
    WebRootEscapes,
    InvalidUpdateChannel,
    FallbackPortPrivileged,
    FallbackPortsEqual,
    LanSetupPortPrivileged,
    TunnelEntryEmpty,
    TunnelHostnameInvalid,
    TunnelKeyInvalid,
    TunnelMultipleNamed,
    TunnelDuplicateHostname,
    GroupNameEmpty,
    GroupNameReserved,
    GroupDuplicate,
    GroupMemberDangling,
    InvalidPhpExtension,
    DuplicateExtensionName,
    DomainAddedDuplicate,
    DomainAddedSuppressedOverlap,
    DomainPrimaryWildcard,
    ProxyNameCollision,
    ProxyRuleDuplicatePrefix,
    ProxyTargetLoop,
    ProxyRuleUnknownSite,
    RouteRuleDuplicatePrefix,
    RouteRuleUnknownSite,
}

impl fmt::Display for ValidateErrorReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let msg = match self {
            Self::DuplicateLinkedSite => "two linked sites share a name",
            Self::HttpHttpsPortsEqual => "ports.http and ports.https must differ",
            Self::HttpPortZero => "ports.http must be non-zero",
            Self::HttpsPortZero => "ports.https must be non-zero",
            Self::MailPortZero => "mail.port must be non-zero",
            Self::DumpsPortZero => "dumps.port must be non-zero",
            Self::UnknownService => "services contains an unrecognised service id",
            Self::ParkedPathEmpty => "parked.paths contains an empty string",
            Self::OverridePathEmpty => "overrides contains an empty path key",
            Self::InvalidPhpSetting => "php.settings contains an unsupported key or invalid value",
            Self::WebRootEscapes => {
                "a web root must be a plain relative path (no leading '/' or '..')"
            }
            Self::InvalidUpdateChannel => "update_channel must be \"stable\" or \"edge\"",
            Self::FallbackPortPrivileged => {
                "ports.fallback_http and ports.fallback_https must be 1024 or higher"
            }
            Self::FallbackPortsEqual => "ports.fallback_http and ports.fallback_https must differ",
            Self::LanSetupPortPrivileged => "lan_setup_port must be 1024 or higher",
            Self::TunnelEntryEmpty => "tunnel entries must have non-empty names and values",
            Self::TunnelHostnameInvalid => "tunnel.sites hostnames must be valid DNS names",
            Self::TunnelKeyInvalid => "tunnel keys and UUIDs contain unsafe characters",
            Self::TunnelMultipleNamed => "only one named tunnel is supported",
            Self::TunnelDuplicateHostname => "tunnel.sites hostnames must be unique",
            Self::GroupNameEmpty => "groups.order contains an empty group name",
            Self::GroupNameReserved => "\"Unallocated\" is reserved and cannot be a group name",
            Self::GroupDuplicate => "groups.order contains a duplicate group name",
            Self::GroupMemberDangling => "groups.members references an unknown group",
            Self::InvalidPhpExtension => {
                "php.extensions contains an entry with an invalid name or path"
            }
            Self::DuplicateExtensionName => {
                "php.extensions contains two entries with the same name for one version"
            }
            Self::DomainAddedDuplicate => "a domains delta lists the same domain twice in `added`",
            Self::DomainAddedSuppressedOverlap => {
                "a domains delta has a domain in both `added` and `suppressed`"
            }
            Self::DomainPrimaryWildcard => {
                "a domains primary must be an exact (non-wildcard) domain"
            }
            Self::ProxyNameCollision => "a proxy name collides with a linked site or another proxy",
            Self::ProxyRuleDuplicatePrefix => "two proxy rules for one site share a path prefix",
            Self::ProxyTargetLoop => {
                "a proxy target must not point at a host under the configured TLD (routing loop)"
            }
            Self::ProxyRuleUnknownSite => {
                "a proxy rule references a linked site that does not exist"
            }
            Self::RouteRuleDuplicatePrefix => {
                "two routing rules for the same site share a path prefix"
            }
            Self::RouteRuleUnknownSite => {
                "a routing rule references a linked site that does not exist"
            }
        };
        f.write_str(msg)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum MigrationErrorReason {
    MissingVersion,
    NonIntegerVersion,
    MissingStep {
        from: u32,
    },
}

impl fmt::Display for MigrationErrorReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingVersion => f.write_str("missing top-level `version` key"),
            Self::NonIntegerVersion => f.write_str("`version` must be a non-negative integer"),
            Self::MissingStep { from } => {
                write!(f, "no migration step registered for version {from}")
            }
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
    use std::io::ErrorKind;
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn display_validate_each_variant_non_empty() {
        for r in [
            ValidateErrorReason::DuplicateLinkedSite,
            ValidateErrorReason::HttpHttpsPortsEqual,
            ValidateErrorReason::HttpPortZero,
            ValidateErrorReason::HttpsPortZero,
            ValidateErrorReason::MailPortZero,
            ValidateErrorReason::DumpsPortZero,
            ValidateErrorReason::UnknownService,
            ValidateErrorReason::ParkedPathEmpty,
            ValidateErrorReason::OverridePathEmpty,
            ValidateErrorReason::InvalidPhpSetting,
            ValidateErrorReason::WebRootEscapes,
            ValidateErrorReason::InvalidUpdateChannel,
            ValidateErrorReason::FallbackPortPrivileged,
            ValidateErrorReason::FallbackPortsEqual,
            ValidateErrorReason::LanSetupPortPrivileged,
            ValidateErrorReason::TunnelEntryEmpty,
            ValidateErrorReason::TunnelHostnameInvalid,
            ValidateErrorReason::TunnelKeyInvalid,
            ValidateErrorReason::TunnelMultipleNamed,
            ValidateErrorReason::TunnelDuplicateHostname,
            ValidateErrorReason::GroupNameEmpty,
            ValidateErrorReason::GroupNameReserved,
            ValidateErrorReason::GroupDuplicate,
            ValidateErrorReason::GroupMemberDangling,
            ValidateErrorReason::InvalidPhpExtension,
            ValidateErrorReason::DuplicateExtensionName,
            ValidateErrorReason::DomainAddedDuplicate,
            ValidateErrorReason::DomainAddedSuppressedOverlap,
            ValidateErrorReason::DomainPrimaryWildcard,
            ValidateErrorReason::ProxyNameCollision,
            ValidateErrorReason::ProxyRuleDuplicatePrefix,
            ValidateErrorReason::ProxyTargetLoop,
            ValidateErrorReason::ProxyRuleUnknownSite,
        ] {
            assert!(!r.to_string().is_empty());
            let _ = format!("{r:?}");
        }
    }

    #[test]
    fn display_migration_each_variant_non_empty() {
        for r in [
            MigrationErrorReason::MissingVersion,
            MigrationErrorReason::NonIntegerVersion,
            MigrationErrorReason::MissingStep { from: 0 },
        ] {
            assert!(!r.to_string().is_empty());
            let _ = format!("{r:?}");
        }
    }

    #[test]
    fn display_config_error_parse_carries_input() {
        let err: toml::de::Error = toml::from_str::<toml::Value>("not = valid = toml").unwrap_err();
        let e = ConfigError::Parse(err);
        let s = e.to_string();
        assert!(s.contains("parse"), "missing 'parse' in {s}");
    }

    #[test]
    fn display_config_error_validate_includes_reason() {
        let e = ConfigError::Validate {
            reason: ValidateErrorReason::HttpPortZero,
        };
        let s = e.to_string();
        assert!(s.contains("non-zero"), "missing reason in {s}");
    }

    #[test]
    fn display_config_error_core_wraps_inner() {
        let core = kaarrot_core::domain::Tld::new("").unwrap_err();
        let e = ConfigError::Core(core);
        let s = e.to_string();
        assert!(s.contains("invalid domain value"), "missing wrapper in {s}");
    }

    #[test]
    fn display_config_error_unsupported_version() {
        let e = ConfigError::UnsupportedVersion {
            found: 99,
            current: 3,
        };
        let s = e.to_string();
        assert!(s.contains("99"), "missing found in {s}");
        assert!(s.contains('3'), "missing current in {s}");
    }

    #[test]
    fn display_config_error_migration_includes_reason() {
        let e = ConfigError::Migration {
            reason: MigrationErrorReason::MissingStep { from: 0 },
        };
        let s = e.to_string();
        assert!(s.contains('0'), "missing from in {s}");
    }

    #[test]
    fn display_config_error_io_includes_path_and_source() {
        let e = ConfigError::Io {
            path: PathBuf::from("/tmp/kaarrot-test.toml"),
            source: std::io::Error::from(ErrorKind::NotFound),
        };
        let s = e.to_string();
        assert!(s.contains("/tmp/kaarrot-test.toml"), "missing path in {s}");
    }

    #[test]
    fn construct_every_config_error_variant() {
        let _ = ConfigError::Parse(toml::from_str::<toml::Value>("x =").unwrap_err());
        let _ = ConfigError::Serialize(toml_ser_error());
        let _ = ConfigError::Validate {
            reason: ValidateErrorReason::HttpPortZero,
        };
        let _ = ConfigError::Core(kaarrot_core::domain::Tld::new("").unwrap_err());
        let _ = ConfigError::UnsupportedVersion {
            found: 99,
            current: 3,
        };
        let _ = ConfigError::Migration {
            reason: MigrationErrorReason::MissingVersion,
        };
        let _ = ConfigError::Io {
            path: PathBuf::from("/x"),
            source: std::io::Error::from(ErrorKind::PermissionDenied),
        };
    }

    fn toml_ser_error() -> toml::ser::Error {
        use std::collections::BTreeMap;
        let mut top = BTreeMap::new();
        top.insert("k".to_string(), 1i64);
        match toml::to_string(&42i64) {
            Ok(_) => panic!("expected toml::ser to reject non-table root"),
            Err(e) => e,
        }
    }
}
