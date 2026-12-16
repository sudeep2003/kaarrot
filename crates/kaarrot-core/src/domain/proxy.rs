use std::net::IpAddr;

use super::error::{
    DomainError, ProxyNameErrorReason, ProxyRuleErrorReason, UpstreamTargetErrorReason,
};
use super::routable::Domain;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpstreamTarget {
    secure: bool,
    host: String,
    port: u16,
}

impl UpstreamTarget {
    pub fn from_url_str(input: &str) -> Result<Self, DomainError> {
        let raw = input.trim();
        let reason = |r: UpstreamTargetErrorReason| DomainError::InvalidUpstreamTarget {
            input: input.to_owned(),
            reason: r,
        };
        if raw.is_empty() {
            return Err(reason(UpstreamTargetErrorReason::Empty));
        }
        let (scheme, rest) = raw
            .split_once("://")
            .ok_or_else(|| reason(UpstreamTargetErrorReason::MissingScheme))?;
        let secure = match scheme.to_ascii_lowercase().as_str() {
            "http" => false,
            "https" => true,
            _ => return Err(reason(UpstreamTargetErrorReason::UnsupportedScheme)),
        };
        if rest.contains('@') {
            return Err(reason(UpstreamTargetErrorReason::HasCredentials));
        }
        if rest.contains('/') || rest.contains('?') || rest.contains('#') {
            return Err(reason(UpstreamTargetErrorReason::HasPathOrQuery));
        }
        let default_port = if secure { 443 } else { 80 };
        let (host, port) = split_host_port(rest, default_port)
            .ok_or_else(|| reason(UpstreamTargetErrorReason::InvalidPort))?;
        if host.is_empty() {
            return Err(reason(UpstreamTargetErrorReason::MissingHost));
        }
        if !is_valid_host(host) {
            return Err(reason(UpstreamTargetErrorReason::InvalidHost));
        }
        if port == 0 {
            return Err(reason(UpstreamTargetErrorReason::InvalidPort));
        }
        Ok(Self {
            secure,
            host: host.to_ascii_lowercase(),
            port,
        })
    }

    #[must_use]
    pub fn secure(&self) -> bool {
        self.secure
    }

    #[must_use]
    pub fn host(&self) -> &str {
        &self.host
    }

    #[must_use]
    pub fn port(&self) -> u16 {
        self.port
    }

    #[must_use]
    pub fn server_name(&self) -> &str {
        &self.host
    }

    #[must_use]
    pub fn is_local(&self, tld: &str) -> bool {
        if self.host == "localhost" {
            return true;
        }
        if self.host == tld
            || self
                .host
                .strip_suffix(tld)
                .is_some_and(|prefix| prefix.ends_with('.'))
        {
            return true;
        }
        match self.host.parse::<IpAddr>() {
            Ok(IpAddr::V4(v4)) => v4.is_loopback() || v4.is_private() || v4.is_link_local(),
            Ok(IpAddr::V6(v6)) => {
                if v6.is_loopback() {
                    return true;
                }
                let seg0 = v6.segments().first().copied().unwrap_or(0);
                let unique_local = (seg0 & 0xfe00) == 0xfc00;
                let link_local = (seg0 & 0xffc0) == 0xfe80;
                unique_local || link_local
            }
            Err(_) => false,
        }
    }
}

impl std::fmt::Display for UpstreamTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let scheme = if self.secure { "https" } else { "http" };
        if self.host.contains(':') {
            write!(f, "{scheme}://[{}]:{}", self.host, self.port)
        } else {
            write!(f, "{scheme}://{}:{}", self.host, self.port)
        }
    }
}

fn split_host_port(rest: &str, default_port: u16) -> Option<(&str, u16)> {
    if let Some(inner) = rest.strip_prefix('[') {
        let (host, after) = inner.split_once(']')?;
        let port = if after.is_empty() {
            default_port
        } else {
            after.strip_prefix(':')?.parse().ok()?
        };
        return Some((host, port));
    }
    match rest.matches(':').count() {
        0 => Some((rest, default_port)),
        1 => {
            let (host, p) = rest.rsplit_once(':')?;
            Some((host, p.parse().ok()?))
        }
        _ => None,
    }
}

