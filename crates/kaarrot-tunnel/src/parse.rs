#[must_use]
pub fn parse_quick_url(chunk: &str) -> Option<String> {
    split_tokens(chunk).find_map(extract_trycloudflare)
}

#[must_use]
pub fn parse_ngrok_url(chunk: &str) -> Option<String> {
    chunk
        .lines()
        .filter(|l| l.contains("started tunnel"))
        .find_map(|l| {
            l.split_whitespace().find_map(|field| {
                let value = field.strip_prefix("url=")?.trim_matches('"');
                (value.starts_with("https://") && value.len() > "https://".len())
                    .then(|| value.trim_end_matches('/').to_owned())
            })
        })
}

#[must_use]
pub fn last_error(chunk: &str) -> Option<String> {
    let structured = chunk.lines().rev().find_map(|l| {
        if !(l.contains("lvl=eror") || l.contains("lvl=crit")) {
            return None;
        }
        let rest = l.split(" err=").nth(1)?.trim_start();
        let msg = match rest.strip_prefix('"') {
            Some(q) => q.split('"').next().unwrap_or(q),
            None => rest.split_whitespace().next().unwrap_or(rest),
        };
        let first = msg.split("\\n").next().unwrap_or(msg).trim();
        (!first.is_empty()).then(|| first.to_owned())
    });
    structured.or_else(|| {
        chunk.lines().rev().find_map(|l| {
            if l.contains(" ERR ") {
                return Some(l.trim().to_owned());
            }
            let rest = l.strip_prefix("ERROR:")?.trim();
            (!rest.is_empty() && !rest.starts_with("http")).then(|| rest.to_owned())
        })
    })
}

#[must_use]
pub fn find_auth_url(chunk: &str) -> Option<String> {
    split_tokens(chunk).find_map(|t| {
        let url = https_url_in(t)?;
        url.contains("cloudflare.com").then(|| url.to_owned())
    })
}

#[must_use]
pub fn is_named_ready(chunk: &str) -> bool {
    const MARKERS: [&str; 2] = ["Registered tunnel connection", "Connection registered"];
    MARKERS.iter().any(|m| chunk.contains(m))
}

