use std::io;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::pin::Pin;
use std::task::{Context, Poll};

use bytes::Bytes;
use http_body::{Body, Frame};
use http_body_util::BodyExt;
use hyper::body::Incoming;
use hyper::{Request, Response};
use tokio::io::{AsyncReadExt, AsyncWriteExt, ReadHalf, WriteHalf};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

use crate::backend::Backend;
use crate::error::ProxyError;
use crate::forward::{empty_body, BoxBody};
use crate::pure::cgi_head::{Head, HeadAccumulator, HeadFeed};
use crate::pure::cgi_params::{build_params, AutoLoginParams};
use crate::pure::fcgi_codec::{
    encode_begin_request_body, encode_name_value, FcgiError, Header, RecordType, FCGI_MAX_PAYLOAD,
    FCGI_RESPONDER, FCGI_VERSION,
};

const REQUEST_ID: u16 = 1;

const STDOUT_CHANNEL_RECORDS: usize = 8;

const X_ACCEL_BUFFERING: &str = "x-accel-buffering";

const MAX_DISCARDED_BYTES: u64 = 8 * 1024 * 1024;

#[allow(clippy::too_many_arguments)]
pub async fn forward(
    req: Request<Incoming>,
    backend: Backend,
    served_root: PathBuf,
    script_rel: Option<PathBuf>,
    server_addr: SocketAddr,
    peer_addr: SocketAddr,
    https: bool,
    auto_login: Option<AutoLoginParams<'_>>,
) -> Result<Response<BoxBody>, ProxyError> {
    let backend_label = backend.to_string();
    let (parts, body) = req.into_parts();

    let stream = open_backend(&backend)
        .await
        .map_err(|source| ProxyError::BackendConnect {
            backend: backend_label.clone(),
            source,
        })?;
    let (mut read_half, write_half) = tokio::io::split(stream);

    let mut prelude: Vec<u8> = Vec::with_capacity(64);
    write_record(
        &mut prelude,
        RecordType::BeginRequest,
        &encode_begin_request_body(FCGI_RESPONDER, false),
    );

    let params = build_params(
        parts.method.as_str(),
        path_and_query_of(&parts.uri),
        &parts.headers,
        &served_root,
        script_rel.as_deref(),
        https,
        peer_addr,
        server_addr,
        auto_login,
    );
    let mut param_buf: Vec<u8> = Vec::new();
    for (name, value) in &params {
        encode_name_value(name, value, &mut param_buf)?;
    }
    for chunk in param_buf.chunks(FCGI_MAX_PAYLOAD) {
        write_record(&mut prelude, RecordType::Params, chunk);
    }
    write_record(&mut prelude, RecordType::Params, &[]);

    let writer_label = backend_label.clone();
    let (stop_writing, stop_signal) = oneshot::channel();
    let task = tokio::spawn(async move {
        let mut body = body;
        let wrote = tokio::select! {
            result = write_request(write_half, prelude, &mut body, &writer_label) => result,
            _ = stop_signal => Ok(()),
        };
        if let Err(e) = wrote {
            tracing::debug!(
                target: "kaarrot_proxy::fcgi",
                backend = %writer_label,
                error = %e,
                "FPM request write ended"
            );
        }
        drain_client_body(&mut body).await;
    });
    let mut writer = WriterHandle {
        task: Some(task),
        stop_writing: Some(stop_writing),
    };

    let mut accumulator = HeadAccumulator::new();
    let parsed = loop {
        let (header, content) = read_record(&mut read_half).await?;
        match header.record_type {
            RecordType::Stdout => match accumulator.feed(&content) {
                HeadFeed::Pending => {}
                HeadFeed::Complete(head) => break Some(head),
                HeadFeed::TooLarge => {
                    return Err(ProxyError::BackendProtocol {
                        source: io::Error::other("FPM response head exceeded the size limit"),
                    })
                }
            },
            RecordType::Stderr => log_stderr(&backend_label, &content),
            RecordType::EndRequest => break None,
            _ => {}
        }
    };
    let Some(mut head) = parsed else {
        writer.wind_down();
        return synthesise_response(accumulator.finish(), empty_body());
    };

    if !can_have_body(&parts.method, head.status) {
        let drained = drain_to_end_request(&mut read_half, &backend_label).await?;
        writer.wind_down();
        if let Some(discarded) = drained {
            let seen = u64::try_from(head.body_remainder.len()).unwrap_or(u64::MAX);
            restore_head_content_length(&mut head, &parts.method, seen.saturating_add(discarded));
        }
        return synthesise_response(head, empty_body());
    }

    let (tx, rx) = mpsc::channel(STDOUT_CHANNEL_RECORDS);
    let remainder = std::mem::take(&mut head.body_remainder);
    tokio::spawn(read_response(
        read_half,
        tx,
        remainder,
        writer,
        backend_label,
    ));
    synthesise_response(head, ChannelBody { rx }.boxed())
}

