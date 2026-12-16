#![forbid(unsafe_code)]

pub mod args;
pub mod config;
pub mod error;
pub mod manager;
pub mod origin;
pub mod parse;
pub mod share;

pub use config::IngressRule;
pub use error::TunnelError;
pub use manager::{LaunchSpec, Step, TunnelManager, TunnelSnapshot, TunnelState};
pub use origin::{OriginTarget, Scheme};
pub use share::{ShareSpec, Tunnels};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TunnelKind {
    Quick,
    Named,
    Ngrok,
}
