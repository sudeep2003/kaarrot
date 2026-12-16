#![forbid(unsafe_code)]

mod error;
mod io;
mod migrate;
mod parse;
mod schema;
mod serialize;

pub use error::{ConfigError, MigrationErrorReason, ValidateErrorReason};
pub use schema::{
    Config, DomainDelta, DomainsSection, DumpsSection, ExtEntry, GroupsSection, MailSection,
    ParkedSection, PhpSection, Ports, ServiceInstance, ServicesSection, SiteOverride,
    TunnelSection, DEFAULT_DNS_PORT, DEFAULT_DUMP_PORT, DEFAULT_MAIL_PORT, RESERVED_GROUP_NAME,
};

pub const CURRENT_VERSION: u32 = 23;
