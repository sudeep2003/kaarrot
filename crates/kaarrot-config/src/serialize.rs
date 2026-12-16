use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::{Config, ConfigError, CURRENT_VERSION};

#[derive(Serialize)]
struct WireSer<'a> {
    version: u32,
    tld: &'a kaarrot_core::domain::Tld,
    dns_port: u16,
    update_channel: &'a str,
    symlink_protection: bool,
    mcp_enabled: bool,
    lan_enabled: bool,
    lan_setup_port: u16,
    ports: PortsSer<'a>,
    php: PhpSectionSer<'a>,
    parked: ParkedSectionSer<'a>,
    linked: &'a [kaarrot_core::domain::Site],
    #[serde(skip_serializing_if = "Vec::is_empty")]
    overrides: Vec<OverrideSer<'a>>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    services: BTreeMap<&'a str, ServiceInstanceSer<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mail: Option<MailSectionSer>,
    #[serde(skip_serializing_if = "Option::is_none")]
    dumps: Option<DumpsSectionSer<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tunnel: Option<TunnelSectionSer<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    groups: Option<GroupsSectionSer<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    domains: Option<DomainsSectionSer<'a>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    proxies: Vec<ProxySer<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    proxy_rules: Option<ProxyRulesSectionSer<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    route_rules: Option<RouteRulesSectionSer<'a>>,
}

#[derive(Serialize)]
struct ProxySer<'a> {
    name: &'a str,
    target: String,
    secure: bool,
}

#[derive(Serialize)]
struct ProxyRulesSectionSer<'a> {
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    linked: BTreeMap<&'a str, Vec<ProxyRuleSer<'a>>>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    parked: BTreeMap<&'a str, Vec<ProxyRuleSer<'a>>>,
}

#[derive(Serialize)]
struct ProxyRuleSer<'a> {
    prefix: &'a str,
    target: String,
}

#[derive(Serialize)]
struct RouteRulesSectionSer<'a> {
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    linked: BTreeMap<&'a str, Vec<RouteRuleSer<'a>>>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    parked: BTreeMap<&'a str, Vec<RouteRuleSer<'a>>>,
}

#[derive(Serialize)]
struct RouteRuleSer<'a> {
    prefix: &'a str,
    target: &'a str,
}

#[derive(Serialize)]
struct DomainsSectionSer<'a> {
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    linked: BTreeMap<&'a str, DomainDeltaSer<'a>>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    parked: BTreeMap<&'a str, DomainDeltaSer<'a>>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    proxy: BTreeMap<&'a str, DomainDeltaSer<'a>>,
}

#[derive(Serialize)]
struct DomainDeltaSer<'a> {
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    added: Vec<&'a str>,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    suppressed: Vec<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    primary: Option<&'a str>,
}

#[derive(Serialize)]
struct TunnelSectionSer<'a> {
    #[serde(skip_serializing_if = "map_is_empty")]
    named: &'a BTreeMap<String, String>,
    #[serde(skip_serializing_if = "map_is_empty")]
    sites: &'a BTreeMap<String, String>,
}

#[derive(Serialize)]
struct GroupsSectionSer<'a> {
    order: &'a [String],
    #[serde(skip_serializing_if = "map_is_empty")]
    members: &'a BTreeMap<String, String>,
}

#[derive(Serialize)]
struct DumpsSectionSer<'a> {
    enabled: bool,
    port: u16,
    persist: bool,
    #[serde(skip_serializing_if = "bool_map_is_empty")]
    features: &'a BTreeMap<String, bool>,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn bool_map_is_empty(m: &&BTreeMap<String, bool>) -> bool {
    m.is_empty()
}

#[derive(Serialize)]
struct PortsSer<'a> {
    http: &'a u16,
    https: &'a u16,
    fallback_http: &'a u16,
    fallback_https: &'a u16,
}

