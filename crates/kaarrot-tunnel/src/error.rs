use kaarrot_services::supervise::ExitReason;

#[derive(Debug, thiserror::Error)]
pub enum TunnelError {
    #[error("cloudflared is not installed")]
    NotInstalled,

    #[error("failed to spawn cloudflared: {0}")]
    Spawn(#[source] std::io::Error),

    #[error("cloudflared process I/O failed: {0}")]
    Io(#[source] std::io::Error),

    #[error("tunnel for {site} did not become ready in time")]
    ReadinessTimedOut {
        site: String,
    },

    #[error("tunnel for {site} failed permanently (last exit: {last_exit})")]
    PermanentFailure {
        site: String,
        last_exit: ExitReason,
    },
}
