#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemProxy {
    pub http: Option<String>,
    pub https: Option<String>,
    pub bypass: String,
}

const ALWAYS_DIRECT: &str = "localhost,127.0.0.1,::1,.test";

#[cfg(windows)]
#[must_use]
pub fn windows_system_proxy() -> Option<SystemProxy> {
    use winreg::enums::HKEY_CURRENT_USER;
    let settings = winreg::RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Internet Settings")
        .ok()?;
    let enabled: u32 = settings.get_value("ProxyEnable").unwrap_or(0);
    if enabled == 0 {
        return None;
    }
    let server: String = settings.get_value("ProxyServer").ok()?;
    let overrides: String = settings.get_value("ProxyOverride").unwrap_or_default();
    parse(&server, &overrides)
}

#[cfg(not(windows))]
#[must_use]
pub fn windows_system_proxy() -> Option<SystemProxy> {
    None
}

#[must_use]
pub fn parse(server: &str, overrides: &str) -> Option<SystemProxy> {
    let as_url = |value: &str| {
        let value = value.trim();
        if value.is_empty() {
            None
        } else if value.contains("://") {
            Some(value.to_owned())
        } else {
            Some(format!("http://{value}"))
        }
    };
    let (http, https) = if server.contains('=') {
        let mut http = None;
        let mut https = None;
        for entry in server.split(';') {
            if let Some((scheme, value)) = entry.split_once('=') {
                match scheme.trim().to_ascii_lowercase().as_str() {
                    "http" => http = as_url(value),
                    "https" => https = as_url(value),
                    _ => {}
                }
            }
        }
        (http, https)
    } else {
        (as_url(server), as_url(server))
    };
    if http.is_none() && https.is_none() {
        return None;
    }
    let mut bypass = ALWAYS_DIRECT.to_owned();
    for entry in overrides.split(';').map(str::trim) {
        if entry.is_empty() || entry.eq_ignore_ascii_case("<local>") {
            continue;
        }
        bypass.push(',');
        bypass.push_str(entry.strip_prefix("*.").unwrap_or(entry));
    }
    Some(SystemProxy { http, https, bypass })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn one_proxy_for_every_protocol() {
        let p = parse("proxy.corp:8080", "").unwrap();
        assert_eq!(p.http.as_deref(), Some("http://proxy.corp:8080"));
        assert_eq!(p.https.as_deref(), Some("http://proxy.corp:8080"));
        assert_eq!(p.bypass, "localhost,127.0.0.1,::1,.test");
    }

    #[test]
    fn a_proxy_per_protocol_and_the_bypass_list() {
        let p = parse(
            "http=web.corp:80;https=secure.corp:443;ftp=ftp.corp:21",
            "*.corp.example; 10.1.2.3;<local>;",
        )
        .unwrap();
        assert_eq!(p.http.as_deref(), Some("http://web.corp:80"));
        assert_eq!(p.https.as_deref(), Some("http://secure.corp:443"));
        assert_eq!(p.bypass, "localhost,127.0.0.1,::1,.test,corp.example,10.1.2.3");
    }

    #[test]
    fn nothing_usable_is_no_proxy() {
        assert_eq!(parse("", ""), None);
        assert_eq!(parse("ftp=ftp.corp:21;socks=s.corp:1080", ""), None);
        assert_eq!(parse("https=http://already.url:3128", "").unwrap().http, None);
    }
}
