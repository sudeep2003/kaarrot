use std::io;
use std::net::SocketAddr;

use http::header::{CONNECTION, UPGRADE};
use http::{HeaderMap, HeaderValue};
use http_body_util::{BodyExt, Empty};
use hyper::body::Incoming;
use hyper::upgrade::Upgraded;
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use tokio::net::TcpStream;

use crate::error::ProxyError;
use crate::forward::{empty_body, BoxBody};

#[must_use]
pub fn is_upgrade(headers: &HeaderMap) -> bool {
    if !headers.contains_key(UPGRADE) {
        return false;
    }
    headers.get_all(CONNECTION).iter().any(|v| {
        v.to_str().ok().is_some_and(|s| {
            s.split(',')
                .any(|tok| tok.trim().eq_ignore_ascii_case("upgrade"))
        })
    })
}

pub async fn forward(
    req: Request<Incoming>,
    addr: SocketAddr,
) -> Result<Response<BoxBody>, ProxyError> {
    let tcp = TcpStream::connect(addr)
        .await
        .map_err(|source| ProxyError::BackendConnect {
            backend: format!("franken:{addr}"),
            source,
        })?;
    tunnel_over(req, TokioIo::new(tcp)).await
}

pub(crate) async fn tunnel_over<IO>(
    mut req: Request<Incoming>,
    io: IO,
) -> Result<Response<BoxBody>, ProxyError>
where
    IO: hyper::rt::Read + hyper::rt::Write + Unpin + Send + 'static,
{
    let on_client = hyper::upgrade::on(&mut req);

    let (mut sender, conn) = hyper::client::conn::http1::handshake(io)
        .await
        .map_err(|source| ProxyError::Hyper { source })?;
    let conn = conn.with_upgrades();
    tokio::spawn(async move {
        if let Err(e) = conn.await {
            tracing::debug!(
                target: "kaarrot_proxy::upgrade",
                error = %e,
                "upgrade connection ended"
            );
        }
    });

    let (parts, _body) = req.into_parts();
    let upstream_req = Request::from_parts(parts, Empty::<bytes::Bytes>::new());
    let mut backend_resp = sender
        .send_request(upstream_req)
        .await
        .map_err(|source| ProxyError::Hyper { source })?;

    let on_backend = hyper::upgrade::on(&mut backend_resp);

    let (mut parts, body) = backend_resp.into_parts();

    if parts.status != http::StatusCode::SWITCHING_PROTOCOLS {
        strip_hop_by_hop_only(&mut parts.headers);
        let boxed: BoxBody = body
            .map_err(|e| std::io::Error::other(e.to_string()))
            .boxed();
        return Ok(Response::from_parts(parts, boxed));
    }

    strip_hop_by_hop(&mut parts.headers);
    let resp: Response<BoxBody> = Response::from_parts(parts, empty_body());

    tokio::spawn(async move {
        match tokio::try_join!(on_client, on_backend) {
            Ok((client_upgraded, backend_upgraded)) => {
                if let Err(e) = run_tunnel(client_upgraded, backend_upgraded).await {
                    tracing::debug!(
                        target: "kaarrot_proxy::upgrade",
                        error = %e,
                        "upgrade tunnel ended with error"
                    );
                }
            }
            Err(e) => {
                tracing::debug!(
                    target: "kaarrot_proxy::upgrade",
                    error = %e,
                    "upgrade future failed"
                );
            }
        }
    });

    Ok(resp)
}

async fn run_tunnel(client: Upgraded, backend: Upgraded) -> io::Result<()> {
    let mut client_io = TokioIo::new(client);
    let mut backend_io = TokioIo::new(backend);
    tokio::io::copy_bidirectional(&mut client_io, &mut backend_io)
        .await
        .map(|_| ())
}

static HOP_BY_HOP_FIXED: &[&str] = &[
    "connection",
    "proxy-connection",
    "keep-alive",
    "te",
    "transfer-encoding",
    "trailer",
];

pub(crate) fn strip_hop_by_hop_only(headers: &mut HeaderMap) {
    let conn_tokens: Vec<&str> = headers
        .get_all(CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|s| s.split(',').map(str::trim))
        .collect();
    let to_remove: Vec<http::HeaderName> = headers
        .iter()
        .filter_map(|(name, _)| {
            let lower = name.as_str();
            if lower == "upgrade"
                || HOP_BY_HOP_FIXED.contains(&lower)
                || conn_tokens.iter().any(|t| t.eq_ignore_ascii_case(lower))
            {
                Some(name.clone())
            } else {
                None
            }
        })
        .collect();
    for name in to_remove {
        headers.remove(&name);
    }
}