fn can_have_body(method: &http::Method, status: http::StatusCode) -> bool {
    *method != http::Method::HEAD && can_have_content_length(method, status)
}

fn can_have_content_length(method: &http::Method, status: http::StatusCode) -> bool {
    if status.is_informational() || (*method == http::Method::CONNECT && status.is_success()) {
        return false;
    }
    !(status == http::StatusCode::NO_CONTENT || status == http::StatusCode::NOT_MODIFIED)
}

fn restore_head_content_length(head: &mut Head, method: &http::Method, body_len: u64) {
    if *method != http::Method::HEAD || !can_have_content_length(method, head.status) {
        return;
    }
    if head
        .headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("content-length"))
    {
        return;
    }
    head.headers
        .push(("Content-Length".to_owned(), body_len.to_string()));
}

async fn drain_to_end_request(
    read_half: &mut ReadHalf<BackendStream>,
    backend_label: &str,
) -> Result<Option<u64>, ProxyError> {
    let mut discarded: u64 = 0;
    loop {
        let (header, content) = read_record(read_half).await?;
        match header.record_type {
            RecordType::Stdout => {
                discarded =
                    discarded.saturating_add(u64::try_from(content.len()).unwrap_or(u64::MAX));
                if discarded > MAX_DISCARDED_BYTES {
                    tracing::debug!(
                        target: "kaarrot_proxy::fcgi",
                        backend = %backend_label,
                        "bodyless response passed the drain limit; closing the FPM connection"
                    );
                    return Ok(None);
                }
            }
            RecordType::Stderr => log_stderr(backend_label, &content),
            RecordType::EndRequest => return Ok(Some(discarded)),
            _ => {}
        }
    }
}

async fn read_response(
    mut read_half: ReadHalf<BackendStream>,
    tx: mpsc::Sender<Result<Frame<Bytes>, io::Error>>,
    body_remainder: Vec<u8>,
    mut writer: WriterHandle,
    backend_label: String,
) {
    if !body_remainder.is_empty()
        && tx
            .send(Ok(Frame::data(Bytes::from(body_remainder))))
            .await
            .is_err()
    {
        return;
    }
    loop {
        let record = tokio::select! {
            record = read_record(&mut read_half) => record,
            () = tx.closed() => break,
        };
        let (header, content) = match record {
            Ok(record) => record,
            Err(e) => {
                let _ = tx.send(Err(io::Error::other(e.to_string()))).await;
                break;
            }
        };
        match header.record_type {
            RecordType::Stdout => {
                if content.is_empty() {
                    continue;
                }
                if tx
                    .send(Ok(Frame::data(Bytes::from(content))))
                    .await
                    .is_err()
                {
                    break;
                }
            }
            RecordType::Stderr => log_stderr(&backend_label, &content),
            RecordType::EndRequest => {
                writer.wind_down();
                break;
            }
            _ => {}
        }
    }
}

async fn write_request(
    mut write_half: WriteHalf<BackendStream>,
    prelude: Vec<u8>,
    body: &mut Incoming,
    backend_label: &str,
) -> io::Result<()> {
    write_half.write_all(&prelude).await?;
    loop {
        match body.frame().await {
            None => break,
            Some(Err(source)) => {
                let _ = write_half.shutdown().await;
                return Err(io::Error::other(source.to_string()));
            }
            Some(Ok(frame)) => {
                if frame.is_trailers() {
                    tracing::debug!(
                        target: "kaarrot_proxy::fcgi",
                        backend = %backend_label,
                        "dropping HTTP trailers - FCGI cannot represent them"
                    );
                    continue;
                }
                let Ok(data) = frame.into_data() else {
                    continue;
                };
                for chunk in data.chunks(FCGI_MAX_PAYLOAD) {
                    let mut buf = Vec::with_capacity(8 + chunk.len());
                    write_record(&mut buf, RecordType::Stdin, chunk);
                    write_half.write_all(&buf).await?;
                }
            }
        }
    }
    let mut term = Vec::with_capacity(8);
    write_record(&mut term, RecordType::Stdin, &[]);
    write_half.write_all(&term).await
}

