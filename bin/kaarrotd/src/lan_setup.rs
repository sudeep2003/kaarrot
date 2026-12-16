use std::convert::Infallible;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use http_body_util::Full;
use hyper::body::Bytes;
use hyper::service::service_fn;
use hyper::{Method, Response, StatusCode};
use hyper_util::rt::TokioIo;
use rand::Rng as _;
use sha2::{Digest as _, Sha256};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{watch, Semaphore};

use kaarrot_ipc::rpc::LanSetupInfo;
use kaarrot_platform::osal::{ActiveLanIpProvider, LanIpProvider as _};

pub const DEFAULT_PORT: u16 = 7654;

const CA_FILENAME: &str = "kaarrot-local-ca.crt";

const CA_PATH: &str = "/kaarrot-local-ca.crt";

const CODE_BYTES: usize = 16;

const SESSION_TTL: Duration = Duration::from_secs(15 * 60);

const MAX_CONNS: usize = 16;

const CONN_TIMEOUT: Duration = Duration::from_secs(15);

const PROBE_TIMEOUT: Duration = Duration::from_millis(750);

const STOP_TIMEOUT: Duration = Duration::from_secs(5);

const PEM_CERT_BEGIN: &str = "-----BEGIN CERTIFICATE-----";

struct Running {
    shutdown: watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
    info: LanSetupInfo,
    expires_at: Instant,
}

static RUNNING: Mutex<Option<Running>> = Mutex::new(None);

fn running() -> std::sync::MutexGuard<'static, Option<Running>> {
    RUNNING.lock().unwrap_or_else(PoisonError::into_inner)
}

pub async fn start(
    ctx: &kaarrot_platform::ctx::Ctx,
    port: Option<u16>,
) -> Result<LanSetupInfo, String> {
    let port = port.unwrap_or(DEFAULT_PORT);

    let lan_ip = ActiveLanIpProvider::new().lan_ipv4().map_err(|e| {
        format!(
            "could not determine this machine's LAN address ({e}). \
             Connect to a network before starting LAN setup."
        )
    })?;

    let ca_path = kaarrot_tls::local_ca::root_ca_path(ctx).map_err(|e| e.to_string())?;
    let ca_pem = read_ca_pem_at(&ca_path).ok_or_else(|| {
        format!(
            "no local CA at {} — restart Kaarrot to create it, then start LAN setup again.",
            ca_path.display()
        )
    })?;

    let ca_sha256 = sha256_hex(&ca_pem);
    let ca_fingerprint_sha256 = der_fingerprint(&ca_pem).ok_or_else(|| {
        format!(
            "{} is not a parseable PEM certificate",
            ca_path.display()
        )
    })?;

    let http_open = lan_port_open(lan_ip, 80).await;
    let https_open = lan_port_open(lan_ip, 443).await;
    let notes = reachability_notes(http_open, https_open);

    let code = mint_code();
    let page = pure::instruction_page(
        lan_ip,
        port,
        &code,
        &ca_fingerprint_sha256,
        &ca_sha256,
        &notes,
    );

    stop().await?;

    let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, port)))
        .await
        .map_err(|e| format!("could not open the LAN setup listener on port {port}: {e}"))?;

    let started = Instant::now();
    let expires_at = started + SESSION_TTL;
    let ctx = Arc::new(SetupContext {
        code: code.clone(),
        expires_at,
        ca_pem,
        page,
    });

    let (shutdown, rx) = watch::channel(false);
    let task = tokio::spawn(serve(listener, ctx, rx, expires_at));

    let info = LanSetupInfo {
        url: pure::setup_url(lan_ip, port, &code),
        lan_ip: lan_ip.to_string(),
        port,
        ca_path: ca_path.display().to_string(),
        ca_sha256,
        ca_fingerprint_sha256,
        expires_in_secs: SESSION_TTL.as_secs(),
        site_http_reachable: http_open,
        site_https_reachable: https_open,
        notes,
    };

    *running() = Some(Running {
        shutdown,
        task,
        info: info.clone(),
        expires_at,
    });

    tracing::info!(%lan_ip, port, "LAN device setup listening");
    Ok(info)
}