fn is_valid_host(host: &str) -> bool {
    if host.parse::<IpAddr>().is_ok() {
        return true;
    }
    if host.is_empty() || host.starts_with('.') || host.ends_with('.') {
        return false;
    }
    host.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.' || b == b'_')
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxyRule {
    prefix: String,
    target: UpstreamTarget,
}

impl ProxyRule {
    pub fn new(prefix: &str, target: UpstreamTarget) -> Result<Self, DomainError> {
        let reason = |r: ProxyRuleErrorReason| DomainError::InvalidProxyRule {
            input: prefix.to_owned(),
            reason: r,
        };
        if prefix.is_empty() {
            return Err(reason(ProxyRuleErrorReason::Empty));
        }
        if !prefix.starts_with('/') {
            return Err(reason(ProxyRuleErrorReason::NotAbsolute));
        }
        if prefix
            .chars()
            .any(|c| c.is_control() || c == ' ' || c == '?' || c == '#')
        {
            return Err(reason(ProxyRuleErrorReason::ContainsControl));
        }
        if prefix.split('/').any(|seg| seg == "..") {
            return Err(reason(ProxyRuleErrorReason::ContainsDotDot));
        }
        let mut normalized = prefix.to_owned();
        while normalized.len() > 1 && normalized.ends_with('/') {
            normalized.pop();
        }
        Ok(Self {
            prefix: normalized,
            target,
        })
    }

    #[must_use]
    pub fn prefix(&self) -> &str {
        &self.prefix
    }

    #[must_use]
    pub fn target(&self) -> &UpstreamTarget {
        &self.target
    }

    #[must_use]
    pub fn matches_path(&self, path: &str) -> bool {
        if self.prefix == "/" {
            return path.starts_with('/');
        }
        path == self.prefix
            || path
                .strip_prefix(self.prefix.as_str())
                .is_some_and(|rest| rest.starts_with('/'))
    }
}

#[must_use]
pub fn match_rule<'a>(rules: &'a [ProxyRule], path: &str) -> Option<&'a ProxyRule> {
    rules
        .iter()
        .filter(|r| r.matches_path(path))
        .max_by_key(|r| r.prefix.len())
}