async fn drain_client_body(body: &mut Incoming) {
    while let Some(Ok(_)) = body.frame().await {}
}

async fn read_record(
    read_half: &mut ReadHalf<BackendStream>,
) -> Result<(Header, Vec<u8>), ProxyError> {
    let mut header_buf = [0u8; 8];
    read_half
        .read_exact(&mut header_buf)
        .await
        .map_err(|source| ProxyError::BackendProtocol { source })?;
    let header = Header::decode(&header_buf)?;
    if header.request_id != REQUEST_ID {
        return Err(ProxyError::Fcgi {
            source: FcgiError::UnexpectedRequestId(header.request_id),
        });
    }
    let mut content = vec![0u8; header.content_length as usize];
    read_half
        .read_exact(&mut content)
        .await
        .map_err(|source| ProxyError::BackendProtocol { source })?;
    if header.padding_length > 0 {
        let mut pad = vec![0u8; header.padding_length as usize];
        read_half
            .read_exact(&mut pad)
            .await
            .map_err(|source| ProxyError::BackendProtocol { source })?;
    }
    Ok((header, content))
}

fn log_stderr(backend_label: &str, content: &[u8]) {
    if content.is_empty() {
        return;
    }
    tracing::warn!(
        target: "kaarrot_proxy::fcgi",
        backend = %backend_label,
        stderr = %String::from_utf8_lossy(content),
        "FPM stderr"
    );
}

fn synthesise_response(head: Head, body: BoxBody) -> Result<Response<BoxBody>, ProxyError> {
    let mut resp = Response::builder().status(head.status);
    if let Some(resp_headers) = resp.headers_mut() {
        for (name, value) in head.headers {
            if name.eq_ignore_ascii_case(X_ACCEL_BUFFERING) {
                continue;
            }
            if let (Ok(n), Ok(v)) = (
                http::HeaderName::from_bytes(name.as_bytes()),
                http::HeaderValue::from_bytes(value.as_bytes()),
            ) {
                resp_headers.append(n, v);
            }
        }
        crate::forward::upgrade::strip_hop_by_hop_only(resp_headers);
    }
    resp.body(body).map_err(|_| ProxyError::BackendProtocol {
        source: io::Error::other("failed to build response"),
    })
}

struct ChannelBody {
    rx: mpsc::Receiver<Result<Frame<Bytes>, io::Error>>,
}

impl Body for ChannelBody {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, io::Error>>> {
        self.get_mut().rx.poll_recv(cx)
    }
}

struct WriterHandle {
    task: Option<JoinHandle<()>>,
    stop_writing: Option<oneshot::Sender<()>>,
}

impl WriterHandle {
    fn wind_down(&mut self) {
        if let Some(stop) = self.stop_writing.take() {
            let _ = stop.send(());
        }
        self.task = None;
    }
}

impl Drop for WriterHandle {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

pub fn upgrade_not_supported() -> Response<BoxBody> {
    Response::builder()
        .status(http::StatusCode::NOT_IMPLEMENTED)
        .header(http::header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .body(crate::forward::bytes_body(
            b"WebSocket upgrade not supported on FastCGI backends.\n",
        ))
        .unwrap_or_else(|_| Response::new(empty_body()))
}

enum BackendStream {
    Tcp(TcpStream),
    #[cfg(unix)]
    Unix(tokio::net::UnixStream),
}

impl tokio::io::AsyncRead for BackendStream {
    fn poll_read(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Tcp(s) => std::pin::Pin::new(s).poll_read(cx, buf),
            #[cfg(unix)]
            Self::Unix(s) => std::pin::Pin::new(s).poll_read(cx, buf),
        }
    }
}

impl tokio::io::AsyncWrite for BackendStream {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<io::Result<usize>> {
        match self.get_mut() {
            Self::Tcp(s) => std::pin::Pin::new(s).poll_write(cx, buf),
            #[cfg(unix)]
            Self::Unix(s) => std::pin::Pin::new(s).poll_write(cx, buf),
        }
    }
    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Tcp(s) => std::pin::Pin::new(s).poll_flush(cx),
            #[cfg(unix)]
            Self::Unix(s) => std::pin::Pin::new(s).poll_flush(cx),
        }
    }
    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Tcp(s) => std::pin::Pin::new(s).poll_shutdown(cx),
            #[cfg(unix)]
            Self::Unix(s) => std::pin::Pin::new(s).poll_shutdown(cx),
        }
    }
}