#[derive(Serialize)]
struct PhpSectionSer<'a> {
    default: &'a kaarrot_core::domain::PhpVersion,
    #[serde(skip_serializing_if = "map_is_empty")]
    settings: &'a BTreeMap<String, String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    version_settings: BTreeMap<String, &'a BTreeMap<String, String>>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    directives: BTreeMap<String, &'a BTreeMap<String, String>>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pool: BTreeMap<String, &'a BTreeMap<String, String>>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    extensions: BTreeMap<String, Vec<ExtEntrySer<'a>>>,
}

#[derive(Serialize)]
struct ExtEntrySer<'a> {
    name: &'a str,
    path: &'a str,
    zend: bool,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn map_is_empty(m: &&BTreeMap<String, String>) -> bool {
    m.is_empty()
}

#[derive(Serialize)]
struct ParkedSectionSer<'a> {
    paths: &'a BTreeSet<String>,
}

#[derive(Serialize)]
struct ServiceInstanceSer<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    version: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    site: Option<&'a str>,
    enabled: bool,
    #[serde(skip_serializing_if = "map_is_empty")]
    overrides: &'a BTreeMap<String, String>,
}

#[derive(Serialize)]
struct MailSectionSer {
    enabled: bool,
    port: u16,
}

#[derive(Serialize)]
struct OverrideSer<'a> {
    path: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    php: Option<&'a kaarrot_core::domain::PhpVersion>,
    #[serde(skip_serializing_if = "Option::is_none")]
    secure: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    web_root: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    wp_auto_login: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    wp_auto_login_user: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    front_controller: Option<bool>,
}

#[allow(clippy::too_many_lines)]
pub(crate) fn to_toml(c: &Config) -> Result<String, ConfigError> {
    let w = WireSer {
        version: CURRENT_VERSION,
        tld: &c.tld,
        dns_port: c.dns_port,
        update_channel: &c.update_channel,
        symlink_protection: c.symlink_protection,
        mcp_enabled: c.mcp_enabled,
        lan_enabled: c.lan_enabled,
        lan_setup_port: c.lan_setup_port,
        ports: PortsSer {
            http: &c.ports.http,
            https: &c.ports.https,
            fallback_http: &c.ports.fallback_http,
            fallback_https: &c.ports.fallback_https,
        },
        php: PhpSectionSer {
            default: &c.php.default,
            settings: &c.php.settings,
            version_settings: c
                .php
                .version_settings
                .iter()
                .map(|(v, m)| (v.to_string(), m))
                .collect(),
            directives: c
                .php
                .directives
                .iter()
                .map(|(v, m)| (v.to_string(), m))
                .collect(),
            pool: c.php.pool.iter().map(|(v, m)| (v.to_string(), m)).collect(),
            extensions: c
                .php
                .extensions
                .iter()
                .map(|(v, entries)| {
                    (
                        v.to_string(),
                        entries
                            .iter()
                            .map(|e| ExtEntrySer {
                                name: &e.name,
                                path: &e.path,
                                zend: e.zend,
                            })
                            .collect(),
                    )
                })
                .collect(),
        },
        parked: ParkedSectionSer {
            paths: &c.parked.paths,
        },
        linked: &c.linked,
        overrides: c
            .overrides
            .iter()
            .map(|(path, ov)| OverrideSer {
                path,
                php: ov.php.as_ref(),
                secure: ov.secure,
                web_root: ov.web_root.as_deref(),
                wp_auto_login: ov.wp_auto_login,
                wp_auto_login_user: ov.wp_auto_login_user.as_deref(),
                front_controller: ov.front_controller,
            })
            .collect(),
        services: c
            .services
            .instances
            .iter()
            .map(|(name, inst)| {
                (
                    name.as_str(),
                    ServiceInstanceSer {
                        version: inst.version.as_deref(),
                        port: inst.port,
                        site: inst.site.as_deref(),
                        enabled: inst.enabled,
                        overrides: &inst.overrides,
                    },
                )
            })
            .collect(),
        mail: if c.mail == crate::MailSection::default() {
            None
        } else {
            Some(MailSectionSer {
                enabled: c.mail.enabled,
                port: c.mail.port,
            })
        },
        dumps: if c.dumps == crate::schema::DumpsSection::default() {
            None
        } else {
            Some(DumpsSectionSer {
                enabled: c.dumps.enabled,
                port: c.dumps.port,
                persist: c.dumps.persist,
                features: &c.dumps.features,
            })
        },
        tunnel: if c.tunnel == crate::schema::TunnelSection::default() {
            None
        } else {
            Some(TunnelSectionSer {
                named: &c.tunnel.named,
                sites: &c.tunnel.sites,
            })
        },
        groups: if c.groups.is_empty() {
            None
        } else {
            Some(GroupsSectionSer {
                order: &c.groups.order,
                members: &c.groups.members,
            })
        },
        domains: if c
            .domains
            .linked
            .values()
            .chain(c.domains.parked.values())
            .chain(c.domains.proxy.values())
            .all(crate::schema::DomainDelta::is_empty)
        {
            None
        } else {
            Some(DomainsSectionSer {
                linked: domain_delta_map(&c.domains.linked),
                parked: domain_delta_map(&c.domains.parked),
                proxy: domain_delta_map(&c.domains.proxy),
            })
        },
        proxies: c
            .proxies
            .iter()
            .map(|p| ProxySer {
                name: p.name(),
                target: p.target().to_string(),
                secure: p.secure(),
            })
            .collect(),
        proxy_rules: {
            let linked = proxy_rule_map(&c.proxy_rules.linked);
            let parked = proxy_rule_map(&c.proxy_rules.parked);
            if linked.is_empty() && parked.is_empty() {
                None
            } else {
                Some(ProxyRulesSectionSer { linked, parked })
            }
        },
        route_rules: {
            let linked = route_rule_map(&c.route_rules.linked);
            let parked = route_rule_map(&c.route_rules.parked);
            if linked.is_empty() && parked.is_empty() {
                None
            } else {
                Some(RouteRulesSectionSer { linked, parked })
            }
        },
    };
    toml::to_string_pretty(&w).map_err(Into::into)
}

