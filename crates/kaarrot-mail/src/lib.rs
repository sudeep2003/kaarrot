#![forbid(unsafe_code)]

pub mod error;
pub mod io;
pub mod pure;
pub mod types;

pub use error::MailError;
pub use io::server::{bind, serve};
pub use io::store::Store;
pub use pure::smtp::RawMessage;
pub use types::{MailAttachment, MailDetail, MailHeader, MailStatus, MailSummary};
