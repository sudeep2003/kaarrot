use std::collections::{BTreeMap, HashMap};

use super::error::DomainError;
use super::host::{self, HostKind};
use super::proxy::{ProxyRule, ProxySite};
use super::routable::Domain;
use super::route_rule::RouteRule;
use super::site::Site;
use super::tld::Tld;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouterConfig {
    tld: Tld,
    dotted_tld: String,
}

impl Default for RouterConfig {
    fn default() -> Self {
        Self::with_tld(Tld::default())
    }
}

impl RouterConfig {
    pub fn new(tld: &str) -> Result<Self, DomainError> {
        Ok(Self::with_tld(Tld::new(tld)?))
    }

    #[must_use]
    pub fn with_tld(tld: Tld) -> Self {
        let mut dotted_tld = String::with_capacity(tld.as_str().len() + 1);
        dotted_tld.push('.');
        dotted_tld.push_str(tld.as_str());
        Self { tld, dotted_tld }
    }

    #[must_use]
    pub fn tld(&self) -> &str {
        self.tld.as_str()
    }

    #[must_use]
    pub fn tld_typed(&self) -> &Tld {
        &self.tld
    }

    #[must_use]
    fn dotted_tld(&self) -> &str {
        &self.dotted_tld
    }
}

impl serde::Serialize for RouterConfig {
    fn serialize<S: serde::Serializer>(&self, ser: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut s = ser.serialize_struct("RouterConfig", 1)?;
        s.serialize_field("tld", &self.tld)?;
        s.end()
    }
}

impl<'de> serde::Deserialize<'de> for RouterConfig {
    fn deserialize<D: serde::Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tld: String,
        }
        let w = Wire::deserialize(de)?;
        RouterConfig::new(&w.tld).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug)]