pub async fn stop() -> Result<(), String> {
    let previous = running().take();
    let Some(prev) = previous else {
        return Ok(());
    };
    let _ = prev.shutdown.send(true);
    if tokio::time::timeout(STOP_TIMEOUT, prev.task).await.is_err() {
        tracing::warn!("LAN device setup listener did not stop within the timeout");
    }
    tracing::info!("LAN device setup stopped");
    Ok(())
}

pub fn status() -> Result<Option<LanSetupInfo>, String> {
    let mut guard = running();
    let Some(current) = guard.as_ref() else {
        return Ok(None);
    };
    let now = Instant::now();
    if current.expires_at <= now {
        *guard = None;
        return Ok(None);
    }
    let mut info = current.info.clone();
    info.expires_in_secs = current.expires_at.saturating_duration_since(now).as_secs();
    Ok(Some(info))
}

struct SetupContext {
    code: String,
    expires_at: Instant,
    ca_pem: Vec<u8>,
    page: String,
}

async fn serve(
    listener: TcpListener,
    ctx: Arc<SetupContext>,
    mut shutdown: watch::Receiver<bool>,
    expires_at: Instant,
) {
    let limit = Arc::new(Semaphore::new(MAX_CONNS));
    let deadline = tokio::time::Instant::from_std(expires_at);
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let (stream, peer) = match accepted {
                    Ok(v) => v,
                    Err(e) => {
                        tracing::debug!(error = %e, "LAN setup: accept failed");
                        continue;
                    }
                };
                if !kaarrot_core::domain::is_lan_source(peer.ip()) {
                    tracing::debug!("LAN setup: dropped a non-LAN peer");
                    continue;
                }
                let Ok(permit) = Arc::clone(&limit).try_acquire_owned() else {
                    tracing::debug!("LAN setup: connection cap reached, dropping");
                    continue;
                };
                let ctx = Arc::clone(&ctx);
                tokio::spawn(async move {
                    let _permit = permit;
                    let _ = tokio::time::timeout(CONN_TIMEOUT, serve_conn(stream, ctx)).await;
                });
            }
            _ = tokio::time::sleep_until(deadline) => {
                tracing::info!("LAN device setup expired; listener closed");
                break;
            }
            _ = shutdown.changed() => break,
        }
    }
}

