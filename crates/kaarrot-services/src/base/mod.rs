pub mod config_render;
pub mod database;
pub mod error;
pub mod health;
pub mod manager;
pub mod release;
pub mod service;
pub mod version;

pub use database::{DbNameError, ExistingDbNameError};
pub use error::ServiceError;
pub use health::{MeilisearchProbe, ReadinessProbe, RedisProbe, ServiceProbes, TcpConnectProbe};
pub use manager::{ServiceManager, ServiceRunState, ServiceSnapshot};
pub use crate::port_alloc::candidate_ports;
pub use release::{
    artifact_url, available_versions, current_os_arch, listing_url, platform_token,
    resolve_from_listing, Arch, Artifact, Os, LISTING_SCHEMA, SERVICES_BASE_URL,
};
pub use service::{
    DatadirScope, LaunchContext, LaunchPlan, MariaDb, Meilisearch, Multiplicity, MySql, Postgres,
    ReadinessKind, Redis, Reverb, ServiceDefinition, ServiceKind, ServiceRegistry, SqlEngine,
};
pub use version::{discover_installed, ServiceVersion};

const _: () = {
    const fn assert_send_static<T: Send + 'static>() {}
    assert_send_static::<
        ServiceManager<
            crate::supervise::TokioProcessSpawner,
            crate::supervise::SystemClock,
            ServiceProbes,
        >,
    >();
};
