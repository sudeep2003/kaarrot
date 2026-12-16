pub mod addr;
pub mod build_stamp;
pub mod event;
pub mod paths;
pub mod rpc;
pub mod base;

pub use kaarrot_core as types;

pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

pub use event::Event;
pub use rpc::{ClientMessage, Request, ServerMessage};