fn route_rule_map(
    src: &BTreeMap<String, Vec<kaarrot_core::domain::RouteRule>>,
) -> BTreeMap<&str, Vec<RouteRuleSer<'_>>> {
    src.iter()
        .filter(|(_, rules)| !rules.is_empty())
        .map(|(k, rules)| {
            (
                k.as_str(),
                rules
                    .iter()
                    .map(|r| RouteRuleSer {
                        prefix: r.prefix(),
                        target: r.target(),
                    })
                    .collect(),
            )
        })
        .collect()
}

fn proxy_rule_map(
    src: &BTreeMap<String, Vec<kaarrot_core::domain::ProxyRule>>,
) -> BTreeMap<&str, Vec<ProxyRuleSer<'_>>> {
    src.iter()
        .filter(|(_, rules)| !rules.is_empty())
        .map(|(k, rules)| {
            (
                k.as_str(),
                rules
                    .iter()
                    .map(|r| ProxyRuleSer {
                        prefix: r.prefix(),
                        target: r.target().to_string(),
                    })
                    .collect(),
            )
        })
        .collect()
}

fn domain_delta_map(
    src: &BTreeMap<String, crate::schema::DomainDelta>,
) -> BTreeMap<&str, DomainDeltaSer<'_>> {
    src.iter()
        .filter(|(_, d)| !d.is_empty())
        .map(|(k, d)| {
            (
                k.as_str(),
                DomainDeltaSer {
                    added: d.added.iter().map(kaarrot_core::domain::Domain::as_str).collect(),
                    suppressed: d.suppressed.iter().map(kaarrot_core::domain::Domain::as_str).collect(),
                    primary: d.primary.as_ref().map(kaarrot_core::domain::Domain::as_str),
                },
            )
        })
        .collect()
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
    fn default_to_toml_starts_with_version_line() {
        let s = to_toml(&Config::default()).unwrap();
        assert!(
            s.starts_with("version = 23\n"),
            "expected `version = 23` first line; got: {s}"
        );
    }

    #[test]
    fn default_config_emits_no_mail_table() {
        let s = to_toml(&Config::default()).unwrap();
        assert!(
            !s.contains("[mail]"),
            "default config must omit the mail table; got: {s}"
        );
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn non_default_mail_section_round_trips() {
        let mut c = Config::default();
        c.mail = crate::MailSection {
            enabled: true,
            port: 3030,
        };
        let s = to_toml(&c).unwrap();
        assert!(s.contains("[mail]"), "enabled mail must emit a table: {s}");
        let back = Config::from_toml(&s).unwrap();
        assert_eq!(back, c);
    }

    #[test]
    fn default_to_toml_parses_back_to_default() {
        let s = to_toml(&Config::default()).unwrap();
        let back = Config::from_toml(&s).unwrap();
        assert_eq!(back, Config::default());
    }

    #[test]
    fn default_config_emits_no_tunnel_table() {
        let s = to_toml(&Config::default()).unwrap();
        assert!(
            !s.contains("[tunnel]"),
            "default config must omit the tunnel table; got: {s}"
        );
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn non_default_tunnel_section_round_trips() {
        let mut c = Config::default();
        c.tunnel = crate::TunnelSection {
            named: BTreeMap::from([("mysite".to_owned(), "uuid-123".to_owned())]),
            sites: BTreeMap::from([("app".to_owned(), "app.example.com".to_owned())]),
        };
        let s = to_toml(&c).unwrap();
        assert!(s.contains("[tunnel.named]"), "must emit named table: {s}");
        assert!(s.contains("[tunnel.sites]"), "must emit sites table: {s}");
        let back = Config::from_toml(&s).unwrap();
        assert_eq!(back, c);
    }

    #[test]
    fn default_config_emits_no_groups_table() {
        let s = to_toml(&Config::default()).unwrap();
        assert!(
            !s.contains("[groups]"),
            "default config must omit the groups table; got: {s}"
        );
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn non_default_groups_section_round_trips() {
        let mut c = Config::default();
        c.groups = crate::GroupsSection {
            order: vec!["Blog".to_owned(), "Shop".to_owned()],
            members: BTreeMap::from([("api".to_owned(), "Blog".to_owned())]),
        };
        let s = to_toml(&c).unwrap();
        assert!(s.contains("[groups]"), "must emit groups table: {s}");
        assert!(
            s.contains("[groups.members]"),
            "must emit members table: {s}"
        );
        let back = Config::from_toml(&s).unwrap();
        assert_eq!(back, c);
    }

    #[test]
    fn default_config_emits_no_domains_table() {
        let s = to_toml(&Config::default()).unwrap();
        assert!(
            !s.contains("[domains"),
            "default config must omit the domains table; got: {s}"
        );
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn populated_domains_section_round_trips() {
        use kaarrot_core::domain::Domain;
        let mut c = Config::default();
        c.domains.linked.insert(
            "blog".to_owned(),
            crate::DomainDelta {
                added: vec![
                    Domain::parse_subpart("corp").unwrap(),
                    Domain::parse_subpart("*.blog").unwrap(),
                ],
                suppressed: vec![Domain::parse_subpart("blog").unwrap()],
                primary: Some(Domain::parse_subpart("corp").unwrap()),
            },
        );
        c.domains.parked.insert(
            "/srv/shop".to_owned(),
            crate::DomainDelta {
                added: vec![Domain::parse_subpart("shop-alias").unwrap()],
                suppressed: vec![],
                primary: None,
            },
        );
        let s = to_toml(&c).unwrap();
        assert!(
            s.contains("[domains.linked.blog]"),
            "must emit linked delta: {s}"
        );
        assert!(
            s.contains("[domains.parked.\"/srv/shop\"]"),
            "must emit parked delta keyed by docroot: {s}"
        );
        let back = Config::from_toml(&s).unwrap();
        assert_eq!(back, c);
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn all_empty_domain_delta_omits_table_and_is_not_round_tripped() {
        let baseline = to_toml(&Config::default()).unwrap();
        let mut c = Config::default();
        c.domains
            .linked
            .insert("blog".to_owned(), crate::DomainDelta::default());
        assert_eq!(to_toml(&c).unwrap(), baseline);
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn populated_proxy_domain_delta_round_trips_with_a_quoted_dotted_key() {
        use kaarrot_core::domain::Domain;
        let mut c = Config::default();
        c.domains.proxy.insert(
            "api.account".to_owned(),
            crate::DomainDelta {
                added: vec![
                    Domain::parse_subpart("corp").unwrap(),
                    Domain::parse_subpart("*.api.account").unwrap(),
                ],
                suppressed: vec![],
                primary: Some(Domain::parse_subpart("corp").unwrap()),
            },
        );
        let s = to_toml(&c).unwrap();
        assert!(
            s.contains("[domains.proxy.\"api.account\"]"),
            "must emit the proxy delta keyed by a quoted dotted name: {s}"
        );
        let back = Config::from_toml(&s).unwrap();
        assert_eq!(back, c);
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn all_empty_proxy_domain_delta_is_pruned() {
        let baseline = to_toml(&Config::default()).unwrap();
        let mut c = Config::default();
        c.domains
            .proxy
            .insert("reverb".to_owned(), crate::DomainDelta::default());
        assert_eq!(to_toml(&c).unwrap(), baseline);
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn linked_deltas_without_proxy_deltas_emit_no_proxy_sub_table() {
        use kaarrot_core::domain::Domain;
        let mut c = Config::default();
        c.domains.linked.insert(
            "blog".to_owned(),
            crate::DomainDelta {
                added: vec![Domain::parse_subpart("corp").unwrap()],
                suppressed: vec![],
                primary: None,
            },
        );
        let s = to_toml(&c).unwrap();
        assert!(
            s.contains("[domains.linked.blog]"),
            "must emit the linked delta: {s}"
        );
        assert!(
            !s.contains("[domains.proxy"),
            "a config with no proxy deltas must emit no proxy sub-table: {s}"
        );
    }

    #[test]
    fn default_config_emits_no_php_extensions_table() {
        let s = to_toml(&Config::default()).unwrap();
        assert!(
            !s.contains("[php.extensions"),
            "default config must omit the php.extensions table; got: {s}"
        );
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn php_extensions_emit_array_of_tables_and_round_trip() {
        use kaarrot_core::domain::PhpVersion;
        let mut c = Config::default();
        c.php.extensions.insert(
            PhpVersion::new(8, 5),
            vec![
                crate::ExtEntry {
                    name: "scrypt".to_owned(),
                    path: "/opt/homebrew/lib/php/pecl/20250925/scrypt.so".to_owned(),
                    zend: false,
                },
                crate::ExtEntry {
                    name: "xdebug".to_owned(),
                    path: "/opt/homebrew/lib/php/pecl/20250925/xdebug.so".to_owned(),
                    zend: true,
                },
            ],
        );
        let s = to_toml(&c).unwrap();
        assert!(
            s.contains("[[php.extensions.\"8.5\"]]"),
            "expected array-of-tables under the version key; got: {s}"
        );
        let back = Config::from_toml(&s).unwrap();
        assert_eq!(back, c);
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn removing_last_extension_returns_to_byte_identical_default() {
        use kaarrot_core::domain::PhpVersion;
        let baseline = to_toml(&Config::default()).unwrap();
        let mut c = Config::default();
        c.php.extensions.insert(
            PhpVersion::new(8, 5),
            vec![crate::ExtEntry {
                name: "scrypt".to_owned(),
                path: "/a/scrypt.so".to_owned(),
                zend: false,
            }],
        );
        c.php.extensions.clear();
        assert_eq!(to_toml(&c).unwrap(), baseline);
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn empty_members_groups_omits_members_table() {
        let mut c = Config::default();
        c.groups = crate::GroupsSection {
            order: vec!["Blog".to_owned()],
            members: BTreeMap::new(),
        };
        let s = to_toml(&c).unwrap();
        assert!(s.contains("[groups]"), "must emit groups table: {s}");
        assert!(
            !s.contains("[groups.members]"),
            "membership-free groups must omit members table; got: {s}"
        );
        let back = Config::from_toml(&s).unwrap();
        assert_eq!(back, c);
    }
}
