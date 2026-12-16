use std::io;
use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum MailError {
    #[error("could not bind mail port {port}: {source}")]
    Bind {
        port: u16,
        source: io::Error,
    },
    #[error("mail store I/O at {path}: {source}")]
    Io {
        path: PathBuf,
        source: io::Error,
    },
    #[error("mail store index: {0}")]
    Index(#[from] serde_json::Error),
}
