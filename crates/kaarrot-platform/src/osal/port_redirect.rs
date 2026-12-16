use std::io::{Read as _, Write as _};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::Duration;

const PROBE_TIMEOUT: Duration = Duration::from_millis(250);

const PROBE_REQUEST: &[u8] = b"GET / HTTP/1.0\r\n\r\n";

pub trait PortRedirector {
    fn is_active(&self) -> Option<bool>;

    fn foreign_web_listener(&self) -> Option<bool> {
        if loopback_redirect_reaches_proxy(80) {
            return Some(false);
        }
        Some(loopback_port_reachable(80) || loopback_port_reachable(443))
    }

    fn redirect_targets(&self) -> Option<(u16, u16)> {
        None
    }

    fn lan_redirect_targets(&self) -> Option<(u16, u16)> {
        None
    }
}

#[must_use]
pub fn loopback_port_reachable(port: u16) -> bool {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    TcpStream::connect_timeout(&addr, PROBE_TIMEOUT).is_ok()
}

#[must_use]
pub fn loopback_redirect_reaches_proxy(port: u16) -> bool {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, PROBE_TIMEOUT) else {
        return false;
    };
    if stream.set_read_timeout(Some(PROBE_TIMEOUT)).is_err()
        || stream.set_write_timeout(Some(PROBE_TIMEOUT)).is_err()
        || stream.write_all(PROBE_REQUEST).is_err()
    {
        return false;
    }
    let mut buf = Vec::new();
    let _ = stream.take(512).read_to_end(&mut buf);
    response_identifies_proxy(&buf)
}

fn response_identifies_proxy(head: &[u8]) -> bool {
    contains_ci(head, b"server") && contains_ci(head, kaarrot_core::domain::SERVER_ID.as_bytes())
}

fn contains_ci(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true;
    }
    if haystack.len() < needle.len() {
        return false;
    }
    haystack
        .windows(needle.len())
        .any(|w| w.eq_ignore_ascii_case(needle))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn marker_matches_hyper_lowercase_header() {
        let resp = b"HTTP/1.0 400 Bad Request\r\nserver: kaarrot\r\ncontent-type: text/plain\r\n\r\nMissing or invalid Host header.\n";
        assert!(response_identifies_proxy(resp));
    }

    #[test]
    fn marker_matches_title_case_header() {
        let resp = b"HTTP/1.1 404 Not Found\r\nServer: kaarrot\r\n\r\n";
        assert!(response_identifies_proxy(resp));
    }

    #[test]
    fn foreign_server_is_rejected() {
        let resp = b"HTTP/1.1 400 Bad Request\r\nServer: nginx/1.25.3\r\n\r\n";
        assert!(!response_identifies_proxy(resp));
    }

    #[test]
    fn empty_or_truncated_head_is_rejected() {
        assert!(!response_identifies_proxy(b""));
        assert!(!response_identifies_proxy(
            b"HTTP/1.1 400 Bad Request\r\nServer: ye"
        ));
    }

    #[test]
    fn contains_ci_basics() {
        assert!(contains_ci(b"abcDEF", b"cde"));
        assert!(contains_ci(b"abc", b""));
        assert!(!contains_ci(b"abc", b"abcd"));
        assert!(!contains_ci(b"abc", b"xyz"));
    }
}