async fn open_backend(backend: &Backend) -> io::Result<BackendStream> {
    match backend {
        Backend::PhpFpmTcp { addr } => Ok(BackendStream::Tcp(TcpStream::connect(addr).await?)),
        #[cfg(unix)]
        Backend::PhpFpm { socket } => Ok(BackendStream::Unix(
            tokio::net::UnixStream::connect(socket).await?,
        )),
        #[cfg(not(unix))]
        Backend::PhpFpm { .. } => Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Unix socket FPM not supported on this OS",
        )),
        Backend::FrankenPhp { .. } => unreachable_franken(),
    }
}

#[cold]
fn unreachable_franken() -> io::Result<BackendStream> {
    Err(io::Error::other(
        "FrankenPhp backend reached FastCGI forwarder — dispatch bug",
    ))
}

fn write_record(out: &mut Vec<u8>, record_type: RecordType, content: &[u8]) {
    let len = u16::try_from(content.len()).unwrap_or(u16::MAX);
    let header = Header {
        version: FCGI_VERSION,
        record_type,
        request_id: REQUEST_ID,
        content_length: len,
        padding_length: 0,
    };
    header.encode(out);
    out.extend_from_slice(content);
}

fn path_and_query_of(uri: &http::Uri) -> &str {
    uri.path_and_query().map_or("/", |pq| pq.as_str())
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

    fn head(status: http::StatusCode, headers: &[(&str, &str)]) -> Head {
        Head {
            status,
            headers: headers
                .iter()
                .map(|(n, v)| ((*n).to_owned(), (*v).to_owned()))
                .collect(),
            body_remainder: Vec::new(),
        }
    }

    #[test]
    fn synthesise_response_carries_status_and_headers() {
        let resp = synthesise_response(
            head(http::StatusCode::CREATED, &[("X-Test", "1")]),
            empty_body(),
        )
        .unwrap();
        assert_eq!(resp.status(), http::StatusCode::CREATED);
        assert_eq!(resp.headers().get("X-Test").unwrap(), "1");
    }

    #[test]
    fn synthesise_response_skips_invalid_header_name() {
        let resp = synthesise_response(
            head(http::StatusCode::OK, &[("Bad Name", "v"), ("Good", "y")]),
            empty_body(),
        )
        .unwrap();
        assert!(resp.headers().get("Good").is_some());
        assert_eq!(resp.headers().len(), 1);
    }

    #[test]
    fn synthesise_response_strips_x_accel_buffering() {
        let resp = synthesise_response(
            head(
                http::StatusCode::OK,
                &[("X-Accel-Buffering", "no"), ("Content-Type", "text/plain")],
            ),
            empty_body(),
        )
        .unwrap();
        assert!(resp.headers().get("x-accel-buffering").is_none());
        assert_eq!(resp.headers().get("Content-Type").unwrap(), "text/plain");
    }

    #[test]
    fn synthesise_response_strips_hop_by_hop_headers() {
        let resp = synthesise_response(
            head(
                http::StatusCode::OK,
                &[
                    ("Connection", "keep-alive, X-Vendor"),
                    ("Keep-Alive", "timeout=5"),
                    ("Transfer-Encoding", "identity"),
                    ("X-Vendor", "dropped by the Connection token"),
                    ("Content-Type", "text/event-stream"),
                ],
            ),
            empty_body(),
        )
        .unwrap();
        for stripped in ["connection", "keep-alive", "transfer-encoding", "x-vendor"] {
            assert!(
                resp.headers().get(stripped).is_none(),
                "{stripped} must not reach the client"
            );
        }
        assert_eq!(
            resp.headers().get("Content-Type").unwrap(),
            "text/event-stream"
        );
    }

    #[test]
    fn synthesise_response_empty_head_builds() {
        let resp =
            synthesise_response(head(http::StatusCode::NO_CONTENT, &[]), empty_body()).unwrap();
        assert_eq!(resp.status(), http::StatusCode::NO_CONTENT);
        assert!(resp.headers().is_empty());
    }

    #[test]
    fn can_have_body_matches_hypers_rule() {
        let cases = [
            (http::Method::GET, http::StatusCode::OK, true),
            (http::Method::HEAD, http::StatusCode::OK, false),
            (http::Method::GET, http::StatusCode::NO_CONTENT, false),
            (http::Method::GET, http::StatusCode::NOT_MODIFIED, false),
            (http::Method::GET, http::StatusCode::CONTINUE, false),
            (http::Method::CONNECT, http::StatusCode::OK, false),
            (http::Method::CONNECT, http::StatusCode::BAD_GATEWAY, true),
            (http::Method::POST, http::StatusCode::CREATED, true),
        ];
        for (method, status, expected) in cases {
            assert_eq!(
                can_have_body(&method, status),
                expected,
                "{method} {status}"
            );
        }
    }

    #[test]
    fn can_have_content_length_matches_hypers_rule() {
        let cases = [
            (http::Method::GET, http::StatusCode::OK, true),
            (http::Method::HEAD, http::StatusCode::OK, true),
            (http::Method::GET, http::StatusCode::NO_CONTENT, false),
            (http::Method::GET, http::StatusCode::NOT_MODIFIED, false),
            (http::Method::GET, http::StatusCode::CONTINUE, false),
            (http::Method::CONNECT, http::StatusCode::OK, false),
            (http::Method::CONNECT, http::StatusCode::BAD_GATEWAY, true),
        ];
        for (method, status, expected) in cases {
            assert_eq!(
                can_have_content_length(&method, status),
                expected,
                "{method} {status}"
            );
        }
    }

    #[test]
    fn restore_head_content_length_fills_in_the_length_for_head() {
        let mut h = head(http::StatusCode::OK, &[("Content-Type", "text/plain")]);
        restore_head_content_length(&mut h, &http::Method::HEAD, 42);
        assert_eq!(
            h.headers,
            vec![
                ("Content-Type".to_owned(), "text/plain".to_owned()),
                ("Content-Length".to_owned(), "42".to_owned()),
            ]
        );
    }

    #[test]
    fn restore_head_content_length_leaves_a_php_supplied_length_alone() {
        let mut h = head(http::StatusCode::OK, &[("content-length", "7")]);
        restore_head_content_length(&mut h, &http::Method::HEAD, 42);
        assert_eq!(
            h.headers,
            vec![("content-length".to_owned(), "7".to_owned())]
        );
    }

    #[test]
    fn restore_head_content_length_skips_everything_else() {
        for (method, status) in [
            (http::Method::GET, http::StatusCode::OK),
            (http::Method::HEAD, http::StatusCode::NO_CONTENT),
            (http::Method::HEAD, http::StatusCode::NOT_MODIFIED),
        ] {
            let mut h = head(status, &[]);
            restore_head_content_length(&mut h, &method, 42);
            assert!(h.headers.is_empty(), "{method} {status}");
        }
    }

    #[test]
    fn upgrade_not_supported_is_501_plaintext() {
        let resp = upgrade_not_supported();
        assert_eq!(resp.status(), http::StatusCode::NOT_IMPLEMENTED);
        assert_eq!(
            resp.headers()
                .get(http::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("text/plain; charset=utf-8")
        );
    }

    #[test]
    fn write_record_frames_header_then_content() {
        let mut out = Vec::new();
        write_record(&mut out, RecordType::Stdout, b"abc");
        assert_eq!(out.len(), 11);
        let header = Header::decode(&out[..8]).unwrap();
        assert_eq!(header.record_type, RecordType::Stdout);
        assert_eq!(header.request_id, REQUEST_ID);
        assert_eq!(header.content_length, 3);
        assert_eq!(header.padding_length, 0);
        assert_eq!(&out[8..], b"abc");
    }

    #[test]
    fn write_record_empty_content_is_terminator() {
        let mut out = Vec::new();
        write_record(&mut out, RecordType::Params, &[]);
        assert_eq!(out.len(), 8);
        assert_eq!(Header::decode(&out).unwrap().content_length, 0);
    }

    #[test]
    fn path_and_query_of_extracts_or_defaults_to_slash() {
        let uri: http::Uri = "http://h/foo?a=1".parse().unwrap();
        assert_eq!(path_and_query_of(&uri), "/foo?a=1");
        let uri: http::Uri = "http://h".parse().unwrap();
        assert_eq!(path_and_query_of(&uri), "/");
    }

    #[test]
    fn unreachable_franken_returns_error() {
        match unreachable_franken() {
            Err(e) => assert!(e.to_string().contains("dispatch bug")),
            Ok(_) => panic!("expected an error"),
        }
    }
}
