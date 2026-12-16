#![forbid(unsafe_code)]

mod error;
mod protocol;
mod render;
mod tools;
pub mod wire;

pub use error::ArgError;

pub const LATEST_PROTOCOL_VERSION: &str = "2025-11-25";

pub const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &[
    LATEST_PROTOCOL_VERSION,
    "2025-06-18",
    "2025-03-26",
    "2024-11-05",
];

pub const SERVER_NAME: &str = "kaarrot";

pub type RequestId = serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Availability {
    Enabled,
    Disabled,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingCall {
    pub request: crate::wire::Request,
    id: RequestId,
    tool: &'static str,
}

impl PendingCall {
    pub fn tool(&self) -> &'static str {
        self.tool
    }

    pub(crate) fn id(&self) -> &RequestId {
        &self.id
    }

    pub fn complete(self, result: Result<crate::wire::Response, String>) -> String {
        let content = match result {
            Ok(resp) => render::render(self.tool, &resp),
            Err(text) => render::tool_error(&text),
        };
        protocol::result_reply(&self.id, content)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outgoing {
    Reply(String),
    None,
    CallDaemon(PendingCall),
    PolicyBlocked(PendingCall),
}

#[derive(Debug, Clone)]
pub struct Server {
    initialized: bool,
    availability: Availability,
    version: String,
}

impl Server {
    pub fn new(availability: Availability, server_version: impl Into<String>) -> Self {
        Self {
            initialized: false,
            availability,
            version: server_version.into(),
        }
    }

    pub fn set_availability(&mut self, availability: Availability) {
        self.availability = availability;
    }

    pub fn availability(&self) -> Availability {
        self.availability
    }

    pub fn handle_line(&mut self, line: &str) -> Outgoing {
        protocol::handle_line(self, line)
    }

    pub fn gate_reply(&self, call: &PendingCall) -> String {
        protocol::gate_reply(self.availability, call)
    }
}

pub fn parse_error_reply(message: &str) -> String {
    protocol::parse_error_reply(message)
}
