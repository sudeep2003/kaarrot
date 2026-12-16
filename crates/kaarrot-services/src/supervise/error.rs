use std::fmt;
use std::io;
use std::process::ExitStatus;

use thiserror::Error;

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum DownloadError {
    #[error("download failed for {url}: {reason}")]
    Transport {
        url: String,
        reason: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SpawnFailureReason {
    BinaryNotFound,
    PermissionDenied,
    WaitFailed,
    Other,
}

impl SpawnFailureReason {
    #[must_use]
    pub fn from_kind(kind: io::ErrorKind) -> Self {
        match kind {
            io::ErrorKind::NotFound => Self::BinaryNotFound,
            io::ErrorKind::PermissionDenied => Self::PermissionDenied,
            _ => Self::Other,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ExitReason {
    Code(i32),
    Signal(i32),
    Unknown,
}

impl fmt::Display for ExitReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Code(c) => write!(f, "exit {c}"),
            Self::Signal(s) => write!(f, "signal {s}"),
            Self::Unknown => f.write_str("unknown"),
        }
    }
}

impl ExitReason {
    pub(crate) fn from_status(status: ExitStatus) -> Self {
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            if let Some(sig) = status.signal() {
                return Self::Signal(sig);
            }
        }
        if let Some(code) = status.code() {
            Self::Code(code)
        } else {
            Self::Unknown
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
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn exit_reason_display() {
        assert_eq!(ExitReason::Code(0).to_string(), "exit 0");
        assert_eq!(ExitReason::Code(137).to_string(), "exit 137");
        assert_eq!(ExitReason::Signal(9).to_string(), "signal 9");
        assert_eq!(ExitReason::Unknown.to_string(), "unknown");
    }

    #[test]
    fn exit_reason_hashable() {
        let mut set = HashSet::new();
        set.insert(ExitReason::Code(0));
        set.insert(ExitReason::Code(1));
        set.insert(ExitReason::Signal(9));
        assert_eq!(set.len(), 3);
        assert!(set.contains(&ExitReason::Code(0)));
    }

    #[test]
    fn spawn_failure_reason_from_kind() {
        assert_eq!(
            SpawnFailureReason::from_kind(io::ErrorKind::NotFound),
            SpawnFailureReason::BinaryNotFound
        );
        assert_eq!(
            SpawnFailureReason::from_kind(io::ErrorKind::PermissionDenied),
            SpawnFailureReason::PermissionDenied
        );
        assert_eq!(
            SpawnFailureReason::from_kind(io::ErrorKind::AddrInUse),
            SpawnFailureReason::Other
        );
    }
}
