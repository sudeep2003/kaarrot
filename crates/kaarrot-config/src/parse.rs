use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::str::FromStr;

use serde::Deserialize;

use crate::error::ValidateErrorReason;
use crate::schema::{
    Config, DumpsSection, MailSection, ParkedSection, PhpSection, Ports, ServiceInstance,
    ServicesSection,
};
use crate::ConfigError;

pub(crate) const KNOWN_SINGLE_SERVICES: &[&str] =
    &["mysql", "mariadb", "meilisearch", "postgres", "redis"];

pub(crate) const KNOWN_PER_SITE_SERVICES: &[&str] = &["reverb"];

pub(crate) fn split_wire_id(key: &str) -> (&str, Option<&str>) {
    match key.split_once(':') {
        Some((ty, site)) => (ty, Some(site)),
        None => (key, None),
    }
}

fn default_autostart_for_key(key: &str) -> bool {
    let (ty, _) = split_wire_id(key);
    !KNOWN_PER_SITE_SERVICES.contains(&ty)
}

fn is_valid_site_label(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 63
        && !s.starts_with('-')
        && !s.ends_with('-')
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Wire {
    version: u32,
    #[serde(default = "default_tld_str")]
    tld: String,
    #[serde(default = "default_dns_port")]
    dns_port: u16,
    #[serde(default = "default_update_channel")]
    update_channel: String,
    #[serde(default = "default_symlink_protection")]
    symlink_protection: bool,
    #[serde(default = "default_mcp_enabled")]
    mcp_enabled: bool,
    #[serde(default = "default_lan_enabled")]
    lan_enabled: bool,
    #[serde(default = "default_lan_setup_port")]
    lan_setup_port: u16,
    #[serde(default)]
    ports: PortsWire,
    #[serde(default)]
    php: PhpSectionWire,
    #[serde(default)]
    parked: ParkedSectionWire,
    #[serde(default)]
    linked: Vec<SiteWire>,
    #[serde(default)]
    overrides: Vec<OverrideWire>,
    #[serde(default)]
    services: BTreeMap<String, ServiceInstanceWire>,
    #[serde(default)]
    mail: MailSectionWire,
    #[serde(default)]
    dumps: DumpsSectionWire,
    #[serde(default)]
    tunnel: TunnelSectionWire,
    #[serde(default)]
    groups: GroupsSectionWire,
    #[serde(default)]
    domains: DomainsSectionWire,
    #[serde(default)]
    proxies: Vec<ProxyWire>,
    #[serde(default)]
    proxy_rules: ProxyRulesSectionWire,
    #[serde(default)]
    route_rules: RouteRulesSectionWire,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProxyWire {
    name: String,
    target: String,
    #[serde(default)]
    secure: bool,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProxyRulesSectionWire {
    #[serde(default)]
    linked: BTreeMap<String, Vec<ProxyRuleWire>>,
    #[serde(default)]
    parked: BTreeMap<String, Vec<ProxyRuleWire>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProxyRuleWire {
    prefix: String,
    target: String,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RouteRulesSectionWire {
    #[serde(default)]
    linked: BTreeMap<String, Vec<RouteRuleWire>>,
    #[serde(default)]
    parked: BTreeMap<String, Vec<RouteRuleWire>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RouteRuleWire {
    prefix: String,
    target: String,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct DomainsSectionWire {
    #[serde(default)]
    linked: BTreeMap<String, DomainDeltaWire>,
    #[serde(default)]
    parked: BTreeMap<String, DomainDeltaWire>,
    #[serde(default)]
    proxy: BTreeMap<String, DomainDeltaWire>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct DomainDeltaWire {
    #[serde(default)]
    added: Vec<String>,
    #[serde(default)]
    suppressed: Vec<String>,
    #[serde(default)]
    primary: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct GroupsSectionWire {
    #[serde(default)]
    order: Vec<String>,
    #[serde(default)]
    members: BTreeMap<String, String>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct TunnelSectionWire {
    #[serde(default)]
    named: BTreeMap<String, String>,
    #[serde(default)]
    sites: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DumpsSectionWire {
    #[serde(default)]
    enabled: bool,
    #[serde(default = "default_dump_port")]
    port: u16,
    #[serde(default)]
    persist: bool,
    #[serde(default)]
    features: BTreeMap<String, bool>,
}

impl Default for DumpsSectionWire {
    fn default() -> Self {
        Self {
            enabled: false,
            port: crate::schema::DEFAULT_DUMP_PORT,
            persist: false,
            features: BTreeMap::new(),
        }
    }
}

fn default_dump_port() -> u16 {
    crate::schema::DEFAULT_DUMP_PORT
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PortsWire {
    http: u16,
    https: u16,
    #[serde(default = "default_fallback_http")]
    fallback_http: u16,
    #[serde(default = "default_fallback_https")]
    fallback_https: u16,
}

fn default_fallback_http() -> u16 {
    Ports::default().fallback_http
}

fn default_fallback_https() -> u16 {
    Ports::default().fallback_https
}

impl Default for PortsWire {
    fn default() -> Self {
        let p = Ports::default();
        Self {
            http: p.http,
            https: p.https,
            fallback_http: p.fallback_http,
            fallback_https: p.fallback_https,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PhpSectionWire {
    default: String,
    #[serde(default)]
    settings: BTreeMap<String, String>,
    #[serde(default)]
    extensions: BTreeMap<String, Vec<ExtEntryWire>>,
    #[serde(default)]
    version_settings: BTreeMap<String, BTreeMap<String, String>>,
    #[serde(default)]
    directives: BTreeMap<String, BTreeMap<String, String>>,
    #[serde(default)]
    pool: BTreeMap<String, BTreeMap<String, String>>,
}

impl Default for PhpSectionWire {
    fn default() -> Self {
        Self {
            default: PhpSection::default().default.to_string(),
            settings: BTreeMap::new(),
            extensions: BTreeMap::new(),
            version_settings: BTreeMap::new(),
            directives: BTreeMap::new(),
            pool: BTreeMap::new(),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExtEntryWire {
    #[serde(default)]
    name: Option<String>,
    path: String,
    #[serde(default)]
    zend: bool,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct ParkedSectionWire {
    #[serde(default)]
    paths: BTreeSet<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ServiceInstanceWire {
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    port: Option<u16>,
    #[serde(default)]
    site: Option<String>,
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default)]
    overrides: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MailSectionWire {
    #[serde(default = "default_mail_enabled")]
    enabled: bool,
    #[serde(default = "default_mail_port")]
    port: u16,
}

impl Default for MailSectionWire {
    fn default() -> Self {
        let m = MailSection::default();
        Self {
            enabled: m.enabled,
            port: m.port,
        }
    }
}

fn default_mail_enabled() -> bool {
    MailSection::default().enabled
}

fn default_mail_port() -> u16 {
    MailSection::default().port
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SiteWire {
    name: String,
    document_root: PathBuf,
    #[serde(default)]
    web_subpath: PathBuf,
    php: String,
    secure: bool,
    kind: kaarrot_core::domain::SiteKind,
    #[serde(default)]
    wp_auto_login: bool,
    #[serde(default)]
    wp_auto_login_user: Option<String>,
    #[serde(default)]
    front_controller: Option<bool>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct OverrideWire {
    path: String,
    #[serde(default)]
    php: Option<String>,
    #[serde(default)]
    secure: Option<bool>,
    #[serde(default)]
    web_root: Option<String>,
    #[serde(default)]
    wp_auto_login: Option<bool>,
    #[serde(default)]
    wp_auto_login_user: Option<String>,
    #[serde(default)]
    front_controller: Option<bool>,
}

fn default_tld_str() -> String {
    kaarrot_core::domain::Tld::default().as_str().to_owned()
}

fn default_dns_port() -> u16 {
    crate::schema::DEFAULT_DNS_PORT
}

fn default_update_channel() -> String {
    crate::schema::DEFAULT_UPDATE_CHANNEL.to_owned()
}

fn default_symlink_protection() -> bool {
    crate::schema::DEFAULT_SYMLINK_PROTECTION
}

fn default_mcp_enabled() -> bool {
    crate::schema::DEFAULT_MCP_ENABLED
}

fn default_lan_enabled() -> bool {
    crate::schema::DEFAULT_LAN_ENABLED
}

fn default_lan_setup_port() -> u16 {
    crate::schema::DEFAULT_LAN_SETUP_PORT
}

pub(crate) fn parse_toml(s: &str) -> Result<Config, ConfigError> {
    let mut value: toml::Value = toml::from_str(s)?;
    let found = crate::migrate::read_version(&value)?;
    if found > crate::CURRENT_VERSION {
        return Err(ConfigError::UnsupportedVersion {
            found,
            current: crate::CURRENT_VERSION,
        });
    }
    if found < crate::CURRENT_VERSION {
        crate::migrate::up(&mut value, found)?;
    }
    let wire: Wire = value.try_into()?;
    let cfg = Config::try_from(wire)?;
    validate(&cfg)?;
    Ok(cfg)
}

impl TryFrom<Wire> for Config {
    type Error = ConfigError;

    #[allow(clippy::too_many_lines)]
    fn try_from(w: Wire) -> Result<Self, ConfigError> {
        if w.version != crate::CURRENT_VERSION {
            return Err(ConfigError::UnsupportedVersion {
                found: w.version,
                current: crate::CURRENT_VERSION,
            });
        }
        let tld = kaarrot_core::domain::Tld::new(&w.tld)?;
        let php = PhpSection {
            default: kaarrot_core::domain::PhpVersion::from_str(&w.php.default)?,
            settings: w.php.settings,
            extensions: convert_extensions(w.php.extensions)?,
            version_settings: convert_version_settings(w.php.version_settings)?,
            directives: convert_directives(w.php.directives)?,
            pool: convert_pool(w.php.pool)?,
        };
        let ports = Ports {
            http: w.ports.http,
            https: w.ports.https,
            fallback_http: w.ports.fallback_http,
            fallback_https: w.ports.fallback_https,
        };
        let parked = ParkedSection {
            paths: w.parked.paths,
        };
        let mut overrides = BTreeMap::new();
        for o in w.overrides {
            let php = o
                .php
                .map(|s| kaarrot_core::domain::PhpVersion::from_str(&s))
                .transpose()?;
            overrides.insert(
                o.path,
                crate::schema::SiteOverride {
                    php,
                    secure: o.secure,
                    web_root: o.web_root,
                    wp_auto_login: o.wp_auto_login,
                    wp_auto_login_user: o.wp_auto_login_user,
                    front_controller: o.front_controller,
                },
            );
        }
        let services = ServicesSection {
            instances: w
                .services
                .into_iter()
                .map(|(name, inst)| {
                    let enabled = inst
                        .enabled
                        .unwrap_or_else(|| default_autostart_for_key(&name));
                    let overrides = convert_service_overrides(&name, inst.overrides);
                    (
                        name,
                        ServiceInstance {
                            version: inst.version,
                            port: inst.port,
                            site: inst.site,
                            enabled,
                            overrides,
                        },
                    )
                })
                .collect(),
        };
        let linked = convert_linked(w.linked)?;
        let mail = MailSection {
            enabled: w.mail.enabled,
            port: w.mail.port,
        };
        let dumps = DumpsSection {
            enabled: w.dumps.enabled,
            port: w.dumps.port,
            persist: w.dumps.persist,
            features: w.dumps.features,
        };
        let tunnel = crate::schema::TunnelSection {
            named: w.tunnel.named,
            sites: w.tunnel.sites,
        };
        let groups = crate::schema::GroupsSection {
            order: w.groups.order,
            members: w.groups.members,
        };
        let domains = crate::schema::DomainsSection {
            linked: convert_domain_deltas(w.domains.linked)?,
            parked: convert_domain_deltas(w.domains.parked)?,
            proxy: convert_domain_deltas(w.domains.proxy)?,
        };
        let proxies = convert_proxies(w.proxies)?;
        let proxy_rules = crate::schema::ProxyRulesSection {
            linked: convert_proxy_rules(w.proxy_rules.linked)?,
            parked: convert_proxy_rules(w.proxy_rules.parked)?,
        };
        let route_rules = crate::schema::RouteRulesSection {
            linked: convert_route_rules(w.route_rules.linked)?,
            parked: convert_route_rules(w.route_rules.parked)?,
        };
        Ok(Config {
            version: crate::CURRENT_VERSION,
            tld,
            dns_port: w.dns_port,
            update_channel: w.update_channel,
            symlink_protection: w.symlink_protection,
            mcp_enabled: w.mcp_enabled,
            lan_enabled: w.lan_enabled,
            lan_setup_port: w.lan_setup_port,
            ports,
            php,
            parked,
            linked,
            overrides,
            services,
            mail,
            dumps,
            tunnel,
            groups,
            domains,
            proxies,
            proxy_rules,
            route_rules,
        })
    }
}

fn convert_proxies(wire: Vec<ProxyWire>) -> Result<Vec<kaarrot_core::domain::ProxySite>, ConfigError> {
    wire.into_iter()
        .map(|p| {
            let target = kaarrot_core::domain::UpstreamTarget::from_url_str(&p.target)?;
            let mut proxy = kaarrot_core::domain::ProxySite::new(&p.name, target)?;
            proxy.set_secure(p.secure);
            Ok(proxy)
        })
        .collect()
}

fn convert_proxy_rules(
    wire: BTreeMap<String, Vec<ProxyRuleWire>>,
) -> Result<BTreeMap<String, Vec<kaarrot_core::domain::ProxyRule>>, ConfigError> {
    wire.into_iter()
        .map(|(key, rules)| {
            let rules = rules
                .into_iter()
                .map(|r| {
                    let target = kaarrot_core::domain::UpstreamTarget::from_url_str(&r.target)?;
                    Ok(kaarrot_core::domain::ProxyRule::new(&r.prefix, target)?)
                })
                .collect::<Result<Vec<_>, ConfigError>>()?;
            Ok((key, rules))
        })
        .collect()
}

fn convert_route_rules(
    wire: BTreeMap<String, Vec<RouteRuleWire>>,
) -> Result<BTreeMap<String, Vec<kaarrot_core::domain::RouteRule>>, ConfigError> {
    wire.into_iter()
        .map(|(key, rules)| {
            let rules = rules
                .into_iter()
                .map(|r| Ok(kaarrot_core::domain::RouteRule::new(&r.prefix, &r.target)?))
                .collect::<Result<Vec<_>, ConfigError>>()?;
            Ok((key, rules))
        })
        .collect()
}

fn convert_domain_deltas(
    wire: BTreeMap<String, DomainDeltaWire>,
) -> Result<BTreeMap<String, crate::schema::DomainDelta>, ConfigError> {
    let mut out = BTreeMap::new();
    for (key, delta) in wire {
        let added = parse_domain_list(delta.added)?;
        let suppressed = parse_domain_list(delta.suppressed)?;
        let primary = delta
            .primary
            .map(|s| kaarrot_core::domain::Domain::parse_subpart(&s))
            .transpose()?;
        out.insert(
            key,
            crate::schema::DomainDelta {
                added,
                suppressed,
                primary,
            },
        );
    }
    Ok(out)
}

fn parse_domain_list(subs: Vec<String>) -> Result<Vec<kaarrot_core::domain::Domain>, ConfigError> {
    subs.into_iter()
        .map(|s| kaarrot_core::domain::Domain::parse_subpart(&s).map_err(ConfigError::from))
        .collect()
}

fn convert_linked(wire: Vec<SiteWire>) -> Result<Vec<kaarrot_core::domain::Site>, ConfigError> {
    let mut linked = Vec::with_capacity(wire.len());
    for sw in wire {
        let php_v = kaarrot_core::domain::PhpVersion::from_str(&sw.php)?;
        let mut s = match sw.kind {
            kaarrot_core::domain::SiteKind::Linked => {
                kaarrot_core::domain::Site::linked(&sw.name, sw.document_root, php_v)?
            }
            kaarrot_core::domain::SiteKind::Parked => {
                kaarrot_core::domain::Site::parked(&sw.name, sw.document_root, php_v)?
            }
        };
        s.set_secure(sw.secure);
        s.set_web_subpath(sw.web_subpath);
        s.set_wp_auto_login(sw.wp_auto_login);
        s.set_wp_auto_login_user(sw.wp_auto_login_user);
        s.set_front_controller(sw.front_controller);
        linked.push(s);
    }
    Ok(linked)
}

fn convert_extensions(
    wire: BTreeMap<String, Vec<ExtEntryWire>>,
) -> Result<BTreeMap<kaarrot_core::domain::PhpVersion, Vec<crate::schema::ExtEntry>>, ConfigError> {
    let mut out = BTreeMap::new();
    for (ver, entries) in wire {
        let v = kaarrot_core::domain::PhpVersion::from_str(&ver)?;
        let converted = entries
            .into_iter()
            .map(|e| {
                let name = e
                    .name
                    .or_else(|| kaarrot_core::domain::php_extensions::default_name_from_path(&e.path))
                    .unwrap_or_default();
                crate::schema::ExtEntry {
                    name,
                    path: e.path,
                    zend: e.zend,
                }
            })
            .collect();
        out.insert(v, converted);
    }
    Ok(out)
}

fn convert_version_settings(
    wire: BTreeMap<String, BTreeMap<String, String>>,
) -> Result<BTreeMap<kaarrot_core::domain::PhpVersion, BTreeMap<String, String>>, ConfigError> {
    let mut out = BTreeMap::new();
    for (ver, entries) in wire {
        let v = kaarrot_core::domain::PhpVersion::from_str(&ver)?;
        let kept: BTreeMap<String, String> = entries
            .into_iter()
            .filter(|(k, val)| kaarrot_core::domain::php_settings::validate_value(k, val).is_ok())
            .collect();
        if !kept.is_empty() {
            out.insert(v, kept);
        }
    }
    Ok(out)
}

fn convert_directives(
    wire: BTreeMap<String, BTreeMap<String, String>>,
) -> Result<BTreeMap<kaarrot_core::domain::PhpVersion, BTreeMap<String, String>>, ConfigError> {
    use kaarrot_core::domain::php_directives;
    let mut out = BTreeMap::new();
    for (ver, entries) in wire {
        let v = kaarrot_core::domain::PhpVersion::from_str(&ver)?;
        let kept: BTreeMap<String, String> = entries
            .into_iter()
            .filter(|(k, val)| {
                php_directives::validate_name(k).is_ok()
                    && php_directives::validate_value(val).is_ok()
                    && php_directives::reserved(k).is_none()
            })
            .collect();
        if !kept.is_empty() {
            out.insert(v, kept);
        }
    }
    Ok(out)
}

fn convert_pool(
    wire: BTreeMap<String, BTreeMap<String, String>>,
) -> Result<BTreeMap<kaarrot_core::domain::PhpVersion, BTreeMap<String, String>>, ConfigError> {
    use kaarrot_core::domain::php_pool;
    let mut out = BTreeMap::new();
    for (ver, entries) in wire {
        let v = kaarrot_core::domain::PhpVersion::from_str(&ver)?;
        let kept: BTreeMap<String, String> = entries
            .into_iter()
            .filter(|(k, val)| {
                php_pool::validate_name(k).is_ok() && php_pool::validate_value(val).is_ok()
            })
            .collect();
        if !kept.is_empty() {
            out.insert(v, kept);
        }
    }
    Ok(out)
}

fn convert_service_overrides(
    key: &str,
    wire: BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    use kaarrot_core::domain::service_directives;
    let (ty, _) = split_wire_id(key);
    let Some(dialect) = service_directives::dialect_for(ty) else {
        return BTreeMap::new();
    };
    wire.into_iter()
        .filter(|(k, val)| {
            service_directives::validate_name(k).is_ok()
                && service_directives::validate_value(dialect, val).is_ok()
                && service_directives::reserved(dialect, k).is_none()
        })
        .collect()
}

pub(crate) fn validate(c: &Config) -> Result<(), ConfigError> {
    validate_ports(c)?;
    validate_unique_linked(c)?;
    validate_nonempty_paths(c)?;
    validate_web_roots(c)?;
    validate_known_services(c)?;
    validate_php_settings(c)?;
    validate_php_extensions(c)?;
    validate_update_channel(c)?;
    validate_tunnel(c)?;
    validate_groups(c)?;
    validate_domains(c)?;
    validate_proxies(c)?;
    validate_route_rules(c)?;
    Ok(())
}

fn validate_proxies(c: &Config) -> Result<(), ConfigError> {
    let dotted_tld = format!(".{}", c.tld.as_str());
    let targets_loop = |t: &kaarrot_core::domain::UpstreamTarget| {
        t.host() == c.tld.as_str() || t.host().ends_with(&dotted_tld)
    };

    let linked_names: BTreeSet<&str> = c.linked.iter().map(kaarrot_core::domain::Site::name).collect();
    let mut seen_proxy: BTreeSet<&str> = BTreeSet::new();
    for p in &c.proxies {
        if linked_names.contains(p.name()) || !seen_proxy.insert(p.name()) {
            return Err(ve(ValidateErrorReason::ProxyNameCollision));
        }
        if targets_loop(p.target()) {
            return Err(ve(ValidateErrorReason::ProxyTargetLoop));
        }
    }

    for (site, rules) in &c.proxy_rules.linked {
        if !linked_names.contains(site.as_str()) {
            return Err(ve(ValidateErrorReason::ProxyRuleUnknownSite));
        }
        validate_rule_set(rules, &targets_loop)?;
    }
    for rules in c.proxy_rules.parked.values() {
        validate_rule_set(rules, &targets_loop)?;
    }
    Ok(())
}

fn validate_route_rules(c: &Config) -> Result<(), ConfigError> {
    let linked_names: BTreeSet<&str> = c.linked.iter().map(kaarrot_core::domain::Site::name).collect();
    for (site, rules) in &c.route_rules.linked {
        if !linked_names.contains(site.as_str()) {
            return Err(ve(ValidateErrorReason::RouteRuleUnknownSite));
        }
        validate_route_rule_set(rules)?;
    }
    for rules in c.route_rules.parked.values() {
        validate_route_rule_set(rules)?;
    }
    Ok(())
}

fn validate_route_rule_set(rules: &[kaarrot_core::domain::RouteRule]) -> Result<(), ConfigError> {
    let mut seen_prefix: BTreeSet<&str> = BTreeSet::new();
    for r in rules {
        if !seen_prefix.insert(r.prefix()) {
            return Err(ve(ValidateErrorReason::RouteRuleDuplicatePrefix));
        }
    }
    Ok(())
}

fn validate_rule_set(
    rules: &[kaarrot_core::domain::ProxyRule],
    targets_loop: &impl Fn(&kaarrot_core::domain::UpstreamTarget) -> bool,
) -> Result<(), ConfigError> {
    let mut seen_prefix: BTreeSet<&str> = BTreeSet::new();
    for r in rules {
        if !seen_prefix.insert(r.prefix()) {
            return Err(ve(ValidateErrorReason::ProxyRuleDuplicatePrefix));
        }
        if targets_loop(r.target()) {
            return Err(ve(ValidateErrorReason::ProxyTargetLoop));
        }
    }
    Ok(())
}

fn validate_php_extensions(c: &Config) -> Result<(), ConfigError> {
    for entries in c.php.extensions.values() {
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        for e in entries {
            if kaarrot_core::domain::php_extensions::validate_entry(&e.name, &e.path, e.zend).is_err() {
                return Err(ve(ValidateErrorReason::InvalidPhpExtension));
            }
            if !seen.insert(e.name.as_str()) {
                return Err(ve(ValidateErrorReason::DuplicateExtensionName));
            }
        }
    }
    Ok(())
}

fn validate_domains(c: &Config) -> Result<(), ConfigError> {
    for delta in c
        .domains
        .linked
        .values()
        .chain(c.domains.parked.values())
        .chain(c.domains.proxy.values())
    {
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        for d in &delta.added {
            if !seen.insert(d.as_str()) {
                return Err(ve(ValidateErrorReason::DomainAddedDuplicate));
            }
        }
        for s in &delta.suppressed {
            if seen.contains(s.as_str()) {
                return Err(ve(ValidateErrorReason::DomainAddedSuppressedOverlap));
            }
        }
        if let Some(p) = &delta.primary {
            if p.is_wildcard() {
                return Err(ve(ValidateErrorReason::DomainPrimaryWildcard));
            }
        }
    }
    Ok(())
}

fn validate_groups(c: &Config) -> Result<(), ConfigError> {
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for name in &c.groups.order {
        if name.is_empty() {
            return Err(ve(ValidateErrorReason::GroupNameEmpty));
        }
        if name.eq_ignore_ascii_case(crate::schema::RESERVED_GROUP_NAME) {
            return Err(ve(ValidateErrorReason::GroupNameReserved));
        }
        if !seen.insert(name.to_ascii_lowercase()) {
            return Err(ve(ValidateErrorReason::GroupDuplicate));
        }
    }
    for group in c.groups.members.values() {
        if !seen.contains(&group.to_ascii_lowercase()) {
            return Err(ve(ValidateErrorReason::GroupMemberDangling));
        }
    }
    Ok(())
}

fn validate_tunnel(c: &Config) -> Result<(), ConfigError> {
    if c.tunnel.named.len() > 1 {
        return Err(ve(ValidateErrorReason::TunnelMultipleNamed));
    }
    for (name, uuid) in &c.tunnel.named {
        if name.is_empty() || uuid.is_empty() {
            return Err(ve(ValidateErrorReason::TunnelEntryEmpty));
        }
        if !is_safe_key(name) || !is_safe_key(uuid) {
            return Err(ve(ValidateErrorReason::TunnelKeyInvalid));
        }
    }
    let mut seen_hostnames = std::collections::BTreeSet::new();
    for (site, hostname) in &c.tunnel.sites {
        if site.is_empty() || hostname.is_empty() {
            return Err(ve(ValidateErrorReason::TunnelEntryEmpty));
        }
        if !is_safe_key(site) {
            return Err(ve(ValidateErrorReason::TunnelKeyInvalid));
        }
        if !is_plausible_hostname(hostname) {
            return Err(ve(ValidateErrorReason::TunnelHostnameInvalid));
        }
        if !seen_hostnames.insert(hostname.as_str()) {
            return Err(ve(ValidateErrorReason::TunnelDuplicateHostname));
        }
    }
    Ok(())
}

fn is_safe_key(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s != "."
        && s != ".."
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
}

fn is_plausible_hostname(host: &str) -> bool {
    if host.is_empty() || host.len() > 253 {
        return false;
    }
    let mut labels = 0usize;
    for label in host.split('.') {
        labels += 1;
        if !is_hostname_label(label) {
            return false;
        }
    }
    labels >= 2
}

fn is_hostname_label(label: &str) -> bool {
    !label.is_empty()
        && label.len() <= 63
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn validate_update_channel(c: &Config) -> Result<(), ConfigError> {
    if !crate::schema::UPDATE_CHANNELS.contains(&c.update_channel.as_str()) {
        return Err(ve(ValidateErrorReason::InvalidUpdateChannel));
    }
    Ok(())
}

fn validate_ports(c: &Config) -> Result<(), ConfigError> {
    if c.ports.http == 0 {
        return Err(ve(ValidateErrorReason::HttpPortZero));
    }
    if c.ports.https == 0 {
        return Err(ve(ValidateErrorReason::HttpsPortZero));
    }
    if c.ports.http == c.ports.https {
        return Err(ve(ValidateErrorReason::HttpHttpsPortsEqual));
    }
    if c.ports.fallback_http < crate::schema::FIRST_UNPRIVILEGED_PORT
        || c.ports.fallback_https < crate::schema::FIRST_UNPRIVILEGED_PORT
    {
        return Err(ve(ValidateErrorReason::FallbackPortPrivileged));
    }
    if c.ports.fallback_http == c.ports.fallback_https {
        return Err(ve(ValidateErrorReason::FallbackPortsEqual));
    }
    if c.mail.port == 0 {
        return Err(ve(ValidateErrorReason::MailPortZero));
    }
    if c.dumps.port == 0 {
        return Err(ve(ValidateErrorReason::DumpsPortZero));
    }
    if c.lan_setup_port < crate::schema::FIRST_UNPRIVILEGED_PORT {
        return Err(ve(ValidateErrorReason::LanSetupPortPrivileged));
    }
    Ok(())
}

fn validate_unique_linked(c: &Config) -> Result<(), ConfigError> {
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    for s in &c.linked {
        if !seen.insert(s.name()) {
            return Err(ve(ValidateErrorReason::DuplicateLinkedSite));
        }
    }
    Ok(())
}

fn validate_nonempty_paths(c: &Config) -> Result<(), ConfigError> {
    for p in &c.parked.paths {
        if p.is_empty() {
            return Err(ve(ValidateErrorReason::ParkedPathEmpty));
        }
    }
    for key in c.overrides.keys() {
        if key.is_empty() {
            return Err(ve(ValidateErrorReason::OverridePathEmpty));
        }
    }
    Ok(())
}

fn validate_web_roots(c: &Config) -> Result<(), ConfigError> {
    for s in &c.linked {
        if web_root_escapes(s.web_subpath()) {
            return Err(ve(ValidateErrorReason::WebRootEscapes));
        }
    }
    for ov in c.overrides.values() {
        if let Some(w) = &ov.web_root {
            if web_root_escapes(std::path::Path::new(w)) {
                return Err(ve(ValidateErrorReason::WebRootEscapes));
            }
        }
    }
    Ok(())
}

fn validate_known_services(c: &Config) -> Result<(), ConfigError> {
    for (key, inst) in &c.services.instances {
        let (ty, site) = split_wire_id(key);
        if KNOWN_SINGLE_SERVICES.contains(&ty) {
            if site.is_some() {
                return Err(ve(ValidateErrorReason::UnknownService));
            }
        } else if KNOWN_PER_SITE_SERVICES.contains(&ty) {
            match site {
                Some(s) if is_valid_site_label(s) => {}
                _ => return Err(ve(ValidateErrorReason::UnknownService)),
            }
        } else {
            return Err(ve(ValidateErrorReason::UnknownService));
        }
        if let Some(field) = inst.site.as_deref() {
            if Some(field) != site {
                return Err(ve(ValidateErrorReason::UnknownService));
            }
        }
    }
    Ok(())
}

fn validate_php_settings(c: &Config) -> Result<(), ConfigError> {
    for (k, v) in &c.php.settings {
        if kaarrot_core::domain::php_settings::validate_value(k, v).is_err() {
            return Err(ve(ValidateErrorReason::InvalidPhpSetting));
        }
    }
    Ok(())
}

fn ve(reason: ValidateErrorReason) -> ConfigError {
    ConfigError::Validate { reason }
}

fn web_root_escapes(p: &std::path::Path) -> bool {
    use std::path::Component;
    p.components()
        .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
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
    use crate::error::MigrationErrorReason;

    #[test]
    fn parse_default_toml_round_trips() {
        let s = Config::default().to_toml().unwrap();
        let back = Config::from_toml(&s).unwrap();
        assert_eq!(back, Config::default());
    }

    #[test]
    fn parse_rejects_missing_version() {
        match Config::from_toml("tld = \"test\"\n") {
            Err(ConfigError::Migration {
                reason: MigrationErrorReason::MissingVersion,
            }) => {}
            other => panic!("expected MissingVersion, got {other:?}"),
        }
    }

    #[test]
    fn parse_rejects_non_integer_version() {
        match Config::from_toml("version = \"1\"\n") {
            Err(ConfigError::Migration {
                reason: MigrationErrorReason::NonIntegerVersion,
            }) => {}
            other => panic!("expected NonIntegerVersion, got {other:?}"),
        }
    }

    #[test]
    fn parse_rejects_negative_version() {
        match Config::from_toml("version = -1\n") {
            Err(ConfigError::Migration {
                reason: MigrationErrorReason::NonIntegerVersion,
            }) => {}
            other => panic!("expected NonIntegerVersion for negative, got {other:?}"),
        }
    }

    #[test]
    fn parse_rejects_future_version() {
        match Config::from_toml("version = 99\n") {
            Err(ConfigError::UnsupportedVersion {
                found: 99,
                current: 23,
            }) => {}
            other => panic!("expected UnsupportedVersion, got {other:?}"),
        }
    }

    #[test]
    fn parse_rejects_unknown_top_level_key() {
        let s = "version = 1\nbogus = true\n";
        assert!(matches!(Config::from_toml(s), Err(ConfigError::Parse(_))));
    }

    #[test]
    fn tunnel_section_parses_and_validates() {
        let s = "version = 8\n[tunnel.named]\nmysite = \"uuid-1\"\n\
                 [tunnel.sites]\napp = \"app.example.com\"\n";
        let c = Config::from_toml(s).unwrap();
        assert_eq!(
            c.tunnel.named.get("mysite").map(String::as_str),
            Some("uuid-1")
        );
        assert_eq!(
            c.tunnel.sites.get("app").map(String::as_str),
            Some("app.example.com")
        );
    }

    #[test]
    fn tunnel_rejects_non_hostname_and_empty_entries() {
        assert!(Config::from_toml("version = 8\n[tunnel.sites]\napp = \"nodot\"\n").is_err());
        assert!(Config::from_toml("version = 8\n[tunnel.sites]\napp = \"\"\n").is_err());
        assert!(Config::from_toml("version = 8\n[tunnel.named]\nmysite = \"\"\n").is_err());
    }

    #[test]
    fn tunnel_rejects_unsafe_keys_and_uuids() {
        let bad_site = "version = 8\n[tunnel.sites]\n\"../escape\" = \"app.example.com\"\n";
        assert!(matches!(
            Config::from_toml(bad_site),
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::TunnelKeyInvalid,
            })
        ));
        let bad_uuid = "version = 8\n[tunnel.named]\nmysite = \"../../etc\"\n";
        assert!(matches!(
            Config::from_toml(bad_uuid),
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::TunnelKeyInvalid,
            })
        ));
        let bad_name = "version = 8\n[tunnel.named]\n\"a/b\" = \"uuid-1\"\n";
        assert!(matches!(
            Config::from_toml(bad_name),
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::TunnelKeyInvalid,
            })
        ));
    }

    #[test]
    fn tunnel_rejects_more_than_one_named_tunnel() {
        let two = "version = 8\n[tunnel.named]\none = \"uuid-1\"\ntwo = \"uuid-2\"\n";
        assert!(matches!(
            Config::from_toml(two),
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::TunnelMultipleNamed,
            })
        ));
        let one = "version = 8\n[tunnel.named]\none = \"uuid-1\"\n";
        assert!(Config::from_toml(one).is_ok());
    }

    #[test]
    fn tunnel_rejects_duplicate_site_hostnames() {
        let dup = "version = 8\n[tunnel.sites]\n\
                   app = \"shared.example.com\"\nblog = \"shared.example.com\"\n";
        assert!(matches!(
            Config::from_toml(dup),
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::TunnelDuplicateHostname,
            })
        ));
        let unique = "version = 8\n[tunnel.sites]\n\
                      app = \"app.example.com\"\nblog = \"blog.example.com\"\n";
        assert!(Config::from_toml(unique).is_ok());
    }

    #[test]
    fn groups_section_parses_and_round_trips() {
        let s = "version = 10\n[groups]\norder = [\"Blog\", \"Shop\"]\n\
                 [groups.members]\napi = \"Blog\"\n";
        let c = Config::from_toml(s).unwrap();
        assert_eq!(c.groups.order, vec!["Blog".to_string(), "Shop".to_string()]);
        assert_eq!(
            c.groups.members.get("api").map(String::as_str),
            Some("Blog")
        );
        let back = Config::from_toml(&c.to_toml().unwrap()).unwrap();
        assert_eq!(back, c);
    }

    #[test]
    fn groups_absent_table_is_empty_and_migrates() {
        let c = Config::from_toml("version = 8\n").unwrap();
        assert!(c.groups.is_empty());
    }

    #[test]
    fn symlink_protection_absent_defaults_on_and_migrates() {
        let c = Config::from_toml("version = 10\n").unwrap();
        assert!(c.symlink_protection);
    }

    #[test]
    fn symlink_protection_false_parses_and_round_trips() {
        let s = "version = 12\nsymlink_protection = false\n";
        let c = Config::from_toml(s).unwrap();
        assert!(!c.symlink_protection);
        let back = Config::from_toml(&c.to_toml().unwrap()).unwrap();
        assert_eq!(back, c);
    }

    #[test]
    fn mcp_enabled_absent_defaults_off_and_migrates() {
        let c = Config::from_toml("version = 15\n").unwrap();
        assert!(!c.mcp_enabled);
    }

    #[test]
    fn mcp_enabled_true_parses_and_round_trips() {
        let s = "version = 16\nmcp_enabled = true\n";
        let c = Config::from_toml(s).unwrap();
        assert!(c.mcp_enabled);
        let back = Config::from_toml(&c.to_toml().unwrap()).unwrap();
        assert_eq!(back, c);
    }

    #[test]
    fn lan_enabled_absent_defaults_off_and_migrates() {
        let c = Config::from_toml("version = 17\n").unwrap();
        assert!(!c.lan_enabled);
        assert_eq!(c.lan_setup_port, crate::schema::DEFAULT_LAN_SETUP_PORT);
    }

    #[test]
    fn lan_enabled_true_parses_and_round_trips() {
        let s = "version = 17\nlan_enabled = true\nlan_setup_port = 9099\n";
        let c = Config::from_toml(s).unwrap();
        assert!(c.lan_enabled);
        assert_eq!(c.lan_setup_port, 9099);
        let back = Config::from_toml(&c.to_toml().unwrap()).unwrap();
        assert_eq!(back, c);
    }

    #[test]
    fn lan_setup_port_privileged_is_rejected() {
        let s = "version = 17\nlan_setup_port = 80\n";
        assert!(Config::from_toml(s).is_err());
    }

    #[test]
    fn domains_absent_table_is_empty_and_migrates() {
        let c = Config::from_toml("version = 10\n").unwrap();
        assert!(c.domains.is_empty());
    }

    #[test]
    fn domains_section_parses_subparts_and_round_trips() {
        let s = "version = 11\n[domains.linked.blog]\n\
                 added = [\"corp\", \"*.blog\"]\nsuppressed = [\"blog\"]\nprimary = \"corp\"\n";
        let c = Config::from_toml(s).unwrap();
        let delta = c.domains.linked.get("blog").unwrap();
        assert_eq!(delta.added.len(), 2);
        assert_eq!(delta.suppressed[0].as_str(), "blog");
        assert_eq!(delta.primary.as_ref().unwrap().as_str(), "corp");
        let back = Config::from_toml(&c.to_toml().unwrap()).unwrap();
        assert_eq!(back, c);
    }

    #[test]
    fn domains_proxy_deltas_parse_and_round_trip_with_a_dotted_key() {
        let s = "version = 22\n[domains.proxy.\"api.account\"]\n\
                 added = [\"corp\", \"*.api.account\"]\nprimary = \"corp\"\n";
        let c = Config::from_toml(s).unwrap();
        let delta = c.domains.proxy.get("api.account").unwrap();
        assert_eq!(delta.added.len(), 2);
        assert_eq!(delta.primary.as_ref().unwrap().as_str(), "corp");
        let emitted = c.to_toml().unwrap();
        assert!(
            emitted.contains("[domains.proxy.\"api.account\"]"),
            "dotted proxy key must be quoted: {emitted}"
        );
        let back = Config::from_toml(&emitted).unwrap();
        assert_eq!(back, c);
    }

    #[test]
    fn domains_proxy_rejects_structural_violations() {
        let dup = "version = 22\n[domains.proxy.reverb]\nadded = [\"corp\", \"corp\"]\n";
        assert!(matches!(
            Config::from_toml(dup),
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::DomainAddedDuplicate,
            })
        ));
        let wild = "version = 22\n[domains.proxy.reverb]\nadded = [\"*.reverb\"]\n\
                    primary = \"*.reverb\"\n";
        assert!(matches!(
            Config::from_toml(wild),
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::DomainPrimaryWildcard,
            })
        ));
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn v22_config_migrates_to_v23_changing_only_the_version_line() {
        let mut c = Config::default();
        c.domains.linked.insert(
            "blog".to_owned(),
            crate::DomainDelta {
                added: vec![kaarrot_core::domain::Domain::parse_subpart("corp").unwrap()],
                suppressed: vec![],
                primary: None,
            },
        );
        let v23 = c.to_toml().unwrap();
        let v22 = v23.replacen("version = 23\n", "version = 22\n", 1);
        assert_ne!(
            v22, v23,
            "the replace must actually downgrade the version line"
        );
        let migrated = Config::from_toml(&v22).unwrap();
        assert_eq!(migrated, c);
        assert_eq!(migrated.to_toml().unwrap(), v23);
    }

    #[test]
    fn front_controller_override_round_trips_both_values() {
        for value in [Some(true), Some(false)] {
            let mut c = Config::default();
            c.overrides.insert(
                "/srv/app".to_owned(),
                crate::schema::SiteOverride {
                    front_controller: value,
                    ..Default::default()
                },
            );
            let back = Config::from_toml(&c.to_toml().unwrap()).unwrap();
            assert_eq!(back, c, "round-trip for {value:?}");
            assert_eq!(
                back.overrides
                    .get("/srv/app")
                    .and_then(|o| o.front_controller),
                value
            );
        }
    }

    #[test]
    fn v12_override_without_front_controller_migrates_to_none() {
        let migrated = Config::from_toml(
            "version = 12\n\n[[overrides]]\npath = \"/srv/blog\"\nsecure = true\n",
        )
        .unwrap();
        assert_eq!(
            migrated
                .overrides
                .get("/srv/blog")
                .and_then(|o| o.front_controller),
            None
        );
    }

    #[test]
    fn domains_rejects_bad_subpart_as_core_error() {
        let s = "version = 11\n[domains.linked.blog]\nadded = [\"*.*.bad\"]\n";
        assert!(matches!(Config::from_toml(s), Err(ConfigError::Core(_))));
    }

    #[test]
    fn domains_rejects_structural_violations() {
        let dup = "version = 11\n[domains.linked.blog]\nadded = [\"corp\", \"corp\"]\n";
        assert!(matches!(
            Config::from_toml(dup),
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::DomainAddedDuplicate,
            })
        ));
        let overlap =
            "version = 11\n[domains.linked.blog]\nadded = [\"corp\"]\nsuppressed = [\"corp\"]\n";
        assert!(matches!(
            Config::from_toml(overlap),
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::DomainAddedSuppressedOverlap,
            })
        ));
        let wild =
            "version = 11\n[domains.linked.blog]\nadded = [\"*.blog\"]\nprimary = \"*.blog\"\n";
        assert!(matches!(
            Config::from_toml(wild),
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::DomainPrimaryWildcard,
            })
        ));
    }

    #[test]
    fn validate_rejects_empty_group_name() {
        let mut c = Config::default();
        c.groups.order.push(String::new());
        match c.validate() {
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::GroupNameEmpty,
            }) => {}
            other => panic!("expected GroupNameEmpty, got {other:?}"),
        }
    }

    #[test]
    fn validate_rejects_reserved_group_name() {
        for name in ["Unallocated", "unallocated", "UNALLOCATED"] {
            let mut c = Config::default();
            c.groups.order.push(name.to_string());
            match c.validate() {
                Err(ConfigError::Validate {
                    reason: ValidateErrorReason::GroupNameReserved,
                }) => {}
                other => panic!("expected GroupNameReserved for {name}, got {other:?}"),
            }
        }
    }

    #[test]
    fn validate_rejects_case_insensitive_duplicate_group() {
        let mut c = Config::default();
        c.groups.order.push("Blog".to_string());
        c.groups.order.push("blog".to_string());
        match c.validate() {
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::GroupDuplicate,
            }) => {}
            other => panic!("expected GroupDuplicate, got {other:?}"),
        }
    }

    #[test]
    fn validate_rejects_dangling_group_membership() {
        let mut c = Config::default();
        c.groups.order.push("Blog".to_string());
        c.groups
            .members
            .insert("api".to_string(), "Nope".to_string());
        match c.validate() {
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::GroupMemberDangling,
            }) => {}
            other => panic!("expected GroupMemberDangling, got {other:?}"),
        }
    }

    #[test]
    fn validate_accepts_valid_groups() {
        let mut c = Config::default();
        c.groups.order.push("Blog".to_string());
        c.groups.order.push("Shop".to_string());
        c.groups
            .members
            .insert("api".to_string(), "Blog".to_string());
        c.validate().unwrap();
    }

    #[test]
    fn validate_accepts_case_insensitive_group_membership() {
        let mut c = Config::default();
        c.groups.order.push("Blog".to_string());
        c.groups
            .members
            .insert("api".to_string(), "blog".to_string());
        c.validate().unwrap();
    }

    #[test]
    fn is_plausible_hostname_checks() {
        assert!(is_plausible_hostname("app.example.com"));
        assert!(is_plausible_hostname("a.b"));
        assert!(is_plausible_hostname("a-b.example.com"));
        assert!(!is_plausible_hostname("nodot"));
        assert!(!is_plausible_hostname(".leading"));
        assert!(!is_plausible_hostname("trailing."));
        assert!(!is_plausible_hostname("has space.com"));
        assert!(!is_plausible_hostname("a..b"));
        assert!(!is_plausible_hostname("-app.com"));
        assert!(!is_plausible_hostname("app-.com"));
        assert!(!is_plausible_hostname(&format!("{}.com", "a".repeat(64))));
        assert!(!is_plausible_hostname(&format!("{}.com", "a".repeat(252))));
    }

    #[test]
    fn parse_rejects_unknown_key_under_ports() {
        let s = "version = 1\n[ports]\nhttp = 80\nhttps = 443\nbogus = 0\n";
        assert!(matches!(Config::from_toml(s), Err(ConfigError::Parse(_))));
    }

    #[test]
    fn parse_rejects_unknown_key_under_php() {
        let s = "version = 1\n[php]\ndefault = \"8.3\"\nbogus = 0\n";
        assert!(matches!(Config::from_toml(s), Err(ConfigError::Parse(_))));
    }

    #[test]
    fn parse_rejects_unknown_key_under_parked() {
        let s = "version = 1\n[parked]\npaths = []\nbogus = 0\n";
        assert!(matches!(Config::from_toml(s), Err(ConfigError::Parse(_))));
    }

    #[test]
    fn parse_rejects_unknown_key_under_services() {
        let s = "version = 1\n[services]\nenabled = []\nbogus = 0\n";
        assert!(matches!(Config::from_toml(s), Err(ConfigError::Parse(_))));
    }

    #[test]
    fn parse_rejects_unknown_key_under_linked_site() {
        let s = r#"
version = 1
[[linked]]
name = "api"
document_root = "docroot"
php = "8.3"
secure = false
kind = "linked"
bogus = 0
"#;
        assert!(matches!(Config::from_toml(s), Err(ConfigError::Parse(_))));
    }

    #[test]
    fn parse_rejects_php_as_bare_scalar() {
        let s = "version = 1\nphp = \"8.3\"\n";
        assert!(matches!(Config::from_toml(s), Err(ConfigError::Parse(_))));
    }

    #[test]
    fn parse_accepts_inline_array_of_tables_for_linked_by_value_equality() {
        let inline = r#"
version = 1
linked = [{ name = "api", document_root = "docroot", php = "8.3", secure = false, kind = "linked" }]
"#;
        let header = r#"
version = 1
[[linked]]
name = "api"
document_root = "docroot"
php = "8.3"
secure = false
kind = "linked"
"#;
        let a = Config::from_toml(inline).unwrap();
        let b = Config::from_toml(header).unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn parse_propagates_php_version_minor_out_of_range() {
        let s = "version = 1\n[php]\ndefault = \"9.999\"\n";
        match Config::from_toml(s) {
            Err(ConfigError::Core(kaarrot_core::domain::DomainError::InvalidPhpVersion {
                reason: kaarrot_core::domain::PhpVersionErrorReason::MinorOutOfRange,
                ..
            })) => {}
            other => panic!("expected MinorOutOfRange, got {other:?}"),
        }
    }

    #[test]
    fn parse_propagates_php_version_non_numeric_overflow() {
        let s = "version = 1\n[php]\ndefault = \"8.99999\"\n";
        match Config::from_toml(s) {
            Err(ConfigError::Core(kaarrot_core::domain::DomainError::InvalidPhpVersion {
                reason: kaarrot_core::domain::PhpVersionErrorReason::NonNumeric,
                ..
            })) => {}
            other => panic!("expected NonNumeric overflow, got {other:?}"),
        }
    }

    #[test]
    fn parse_propagates_invalid_tld() {
        let s = "version = 1\ntld = \"te st\"\n";
        match Config::from_toml(s) {
            Err(ConfigError::Core(kaarrot_core::domain::DomainError::InvalidTld {
                reason: kaarrot_core::domain::TldErrorReason::ContainsWhitespace,
                ..
            })) => {}
            other => panic!("expected ContainsWhitespace, got {other:?}"),
        }
    }

    #[test]
    fn parse_propagates_invalid_site_name() {
        let s = r#"
version = 1
[[linked]]
name = "FOO.BAR"
document_root = "docroot"
php = "8.3"
secure = false
kind = "linked"
"#;
        match Config::from_toml(s) {
            Err(ConfigError::Core(kaarrot_core::domain::DomainError::InvalidSiteName { .. })) => {}
            other => panic!("expected InvalidSiteName, got {other:?}"),
        }
    }

    #[test]
    fn parse_strips_trailing_dot_from_tld_silently() {
        let s = "version = 1\ntld = \"test.\"\n";
        let c = Config::from_toml(s).unwrap();
        assert_eq!(c.tld.as_str(), "test");
    }

    #[test]
    fn parse_treats_absent_parked_block_as_empty() {
        let c = Config::from_toml("version = 1\n").unwrap();
        assert!(c.parked.paths.is_empty());
    }

    #[test]
    fn parse_treats_absent_services_block_as_empty() {
        let c = Config::from_toml("version = 1\n").unwrap();
        assert!(c.services.instances.is_empty());
    }

    #[test]
    fn parse_treats_absent_overrides_block_as_empty() {
        let c = Config::from_toml("version = 1\n").unwrap();
        assert!(c.overrides.is_empty());
    }

    #[test]
    fn parse_rejects_unknown_key_under_override() {
        let s = r#"
version = 1
[[overrides]]
path = "/srv/blog"
php = "8.4"
bogus = 0
"#;
        assert!(matches!(Config::from_toml(s), Err(ConfigError::Parse(_))));
    }

    #[test]
    fn parse_overrides_round_trip() {
        let s = r#"
version = 1
[[overrides]]
path = "/srv/blog"
php = "8.4"
secure = true

[[overrides]]
path = "/srv/wiki"
secure = false
"#;
        let c = Config::from_toml(s).unwrap();
        let blog = c.overrides.get("/srv/blog").unwrap();
        assert_eq!(blog.php, Some(kaarrot_core::domain::PhpVersion::new(8, 4)));
        assert_eq!(blog.secure, Some(true));
        let wiki = c.overrides.get("/srv/wiki").unwrap();
        assert_eq!(wiki.php, None);
        assert_eq!(wiki.secure, Some(false));
        let back = Config::from_toml(&c.to_toml().unwrap()).unwrap();
        assert_eq!(back, c);
    }

    #[test]
    fn parse_propagates_invalid_override_php_version() {
        let s = r#"
version = 1
[[overrides]]
path = "/srv/blog"
php = "not-a-version"
"#;
        assert!(matches!(Config::from_toml(s), Err(ConfigError::Core(_))));
    }

    #[test]
    fn parse_absent_update_channel_defaults_to_stable() {
        let c = Config::from_toml("version = 5\n").unwrap();
        assert_eq!(c.update_channel, "stable");
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn update_channel_round_trips() {
        let mut c = Config::default();
        c.update_channel = "edge".to_string();
        let s = c.to_toml().unwrap();
        assert!(
            s.contains("update_channel = \"edge\""),
            "expected update_channel scalar; got: {s}"
        );
        let back = Config::from_toml(&s).unwrap();
        assert_eq!(back.update_channel, "edge");
        assert_eq!(back, c);
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn validate_rejects_unknown_update_channel() {
        let mut c = Config::default();
        c.update_channel = "nightly".to_string();
        match c.validate() {
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::InvalidUpdateChannel,
            }) => {}
            other => panic!("expected InvalidUpdateChannel, got {other:?}"),
        }
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn validate_accepts_each_known_update_channel() {
        for ch in crate::schema::UPDATE_CHANNELS {
            let mut c = Config::default();
            c.update_channel = (*ch).to_string();
            c.validate()
                .unwrap_or_else(|e| panic!("rejected {ch}: {e}"));
        }
    }

    #[test]
    fn validate_rejects_empty_override_path() {
        let mut c = Config::default();
        c.overrides
            .insert(String::new(), crate::SiteOverride::default());
        match c.validate() {
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::OverridePathEmpty,
            }) => {}
            other => panic!("expected OverridePathEmpty, got {other:?}"),
        }
    }

    #[test]
    fn validate_accepts_default() {
        Config::default().validate().unwrap();
    }

    fn upstream(url: &str) -> kaarrot_core::domain::UpstreamTarget {
        kaarrot_core::domain::UpstreamTarget::from_url_str(url).unwrap()
    }

    fn linked_site(name: &str, root: &str) -> kaarrot_core::domain::Site {
        kaarrot_core::domain::Site::linked(name, root, kaarrot_core::domain::PhpVersion::new(8, 3)).unwrap()
    }

    #[test]
    fn proxies_and_rules_round_trip() {
        let mut c = Config::default();
        c.linked.push(linked_site("app", "/srv/app"));
        let mut p = kaarrot_core::domain::ProxySite::new("reverb", upstream("http://127.0.0.1:3000")).unwrap();
        p.set_secure(true);
        c.proxies.push(p);
        c.proxy_rules.linked.insert(
            "app".to_owned(),
            vec![kaarrot_core::domain::ProxyRule::new("/ws", upstream("https://127.0.0.1:3443")).unwrap()],
        );
        c.proxy_rules.parked.insert(
            "/srv/blog".to_owned(),
            vec![kaarrot_core::domain::ProxyRule::new("/api", upstream("http://127.0.0.1:9000")).unwrap()],
        );
        let toml = c.to_toml().unwrap();
        let back = Config::from_toml(&toml).unwrap();
        assert_eq!(c, back);
        assert_eq!(back.to_toml().unwrap(), toml);
    }

    #[test]
    fn removing_last_proxy_rule_returns_to_byte_identical_default() {
        let mut c = Config::default();
        c.proxy_rules.linked.insert("app".to_owned(), Vec::new());
        assert_eq!(c.to_toml().unwrap(), Config::default().to_toml().unwrap());
    }

    #[test]
    fn default_config_emits_no_proxy_tables() {
        let s = Config::default().to_toml().unwrap();
        assert!(!s.contains("[[proxies]]"), "got: {s}");
        assert!(!s.contains("[proxy_rules"), "got: {s}");
    }

    #[test]
    fn route_rules_round_trip() {
        let mut c = Config::default();
        c.linked.push(linked_site("app", "/srv/app"));
        c.route_rules.linked.insert(
            "app".to_owned(),
            vec![
                kaarrot_core::domain::RouteRule::new("/api", "api/index.php").unwrap(),
                kaarrot_core::domain::RouteRule::new("/", "index.html").unwrap(),
            ],
        );
        c.route_rules.parked.insert(
            "/srv/blog".to_owned(),
            vec![kaarrot_core::domain::RouteRule::new("/admin", "admin/index.php").unwrap()],
        );
        let toml = c.to_toml().unwrap();
        let back = Config::from_toml(&toml).unwrap();
        assert_eq!(c, back);
        assert_eq!(back.to_toml().unwrap(), toml);
    }

    #[test]
    fn removing_last_route_rule_returns_to_byte_identical_default() {
        let mut c = Config::default();
        c.route_rules.linked.insert("app".to_owned(), Vec::new());
        assert_eq!(c.to_toml().unwrap(), Config::default().to_toml().unwrap());
    }

    #[test]
    fn validate_rejects_unknown_route_rule_site() {
        let mut c = Config::default();
        c.route_rules.linked.insert(
            "ghost".to_owned(),
            vec![kaarrot_core::domain::RouteRule::new("/api", "api/index.php").unwrap()],
        );
        match c.validate() {
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::RouteRuleUnknownSite,
            }) => {}
            other => panic!("expected RouteRuleUnknownSite, got {other:?}"),
        }
    }

    #[test]
    fn validate_rejects_duplicate_route_rule_prefix() {
        let mut c = Config::default();
        c.linked.push(linked_site("app", "/srv/app"));
        c.route_rules.linked.insert(
            "app".to_owned(),
            vec![
                kaarrot_core::domain::RouteRule::new("/api", "api/index.php").unwrap(),
                kaarrot_core::domain::RouteRule::new("/api/", "other/index.php").unwrap(),
            ],
        );
        match c.validate() {
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::RouteRuleDuplicatePrefix,
            }) => {}
            other => panic!("expected RouteRuleDuplicatePrefix, got {other:?}"),
        }
    }

    #[test]
    fn parse_rejects_bad_route_rule_target() {
        let s = "version = 21\n\
[[route_rules.linked.app]]\n\
prefix = \"/api\"\n\
target = \"../../etc/passwd\"\n";
        assert!(
            matches!(Config::from_toml(s), Err(ConfigError::Core(_))),
            "a hand-edited escaping target must fail at load"
        );
    }

    #[test]
    fn validate_rejects_proxy_name_collision_with_linked() {
        let mut c = Config::default();
        c.linked.push(
            kaarrot_core::domain::Site::linked("reverb", "/srv/reverb", kaarrot_core::domain::PhpVersion::new(8, 3))
                .unwrap(),
        );
        c.proxies
            .push(kaarrot_core::domain::ProxySite::new("reverb", upstream("http://127.0.0.1:3000")).unwrap());
        match c.validate() {
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::ProxyNameCollision,
            }) => {}
            other => panic!("expected ProxyNameCollision, got {other:?}"),
        }
    }

    #[test]
    fn validate_rejects_duplicate_rule_prefix() {
        let mut c = Config::default();
        c.linked.push(linked_site("app", "/srv/app"));
        c.proxy_rules.linked.insert(
            "app".to_owned(),
            vec![
                kaarrot_core::domain::ProxyRule::new("/ws", upstream("http://127.0.0.1:3000")).unwrap(),
                kaarrot_core::domain::ProxyRule::new("/ws/", upstream("http://127.0.0.1:3001")).unwrap(),
            ],
        );
        match c.validate() {
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::ProxyRuleDuplicatePrefix,
            }) => {}
            other => panic!("expected ProxyRuleDuplicatePrefix, got {other:?}"),
        }
    }

    #[test]
    fn validate_rejects_proxy_rule_dangling_linked_site() {
        let mut c = Config::default();
        c.proxy_rules.linked.insert(
            "ghost".to_owned(),
            vec![kaarrot_core::domain::ProxyRule::new("/ws", upstream("http://127.0.0.1:3000")).unwrap()],
        );
        match c.validate() {
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::ProxyRuleUnknownSite,
            }) => {}
            other => panic!("expected ProxyRuleUnknownSite, got {other:?}"),
        }
    }

    #[test]
    fn validate_rejects_proxy_rule_miscased_linked_site() {
        let mut c = Config::default();
        c.linked.push(linked_site("myapp", "/srv/myapp"));
        c.proxy_rules.linked.insert(
            "MyApp".to_owned(),
            vec![kaarrot_core::domain::ProxyRule::new("/ws", upstream("http://127.0.0.1:3000")).unwrap()],
        );
        match c.validate() {
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::ProxyRuleUnknownSite,
            }) => {}
            other => panic!("expected ProxyRuleUnknownSite, got {other:?}"),
        }
    }

    #[test]
    fn validate_rejects_tld_target() {
        let mut c = Config::default();
        c.proxies
            .push(kaarrot_core::domain::ProxySite::new("loop", upstream("http://other.test")).unwrap());
        match c.validate() {
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::ProxyTargetLoop,
            }) => {}
            other => panic!("expected ProxyTargetLoop, got {other:?}"),
        }
    }

    #[test]
    fn validate_rejects_http_zero() {
        let mut c = Config::default();
        c.ports.http = 0;
        match c.validate() {
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::HttpPortZero,
            }) => {}
            other => panic!("expected HttpPortZero, got {other:?}"),
        }
    }

    #[test]
    fn validate_rejects_https_zero() {
        let mut c = Config::default();
        c.ports.https = 0;
        match c.validate() {
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::HttpsPortZero,
            }) => {}
            other => panic!("expected HttpsPortZero, got {other:?}"),
        }
    }

    #[test]
    fn validate_rejects_privileged_fallback_port() {
        let mut c = Config::default();
        c.ports.fallback_http = 80;
        match c.validate() {
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::FallbackPortPrivileged,
            }) => {}
            other => panic!("expected FallbackPortPrivileged, got {other:?}"),
        }
        let mut c = Config::default();
        c.ports.fallback_https = 443;
        match c.validate() {
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::FallbackPortPrivileged,
            }) => {}
            other => panic!("expected FallbackPortPrivileged, got {other:?}"),
        }
    }

    #[test]
    fn validate_accepts_1024_fallback_boundary() {
        let mut c = Config::default();
        c.ports.fallback_http = 1024;
        c.ports.fallback_https = 1025;
        c.validate().unwrap();
    }

    #[test]
    fn validate_rejects_equal_fallback_ports() {
        let mut c = Config::default();
        c.ports.fallback_http = 9000;
        c.ports.fallback_https = 9000;
        match c.validate() {
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::FallbackPortsEqual,
            }) => {}
            other => panic!("expected FallbackPortsEqual, got {other:?}"),
        }
    }

    #[test]
    fn validate_rejects_zero_mail_port() {
        let mut c = Config::default();
        c.mail.port = 0;
        match c.validate() {
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::MailPortZero,
            }) => {}
            other => panic!("expected MailPortZero, got {other:?}"),
        }
    }

    #[test]
    fn validate_rejects_zero_dumps_port() {
        let mut c = Config::default();
        c.dumps.port = 0;
        match c.validate() {
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::DumpsPortZero,
            }) => {}
            other => panic!("expected DumpsPortZero, got {other:?}"),
        }
    }

    #[test]
    fn validate_rejects_equal_http_https() {
        let mut c = Config::default();
        c.ports.http = 8000;
        c.ports.https = 8000;
        match c.validate() {
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::HttpHttpsPortsEqual,
            }) => {}
            other => panic!("expected HttpHttpsPortsEqual, got {other:?}"),
        }
    }

    #[test]
    fn validate_rejects_duplicate_linked_name() {
        let mut c = Config::default();
        let s1 = kaarrot_core::domain::Site::linked("api", "/a", kaarrot_core::domain::PhpVersion::new(8, 3)).unwrap();
        let s2 = kaarrot_core::domain::Site::linked("api", "/b", kaarrot_core::domain::PhpVersion::new(8, 3)).unwrap();
        c.linked.push(s1);
        c.linked.push(s2);
        match c.validate() {
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::DuplicateLinkedSite,
            }) => {}
            other => panic!("expected DuplicateLinkedSite, got {other:?}"),
        }
    }

    #[test]
    fn validate_rejects_empty_parked_path() {
        let mut c = Config::default();
        c.parked.paths.insert(String::new());
        match c.validate() {
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::ParkedPathEmpty,
            }) => {}
            other => panic!("expected ParkedPathEmpty, got {other:?}"),
        }
    }

    #[test]
    fn validate_rejects_unknown_service() {
        let mut c = Config::default();
        c.services
            .instances
            .insert("sqlserver".to_string(), ServiceInstance::default());
        match c.validate() {
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::UnknownService,
            }) => {}
            other => panic!("expected UnknownService, got {other:?}"),
        }
    }

    #[test]
    fn validate_accepts_each_known_single_service() {
        for s in KNOWN_SINGLE_SERVICES {
            let mut c = Config::default();
            c.services
                .instances
                .insert((*s).to_string(), ServiceInstance::default());
            c.validate().unwrap_or_else(|e| panic!("rejected {s}: {e}"));
        }
    }

    #[test]
    fn validate_accepts_per_site_wire_id() {
        let mut c = Config::default();
        c.services.instances.insert(
            "reverb:blog".to_string(),
            ServiceInstance {
                site: Some("blog".to_string()),
                enabled: false,
                ..ServiceInstance::default()
            },
        );
        c.validate().expect("reverb:blog should validate");
    }

    #[test]
    fn validate_rejects_per_site_type_without_suffix() {
        let mut c = Config::default();
        c.services
            .instances
            .insert("reverb".to_string(), ServiceInstance::default());
        assert!(matches!(
            c.validate(),
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::UnknownService,
            })
        ));
    }

    #[test]
    fn validate_rejects_single_type_with_suffix() {
        let mut c = Config::default();
        c.services
            .instances
            .insert("mysql:x".to_string(), ServiceInstance::default());
        assert!(matches!(
            c.validate(),
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::UnknownService,
            })
        ));
    }

    #[test]
    fn validate_rejects_site_field_mismatching_key() {
        let mut c = Config::default();
        c.services.instances.insert(
            "reverb:blog".to_string(),
            ServiceInstance {
                site: Some("shop".to_string()),
                ..ServiceInstance::default()
            },
        );
        assert!(matches!(
            c.validate(),
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::UnknownService,
            })
        ));
    }

    #[test]
    fn reverb_wire_default_enabled_is_false_when_absent() {
        let toml = "version = 14\n[services.\"reverb:blog\"]\nsite = \"blog\"\n";
        let c = Config::from_toml(toml).expect("parses");
        let inst = c.services.instances.get("reverb:blog").expect("present");
        assert!(
            !inst.enabled,
            "reverb autostart must default off when absent"
        );
    }

    #[test]
    fn engine_wire_default_enabled_is_true_when_absent() {
        let toml = "version = 14\n[services.redis]\n";
        let c = Config::from_toml(toml).expect("parses");
        let inst = c.services.instances.get("redis").expect("present");
        assert!(inst.enabled, "engine autostart must default on when absent");
    }

    #[test]
    fn explicit_enabled_is_preserved_across_roundtrip() {
        let toml = "version = 14\n[services.\"reverb:blog\"]\nsite = \"blog\"\nenabled = true\n";
        let c = Config::from_toml(toml).expect("parses");
        assert!(c.services.instances.get("reverb:blog").unwrap().enabled);
        let back = c.to_toml().expect("serialises");
        let c2 = Config::from_toml(&back).expect("reparses");
        assert!(c2.services.instances.get("reverb:blog").unwrap().enabled);
    }

    #[test]
    fn invalid_service_overrides_are_dropped_leniently() {
        let toml = "version = 22\n[services.mysql.overrides]\n\
                    max_connections = \"500\"\n\
                    \"bind-address\" = \"0.0.0.0\"\n\
                    \"1bad\" = \"x\"\n\
                    sql_mode = \"a\\nb\"\n\
                    [services.meilisearch.overrides]\n\
                    max_connections = \"500\"\n";
        let c = Config::from_toml(toml).expect("parses");
        let mysql = c.services.instances.get("mysql").expect("present");
        assert_eq!(mysql.overrides.len(), 1);
        assert_eq!(
            mysql.overrides.get("max_connections").map(String::as_str),
            Some("500")
        );
        let meili = c.services.instances.get("meilisearch").expect("present");
        assert!(meili.overrides.is_empty());
    }

    #[test]
    fn reserved_service_overrides_are_dropped_in_either_spelling() {
        let toml = "version = 22\n[services.mariadb.overrides]\n\
                    bind_address = \"0.0.0.0\"\n\
                    \"log-error\" = \"/tmp/x.log\"\n";
        let c = Config::from_toml(toml).expect("parses");
        assert!(c
            .services
            .instances
            .get("mariadb")
            .expect("present")
            .overrides
            .is_empty());
    }

    #[test]
    fn validate_returns_first_failure_in_documented_order() {
        let mut c = Config::default();
        c.ports.http = 0;
        let s1 = kaarrot_core::domain::Site::linked("api", "/a", kaarrot_core::domain::PhpVersion::new(8, 3)).unwrap();
        let s2 = kaarrot_core::domain::Site::linked("api", "/b", kaarrot_core::domain::PhpVersion::new(8, 3)).unwrap();
        c.linked.push(s1);
        c.linked.push(s2);
        match c.validate() {
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::HttpPortZero,
            }) => {}
            other => panic!("(a) expected HttpPortZero, got {other:?}"),
        }

        let mut c = Config::default();
        c.ports.http = 9000;
        c.ports.https = 9000;
        let s1 = kaarrot_core::domain::Site::linked("api", "/a", kaarrot_core::domain::PhpVersion::new(8, 3)).unwrap();
        let s2 = kaarrot_core::domain::Site::linked("api", "/b", kaarrot_core::domain::PhpVersion::new(8, 3)).unwrap();
        c.linked.push(s1);
        c.linked.push(s2);
        match c.validate() {
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::HttpHttpsPortsEqual,
            }) => {}
            other => panic!("(b) expected HttpHttpsPortsEqual, got {other:?}"),
        }

        let mut c = Config::default();
        let s1 = kaarrot_core::domain::Site::linked("api", "/a", kaarrot_core::domain::PhpVersion::new(8, 3)).unwrap();
        let s2 = kaarrot_core::domain::Site::linked("api", "/b", kaarrot_core::domain::PhpVersion::new(8, 3)).unwrap();
        c.linked.push(s1);
        c.linked.push(s2);
        c.parked.paths.insert(String::new());
        match c.validate() {
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::DuplicateLinkedSite,
            }) => {}
            other => panic!("(c) expected DuplicateLinkedSite, got {other:?}"),
        }

        let mut c = Config::default();
        c.parked.paths.insert(String::new());
        c.overrides
            .insert(String::new(), crate::SiteOverride::default());
        match c.validate() {
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::ParkedPathEmpty,
            }) => {}
            other => panic!("(d) expected ParkedPathEmpty, got {other:?}"),
        }

        let mut c = Config::default();
        c.overrides
            .insert(String::new(), crate::SiteOverride::default());
        c.services
            .instances
            .insert("sqlserver".to_string(), ServiceInstance::default());
        match c.validate() {
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::OverridePathEmpty,
            }) => {}
            other => panic!("(f) expected OverridePathEmpty, got {other:?}"),
        }

        let mut c = Config::default();
        c.services
            .instances
            .insert("sqlserver".to_string(), ServiceInstance::default());
        c.php
            .settings
            .insert("memory_limit".to_string(), "bogus".to_string());
        match c.validate() {
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::UnknownService,
            }) => {}
            other => panic!("(e) expected UnknownService, got {other:?}"),
        }
    }

    #[test]
    fn validate_rejects_unsupported_and_bad_php_setting() {
        let mut c = Config::default();
        c.php
            .settings
            .insert("allow_url_fopen".to_string(), "1".to_string());
        assert!(matches!(
            c.validate(),
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::InvalidPhpSetting,
            })
        ));

        let mut c = Config::default();
        c.php
            .settings
            .insert("memory_limit".to_string(), "256M; evil".to_string());
        assert!(matches!(
            c.validate(),
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::InvalidPhpSetting,
            })
        ));
    }

    #[test]
    fn default_config_omits_dumps_table() {
        let s = Config::default().to_toml().unwrap();
        assert!(
            !s.contains("[dumps]"),
            "default config must omit the dumps table; got: {s}"
        );
        let back = Config::from_toml(&s).unwrap();
        assert_eq!(back.dumps, crate::DumpsSection::default());
    }

    #[test]
    fn dumps_section_round_trips_through_toml() {
        let mut c = Config::default();
        c.dumps.enabled = true;
        c.dumps.port = 2400;
        c.dumps.features.insert("queries".to_string(), false);
        let s = c.to_toml().unwrap();
        assert!(s.contains("[dumps]"), "expected [dumps] table; got: {s}");
        let back = Config::from_toml(&s).unwrap();
        assert_eq!(back, c);
        assert_eq!(back.dumps.port, 2400);
        assert!(back.dumps.enabled);
        assert_eq!(back.dumps.features.get("queries"), Some(&false));
    }

    #[test]
    fn v3_config_without_dumps_migrates_to_default_dumps() {
        let c = Config::from_toml("version = 3\n").unwrap();
        assert_eq!(c.dumps, crate::DumpsSection::default());
    }

    #[test]
    fn php_extensions_round_trip_and_default_name() {
        let s = "version = 10\n[php]\ndefault = \"8.3\"\n\
                 [[php.extensions.\"8.5\"]]\n\
                 path = \"/opt/php/pecl/scrypt.so\"\nzend = false\n";
        let c = Config::from_toml(s).unwrap();
        let v = c
            .php
            .extensions
            .get(&kaarrot_core::domain::PhpVersion::new(8, 5))
            .unwrap();
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].name, "scrypt");
        assert_eq!(v[0].path, "/opt/php/pecl/scrypt.so");
        assert!(!v[0].zend);
    }

    #[test]
    fn version_settings_and_directives_round_trip() {
        let s = "version = 18\n[php]\ndefault = \"8.3\"\n\
                 [php.version_settings.\"8.3\"]\nmemory_limit = \"1G\"\n\
                 [php.directives.\"8.3\"]\n\"xdebug.mode\" = \"debug\"\n";
        let c = Config::from_toml(s).unwrap();
        let v83 = kaarrot_core::domain::PhpVersion::new(8, 3);
        assert_eq!(
            c.php
                .version_settings
                .get(&v83)
                .and_then(|m| m.get("memory_limit"))
                .map(String::as_str),
            Some("1G")
        );
        assert_eq!(
            c.php
                .directives
                .get(&v83)
                .and_then(|m| m.get("xdebug.mode"))
                .map(String::as_str),
            Some("debug")
        );
        let back = Config::from_toml(&c.to_toml().unwrap()).unwrap();
        assert_eq!(back, c);
    }

    #[test]
    fn invalid_version_settings_and_directives_entries_are_dropped_leniently() {
        let s = "version = 16\n[php]\ndefault = \"8.3\"\n\
                 [php.version_settings.\"8.3\"]\n\
                 memory_limit = \"1G\"\n\
                 allow_url_fopen = \"1\"\n\
                 max_execution_time = \"bogus\"\n\
                 [php.directives.\"8.3\"]\n\
                 \"xdebug.mode\" = \"debug\"\n\
                 \"1bad\" = \"x\"\n\
                 \"opcache.bad\" = \"a;b\"\n\
                 extension = \"/evil.so\"\n\
                 memory_limit = \"2G\"\n";
        let c = Config::from_toml(s).unwrap();
        let v83 = kaarrot_core::domain::PhpVersion::new(8, 3);
        let vs = c.php.version_settings.get(&v83).unwrap();
        assert_eq!(vs.len(), 1);
        assert_eq!(vs.get("memory_limit").map(String::as_str), Some("1G"));
        let dirs = c.php.directives.get(&v83).unwrap();
        assert_eq!(dirs.len(), 1);
        assert_eq!(dirs.get("xdebug.mode").map(String::as_str), Some("debug"));
    }

    #[test]
    fn fully_invalid_version_tables_vanish_and_bad_version_key_errors() {
        let s = "version = 16\n[php]\ndefault = \"8.3\"\n\
                 [php.version_settings.\"8.3\"]\nallow_url_fopen = \"1\"\n\
                 [php.directives.\"8.3\"]\nextension = \"/evil.so\"\n";
        let c = Config::from_toml(s).unwrap();
        assert!(c.php.version_settings.is_empty());
        assert!(c.php.directives.is_empty());

        let bad = "version = 16\n[php]\ndefault = \"8.3\"\n\
                   [php.version_settings.\"eight\"]\nmemory_limit = \"1G\"\n";
        assert!(Config::from_toml(bad).is_err());
        let bad2 = "version = 16\n[php]\ndefault = \"8.3\"\n\
                    [php.directives.\"eight\"]\n\"xdebug.mode\" = \"debug\"\n";
        assert!(Config::from_toml(bad2).is_err());
    }

    #[test]
    fn pool_settings_round_trip() {
        let s = "version = 20\n[php]\ndefault = \"8.3\"\n\
                 [php.pool.\"8.3\"]\nmax_children = \"32\"\n";
        let c = Config::from_toml(s).unwrap();
        let v83 = kaarrot_core::domain::PhpVersion::new(8, 3);
        assert_eq!(
            c.php
                .pool
                .get(&v83)
                .and_then(|m| m.get("max_children"))
                .map(String::as_str),
            Some("32")
        );
        let back = Config::from_toml(&c.to_toml().unwrap()).unwrap();
        assert_eq!(back, c);
    }

    #[test]
    fn invalid_pool_entries_are_dropped_leniently() {
        let s = "version = 20\n[php]\ndefault = \"8.3\"\n\
                 [php.pool.\"8.3\"]\n\
                 max_children = \"32\"\n\
                 start_servers = \"4\"\n\
                 [php.pool.\"8.4\"]\n\
                 max_children = \"0\"\n\
                 [php.pool.\"8.5\"]\n\
                 max_children = \"2000\"\n\
                 [php.pool.\"8.2\"]\n\
                 max_children = \"abc\"\n";
        let c = Config::from_toml(s).unwrap();
        let v83 = kaarrot_core::domain::PhpVersion::new(8, 3);
        let pool = c.php.pool.get(&v83).unwrap();
        assert_eq!(pool.len(), 1);
        assert_eq!(pool.get("max_children").map(String::as_str), Some("32"));
        for (major, minor) in [(8, 4), (8, 5), (8, 2)] {
            assert!(
                !c.php
                    .pool
                    .contains_key(&kaarrot_core::domain::PhpVersion::new(major, minor)),
                "{major}.{minor}"
            );
        }
    }

    #[test]
    fn bad_pool_version_key_errors() {
        let bad = "version = 20\n[php]\ndefault = \"8.3\"\n\
                   [php.pool.\"eight\"]\nmax_children = \"32\"\n";
        assert!(Config::from_toml(bad).is_err());
    }

    #[test]
    fn validate_rejects_invalid_extension_path() {
        let mut c = Config::default();
        c.php.extensions.insert(
            kaarrot_core::domain::PhpVersion::new(8, 5),
            vec![crate::ExtEntry {
                name: "scrypt".to_string(),
                path: "relative/scrypt.so".to_string(),
                zend: false,
            }],
        );
        match c.validate() {
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::InvalidPhpExtension,
            }) => {}
            other => panic!("expected InvalidPhpExtension, got {other:?}"),
        }
    }

    #[test]
    fn validate_rejects_duplicate_extension_name_within_version() {
        let mut c = Config::default();
        c.php.extensions.insert(
            kaarrot_core::domain::PhpVersion::new(8, 5),
            vec![
                crate::ExtEntry {
                    name: "dup".to_string(),
                    path: "/a/one.so".to_string(),
                    zend: false,
                },
                crate::ExtEntry {
                    name: "dup".to_string(),
                    path: "/a/two.so".to_string(),
                    zend: false,
                },
            ],
        );
        match c.validate() {
            Err(ConfigError::Validate {
                reason: ValidateErrorReason::DuplicateExtensionName,
            }) => {}
            other => panic!("expected DuplicateExtensionName, got {other:?}"),
        }
    }

    #[test]
    fn php_settings_round_trip_through_toml() {
        let mut c = Config::default();
        c.php
            .settings
            .insert("memory_limit".to_string(), "512M".to_string());
        c.php
            .settings
            .insert("max_execution_time".to_string(), "300".to_string());
        let back = Config::from_toml(&c.to_toml().unwrap()).unwrap();
        assert_eq!(back, c);
    }
}