pub enum Route<'a> {
    Php(&'a Site),
    Proxy(&'a ProxySite),
}

#[derive(Debug, Clone)]
pub struct SiteRouter {
    config: RouterConfig,
    sites: BTreeMap<String, Site>,
    domains: BTreeMap<String, Vec<Domain>>,
    primaries: BTreeMap<String, Domain>,
    exact: HashMap<String, String>,
    wildcards: HashMap<String, String>,
    proxy_sites: BTreeMap<String, ProxySite>,
    proxy_rules: BTreeMap<String, Vec<ProxyRule>>,
    route_rules: BTreeMap<String, Vec<RouteRule>>,
}

impl SiteRouter {
    #[must_use]
    pub fn new(config: RouterConfig) -> Self {
        Self {
            config,
            sites: BTreeMap::new(),
            domains: BTreeMap::new(),
            primaries: BTreeMap::new(),
            exact: HashMap::new(),
            wildcards: HashMap::new(),
            proxy_sites: BTreeMap::new(),
            proxy_rules: BTreeMap::new(),
            route_rules: BTreeMap::new(),
        }
    }

    pub fn from_sites(
        config: RouterConfig,
        sites: impl IntoIterator<Item = Site>,
    ) -> Result<Self, DomainError> {
        let mut r = Self::new(config);
        for s in sites {
            r.insert(s)?;
        }
        Ok(r)
    }

    pub fn insert(&mut self, site: Site) -> Result<(), DomainError> {
        let apex = Domain::apex(site.name());
        self.insert_with_domains(site, vec![apex.clone()], apex)
    }

    pub fn insert_with_domains(
        &mut self,
        site: Site,
        effective: Vec<Domain>,
        primary: Domain,
    ) -> Result<(), DomainError> {
        if self.sites.contains_key(site.name()) || self.proxy_sites.contains_key(site.name()) {
            return Err(DomainError::DuplicateSite {
                name: site.name().to_owned(),
            });
        }
        for d in &effective {
            let index = if d.is_wildcard() {
                &self.wildcards
            } else {
                &self.exact
            };
            if index.contains_key(d.as_str()) {
                return Err(DomainError::DuplicateDomain {
                    domain: d.as_str().to_owned(),
                });
            }
        }

        let name = site.name().to_owned();
        for d in &effective {
            if d.is_wildcard() {
                self.wildcards.insert(d.as_str().to_owned(), name.clone());
            } else {
                self.exact.insert(d.as_str().to_owned(), name.clone());
            }
        }
        self.primaries.insert(name.clone(), primary);
        self.domains.insert(name.clone(), effective);
        self.sites.insert(name, site);
        Ok(())
    }

    pub fn remove(&mut self, name: &str) -> Result<Site, DomainError> {
        let site = self
            .sites
            .remove(name)
            .ok_or_else(|| DomainError::SiteNotFound {
                name: name.to_owned(),
            })?;
        if let Some(domains) = self.domains.remove(name) {
            for d in domains {
                let index = if d.is_wildcard() {
                    &mut self.wildcards
                } else {
                    &mut self.exact
                };
                if index.get(d.as_str()).is_some_and(|owner| owner == name) {
                    index.remove(d.as_str());
                }
            }
        }
        self.primaries.remove(name);
        self.proxy_rules.remove(name);
        self.route_rules.remove(name);
        Ok(site)
    }

    #[must_use]
    pub fn get(&self, name: &str) -> Option<&Site> {
        self.sites.get(name)
    }

    pub fn get_mut(&mut self, name: &str) -> Option<&mut Site> {
        self.sites.get_mut(name)
    }

    #[must_use]
    pub fn proxy(&self, name: &str) -> Option<&ProxySite> {
        self.proxy_sites.get(name)
    }

    #[must_use]
    pub fn primary_domain(&self, name: &str) -> Option<&Domain> {
        self.primaries.get(name)
    }

    #[must_use]
    pub fn primary_fqdn(&self, name: &str) -> String {
        let tld = self.config.tld();
        self.primary_domain(name)
            .map_or_else(|| format!("{name}.{tld}"), |d| d.to_fqdn(tld))
    }

    #[must_use]
    pub fn effective_domains(&self, name: &str) -> Option<&[Domain]> {
        self.domains.get(name).map(Vec::as_slice)
    }

    #[must_use]
    pub fn domain_owner(&self, domain: &Domain) -> Option<&str> {
        let index = if domain.is_wildcard() {
            &self.wildcards
        } else {
            &self.exact
        };
        index.get(domain.as_str()).map(String::as_str)
    }

    #[must_use]
    pub fn apex_shadowed_by(&self, name: &str) -> Option<&str> {
        self.exact
            .get(name)
            .filter(|owner| owner.as_str() != name)
            .map(String::as_str)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Site> + '_ {
        self.sites.values()
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.sites.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.sites.is_empty()
    }

    #[must_use]
    pub fn config(&self) -> &RouterConfig {
        &self.config
    }

    #[must_use]
    pub fn resolve(&self, host: &str) -> Option<&Site> {
        match self.resolve_route(host)? {
            Route::Php(site) => Some(site),
            Route::Proxy(_) => None,
        }
    }

    #[must_use]
    pub fn resolve_route(&self, host: &str) -> Option<Route<'_>> {
        let host = match host::normalise(host) {
            HostKind::Hostname(c) => c,
            HostKind::Unroutable => return None,
        };
        let tld = self.config.tld();
        let dotted = self.config.dotted_tld();

        if host.as_ref() == tld {
            return None;
        }

        let sub = host.as_ref().strip_suffix(dotted)?;
        if sub.is_empty() {
            return None;
        }

        if let Some(name) = self.exact.get(sub) {
            return self.route_for(name);
        }

        if let Some((_, rest)) = sub.split_once('.') {
            let mut key = String::with_capacity(rest.len() + 2);
            key.push_str("*.");
            key.push_str(rest);
            if let Some(name) = self.wildcards.get(&key) {
                return self.route_for(name);
            }
        }
        None
    }

    fn route_for(&self, name: &str) -> Option<Route<'_>> {
        if let Some(site) = self.sites.get(name) {
            return Some(Route::Php(site));
        }
        self.proxy_sites.get(name).map(Route::Proxy)
    }

    pub fn insert_proxy(&mut self, proxy: ProxySite) -> Result<(), DomainError> {
        let apex = Domain::apex(proxy.name());
        self.insert_proxy_with_domains(proxy, vec![apex.clone()], apex)
    }

    pub fn insert_proxy_with_domains(
        &mut self,
        proxy: ProxySite,
        effective: Vec<Domain>,
        primary: Domain,
    ) -> Result<(), DomainError> {
        if self.sites.contains_key(proxy.name()) || self.proxy_sites.contains_key(proxy.name()) {
            return Err(DomainError::DuplicateSite {
                name: proxy.name().to_owned(),
            });
        }
        for d in &effective {
            let index = if d.is_wildcard() {
                &self.wildcards
            } else {
                &self.exact
            };
            if index.contains_key(d.as_str()) {
                return Err(DomainError::DuplicateDomain {
                    domain: d.as_str().to_owned(),
                });
            }
        }

        let name = proxy.name().to_owned();
        for d in &effective {
            if d.is_wildcard() {
                self.wildcards.insert(d.as_str().to_owned(), name.clone());
            } else {
                self.exact.insert(d.as_str().to_owned(), name.clone());
            }
        }
        self.primaries.insert(name.clone(), primary);
        self.domains.insert(name.clone(), effective);
        self.proxy_sites.insert(name, proxy);
        Ok(())
    }

    pub fn remove_proxy(&mut self, name: &str) -> Result<ProxySite, DomainError> {
        let proxy = self
            .proxy_sites
            .remove(name)
            .ok_or_else(|| DomainError::SiteNotFound {
                name: name.to_owned(),
            })?;
        if let Some(domains) = self.domains.remove(name) {
            for d in domains {
                let index = if d.is_wildcard() {
                    &mut self.wildcards
                } else {
                    &mut self.exact
                };
                if index.get(d.as_str()).is_some_and(|owner| owner == name) {
                    index.remove(d.as_str());
                }
            }
        }
        self.primaries.remove(name);
        Ok(proxy)
    }

    pub fn proxy_iter(&self) -> impl Iterator<Item = &ProxySite> + '_ {
        self.proxy_sites.values()
    }

    #[must_use]
    pub fn rules_for(&self, site: &str) -> &[ProxyRule] {
        self.proxy_rules.get(site).map_or(&[], Vec::as_slice)
    }

    pub fn set_proxy_rules(&mut self, site: &str, rules: Vec<ProxyRule>) {
        if rules.is_empty() {
            self.proxy_rules.remove(site);
        } else {
            self.proxy_rules.insert(site.to_owned(), rules);
        }
    }

    #[must_use]
    pub fn route_rules_for(&self, site: &str) -> &[RouteRule] {
        self.route_rules.get(site).map_or(&[], Vec::as_slice)
    }

    pub fn set_route_rules(&mut self, site: &str, rules: Vec<RouteRule>) {
        if rules.is_empty() {
            self.route_rules.remove(site);
        } else {
            self.route_rules.insert(site.to_owned(), rules);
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
    use crate::domain::php::PhpVersion;
    use crate::domain::site::SiteKind;

    fn v83() -> PhpVersion {
        PhpVersion::new(8, 3)
    }

    fn parked(name: &str) -> Site {
        Site::parked(name, format!("/srv/{name}"), v83()).unwrap()
    }

    fn dom(sub: &str) -> Domain {
        Domain::parse_subpart(sub).unwrap()
    }

    fn insert_domains(r: &mut SiteRouter, name: &str, subs: &[&str]) {
        let effective: Vec<Domain> = subs.iter().map(|s| dom(s)).collect();
        let primary = effective
            .iter()
            .find(|d| !d.is_wildcard())
            .cloned()
            .unwrap_or_else(|| Domain::apex(name));
        r.insert_with_domains(parked(name), effective, primary)
            .unwrap();
    }

    fn router_with(tld: &str, sites: &[&str]) -> SiteRouter {
        let cfg = RouterConfig::new(tld).unwrap();
        let mut r = SiteRouter::new(cfg);
        for n in sites {
            r.insert(parked(n)).unwrap();
        }
        r
    }

    fn proxy(name: &str) -> crate::domain::proxy::ProxySite {
        let target =
            crate::domain::proxy::UpstreamTarget::from_url_str("http://127.0.0.1:8080").unwrap();
        crate::domain::proxy::ProxySite::new(name, target).unwrap()
    }

    fn insert_proxy_domains(
        r: &mut SiteRouter,
        name: &str,
        subs: &[&str],
    ) -> Result<(), DomainError> {
        let effective: Vec<Domain> = subs.iter().map(|s| dom(s)).collect();
        let primary = effective
            .iter()
            .find(|d| !d.is_wildcard())
            .cloned()
            .unwrap_or_else(|| Domain::apex(name));
        r.insert_proxy_with_domains(proxy(name), effective, primary)
    }

    fn proxy_route<'a>(r: &'a SiteRouter, host: &str) -> Option<&'a str> {
        match r.resolve_route(host) {
            Some(Route::Proxy(p)) => Some(p.name()),
            Some(Route::Php(s)) => panic!("host {host:?} routed to PHP site {}", s.name()),
            None => None,
        }
    }

    #[test]
    fn resolve_route_distinguishes_php_and_proxy() {
        let mut r = router_with("test", &["app"]);
        r.insert_proxy(proxy("reverb")).unwrap();
        assert!(matches!(r.resolve_route("app.test"), Some(Route::Php(s)) if s.name() == "app"));
        assert!(
            matches!(r.resolve_route("reverb.test"), Some(Route::Proxy(p)) if p.name() == "reverb")
        );
        assert!(r.resolve("reverb.test").is_none());
        assert!(r.resolve_route("nope.test").is_none());
    }

    #[test]
    fn insert_proxy_rejects_name_and_apex_collisions() {
        let mut r = router_with("test", &["app"]);
        assert!(matches!(
            r.insert_proxy(proxy("app")),
            Err(DomainError::DuplicateSite { .. })
        ));
        r.insert_proxy(proxy("reverb")).unwrap();
        assert!(matches!(
            r.insert_proxy(proxy("reverb")),
            Err(DomainError::DuplicateSite { .. })
        ));
    }

    #[test]
    fn remove_proxy_clears_apex_index() {
        let mut r = router_with("test", &[]);
        r.insert_proxy(proxy("reverb")).unwrap();
        assert!(r.resolve_route("reverb.test").is_some());
        let removed = r.remove_proxy("reverb").unwrap();
        assert_eq!(removed.name(), "reverb");
        assert!(r.resolve_route("reverb.test").is_none());
        r.insert_proxy(proxy("reverb")).unwrap();
        assert!(matches!(
            r.remove_proxy("missing"),
            Err(DomainError::SiteNotFound { .. })
        ));
    }

    #[test]
    fn proxy_with_domains_routes_exact_and_wildcard() {
        let mut r = router_with("test", &[]);
        insert_proxy_domains(
            &mut r,
            "account-dev",
            &["account-dev", "custom-domain", "*.account-dev"],
        )
        .unwrap();

        let cases: &[(&str, Option<&str>)] = &[
            ("account-dev.test", Some("account-dev")),
            ("custom-domain.test", Some("account-dev")),
            ("api.account-dev.test", Some("account-dev")),
            ("x.y.account-dev.test", None),
            ("other.test", None),
        ];
        for (host, want) in cases {
            assert_eq!(proxy_route(&r, host), *want, "host {host:?}");
            assert!(r.resolve(host).is_none(), "host {host:?}");
        }
    }

    #[test]
    fn exact_site_domain_beats_proxy_wildcard() {
        let mut r = router_with("test", &[]);
        insert_proxy_domains(&mut r, "account-dev", &["account-dev", "*.account-dev"]).unwrap();
        insert_domains(&mut r, "api", &["api", "api.account-dev"]);
        assert_eq!(
            r.resolve("api.account-dev.test").map(Site::name),
            Some("api")
        );
        assert_eq!(proxy_route(&r, "x.account-dev.test"), Some("account-dev"));
    }

    #[test]
    fn remove_proxy_clears_every_domain_key() {
        let mut r = router_with("test", &[]);
        insert_proxy_domains(
            &mut r,
            "account-dev",
            &["account-dev", "custom-domain", "*.account-dev"],
        )
        .unwrap();
        assert_eq!(r.primary_domain("account-dev"), Some(&dom("account-dev")));
        assert!(r.proxy("account-dev").is_some());
        assert!(r.proxy("never-inserted").is_none());

        let removed = r.remove_proxy("account-dev").unwrap();
        assert_eq!(removed.name(), "account-dev");
        assert!(r.proxy("account-dev").is_none());
        for host in [
            "account-dev.test",
            "custom-domain.test",
            "api.account-dev.test",
        ] {
            assert!(r.resolve_route(host).is_none(), "host {host:?}");
        }
        assert_eq!(r.primary_domain("account-dev"), None);
        assert_eq!(r.effective_domains("account-dev"), None);

        insert_domains(&mut r, "custom-domain", &["custom-domain"]);
        assert_eq!(
            r.resolve("custom-domain.test").map(Site::name),
            Some("custom-domain")
        );
    }

    #[test]
    fn insert_rejects_cross_namespace_claims() {
        let mut r = router_with("test", &[]);
        insert_proxy_domains(&mut r, "reverb", &["reverb", "shared", "*.reverb"]).unwrap();

        match r.insert_with_domains(
            parked("blog"),
            vec![dom("blog"), dom("shared")],
            dom("blog"),
        ) {
            Err(DomainError::DuplicateDomain { domain }) => assert_eq!(domain, "shared"),
            other => panic!("expected DuplicateDomain, got {other:?}"),
        }
        assert!(r.get("blog").is_none());
        assert_eq!(proxy_route(&r, "shared.test"), Some("reverb"));

        match r.insert_with_domains(
            parked("wild"),
            vec![dom("wild"), dom("*.reverb")],
            dom("wild"),
        ) {
            Err(DomainError::DuplicateDomain { domain }) => assert_eq!(domain, "*.reverb"),
            other => panic!("expected DuplicateDomain, got {other:?}"),
        }

        insert_domains(&mut r, "shop", &["shop", "corp"]);
        match insert_proxy_domains(&mut r, "other", &["other", "corp"]) {
            Err(DomainError::DuplicateDomain { domain }) => assert_eq!(domain, "corp"),
            other => panic!("expected DuplicateDomain, got {other:?}"),
        }
        assert!(r.resolve_route("other.test").is_none());

        match insert_proxy_domains(&mut r, "shop", &["shop-alias"]) {
            Err(DomainError::DuplicateSite { name }) => assert_eq!(name, "shop"),
            other => panic!("expected DuplicateSite, got {other:?}"),
        }
    }

    #[test]
    fn domain_owner_reports_proxy_name() {
        let mut r = router_with("test", &[]);
        insert_proxy_domains(&mut r, "reverb", &["reverb", "custom-domain", "*.reverb"]).unwrap();
        assert_eq!(r.domain_owner(&dom("custom-domain")), Some("reverb"));
        assert_eq!(r.domain_owner(&dom("*.reverb")), Some("reverb"));
        assert_eq!(r.domain_owner(&dom("reverb")), Some("reverb"));
        assert_eq!(r.domain_owner(&dom("nobody")), None);
    }

    #[test]
    fn dotted_proxy_name_routes_its_apex() {
        let mut r = router_with("test", &["account"]);
        r.insert_proxy(proxy("api.account")).unwrap();
        assert_eq!(proxy_route(&r, "api.account.test"), Some("api.account"));
        assert_eq!(r.resolve("account.test").map(Site::name), Some("account"));
        assert_eq!(
            r.effective_domains("api.account"),
            Some(&[dom("api.account")][..])
        );
        r.remove_proxy("api.account").unwrap();
        assert!(r.resolve_route("api.account.test").is_none());
    }

    #[test]
    fn proxy_rules_set_get_and_clear() {
        let mut r = router_with("test", &["app"]);
        assert!(r.rules_for("app").is_empty());
        let target =
            crate::domain::proxy::UpstreamTarget::from_url_str("http://127.0.0.1:8080").unwrap();
        let rule = crate::domain::proxy::ProxyRule::new("/ws", target).unwrap();
        r.set_proxy_rules("app", vec![rule]);
        assert_eq!(r.rules_for("app").len(), 1);
        assert_eq!(r.rules_for("app")[0].prefix(), "/ws");
        r.set_proxy_rules("app", vec![]);
        assert!(r.rules_for("app").is_empty());
    }

    #[test]
    fn route_rules_set_get_and_clear() {
        let mut r = router_with("test", &["app"]);
        assert!(r.route_rules_for("app").is_empty());
        let rule = crate::domain::route_rule::RouteRule::new("/api", "api/index.php").unwrap();
        r.set_route_rules("app", vec![rule]);
        assert_eq!(r.route_rules_for("app").len(), 1);
        assert_eq!(r.route_rules_for("app")[0].target(), "api/index.php");
        r.set_route_rules("app", vec![]);
        assert!(r.route_rules_for("app").is_empty());
    }

    #[test]
    fn removing_a_site_clears_its_route_rules() {
        let mut r = router_with("test", &["app"]);
        let rule = crate::domain::route_rule::RouteRule::new("/api", "api/index.php").unwrap();
        r.set_route_rules("app", vec![rule]);
        r.remove("app").unwrap();
        assert!(r.route_rules_for("app").is_empty());
    }

    #[test]
    fn resolve_apex_only_default() {
        let r = router_with("test", &["foo", "api-foo"]);
        let cases: &[(&str, Option<&str>)] = &[
            ("foo.test", Some("foo")),
            ("foo.test:8443", Some("foo")),
            ("foo.test.", Some("foo")),
            ("FOO.TEST", Some("foo")),
            ("api-foo.test", Some("api-foo")),
            ("api.foo.test", None),
            ("a.b.foo.test", None),
            ("bar.test", None),
            ("test", None),
            ("test.", None),
            ("", None),
            ("föö.test", None),
            ("foo.example", None),
            ("foo.notthetest", None),
            ("foo..test", None),
            ("[::1]", None),
        ];
        for (host, want) in cases {
            assert_eq!(r.resolve(host).map(Site::name), *want, "host {host:?}");
        }
    }

    #[test]
    fn resolve_wildcard_single_label_and_precedence() {
        let cfg = RouterConfig::new("test").unwrap();
        let mut r = SiteRouter::new(cfg);
        insert_domains(&mut r, "foo", &["foo"]);
        insert_domains(&mut r, "wild", &["wild", "*.foo"]);
        insert_domains(&mut r, "api", &["api", "api.foo"]);

        let cases: &[(&str, Option<&str>)] = &[
            ("foo.test", Some("foo")),
            ("xyz.foo.test", Some("wild")),
            ("api.foo.test", Some("api")),
            ("x.api.foo.test", None),
            ("wild.test", Some("wild")),
            ("api.test", Some("api")),
        ];
        for (host, want) in cases {
            assert_eq!(r.resolve(host).map(Site::name), *want, "host {host:?}");
        }
    }

    #[test]
    fn resolve_nested_wildcard_and_independent_sites() {
        let cfg = RouterConfig::new("test").unwrap();
        let mut r = SiteRouter::new(cfg);
        insert_domains(&mut r, "a", &["foo"]);
        insert_domains(&mut r, "b", &["b", "*.foo"]);
        insert_domains(&mut r, "c", &["c", "*.api.foo"]);

        assert_eq!(r.resolve("foo.test").map(Site::name), Some("a"));
        assert_eq!(r.resolve("x.foo.test").map(Site::name), Some("b"));
        assert_eq!(r.resolve("x.api.foo.test").map(Site::name), Some("c"));
        assert_eq!(r.resolve("api.foo.test").map(Site::name), Some("b"));
    }

    #[test]
    fn multi_label_tld_resolution() {
        let cfg = RouterConfig::new("dev.local").unwrap();
        let mut r = SiteRouter::new(cfg);
        insert_domains(&mut r, "foo", &["foo", "*.foo"]);
        assert_eq!(r.resolve("foo.dev.local").map(Site::name), Some("foo"));
        assert_eq!(r.resolve("api.foo.dev.local").map(Site::name), Some("foo"));
        assert_eq!(r.resolve("a.b.foo.dev.local").map(Site::name), None);
    }

    #[test]
    fn insert_rejects_duplicate_name() {
        let mut r = SiteRouter::new(RouterConfig::default());
        r.insert(parked("foo")).unwrap();
        let dup = Site::parked("FOO", "/srv/foo", v83()).unwrap();
        match r.insert(dup) {
            Err(DomainError::DuplicateSite { name }) => assert_eq!(name, "foo"),
            other => panic!("expected DuplicateSite, got {other:?}"),
        }
    }

    #[test]
    fn insert_rejects_duplicate_domain() {
        let cfg = RouterConfig::new("test").unwrap();
        let mut r = SiteRouter::new(cfg);
        insert_domains(&mut r, "a", &["a", "shared"]);
        let effective = vec![dom("b"), dom("shared")];
        match r.insert_with_domains(parked("b"), effective, dom("b")) {
            Err(DomainError::DuplicateDomain { domain }) => assert_eq!(domain, "shared"),
            other => panic!("expected DuplicateDomain, got {other:?}"),
        }
        assert!(r.get("b").is_none());
        assert_eq!(r.resolve("shared.test").map(Site::name), Some("a"));
    }

    #[test]
    fn exact_and_wildcard_same_base_coexist() {
        let cfg = RouterConfig::new("test").unwrap();
        let mut r = SiteRouter::new(cfg);
        insert_domains(&mut r, "a", &["foo"]);
        insert_domains(&mut r, "b", &["b", "*.foo"]);
        assert_eq!(r.resolve("foo.test").map(Site::name), Some("a"));
        assert_eq!(r.resolve("x.foo.test").map(Site::name), Some("b"));
    }

    #[test]
    fn remove_clears_domain_indices() {
        let cfg = RouterConfig::new("test").unwrap();
        let mut r = SiteRouter::new(cfg);
        insert_domains(&mut r, "foo", &["foo", "corp", "*.foo"]);
        assert_eq!(r.resolve("corp.test").map(Site::name), Some("foo"));
        let removed = r.remove("foo").unwrap();
        assert_eq!(removed.name(), "foo");
        assert!(r.is_empty());
        assert_eq!(r.resolve("corp.test"), None);
        assert_eq!(r.resolve("x.foo.test"), None);
        insert_domains(&mut r, "corp", &["corp"]);
        assert_eq!(r.resolve("corp.test").map(Site::name), Some("corp"));
    }

    #[test]
    fn remove_errors_when_missing() {
        let mut r = SiteRouter::new(RouterConfig::default());
        match r.remove("nope") {
            Err(DomainError::SiteNotFound { name }) => assert_eq!(name, "nope"),
            other => panic!("expected SiteNotFound, got {other:?}"),
        }
    }

    #[test]
    fn primary_and_effective_accessors() {
        let cfg = RouterConfig::new("test").unwrap();
        let mut r = SiteRouter::new(cfg);
        r.insert_with_domains(parked("foo"), vec![dom("corp"), dom("*.foo")], dom("corp"))
            .unwrap();
        assert_eq!(r.primary_domain("foo"), Some(&dom("corp")));
        assert_eq!(
            r.effective_domains("foo"),
            Some(&[dom("corp"), dom("*.foo")][..])
        );
        assert_eq!(r.primary_domain("missing"), None);
    }

    #[test]
    fn apex_shadowed_by_reports_claimant() {
        let cfg = RouterConfig::new("test").unwrap();
        let mut r = SiteRouter::new(cfg);
        insert_domains(&mut r, "shop", &["shop", "blog"]);
        insert_domains(&mut r, "blog", &["*.blog"]);
        assert_eq!(r.apex_shadowed_by("blog"), Some("shop"));
        assert_eq!(r.apex_shadowed_by("shop"), None);
    }

    #[test]
    fn get_mut_allows_field_update_without_rename() {
        let cfg = RouterConfig::new("test").unwrap();
        let mut r = SiteRouter::new(cfg);
        insert_domains(&mut r, "foo", &["foo", "*.foo"]);
        r.get_mut("foo").unwrap().set_php(PhpVersion::new(8, 4));
        assert_eq!(r.get("foo").unwrap().php(), PhpVersion::new(8, 4));
        assert_eq!(r.resolve("foo.test").map(Site::name), Some("foo"));
        assert_eq!(r.resolve("x.foo.test").map(Site::name), Some("foo"));
    }

    #[test]
    fn iter_yields_sites_in_name_order() {
        let r = router_with("test", &["charlie", "alpha", "bravo"]);
        let names: Vec<&str> = r.iter().map(Site::name).collect();
        assert_eq!(names, vec!["alpha", "bravo", "charlie"]);
    }

    #[test]
    fn from_sites_returns_first_duplicate_name_in_error() {
        let res = SiteRouter::from_sites(
            RouterConfig::default(),
            [parked("a"), parked("b"), parked("a"), parked("c")],
        );
        match res {
            Err(DomainError::DuplicateSite { name }) => assert_eq!(name, "a"),
            other => panic!("expected DuplicateSite, got {other:?}"),
        }
    }

    #[test]
    fn linked_and_parked_route_alike() {
        let cfg = RouterConfig::default();
        let mut r = SiteRouter::new(cfg);
        r.insert(Site::linked("foo", "/srv/foo", v83()).unwrap())
            .unwrap();
        assert_eq!(
            r.resolve("foo.test").map(Site::kind),
            Some(SiteKind::Linked)
        );
    }

    #[test]
    fn new_creates_empty_router() {
        let r = SiteRouter::new(RouterConfig::default());
        assert_eq!(r.len(), 0);
        assert!(r.is_empty());
    }

    #[test]
    fn routerconfig_new_validates() {
        assert!(RouterConfig::new("").is_err());
        assert!(RouterConfig::new("..").is_err());
        assert!(RouterConfig::new("test").is_ok());
    }

    #[test]
    fn routerconfig_default_is_test() {
        assert_eq!(RouterConfig::default().tld(), "test");
    }

    #[test]
    fn routerconfig_with_tld_caches_dotted_tld() {
        let cfg = RouterConfig::with_tld(Tld::default());
        assert_eq!(cfg.dotted_tld(), ".test");
        let cfg2 = RouterConfig::with_tld(Tld::new("dev.local").unwrap());
        assert_eq!(cfg2.dotted_tld(), ".dev.local");
    }

    #[test]
    fn routerconfig_serde_round_trip_json() {
        let cfg = RouterConfig::default();
        let s = serde_json::to_string(&cfg).unwrap();
        assert!(s.contains(r#""tld":"test""#), "got: {s}");
        let back: RouterConfig = serde_json::from_str(&s).unwrap();
        assert_eq!(back, cfg);
    }

    #[test]
    fn routerconfig_serialize_omits_dotted_tld() {
        let json = serde_json::to_string(&RouterConfig::default()).unwrap();
        assert_eq!(json, r#"{"tld":"test"}"#);
    }

    #[test]
    fn routerconfig_deserialize_rejects_unknown_field() {
        let res: Result<RouterConfig, _> = serde_json::from_str(r#"{"tld":"test","extra":"x"}"#);
        assert!(res.is_err(), "expected unknown-field rejection");
    }
}