async fn serve_conn(stream: TcpStream, ctx: Arc<SetupContext>) {
    let service = service_fn(move |req: hyper::Request<hyper::body::Incoming>| {
        let ctx = Arc::clone(&ctx);
        async move {
            Ok::<_, Infallible>(respond(
                &ctx,
                decide(
                    &ctx,
                    req.method() == Method::GET,
                    req.uri().path(),
                    req.uri().query(),
                    Instant::now(),
                ),
            ))
        }
    });
    if let Err(e) = hyper::server::conn::http1::Builder::new()
        .serve_connection(TokioIo::new(stream), service)
        .await
    {
        tracing::debug!(error = %e, "LAN setup: connection error");
    }
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum Decision {
    Page,
    Ca,
    Text(StatusCode, &'static str),
}

fn decide(
    ctx: &SetupContext,
    is_get: bool,
    path: &str,
    query: Option<&str>,
    now: Instant,
) -> Decision {
    if !is_get {
        return Decision::Text(StatusCode::METHOD_NOT_ALLOWED, "GET only");
    }
    let route = pure::classify(path);
    if route == pure::Route::NotFound {
        return Decision::Text(StatusCode::NOT_FOUND, "not found");
    }
    if ctx.expires_at <= now {
        return Decision::Text(StatusCode::FORBIDDEN, "this setup session has expired");
    }
    let Some(code) = pure::extract_code(query) else {
        return Decision::Text(StatusCode::FORBIDDEN, "missing code");
    };
    if !pure::ct_eq(&ctx.code, &code) {
        return Decision::Text(StatusCode::FORBIDDEN, "invalid code");
    }
    match route {
        pure::Route::Page => Decision::Page,
        pure::Route::Ca => Decision::Ca,
        pure::Route::NotFound => Decision::Text(StatusCode::NOT_FOUND, "not found"),
    }
}

fn respond(ctx: &SetupContext, decision: Decision) -> Response<Full<Bytes>> {
    match decision {
        Decision::Page => build(
            StatusCode::OK,
            "text/html; charset=utf-8",
            None,
            ctx.page.as_bytes().to_vec(),
        ),
        Decision::Ca => build(
            StatusCode::OK,
            "application/x-x509-ca-cert",
            Some(CA_FILENAME),
            ctx.ca_pem.clone(),
        ),
        Decision::Text(status, msg) => build(
            status,
            "text/plain; charset=utf-8",
            None,
            msg.as_bytes().to_vec(),
        ),
    }
}

fn build(
    status: StatusCode,
    content_type: &str,
    filename: Option<&str>,
    body: Vec<u8>,
) -> Response<Full<Bytes>> {
    let mut builder = Response::builder()
        .status(status)
        .header("content-type", content_type)
        .header("cache-control", "no-store");
    if let Some(name) = filename {
        builder = builder.header(
            "content-disposition",
            format!("attachment; filename=\"{name}\""),
        );
    }
    builder
        .body(Full::new(Bytes::from(body)))
        .unwrap_or_else(|_| Response::new(Full::new(Bytes::new())))
}

fn read_ca_pem_at(path: &Path) -> Option<Vec<u8>> {
    let bytes = std::fs::read(path).ok()?;
    let looks_like_pem = std::str::from_utf8(&bytes)
        .is_ok_and(|text| text.contains(PEM_CERT_BEGIN));
    looks_like_pem.then_some(bytes)
}

fn der_fingerprint(pem: &[u8]) -> Option<String> {
    let (_, parsed) = x509_parser::pem::parse_x509_pem(pem).ok()?;
    Some(pure::colon_hex(&Sha256::digest(&parsed.contents)))
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

fn mint_code() -> String {
    let mut bytes = [0u8; CODE_BYTES];
    rand::rng().fill_bytes(&mut bytes);
    hex::encode(bytes)
}

async fn lan_port_open(ip: Ipv4Addr, port: u16) -> bool {
    matches!(
        tokio::time::timeout(PROBE_TIMEOUT, TcpStream::connect((ip, port))).await,
        Ok(Ok(_))
    )
}

#[must_use]
pub fn reachability_notes(http_open: bool, https_open: bool) -> Vec<String> {
    let mut notes = Vec::new();
    if http_open || https_open {
        notes.push(
            "This machine accepts web connections on its LAN address. If a device still \
             cannot connect, check the host firewall — this probe runs on the host and \
             does not cross it."
                .to_owned(),
        );
    } else {
        notes.push(
            "The web server is bound to 127.0.0.1 only, so no other device can reach a \
             site on this machine yet. Installing the certificate still works and is the \
             prerequisite step; serving to the LAN is a separate change."
                .to_owned(),
        );
    }
    notes.push(
        "Phones do not resolve .test names. Even once the web server accepts LAN \
         connections, a device reaching this machine by IP sends a Host header the \
         site's vhost does not answer to, so it lands on the default page rather than \
         the site."
            .to_owned(),
    );
    notes
}

pub mod pure {
    use std::net::Ipv4Addr;

    #[derive(Debug, PartialEq, Eq, Clone, Copy)]
    pub enum Route {
        Page,
        Ca,
        NotFound,
    }

    #[must_use]
    pub fn classify(path: &str) -> Route {
        match path {
            "/" => Route::Page,
            super::CA_PATH => Route::Ca,
            _ => Route::NotFound,
        }
    }

    #[must_use]
    pub fn extract_code(query: Option<&str>) -> Option<String> {
        query?
            .split('&')
            .find_map(|pair| pair.strip_prefix("code="))
            .filter(|v| !v.is_empty())
            .map(ToOwned::to_owned)
    }

    #[must_use]
    pub fn ct_eq(a: &str, b: &str) -> bool {
        use subtle::ConstantTimeEq as _;
        let (a, b) = (a.as_bytes(), b.as_bytes());
        if a.len() != b.len() {
            return false;
        }
        a.ct_eq(b).into()
    }

    #[must_use]
    pub fn colon_hex(bytes: &[u8]) -> String {
        bytes
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect::<Vec<_>>()
            .join(":")
    }

    #[must_use]
    pub fn setup_url(ip: Ipv4Addr, port: u16, code: &str) -> String {
        format!("http://{ip}:{port}/?code={code}")
    }

    #[must_use]
    pub fn escape_html(s: &str) -> String {
        let mut out = String::with_capacity(s.len());
        for c in s.chars() {
            match c {
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '"' => out.push_str("&quot;"),
                '\'' => out.push_str("&#39;"),
                _ => out.push(c),
            }
        }
        out
    }

    #[must_use]
    pub fn instruction_page(
        ip: Ipv4Addr,
        port: u16,
        code: &str,
        fingerprint: &str,
        file_sha256: &str,
        notes: &[String],
    ) -> String {
        let download = format!(
            "{}?code={}",
            escape_html(super::CA_PATH),
            escape_html(code)
        );
        let notes_html = notes
            .iter()
            .map(|n| format!("<li>{}</li>", escape_html(n)))
            .collect::<Vec<_>>()
            .join("\n      ");
        let host = escape_html(&format!("{ip}:{port}"));
        let fingerprint = escape_html(fingerprint);
        let file_sha256 = escape_html(file_sha256);
        let filename = escape_html(super::CA_FILENAME);

        format!(
            r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Kaarrot — trust this machine's local certificate</title>
<style>
  :root {{ color-scheme: dark; }}
  body {{ margin: 0; padding: 24px 18px 64px; background: #0f1115; color: #ece9e2;
         font: 16px/1.6 -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif; }}
  main {{ max-width: 34rem; margin: 0 auto; }}
  h1 {{ font-size: 1.4rem; line-height: 1.3; margin: 0 0 4px; }}
  h2 {{ font-size: 1.05rem; margin: 28px 0 8px; }}
  p, li {{ color: #ece9e2; }}
  .muted {{ color: #8b93a1; font-size: .9rem; }}
  .card {{ background: #15181e; border: 1px solid #262c38; border-radius: 12px;
           padding: 16px; margin: 16px 0; }}
  .dl {{ display: block; text-align: center; background: #e8632a; color: #0f1115;
         font-weight: 700; text-decoration: none; padding: 14px 16px;
         border-radius: 10px; margin: 20px 0 8px; }}
  code {{ font-family: "Source Code Pro", ui-monospace, SFMono-Regular, Menlo, monospace;
          font-size: .8rem; word-break: break-all; color: #ece9e2; }}
  ol, ul {{ padding-left: 1.25rem; }}
  li {{ margin: 6px 0; }}
</style>
</head>
<body>
<main>
  <h1>Trust this machine's local certificate</h1>
  <p class="muted">Served by Kaarrot on {host}.</p>

  <a class="dl" href="{download}">Download {filename}</a>
  <p class="muted">This is the public certificate only. The private key never leaves the
  machine.</p>

  <div class="card">
    <h2>Check this before you install</h2>
    <p class="muted">Your device shows the certificate's SHA-256 fingerprint. It must match:</p>
    <p><code>{fingerprint}</code></p>
    <p class="muted">SHA-256 of the downloaded file: <code>{file_sha256}</code></p>
  </div>

  <h2>iPhone / iPad</h2>
  <ol>
    <li>Tap the download button, then <b>Allow</b>.</li>
    <li>Open <b>Settings</b> — a <b>Profile Downloaded</b> item appears near the top. Tap it, then <b>Install</b>.</li>
    <li>Go to <b>Settings &rarr; General &rarr; About &rarr; Certificate Trust Settings</b> and switch this certificate <b>on</b>.</li>
  </ol>
  <p class="muted">Step 3 is not optional — without it iOS installs the certificate but does
  not trust it, and sites still show a warning.</p>

  <h2>Android</h2>
  <ol>
    <li>Tap the download button.</li>
    <li>Open <b>Settings &rarr; Security &rarr; Encryption &amp; credentials &rarr; Install a certificate &rarr; CA certificate</b>.</li>
    <li>Accept the warning, then pick the downloaded <b>{filename}</b>.</li>
  </ol>
  <p class="muted">Menu names vary by manufacturer; searching Settings for
  &ldquo;certificate&rdquo; finds it on every build. Apps that pin their own trust store —
  Firefox, and anything using a network security config — will not use this certificate.</p>

  <h2>What this does and does not do</h2>
  <ul>
      {notes_html}
  </ul>
</main>
</body>
</html>
"#
        )
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::pure::*;
    use super::*;

    const SAMPLE_CODE: &str = "0123456789abcdef0123456789abcdef";

    fn ctx() -> SetupContext {
        SetupContext {
            code: SAMPLE_CODE.to_owned(),
            expires_at: Instant::now() + Duration::from_secs(60),
            ca_pem: b"-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n".to_vec(),
            page: "<!doctype html>".to_owned(),
        }
    }

    fn expired_ctx() -> SetupContext {
        SetupContext {
            expires_at: Instant::now(),
            ..ctx()
        }
    }

    #[test]
    fn only_the_two_real_routes_classify() {
        assert_eq!(classify("/"), Route::Page);
        assert_eq!(classify(CA_PATH), Route::Ca);
        for path in [
            "/remote-setup",
            "/kaarrot-local-ca.crt/",
            "/../rootCA-key.pem",
            "/index.html",
            "",
        ] {
            assert_eq!(classify(path), Route::NotFound, "for path {path:?}");
        }
    }

    #[test]
    fn the_ca_route_matches_the_served_filename() {
        assert_eq!(CA_PATH, format!("/{CA_FILENAME}"));
    }

    #[test]
    fn both_routes_require_the_code() {
        let c = ctx();
        for path in ["/", CA_PATH] {
            assert!(
                matches!(
                    decide(&c, true, path, None, Instant::now()),
                    Decision::Text(StatusCode::FORBIDDEN, _)
                ),
                "{path} must not serve without a code"
            );
            assert!(
                matches!(
                    decide(&c, true, path, Some("code=wrong"), Instant::now()),
                    Decision::Text(StatusCode::FORBIDDEN, _)
                ),
                "{path} must not serve on a wrong code"
            );
        }
        let q = Some("code=0123456789abcdef0123456789abcdef");
        assert_eq!(decide(&c, true, "/", q, Instant::now()), Decision::Page);
        assert_eq!(decide(&c, true, CA_PATH, q, Instant::now()), Decision::Ca);
    }

    #[test]
    fn the_code_is_reusable_within_the_session() {
        let c = ctx();
        let q = Some("code=0123456789abcdef0123456789abcdef");
        assert_eq!(decide(&c, true, "/", q, Instant::now()), Decision::Page);
        assert_eq!(decide(&c, true, CA_PATH, q, Instant::now()), Decision::Ca);
        assert_eq!(decide(&c, true, CA_PATH, q, Instant::now()), Decision::Ca);
    }

    #[test]
    fn a_lapsed_session_refuses_even_the_right_code() {
        let c = expired_ctx();
        let q = Some("code=0123456789abcdef0123456789abcdef");
        assert!(matches!(
            decide(&c, true, "/", q, Instant::now()),
            Decision::Text(StatusCode::FORBIDDEN, _)
        ));
        assert!(matches!(
            decide(&c, true, CA_PATH, q, Instant::now()),
            Decision::Text(StatusCode::FORBIDDEN, _)
        ));
    }

    #[test]
    fn a_bad_path_is_a_404_before_the_code_is_consulted() {
        let c = ctx();
        assert!(matches!(
            decide(&c, true, "/nope", Some("code=0123456789abcdef0123456789abcdef"), Instant::now()),
            Decision::Text(StatusCode::NOT_FOUND, _)
        ));
        assert!(matches!(
            decide(&expired_ctx(), true, "/nope", None, Instant::now()),
            Decision::Text(StatusCode::NOT_FOUND, _)
        ));
    }

    #[test]
    fn non_get_methods_are_refused() {
        let c = ctx();
        assert!(matches!(
            decide(&c, false, "/", Some("code=0123456789abcdef0123456789abcdef"), Instant::now()),
            Decision::Text(StatusCode::METHOD_NOT_ALLOWED, _)
        ));
    }

    #[test]
    fn extract_code_parses_the_parameter() {
        assert_eq!(extract_code(Some("code=abc")).as_deref(), Some("abc"));
        assert_eq!(extract_code(Some("x=1&code=abc")).as_deref(), Some("abc"));
        assert_eq!(extract_code(Some("code=")), None);
        assert_eq!(extract_code(Some("mycode=abc")), None);
        assert_eq!(extract_code(Some("nope=1")), None);
        assert_eq!(extract_code(None), None);
    }

    #[test]
    fn ct_eq_matches_only_equal() {
        assert!(ct_eq("deadbeef", "deadbeef"));
        assert!(!ct_eq("deadbeef", "deadbee0"));
        assert!(!ct_eq("deadbeef", "deadbee"));
        assert!(!ct_eq("", "x"));
    }

    #[test]
    fn codes_are_distinct_and_full_width() {
        let (a, b) = (mint_code(), mint_code());
        assert_ne!(a, b);
        assert_eq!(a.len(), CODE_BYTES * 2);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit() && !c.is_uppercase()));
    }

    #[test]
    fn the_code_carries_at_least_128_bits() {
        const {
            assert!(
                CODE_BYTES >= 16,
                "the endpoint has no lockout, so the code must be infeasible to guess"
            );
        }
    }

    #[test]
    fn the_ca_is_served_as_an_installable_certificate_download() {
        let c = ctx();
        let res = respond(&c, Decision::Ca);
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(
            res.headers().get("content-type").unwrap(),
            "application/x-x509-ca-cert",
            "iOS and Android decide 'this is a certificate' from the content type"
        );
        assert_eq!(
            res.headers().get("content-disposition").unwrap(),
            "attachment; filename=\"kaarrot-local-ca.crt\""
        );
    }

    #[test]
    fn the_page_is_html_and_nothing_is_cached() {
        let c = ctx();
        let page = respond(&c, Decision::Page);
        assert_eq!(
            page.headers().get("content-type").unwrap(),
            "text/html; charset=utf-8"
        );
        for res in [
            respond(&c, Decision::Page),
            respond(&c, Decision::Ca),
            respond(&c, Decision::Text(StatusCode::NOT_FOUND, "not found")),
        ] {
            assert_eq!(res.headers().get("cache-control").unwrap(), "no-store");
        }
    }

    #[tokio::test]
    async fn the_private_key_is_never_read_or_served() {
        let tmp = tempfile::tempdir().unwrap();
        let ctx = kaarrot_platform::ctx::Ctx::with_dirs(
            tmp.path().to_path_buf(),
            None,
            Arc::new(kaarrot_platform::ctx::NullSink),
        );
        let ca = kaarrot_tls::CertManager::new().load_or_create(&ctx).await.unwrap();
        let resolved = kaarrot_tls::local_ca::root_ca_path(&ctx).unwrap();
        let key_path = resolved.with_file_name("root-ca-key.pem");
        assert!(key_path.is_file(), "the key must exist for this test to mean anything");

        let served = read_ca_pem_at(&resolved).unwrap();
        assert_eq!(served.as_slice(), ca.cert_pem().as_bytes());
        assert!(
            !served.windows(11).any(|w| w == b"PRIVATE KEY"),
            "no part of the private key may reach the served payload"
        );
        assert!(
            read_ca_pem_at(&key_path).is_none(),
            "a private-key PEM must not pass the certificate check"
        );
    }

    #[test]
    fn only_a_real_pem_certificate_is_accepted() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("rootCA.pem");

        assert!(read_ca_pem_at(&path).is_none(), "absent is not an error");

        std::fs::write(&path, "this is not a certificate\n").unwrap();
        assert!(
            read_ca_pem_at(&path).is_none(),
            "a file that is not a PEM certificate must be refused, not served"
        );

        let pem = b"-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n";
        std::fs::write(&path, pem).unwrap();
        assert_eq!(read_ca_pem_at(&path).as_deref(), Some(&pem[..]));
    }

    #[test]
    fn sha256_hex_matches_a_known_vector() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn colon_hex_is_the_shape_certificate_viewers_print() {
        assert_eq!(colon_hex(&[0x0a, 0xff, 0x00]), "0A:FF:00");
        assert_eq!(colon_hex(&[]), "");
    }

    #[test]
    fn the_fingerprint_is_over_the_der_not_the_pem() {
        let der = [0x30u8, 0x03, 0x02, 0x01, 0x05];
        let b64 = "MAMCAQU=";
        let pem =
            format!("-----BEGIN CERTIFICATE-----\n{b64}\n-----END CERTIFICATE-----\n");

        let got = der_fingerprint(pem.as_bytes()).expect("a wrapped DER blob parses");
        assert_eq!(got, colon_hex(&Sha256::digest(der)));
        assert_ne!(
            got,
            colon_hex(&Sha256::digest(pem.as_bytes())),
            "hashing the PEM text would match nothing the device displays"
        );
    }

    #[test]
    fn a_non_certificate_has_no_fingerprint() {
        assert!(der_fingerprint(b"not a pem at all").is_none());
    }

    #[test]
    fn the_setup_url_is_plain_http_and_carries_the_code() {
        assert_eq!(
            setup_url(Ipv4Addr::new(192, 168, 1, 42), 7654, "abc"),
            "http://192.168.1.42:7654/?code=abc"
        );
    }

    fn sample_page() -> String {
        instruction_page(
            Ipv4Addr::new(192, 168, 1, 42),
            7654,
            SAMPLE_CODE,
            "AA:BB:CC",
            "deadbeef",
            &reachability_notes(false, false),
        )
    }

    #[test]
    fn the_page_links_the_download_with_the_code() {
        let p = sample_page();
        assert!(p.contains(&format!("href=\"{CA_PATH}?code={SAMPLE_CODE}\"")));
        assert!(p.contains("192.168.1.42:7654"));
    }

    #[test]
    fn the_page_shows_both_hashes() {
        let p = sample_page();
        assert!(p.contains("AA:BB:CC"), "the DER fingerprint is what the device shows");
        assert!(p.contains("deadbeef"), "the file hash is shown too");
    }

    #[test]
    fn the_page_spells_out_the_ios_trust_step() {
        let p = sample_page();
        assert!(p.contains("Certificate Trust Settings"));
        assert!(p.contains("Profile Downloaded"));
        assert!(p.contains("CA certificate"), "the Android path is covered too");
    }

    #[test]
    fn the_page_is_self_contained_with_exactly_one_link() {
        let p = sample_page();
        for external in ["http://", "https://", "//fonts.", "<script", "<img", "<iframe"] {
            assert!(
                !p.contains(external),
                "the page must not reference {external}"
            );
        }
        let links: Vec<_> = p.match_indices("href=").collect();
        assert_eq!(links.len(), 1, "the page offers one link and no others");
        assert!(p.contains(&format!("href=\"{CA_PATH}?code=")));
    }

    #[test]
    fn the_page_escapes_interpolated_values() {
        let p = instruction_page(
            Ipv4Addr::LOCALHOST,
            80,
            "a\"b",
            "<script>",
            "&",
            &["<b>note</b>".to_owned()],
        );
        assert!(!p.contains("<script>"));
        assert!(p.contains("&lt;script&gt;"));
        assert!(p.contains("&lt;b&gt;note&lt;/b&gt;"));
        assert!(p.contains("a&quot;b"));
    }

    #[test]
    fn escape_html_covers_every_dangerous_character() {
        assert_eq!(
            escape_html(r#"<a href="x" a='y'>&</a>"#),
            "&lt;a href=&quot;x&quot; a=&#39;y&#39;&gt;&amp;&lt;/a&gt;"
        );
        assert_eq!(escape_html("plain"), "plain");
    }

    #[test]
    fn a_loopback_bound_server_is_reported_as_unreachable() {
        let notes = reachability_notes(false, false);
        assert!(
            notes.iter().any(|n| n.contains("127.0.0.1")),
            "the loopback bind must be named, not glossed"
        );
        assert!(notes.iter().any(|n| n.contains("Installing the certificate still works")));
    }

    #[test]
    fn the_dot_test_limitation_is_stated_whether_or_not_the_port_is_open() {
        for (http, https) in [(false, false), (true, false), (false, true), (true, true)] {
            let notes = reachability_notes(http, https);
            assert!(
                notes.iter().any(|n| n.contains(".test")),
                "phones cannot resolve .test — that must be said in every case ({http}, {https})"
            );
        }
    }

    #[test]
    fn an_open_port_still_warns_about_the_host_firewall() {
        let notes = reachability_notes(true, true);
        assert!(
            notes.iter().any(|n| n.contains("firewall")),
            "the probe runs on the host and does not cross the firewall"
        );
    }

    #[tokio::test]
    async fn stopping_when_nothing_runs_is_success() {
        assert!(stop().await.is_ok());
        assert!(stop().await.is_ok());
        assert_eq!(status().unwrap().map(|i| i.port), None);
    }

    #[tokio::test]
    async fn stop_waits_for_the_listener_to_release_the_port() {
        let expires_at = Instant::now() + Duration::from_secs(30);
        let ctx = Arc::new(SetupContext {
            code: SAMPLE_CODE.to_owned(),
            expires_at,
            ca_pem: Vec::new(),
            page: String::new(),
        });
        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let (shutdown, rx) = watch::channel(false);
        let task = tokio::spawn(serve(listener, ctx, rx, expires_at));

        *running() = Some(Running {
            shutdown,
            task,
            info: LanSetupInfo {
                url: String::new(),
                lan_ip: addr.ip().to_string(),
                port: addr.port(),
                ca_path: String::new(),
                ca_sha256: String::new(),
                ca_fingerprint_sha256: String::new(),
                expires_in_secs: 30,
                site_http_reachable: false,
                site_https_reachable: false,
                notes: Vec::new(),
            },
            expires_at,
        });
        assert!(status().unwrap().is_some());

        stop().await.unwrap();

        assert!(status().unwrap().is_none());
        assert!(
            TcpStream::connect(addr).await.is_err(),
            "once stop() returns the socket must already be gone, \
             or a restart on the fixed port races its own predecessor"
        );
        TcpListener::bind(addr)
            .await
            .expect("the port is immediately rebindable after stop()");
    }

    #[test]
    fn the_session_ttl_is_bounded() {
        assert!(
            SESSION_TTL <= Duration::from_secs(60 * 60),
            "an abandoned session must not leave a LAN listener open all day"
        );
    }

    #[tokio::test]
    async fn the_listener_serves_the_ca_and_then_shuts_down() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let pem = b"-----BEGIN CERTIFICATE-----\nMAMCAQU=\n-----END CERTIFICATE-----\n".to_vec();
        let expires_at = Instant::now() + Duration::from_secs(30);
        let ctx = Arc::new(SetupContext {
            code: SAMPLE_CODE.to_owned(),
            expires_at,
            ca_pem: pem.clone(),
            page: "<!doctype html><h1>page</h1>".to_owned(),
        });

        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let (shutdown, rx) = watch::channel(false);
        let task = tokio::spawn(serve(listener, ctx, rx, expires_at));

        async fn get(addr: SocketAddr, target: &str) -> String {
            let mut s = TcpStream::connect(addr).await.unwrap();
            s.write_all(
                format!("GET {target} HTTP/1.1\r\nHost: probe\r\nConnection: close\r\n\r\n")
                    .as_bytes(),
            )
            .await
            .unwrap();
            let mut buf = Vec::new();
            s.read_to_end(&mut buf).await.unwrap();
            String::from_utf8_lossy(&buf).into_owned()
        }

        let ca = get(addr, &format!("{CA_PATH}?code={SAMPLE_CODE}")).await;
        assert!(ca.starts_with("HTTP/1.1 200 OK"), "got: {ca}");
        assert!(ca.contains("application/x-x509-ca-cert"));
        assert!(ca.contains("-----BEGIN CERTIFICATE-----"));

        let page = get(addr, &format!("/?code={SAMPLE_CODE}")).await;
        assert!(page.contains("<h1>page</h1>"));

        let refused = get(addr, "/?code=nope").await;
        assert!(refused.starts_with("HTTP/1.1 403"), "got: {refused}");
        assert!(!refused.contains("BEGIN CERTIFICATE"));

        let missing = get(addr, "/rootCA-key.pem").await;
        assert!(missing.starts_with("HTTP/1.1 404"), "got: {missing}");

        shutdown.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .expect("the listener must stop when told")
            .unwrap();

        assert!(
            TcpStream::connect(addr).await.is_err(),
            "the port must be released once the session stops"
        );
    }

    #[tokio::test]
    async fn the_reachability_probe_reports_a_closed_port() {
        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        assert!(!lan_port_open(Ipv4Addr::LOCALHOST, port).await);
    }

    #[tokio::test]
    async fn the_reachability_probe_reports_an_open_port() {
        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let _ = listener.accept().await;
        });
        assert!(lan_port_open(Ipv4Addr::LOCALHOST, port).await);
    }
}