fn strip_hop_by_hop(headers: &mut HeaderMap) {
    let conn_tokens: Vec<&str> = headers
        .get_all(CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|s| s.split(',').map(str::trim))
        .collect();
    let to_remove: Vec<http::HeaderName> = headers
        .iter()
        .filter_map(|(name, _)| {
            let lower = name.as_str();
            if lower == "upgrade" {
                return None;
            }
            if HOP_BY_HOP_FIXED.contains(&lower)
                || conn_tokens.iter().any(|t| t.eq_ignore_ascii_case(lower))
            {
                Some(name.clone())
            } else {
                None
            }
        })
        .collect();
    for name in to_remove {
        headers.remove(&name);
    }
    headers.insert(CONNECTION, HeaderValue::from_static("upgrade"));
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
    fn is_upgrade_detects_single_token() {
        let mut h = HeaderMap::new();
        h.insert(UPGRADE, "websocket".parse().unwrap());
        h.insert(CONNECTION, "upgrade".parse().unwrap());
        assert!(is_upgrade(&h));
    }

    #[test]
    fn is_upgrade_detects_comma_listed_token() {
        let mut h = HeaderMap::new();
        h.insert(UPGRADE, "websocket".parse().unwrap());
        h.insert(CONNECTION, "keep-alive, Upgrade".parse().unwrap());
        assert!(is_upgrade(&h));
    }

    #[test]
    fn is_upgrade_requires_upgrade_header() {
        let mut h = HeaderMap::new();
        h.insert(CONNECTION, "upgrade".parse().unwrap());
        assert!(!is_upgrade(&h));
    }

    #[test]
    fn strip_hop_by_hop_removes_fixed_set_keeps_upgrade() {
        let mut h = HeaderMap::new();
        h.insert(UPGRADE, "websocket".parse().unwrap());
        h.insert(CONNECTION, "keep-alive, upgrade".parse().unwrap());
        h.insert(http::header::TRANSFER_ENCODING, "chunked".parse().unwrap());
        h.insert(http::header::CONTENT_TYPE, "text/plain".parse().unwrap());
        strip_hop_by_hop(&mut h);
        assert!(h.get(UPGRADE).is_some());
        assert_eq!(h.get(CONNECTION).unwrap(), "upgrade");
        assert!(h.get(http::header::TRANSFER_ENCODING).is_none());
        assert!(h.get(http::header::CONTENT_TYPE).is_some());
    }

    #[test]
    fn strip_hop_by_hop_only_removes_upgrade_and_connection_no_restamp() {
        let mut h = HeaderMap::new();
        h.insert(UPGRADE, "websocket".parse().unwrap());
        h.insert(CONNECTION, "keep-alive, upgrade".parse().unwrap());
        h.insert(http::header::TRANSFER_ENCODING, "chunked".parse().unwrap());
        h.insert("keep-alive", "timeout=5".parse().unwrap());
        h.insert(http::header::CONTENT_TYPE, "text/plain".parse().unwrap());
        strip_hop_by_hop_only(&mut h);
        assert!(h.get(UPGRADE).is_none());
        assert!(h.get(CONNECTION).is_none());
        assert!(h.get(http::header::TRANSFER_ENCODING).is_none());
        assert!(h.get("keep-alive").is_none());
        assert!(h.get(http::header::CONTENT_TYPE).is_some());
    }

    #[test]
    fn strip_hop_by_hop_only_removes_connection_listed_tokens() {
        let mut h = HeaderMap::new();
        h.insert(CONNECTION, "x-custom".parse().unwrap());
        h.insert("x-custom", "drop-me".parse().unwrap());
        h.insert(http::header::CONTENT_TYPE, "text/plain".parse().unwrap());
        strip_hop_by_hop_only(&mut h);
        assert!(h.get("x-custom").is_none());
        assert!(h.get(CONNECTION).is_none());
        assert!(h.get(http::header::CONTENT_TYPE).is_some());
    }

    #[test]
    fn is_upgrade_false_when_connection_lacks_token() {
        let mut h = HeaderMap::new();
        h.insert(UPGRADE, "websocket".parse().unwrap());
        h.insert(CONNECTION, "keep-alive".parse().unwrap());
        assert!(!is_upgrade(&h));
    }

    #[test]
    fn is_upgrade_false_without_connection_header() {
        let mut h = HeaderMap::new();
        h.insert(UPGRADE, "websocket".parse().unwrap());
        assert!(!is_upgrade(&h));
    }

    #[test]
    fn strip_hop_by_hop_removes_connection_listed_tokens() {
        let mut h = HeaderMap::new();
        h.insert(UPGRADE, "websocket".parse().unwrap());
        h.insert(CONNECTION, "upgrade, x-custom".parse().unwrap());
        h.insert("x-custom", "drop-me".parse().unwrap());
        h.insert(http::header::CONTENT_TYPE, "text/plain".parse().unwrap());
        strip_hop_by_hop(&mut h);
        assert!(h.get("x-custom").is_none());
        assert!(h.get(http::header::CONTENT_TYPE).is_some());
        assert_eq!(h.get(CONNECTION).unwrap(), "upgrade");
    }

    #[test]
    fn strip_hop_by_hop_inserts_connection_upgrade_when_absent() {
        let mut h = HeaderMap::new();
        h.insert(http::header::CONTENT_TYPE, "text/plain".parse().unwrap());
        strip_hop_by_hop(&mut h);
        assert_eq!(h.get(CONNECTION).unwrap(), "upgrade");
    }

    #[test]
    fn strip_hop_by_hop_removes_each_fixed_token() {
        let mut h = HeaderMap::new();
        h.insert(http::header::TE, "trailers".parse().unwrap());
        h.insert("proxy-connection", "keep-alive".parse().unwrap());
        h.insert(http::header::TRAILER, "x".parse().unwrap());
        h.insert("keep-alive", "timeout=5".parse().unwrap());
        h.insert(http::header::TRANSFER_ENCODING, "chunked".parse().unwrap());
        strip_hop_by_hop(&mut h);
        assert!(h.get(http::header::TE).is_none());
        assert!(h.get("proxy-connection").is_none());
        assert!(h.get(http::header::TRAILER).is_none());
        assert!(h.get("keep-alive").is_none());
        assert!(h.get(http::header::TRANSFER_ENCODING).is_none());
    }
}