#[must_use]
pub fn find_tunnel_id(text: &str) -> Option<String> {
    split_tokens(text)
        .map(|t| t.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-'))
        .find(|t| is_uuid(t))
        .map(str::to_owned)
}

fn is_uuid(s: &str) -> bool {
    let groups = [8usize, 4, 4, 4, 12];
    let mut parts = s.split('-');
    for &len in &groups {
        match parts.next() {
            Some(p) if p.len() == len && p.bytes().all(|b| b.is_ascii_hexdigit()) => {}
            _ => return false,
        }
    }
    parts.next().is_none()
}

fn split_tokens(chunk: &str) -> impl Iterator<Item = &str> {
    chunk
        .split(|c: char| c.is_whitespace() || matches!(c, '|' | '"' | '\'' | '*' | '+' | '<' | '>'))
}

fn https_url_in(token: &str) -> Option<&str> {
    let start = token.find("https://")?;
    let url = token.get(start..)?;
    Some(url.trim_end_matches(['.', ',', ')', ']', '}', ';', ':']))
}

fn extract_trycloudflare(token: &str) -> Option<String> {
    let url = https_url_in(token)?;
    let host = url.strip_prefix("https://")?;
    let host = host.split('/').next().unwrap_or(host);
    if host.len() > ".trycloudflare.com".len() && host.ends_with(".trycloudflare.com") {
        Some(format!("https://{host}"))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_url_from_banner_box() {
        let chunk = "\
2024-01-01T00:00:00Z INF +--------------------------------------------------------+
2024-01-01T00:00:00Z INF |  Your quick Tunnel has been created! Visit it at:       |
2024-01-01T00:00:00Z INF |  https://calm-river-1234.trycloudflare.com              |
2024-01-01T00:00:00Z INF +--------------------------------------------------------+";
        assert_eq!(
            parse_quick_url(chunk).as_deref(),
            Some("https://calm-river-1234.trycloudflare.com")
        );
    }

    #[test]
    fn parses_url_on_a_plain_line() {
        let chunk = "registered tunnel https://abc-def.trycloudflare.com for you";
        assert_eq!(
            parse_quick_url(chunk).as_deref(),
            Some("https://abc-def.trycloudflare.com")
        );
    }

    #[test]
    fn ignores_noise_and_other_urls() {
        let chunk = "INF connecting to https://api.cloudflare.com/region edge=v2";
        assert_eq!(parse_quick_url(chunk), None);
    }

    #[test]
    fn returns_none_before_url_appears() {
        assert_eq!(parse_quick_url("INF Starting tunnel\nINF Connecting"), None);
        assert_eq!(parse_quick_url(""), None);
    }

    #[test]
    fn bare_apex_is_not_a_valid_tunnel_host() {
        assert_eq!(parse_quick_url("https://trycloudflare.com"), None);
    }

    #[test]
    fn parses_ngrok_url_from_logfmt() {
        let log = r#"t=2026-10-20T10:00:00+0000 lvl=info msg="starting web service" obj=web addr=127.0.0.1:4040
t=2026-10-20T10:00:01+0000 lvl=info msg="started tunnel" obj=tunnels name=command_line addr=http://127.0.0.1:80 url=https://ab12-34.ngrok-free.app"#;
        assert_eq!(
            parse_ngrok_url(log).as_deref(),
            Some("https://ab12-34.ngrok-free.app")
        );
        assert_eq!(parse_ngrok_url("lvl=info msg=\"starting web service\" addr=http://x"), None);
    }

    #[test]
    fn the_last_error_line_is_found_in_either_style() {
        let ngrok = "lvl=info msg=x\nlvl=eror msg=\"session closing\" obj=tunnels.session err=\"authentication failed: The authtoken you specified does not look like a proper ngrok tunnel authtoken.\"";
        assert!(last_error(ngrok).is_some_and(|e| e.starts_with("authentication failed")));
        let cf = "2026 INF Starting\n2026 ERR failed to request quick Tunnel: Post: dial tcp: no such host";
        assert!(last_error(cf).is_some_and(|e| e.contains("failed to request quick Tunnel")));
        assert_eq!(last_error("INF all good"), None);
    }

    #[test]
    fn a_rejected_ngrok_token_reads_as_its_first_line() {
        let log = r#"t=2026-10-20T07:14:45+0530 lvl=crit msg="command failed" err="authentication failed: The authtoken you specified is an ngrok v1 authtoken, but you're using ngrok v2.\nInstructions to install your authtoken are on your ngrok dashboard:\nhttps://dashboard.ngrok.com/get-started/your-authtoken\r\n\r\nERR_NGROK_106\r\n"
t=2026-10-20T07:14:45+0530 lvl=info msg="no more state changes" obj=tunnels.session
ERROR:  authentication failed: The authtoken you specified is an ngrok v1 authtoken, but you're using ngrok v2.
ERROR:  https://ngrok.com/docs/errors/err_ngrok_106
ERROR:"#;
        assert_eq!(
            last_error(log).as_deref(),
            Some("authentication failed: The authtoken you specified is an ngrok v1 authtoken, but you're using ngrok v2.")
        );
        let plain = "ERROR:  failed to start tunnel: account limit\nERROR:  https://ngrok.com/docs\nERROR:";
        assert_eq!(last_error(plain).as_deref(), Some("failed to start tunnel: account limit"));
    }

    #[test]
    fn named_ready_markers_match() {
        assert!(is_named_ready(
            "INF Registered tunnel connection connIndex=0 location=lhr"
        ));
        assert!(is_named_ready("Connection registered connIndex=1"));
        assert!(!is_named_ready("INF Starting tunnel"));
    }

    #[test]
    fn finds_login_auth_url() {
        let chunk = "Please open the following URL and log in:\n\
            https://dash.cloudflare.com/argotunnel?callback=https%3A%2F%2Flogin.example .";
        assert_eq!(
            find_auth_url(chunk).as_deref(),
            Some("https://dash.cloudflare.com/argotunnel?callback=https%3A%2F%2Flogin.example")
        );
    }

    #[test]
    fn login_url_absent_yields_none() {
        assert_eq!(find_auth_url("INF waiting for login"), None);
    }

    #[test]
    fn finds_tunnel_id_from_create_output() {
        let out = "Created tunnel mysite with id 6ff42ae2-765d-4adf-8112-31c55c1551ef\n";
        assert_eq!(
            find_tunnel_id(out).as_deref(),
            Some("6ff42ae2-765d-4adf-8112-31c55c1551ef")
        );
    }

    #[test]
    fn rejects_non_uuid() {
        assert_eq!(find_tunnel_id("no id here, just words and 12345"), None);
        assert!(!is_uuid("6ff42ae2-765d-4adf-8112-31c55c1551e"));
        assert!(!is_uuid("zzzzzzzz-765d-4adf-8112-31c55c1551ef"));
        assert!(is_uuid("6ff42ae2-765d-4adf-8112-31c55c1551ef"));
    }
}
