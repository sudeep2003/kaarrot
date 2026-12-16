#![forbid(unsafe_code)]

mod answer;
mod error;
mod responder;
mod server;

pub use answer::Answer;
pub use error::{BindProto, DnsError};
pub use responder::Responder;
pub use server::{AnswerAddrs, Bound};

pub const ANSWER_TTL_SECS: u32 = 60;

#[cfg(windows)]
pub(crate) const RETRY_BUDGET: usize = 300;
#[cfg(not(windows))]
pub(crate) const RETRY_BUDGET: usize = 5;
