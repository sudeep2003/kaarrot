#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ClientError {
    #[error("{0}")]
    Usage(String),
    #[error("daemon not running — start `kaarrotd` ({0})")]
    DaemonUnreachable(String),
    #[error("daemon not running — start `kaarrotd` ({0})")]
    ConnectionClosed(String),
    #[error("ipc: {0}")]
    Ipc(#[from] kaarrot_ipc::base::IpcError),
    #[error("platform: {0}")]
    Platform(#[from] kaarrot_platform::PlatformError),
    #[error("{0}")]
    Fingerprint(#[from] kaarrot_platform::FingerprintParseError),
    #[error("{0}")]
    Refused(String),
}

impl ClientError {
    pub fn is_daemon_down(&self) -> bool {
        matches!(self, Self::DaemonUnreachable(_) | Self::ConnectionClosed(_))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn both_daemon_down_shapes_are_recognised() {
        assert!(ClientError::DaemonUnreachable("refused".into()).is_daemon_down());
        assert!(ClientError::ConnectionClosed("closed mid-exchange".into()).is_daemon_down());

        assert!(!ClientError::Usage("bad flag".into()).is_daemon_down());
        assert!(!ClientError::Refused("helper said no".into()).is_daemon_down());
        assert!(
            !ClientError::Ipc(kaarrot_ipc::base::IpcError::UnexpectedEof { bytes: 3 }).is_daemon_down(),
            "a framing fault is a transport error (74), not a missing daemon"
        );
    }

    #[test]
    fn connection_closed_reads_the_same_as_an_absent_daemon() {
        let closed = ClientError::ConnectionClosed("daemon closed the connection".into());
        assert!(
            closed.to_string().contains("daemon not running"),
            "got: {closed}"
        );
    }
}