pub fn validate_proxy_name(raw: &str) -> Result<String, DomainError> {
    let name = |reason| DomainError::InvalidProxyName {
        name: raw.to_owned(),
        reason,
    };
    let parsed = Domain::parse_subpart(raw).map_err(|e| match e {
        DomainError::InvalidDomain { reason, .. } => name(ProxyNameErrorReason::Shape(reason)),
        other => other,
    })?;
    if parsed.is_wildcard() {
        return Err(name(ProxyNameErrorReason::Wildcard));
    }
    Ok(parsed.as_str().to_owned())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxySite {
    name: String,
    target: UpstreamTarget,
    secure: bool,
}

impl ProxySite {
    pub fn new(name: &str, target: UpstreamTarget) -> Result<Self, DomainError> {
        let name = validate_proxy_name(name)?;
        Ok(Self {
            name,
            target,
            secure: false,
        })
    }

    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    #[must_use]
    pub fn target(&self) -> &UpstreamTarget {
        &self.target
    }

    #[must_use]
    pub fn secure(&self) -> bool {
        self.secure
    }

    pub fn set_secure(&mut self, secure: bool) {
        self.secure = secure;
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
    use crate::domain::error::DomainErrorReason;

    fn target(url: &str) -> UpstreamTarget {
        UpstreamTarget::from_url_str(url).unwrap()
    }

    #[test]
    fn parses_http_default_port() {
        let t = target("http://localhost");
        assert!(!t.secure());
        assert_eq!(t.host(), "localhost");
        assert_eq!(t.port(), 80);
    }

    #[test]
    fn parses_https_default_port() {
        let t = target("https://api.example.com");
        assert!(t.secure());
        assert_eq!(t.port(), 443);
    }

    #[test]
    fn parses_explicit_port() {
        let t = target("http://127.0.0.1:8080");
        assert_eq!(t.host(), "127.0.0.1");
        assert_eq!(t.port(), 8080);
    }

    #[test]
    fn parses_bracketed_ipv6() {
        let t = target("http://[::1]:8080");
        assert_eq!(t.host(), "::1");
        assert_eq!(t.port(), 8080);
        assert_eq!(t.server_name(), "::1");
        assert_eq!(t.to_string(), "http://[::1]:8080");
    }

    #[test]
    fn parses_bracketed_ipv6_default_port() {
        let t = target("https://[fe80::1]");
        assert_eq!(t.host(), "fe80::1");
        assert_eq!(t.port(), 443);
    }

    #[test]
    fn display_round_trips_through_parse() {
        for url in [
            "http://localhost:80",
            "https://example.com:443",
            "http://[::1]:9000",
        ] {
            let t = target(url);
            let reparsed = UpstreamTarget::from_url_str(&t.to_string()).unwrap();
            assert_eq!(t, reparsed);
        }
    }

    #[test]
    fn rejects_bad_targets() {
        for bad in [
            "",
            "localhost:8080",
            "ftp://localhost",
            "http://user:pass@host",
            "http://host/path",
            "http://host?q=1",
            "http://host:0",
            "http://host:99999",
            "http://host:",
            "http://::1:8080",
            "http://",
        ] {
            assert!(
                UpstreamTarget::from_url_str(bad).is_err(),
                "expected error for {bad:?}"
            );
        }
    }

    #[test]
    fn is_local_classifies_hosts() {
        assert!(target("http://localhost").is_local("test"));
        assert!(target("http://127.0.0.1").is_local("test"));
        assert!(target("http://10.1.2.3").is_local("test"));
        assert!(target("http://192.168.1.1").is_local("test"));
        assert!(target("http://169.254.1.1").is_local("test"));
        assert!(target("http://[::1]").is_local("test"));
        assert!(target("http://[fc00::1]").is_local("test"));
        assert!(target("http://[fe80::1]").is_local("test"));
        assert!(target("http://myapp.test").is_local("test"));
        assert!(!target("http://api.example.com").is_local("test"));
        assert!(!target("http://8.8.8.8").is_local("test"));
        assert!(!target("http://[2606:4700::1]").is_local("test"));
    }

    #[test]
    fn rule_normalizes_and_matches() {
        let r = ProxyRule::new("/app/", target("http://127.0.0.1:8080")).unwrap();
        assert_eq!(r.prefix(), "/app");
        assert!(r.matches_path("/app"));
        assert!(r.matches_path("/app/foo"));
        assert!(!r.matches_path("/apple"));
        assert!(!r.matches_path("/"));
    }

    #[test]
    fn root_rule_is_catch_all() {
        let r = ProxyRule::new("/", target("http://127.0.0.1:8080")).unwrap();
        assert_eq!(r.prefix(), "/");
        assert!(r.matches_path("/"));
        assert!(r.matches_path("/anything"));
    }

    #[test]
    fn rejects_bad_prefixes() {
        for bad in ["", "app", "/a/../b", "/x\ty"] {
            assert!(
                ProxyRule::new(bad, target("http://127.0.0.1:8080")).is_err(),
                "expected error for {bad:?}"
            );
        }
    }

    #[test]
    fn match_rule_picks_longest_prefix() {
        let rules = vec![
            ProxyRule::new("/app", target("http://127.0.0.1:8080")).unwrap(),
            ProxyRule::new("/app/admin", target("http://127.0.0.1:9090")).unwrap(),
        ];
        let hit = match_rule(&rules, "/app/admin/x").unwrap();
        assert_eq!(hit.prefix(), "/app/admin");
        let hit = match_rule(&rules, "/app/other").unwrap();
        assert_eq!(hit.prefix(), "/app");
        assert!(match_rule(&rules, "/nope").is_none());
    }

    #[test]
    fn proxysite_validates_name() {
        let p = ProxySite::new("Reverb", target("http://localhost:8080")).unwrap();
        assert_eq!(p.name(), "reverb");
        assert!(!p.secure());
        let dotted = ProxySite::new("API.Account", target("http://localhost:8080")).unwrap();
        assert_eq!(dotted.name(), "api.account");
        assert!(ProxySite::new("bad_name", target("http://localhost:8080")).is_err());
    }

    #[test]
    fn proxysite_name_error_says_proxy_not_site() {
        let err = ProxySite::new("Bad_Name", target("http://localhost:8080")).unwrap_err();
        let s = err.to_string();
        assert!(s.contains("proxy name"), "got: {s}");
        assert!(!s.contains("site name"), "got: {s}");
    }

    #[test]
    fn validate_proxy_name_accepts() {
        let cases: &[(&str, &str)] = &[
            ("reverb", "reverb"),
            ("Reverb", "reverb"),
            ("api.account", "api.account"),
            ("API.Account", "api.account"),
            ("a-b.c-d.e", "a-b.c-d.e"),
            ("9lives", "9lives"),
            (&"a".repeat(63), &"a".repeat(63)),
        ];
        for (raw, want) in cases {
            assert_eq!(
                validate_proxy_name(raw).as_deref(),
                Ok(*want),
                "raw {raw:?}"
            );
        }
    }

    #[test]
    fn validate_proxy_name_rejects_with_reason() {
        let too_long_label = "a".repeat(64);
        let cases: &[(&str, ProxyNameErrorReason)] = &[
            ("", ProxyNameErrorReason::Shape(DomainErrorReason::Empty)),
            ("*.account", ProxyNameErrorReason::Wildcard),
            (
                "api.*.account",
                ProxyNameErrorReason::Shape(DomainErrorReason::MisplacedWildcard),
            ),
            (
                "*",
                ProxyNameErrorReason::Shape(DomainErrorReason::BareWildcard),
            ),
            (
                ".account",
                ProxyNameErrorReason::Shape(DomainErrorReason::EmptyLabel),
            ),
            (
                "api..account",
                ProxyNameErrorReason::Shape(DomainErrorReason::EmptyLabel),
            ),
            (
                "bad_name",
                ProxyNameErrorReason::Shape(DomainErrorReason::InvalidCharacter),
            ),
            (
                "föö",
                ProxyNameErrorReason::Shape(DomainErrorReason::InvalidCharacter),
            ),
            (
                "-lead",
                ProxyNameErrorReason::Shape(DomainErrorReason::LeadingOrTrailingHyphen),
            ),
            (
                &too_long_label,
                ProxyNameErrorReason::Shape(DomainErrorReason::LabelTooLong),
            ),
        ];
        for (raw, want) in cases {
            match validate_proxy_name(raw) {
                Err(DomainError::InvalidProxyName { name, reason }) => {
                    assert_eq!(&name, raw, "raw {raw:?}");
                    assert_eq!(reason, *want, "raw {raw:?}");
                }
                other => panic!("expected InvalidProxyName for {raw:?}, got {other:?}"),
            }
        }
    }

    #[test]
    fn proxysite_secure_toggles() {
        let mut p = ProxySite::new("reverb", target("http://localhost:8080")).unwrap();
        p.set_secure(true);
        assert!(p.secure());
    }
}
