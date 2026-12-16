pub mod detect;
pub mod error;
pub mod host;
pub mod net;
pub mod php;
pub mod php_directives;
pub mod php_extensions;
pub mod php_pool;
pub mod php_settings;
pub mod proxy;
pub mod routable;
pub mod route_rule;
pub mod router;
pub mod service_directives;
pub mod site;
pub mod site_domains;
pub mod tld;

pub use detect::{detect, Detection, ProjectSignals, ROOT_MARKERS, WEB_DIR_CANDIDATES};
pub use error::{
    DomainError, DomainErrorReason, PhpVersionErrorReason, ProxyNameErrorReason,
    ProxyRuleErrorReason, RouteRuleErrorReason, SiteNameErrorReason, TldErrorReason,
    UpstreamTargetErrorReason,
};
pub use host::{normalise, HostKind};
pub use net::is_lan_source;
pub use php::{PhpVersion, FIRST_SUPPORTED_MINOR};
pub use php_directives::{DirectiveError, DirectiveNameErrorReason};
pub use php_extensions::{ExtError, NameErrorReason, PathErrorReason};
pub use php_pool::{PoolNameErrorReason, PoolSettingError, PoolValueErrorReason};
pub use php_settings::{PhpSettingError, ValueErrorReason};
pub use proxy::{match_rule, validate_proxy_name, ProxyRule, ProxySite, UpstreamTarget};
pub use routable::{choose_primary, effective_domains, Domain};
pub use route_rule::RouteRule;
pub use router::{Route, RouterConfig, SiteRouter};
pub use service_directives::{
    OverrideDialect, OverrideError, OverrideNameErrorReason, OverrideValueErrorReason,
};
pub use site::{normalize_site_name, slugify_site_name, Site, SiteKind};
pub use site_domains::{collisions, conflicts_against, DomainCollision, DomainConflict, SiteClaim};
pub use tld::Tld;

pub const CA_COMMON_NAME: &str = "Kaarrot Local CA";

pub const SERVER_ID: &str = "kaarrot";
