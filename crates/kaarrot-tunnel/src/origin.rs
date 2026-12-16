#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scheme {
    Http,
    Https,
}

impl Scheme {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Scheme::Http => "http",
            Scheme::Https => "https",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OriginTarget {
    pub scheme: Scheme,
    pub port: u16,
    pub host_header: String,
    pub origin_server_name: Option<String>,
    pub no_tls_verify: bool,
}

impl OriginTarget {
    #[must_use]
    #[allow(clippy::similar_names)]
    pub fn for_site(host: &str, secure: bool, http_bound: u16, https_bound: u16) -> Self {
        let host_header = host.to_owned();
        if secure {
            Self {
                scheme: Scheme::Https,
                port: https_bound,
                origin_server_name: Some(host_header.clone()),
                no_tls_verify: true,
                host_header,
            }
        } else {
            Self {
                scheme: Scheme::Http,
                port: http_bound,
                origin_server_name: None,
                no_tls_verify: false,
                host_header,
            }
        }
    }

    #[must_use]
    pub fn url(&self) -> String {
        format!("{}://127.0.0.1:{}", self.scheme.as_str(), self.port)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secure_site_targets_https_listener_with_sni_and_no_verify() {
        let o = OriginTarget::for_site("app.test", true, 8080, 8443);
        assert_eq!(o.scheme, Scheme::Https);
        assert_eq!(o.port, 8443);
        assert_eq!(o.url(), "https://127.0.0.1:8443");
        assert_eq!(o.host_header, "app.test");
        assert_eq!(o.origin_server_name.as_deref(), Some("app.test"));
        assert!(o.no_tls_verify);
    }

    #[test]
    fn non_secure_site_targets_http_listener_plainly() {
        let o = OriginTarget::for_site("blog.test", false, 8080, 8443);
        assert_eq!(o.scheme, Scheme::Http);
        assert_eq!(o.port, 8080);
        assert_eq!(o.url(), "http://127.0.0.1:8080");
        assert_eq!(o.host_header, "blog.test");
        assert_eq!(o.origin_server_name, None);
        assert!(!o.no_tls_verify);
    }

    #[test]
    fn primary_host_and_bound_ports_used_verbatim() {
        let o = OriginTarget::for_site("corp.test", true, 80, 443);
        assert_eq!(o.url(), "https://127.0.0.1:443");
        assert_eq!(o.host_header, "corp.test");
    }
}
