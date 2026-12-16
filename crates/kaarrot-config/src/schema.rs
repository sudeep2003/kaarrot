use std::collections::{BTreeMap, BTreeSet};

use kaarrot_core::domain::{Domain, PhpVersion, ProxyRule, ProxySite, RouteRule, Site, Tld};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub(crate) version: u32,
    pub tld: Tld,
    pub dns_port: u16,
    pub update_channel: String,
    pub symlink_protection: bool,
    pub mcp_enabled: bool,
    pub lan_enabled: bool,
    pub lan_setup_port: u16,
    pub ports: Ports,
    pub php: PhpSection,
    pub parked: ParkedSection,
    pub linked: Vec<Site>,
    pub overrides: BTreeMap<String, SiteOverride>,
    pub services: ServicesSection,
    pub mail: MailSection,
    pub dumps: DumpsSection,
    pub tunnel: TunnelSection,
    pub groups: GroupsSection,
    pub domains: DomainsSection,
    pub proxies: Vec<ProxySite>,
    pub proxy_rules: ProxyRulesSection,
    pub route_rules: RouteRulesSection,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            version: crate::CURRENT_VERSION,
            tld: Tld::default(),
            dns_port: DEFAULT_DNS_PORT,
            update_channel: DEFAULT_UPDATE_CHANNEL.to_owned(),
            symlink_protection: DEFAULT_SYMLINK_PROTECTION,
            mcp_enabled: DEFAULT_MCP_ENABLED,
            lan_enabled: DEFAULT_LAN_ENABLED,
            lan_setup_port: DEFAULT_LAN_SETUP_PORT,
            ports: Ports::default(),
            php: PhpSection::default(),
            parked: ParkedSection::default(),
            linked: Vec::new(),
            overrides: BTreeMap::new(),
            services: ServicesSection::default(),
            mail: MailSection::default(),
            dumps: DumpsSection::default(),
            tunnel: TunnelSection::default(),
            groups: GroupsSection::default(),
            domains: DomainsSection::default(),
            proxies: Vec::new(),
            proxy_rules: ProxyRulesSection::default(),
            route_rules: RouteRulesSection::default(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProxyRulesSection {
    pub linked: BTreeMap<String, Vec<ProxyRule>>,
    pub parked: BTreeMap<String, Vec<ProxyRule>>,
}

impl ProxyRulesSection {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.linked
            .values()
            .chain(self.parked.values())
            .all(Vec::is_empty)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RouteRulesSection {
    pub linked: BTreeMap<String, Vec<RouteRule>>,
    pub parked: BTreeMap<String, Vec<RouteRule>>,
}

impl RouteRulesSection {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.linked
            .values()
            .chain(self.parked.values())
            .all(Vec::is_empty)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DomainsSection {
    pub linked: BTreeMap<String, DomainDelta>,
    pub parked: BTreeMap<String, DomainDelta>,
    pub proxy: BTreeMap<String, DomainDelta>,
}

impl DomainsSection {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.linked.is_empty() && self.parked.is_empty() && self.proxy.is_empty()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DomainDelta {
    pub added: Vec<Domain>,
    pub suppressed: Vec<Domain>,
    pub primary: Option<Domain>,
}

impl DomainDelta {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.suppressed.is_empty() && self.primary.is_none()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GroupsSection {
    pub order: Vec<String>,
    pub members: BTreeMap<String, String>,
}

impl GroupsSection {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.order.is_empty() && self.members.is_empty()
    }
}

pub const RESERVED_GROUP_NAME: &str = "Unallocated";

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TunnelSection {
    pub named: BTreeMap<String, String>,
    pub sites: BTreeMap<String, String>,
}

pub const DEFAULT_DUMP_PORT: u16 = 2304;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DumpsSection {
    pub enabled: bool,
    pub port: u16,
    pub persist: bool,
    pub features: BTreeMap<String, bool>,
}

impl Default for DumpsSection {
    fn default() -> Self {
        Self {
            enabled: false,
            port: DEFAULT_DUMP_PORT,
            persist: false,
            features: BTreeMap::new(),
        }
    }
}

impl Config {
    pub fn from_toml(s: &str) -> Result<Self, crate::ConfigError> {
        crate::parse::parse_toml(s)
    }

    pub fn to_toml(&self) -> Result<String, crate::ConfigError> {
        crate::serialize::to_toml(self)
    }

    pub fn validate(&self) -> Result<(), crate::ConfigError> {
        crate::parse::validate(self)
    }

    pub fn load(path: &std::path::Path) -> Result<Self, crate::ConfigError> {
        crate::io::load(path)
    }

    pub fn save(&self, path: &std::path::Path) -> Result<(), crate::ConfigError> {
        crate::io::save(self, path)
    }
}

pub const DEFAULT_DNS_PORT: u16 = 1053;

pub const DEFAULT_UPDATE_CHANNEL: &str = "stable";

pub const UPDATE_CHANNELS: &[&str] = &["stable", "edge"];

pub const DEFAULT_SYMLINK_PROTECTION: bool = true;

pub const DEFAULT_MCP_ENABLED: bool = false;

pub const DEFAULT_LAN_ENABLED: bool = false;

pub const DEFAULT_LAN_SETUP_PORT: u16 = 7073;

pub const FIRST_UNPRIVILEGED_PORT: u16 = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ports {
    pub http: u16,
    pub https: u16,
    pub fallback_http: u16,
    pub fallback_https: u16,
}

impl Ports {
    #[must_use]
    pub const fn well_known() -> Self {
        Self {
            http: 80,
            https: 443,
            fallback_http: 8080,
            fallback_https: 8443,
        }
    }

    #[must_use]
    pub const fn unprivileged() -> Self {
        Self {
            http: 8080,
            https: 8443,
            fallback_http: 8080,
            fallback_https: 8443,
        }
    }
}

impl Default for Ports {
    fn default() -> Self {
        Self::well_known()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhpSection {
    pub default: PhpVersion,
    pub settings: BTreeMap<String, String>,
    pub extensions: BTreeMap<PhpVersion, Vec<ExtEntry>>,
    pub version_settings: BTreeMap<PhpVersion, BTreeMap<String, String>>,
    pub directives: BTreeMap<PhpVersion, BTreeMap<String, String>>,
    pub pool: BTreeMap<PhpVersion, BTreeMap<String, String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtEntry {
    pub name: String,
    pub path: String,
    pub zend: bool,
}

impl Default for PhpSection {
    fn default() -> Self {
        Self {
            default: PhpVersion::new(8, 3),
            settings: kaarrot_core::domain::php_settings::default_settings()
                .into_iter()
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .collect(),
            extensions: BTreeMap::new(),
            version_settings: BTreeMap::new(),
            directives: BTreeMap::new(),
            pool: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParkedSection {
    pub paths: BTreeSet<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SiteOverride {
    pub php: Option<PhpVersion>,
    pub secure: Option<bool>,
    pub web_root: Option<String>,
    pub wp_auto_login: Option<bool>,
    pub wp_auto_login_user: Option<String>,
    pub front_controller: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServicesSection {
    pub instances: BTreeMap<String, ServiceInstance>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceInstance {
    pub version: Option<String>,
    pub port: Option<u16>,
    pub site: Option<String>,
    pub enabled: bool,
    pub overrides: BTreeMap<String, String>,
}

impl Default for ServiceInstance {
    fn default() -> Self {
        Self {
            version: None,
            port: None,
            site: None,
            enabled: true,
            overrides: BTreeMap::new(),
        }
    }
}

pub const DEFAULT_MAIL_PORT: u16 = 2525;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MailSection {
    pub enabled: bool,
    pub port: u16,
}

impl Default for MailSection {
    fn default() -> Self {
        Self {
            enabled: true,
            port: DEFAULT_MAIL_PORT,
        }
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    #[test]
    fn default_config_carries_current_version() {
        assert_eq!(Config::default().version, crate::CURRENT_VERSION);
    }

    #[test]
    fn default_ports_is_well_known() {
        assert_eq!(Ports::default(), Ports::well_known());
        assert_eq!(Ports::well_known().http, 80);
        assert_eq!(Ports::well_known().https, 443);
    }

    #[test]
    fn unprivileged_ports_match_documented_fallback() {
        assert_eq!(Ports::unprivileged().http, 8080);
        assert_eq!(Ports::unprivileged().https, 8443);
    }

    #[test]
    fn default_php_section_is_8_3() {
        assert_eq!(PhpSection::default().default, PhpVersion::new(8, 3));
    }

    #[test]
    fn default_parked_and_services_empty() {
        assert!(ParkedSection::default().paths.is_empty());
        assert!(ServicesSection::default().instances.is_empty());
    }

    #[test]
    fn default_service_instance_is_enabled_and_unpinned() {
        let inst = ServiceInstance::default();
        assert!(inst.enabled);
        assert_eq!(inst.version, None);
        assert_eq!(inst.port, None);
        assert!(inst.overrides.is_empty());
    }

    #[test]
    fn default_groups_empty() {
        let g = &Config::default().groups;
        assert!(g.is_empty());
        assert!(g.order.is_empty());
        assert!(g.members.is_empty());
    }

    #[test]
    fn default_overrides_empty() {
        assert!(Config::default().overrides.is_empty());
        assert_eq!(
            SiteOverride::default(),
            SiteOverride {
                php: None,
                secure: None,
                web_root: None,
                wp_auto_login: None,
                wp_auto_login_user: None,
                front_controller: None,
            }
        );
    }
}
