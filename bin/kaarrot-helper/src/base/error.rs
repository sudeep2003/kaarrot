#![cfg_attr(
    not(unix),
    allow(dead_code, reason = "Unix-only failure modes, kept for exit-code parity")
)]

use std::path::PathBuf;

use kaarrot_platform::ArgvParseError;
use thiserror::Error;

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum HelperError {
    #[error("argv usage: {0}")]
    ArgvUsage(String),

    #[error("argv data: {0}")]
    ArgvData(#[from] ArgvParseError),

    #[error("not running privileged (effective uid != 0)")]
    NotPrivileged,

    #[error("operation not supported on this OS: {operation}")]
    Unsupported {
        operation: &'static str,
    },

    #[error("validation: {reason}")]
    Validation {
        reason: ValidationReason,
    },

    #[error("fingerprint mismatch: argv says {expected}, PEM hashes to {actual}")]
    FingerprintMismatch {
        expected: String,
        actual: String,
    },

    #[error("I/O at {path}: {source}", path = path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("external command {tool} failed: {reason}")]
    Command {
        tool: &'static str,
        reason: CommandReason,
    },

    #[cfg(target_os = "linux")]
    #[error("resolver post-condition failed: {reason}")]
    ResolverPostcondition {
        reason: &'static str,
    },

    #[error(
        "internal wire-contract drift: clap parsed {clap:?} but from_argv parsed {from_argv:?}"
    )]
    WireDrift {
        clap: &'static str,
        from_argv: &'static str,
    },
}

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ValidationReason {
    #[error("fingerprint must be exactly 64 lowercase hex characters")]
    BadFingerprintHex,
    #[error("path must be absolute: {}", .0.display())]
    PathNotAbsolute(PathBuf),
    #[error("path does not exist: {}", .0.display())]
    PathMissing(PathBuf),
    #[error("path is not a regular file: {}", .0.display())]
    PathNotFile(PathBuf),
    #[cfg(target_os = "linux")]
    #[error("binary basename must be 'kaarrotd', got {0:?}")]
    BinaryNameUnexpected(String),
    #[error("tld invalid: {0}")]
    TldInvalid(String),
    #[error("expected exactly 1 CERTIFICATE block, got {count}")]
    ExpectedSingleCertPem {
        count: usize,
    },
    #[error("PEM could not be parsed")]
    PemParseFailed,
    #[error("certificate is not kaarrot's CA (subject CN {found_cn:?}); refusing to remove it")]
    CertNotKaarrotOwned {
        found_cn: Option<String>,
    },
    #[cfg(target_os = "linux")]
    #[error("no recognised CA anchor directory")]
    NoAnchorDir,
    #[cfg(target_os = "macos")]
    #[error("port must be non-zero (flag {0})")]
    PortInvalid(&'static str),
    #[cfg(target_os = "macos")]
    #[error("--lan-ip must be a routable address, not loopback/unspecified")]
    LanIpInvalid,
}

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum CommandReason {
    #[error("spawn failed: {0}")]
    Spawn(#[source] std::io::Error),
    #[error("exited {0}")]
    NonZero(i32),
    #[error("killed by signal")]
    Signal,
    #[error("not on PATH")]
    NotFound,
}

#[must_use]
pub fn exit_code(err: &HelperError) -> u8 {
    match err {
        HelperError::ArgvUsage(_) => 64,
        HelperError::ArgvData(_)
        | HelperError::Validation { .. }
        | HelperError::FingerprintMismatch { .. } => 65,
        HelperError::Command {
            reason: CommandReason::NotFound,
            ..
        } => 69,
        HelperError::WireDrift { .. } => 70,
        HelperError::Io { .. } => 74,
        HelperError::Command { .. } => 75,
        #[cfg(target_os = "linux")]
        HelperError::ResolverPostcondition { .. } => 75,
        HelperError::NotPrivileged => 77,
        HelperError::Unsupported { .. } => 78,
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
    fn argv_usage_maps_to_64() {
        assert_eq!(exit_code(&HelperError::ArgvUsage("x".into())), 64);
    }

    #[test]
    fn argv_data_maps_to_65() {
        assert_eq!(exit_code(&HelperError::ArgvData(ArgvParseError::Empty)), 65);
    }

    #[test]
    fn validation_maps_to_65() {
        assert_eq!(
            exit_code(&HelperError::Validation {
                reason: ValidationReason::BadFingerprintHex
            }),
            65
        );
        assert_eq!(
            exit_code(&HelperError::Validation {
                reason: ValidationReason::CertNotKaarrotOwned { found_cn: None }
            }),
            65
        );
    }

    #[test]
    fn fingerprint_mismatch_maps_to_65() {
        assert_eq!(
            exit_code(&HelperError::FingerprintMismatch {
                expected: "a".into(),
                actual: "b".into(),
            }),
            65
        );
    }

    #[test]
    fn command_not_found_maps_to_69() {
        assert_eq!(
            exit_code(&HelperError::Command {
                tool: "x",
                reason: CommandReason::NotFound,
            }),
            69
        );
    }

    #[test]
    fn wire_drift_maps_to_70() {
        assert_eq!(
            exit_code(&HelperError::WireDrift {
                clap: "install-ca",
                from_argv: "uninstall-ca",
            }),
            70
        );
    }

    #[test]
    fn io_maps_to_74() {
        assert_eq!(
            exit_code(&HelperError::Io {
                path: PathBuf::from("/tmp/x"),
                source: std::io::Error::from(std::io::ErrorKind::NotFound),
            }),
            74
        );
    }

    #[test]
    fn command_other_maps_to_75() {
        assert_eq!(
            exit_code(&HelperError::Command {
                tool: "x",
                reason: CommandReason::NonZero(2),
            }),
            75
        );
        assert_eq!(
            exit_code(&HelperError::Command {
                tool: "x",
                reason: CommandReason::Signal,
            }),
            75
        );
        assert_eq!(
            exit_code(&HelperError::Command {
                tool: "x",
                reason: CommandReason::Spawn(std::io::Error::from(std::io::ErrorKind::Other)),
            }),
            75
        );
    }

    #[test]
    fn not_privileged_maps_to_77() {
        assert_eq!(exit_code(&HelperError::NotPrivileged), 77);
    }

    #[test]
    fn unsupported_maps_to_78() {
        assert_eq!(
            exit_code(&HelperError::Unsupported {
                operation: "setcap"
            }),
            78
        );
    }

    #[test]
    fn validation_reason_displays_carry_input() {
        let r = ValidationReason::PathNotAbsolute(PathBuf::from("foo"));
        assert!(r.to_string().contains("foo"));
        #[cfg(target_os = "linux")]
        {
            let r = ValidationReason::BinaryNameUnexpected("zerdd".into());
            assert!(r.to_string().contains("zerdd"));
        }
        let r = ValidationReason::ExpectedSingleCertPem { count: 2 };
        assert!(r.to_string().contains('2'));
    }

    #[test]
    fn argv_data_conversion_from_argv_parse_error() {
        let err: HelperError = ArgvParseError::BadFingerprint.into();
        assert!(matches!(err, HelperError::ArgvData(_)));
        assert_eq!(exit_code(&err), 65);
    }
}
