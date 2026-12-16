use std::future::Future;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::Arc;

use http::header::{
    ACCEPT, ALLOW, CACHE_CONTROL, CONTENT_TYPE, COOKIE, HOST, LOCATION, SERVER, SET_COOKIE,
};
use http::{HeaderValue, Method, StatusCode};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use tokio::net::TcpListener;
use tokio::sync::Notify;
use tokio_rustls::TlsAcceptor;
use kaarrot_core::domain::{match_rule, Route, RouteRule, Site, SiteKind, SiteRouter, UpstreamTarget};

use crate::backend::Backend;
use crate::client_tls::ProxyClientTls;
use crate::error::ProxyError;
use crate::forward::{
    bytes_body, empty_body, fcgi, http as http_fwd, owned_bytes_body, proxy as proxy_fwd,
    script_file, static_file, upgrade, BoxBody,
};
use crate::pure::cgi_params;
use crate::pure::query;
use crate::pure::redirect::{build_redirect_uri, directory_redirect_location};
use crate::pure::route_rules::match_route;
use crate::pure::try_files::is_php_source;
use crate::pure::unbound::{self, PickerSite};
use crate::tls::build_server_config;
use crate::traits::{BackendResolver, CertStore, LoginTokenConsumer};

const LOGIN_TOKEN_PARAM: &str = "kaarrot_login_token";

pub type SharedRouter = Arc<tokio::sync::RwLock<kaarrot_core::domain::SiteRouter>>;

#[derive(Clone, Copy, Debug)]
enum Listener {
    Http,
    Https,
}

pub struct HttpsBinding<C: CertStore> {
    pub listener: TcpListener,
    pub public_port: Arc<AtomicU16>,
    pub cert_store: Arc<C>,
}

pub struct ProxyServer;

impl ProxyServer {
    #[allow(
        clippy::too_many_arguments,
        clippy::too_many_lines,
        clippy::fn_params_excessive_bools
    )]
    pub async fn serve<R, C, S, L>(
        http_listener: TcpListener,
        https: Option<HttpsBinding<C>>,
        router: SharedRouter,
        backend_resolver: Arc<R>,
        login_tokens: Arc<L>,
        login_prepend_script: Option<std::path::PathBuf>,
        symlink_protection: Arc<AtomicBool>,
        client_tls: Arc<ProxyClientTls>,
        peer_filter: bool,
        shutdown: S,
    ) -> Result<(), ProxyError>
    where
        R: BackendResolver,
        C: CertStore,
        S: Future<Output = ()> + Send + 'static,
        L: LoginTokenConsumer,
    {
        crate::tls::init_crypto_once();

        let notify = Arc::new(Notify::new());

        let notify_for_shutdown = notify.clone();
        let shutdown_task = tokio::spawn(async move {
            shutdown.await;
            notify_for_shutdown.notify_waiters();
        });

        let redirect_port = https.as_ref().map(|h| h.public_port.clone());
        let tls_acceptor = https
            .as_ref()
            .map(|h| TlsAcceptor::from(build_server_config(h.cert_store.clone())));
        let https_listener_opt = https.map(|h| h.listener);

        let http_router = router.clone();
        let http_resolver = backend_resolver.clone();
        let http_login_tokens = login_tokens.clone();
        let http_login_prepend = login_prepend_script.clone();
        let http_symlink_protection = symlink_protection.clone();
        let http_client_tls = client_tls.clone();
        let http_notify = notify.clone();
        let http_accept = tokio::spawn(async move {
            let notified = http_notify.notified();
            tokio::pin!(notified);
            loop {
                tokio::select! {
                    biased;
                    () = &mut notified => break,
                    accepted = http_listener.accept() => {
                        match accepted {
                            Ok((stream, peer)) => {
                                if peer_filter && !kaarrot_core::domain::is_lan_source(peer.ip()) {
                                    continue;
                                }
                                let router = http_router.clone();
                                let resolver = http_resolver.clone();
                                let login_tokens = http_login_tokens.clone();
                                let login_prepend = http_login_prepend.clone();
                                let symlink_protection = http_symlink_protection.clone();
                                let client_tls = http_client_tls.clone();
                                tokio::spawn(serve_http_connection(
                                    stream, peer, router, resolver, login_tokens, login_prepend, redirect_port.clone(), symlink_protection, client_tls,
                                ));
                            }
                            Err(e) => {
                                tracing::debug!(
                                    target: "kaarrot_proxy::accept",
                                    error = %e,
                                    "HTTP accept failed",
                                );
                            }
                        }
                    }
                }
            }
        });

        let tls_accept = if let (Some(listener), Some(acceptor)) =
            (https_listener_opt, tls_acceptor)
        {
            let router = router.clone();
            let resolver = backend_resolver.clone();
            let login_tokens = login_tokens.clone();
            let login_prepend_script = login_prepend_script.clone();
            let symlink_protection = symlink_protection.clone();
            let secure_client_tls = client_tls.clone();
            let notify_https = notify.clone();
            Some(tokio::spawn(async move {
                let notified = notify_https.notified();
                tokio::pin!(notified);
                loop {
                    tokio::select! {
                        biased;
                        () = &mut notified => break,
                        accepted = listener.accept() => {
                            match accepted {
                                Ok((stream, peer)) => {
                                    if peer_filter && !kaarrot_core::domain::is_lan_source(peer.ip()) {
                                        continue;
                                    }
                                    let router = router.clone();
                                    let resolver = resolver.clone();
                                    let login_tokens = login_tokens.clone();
                                    let login_prepend = login_prepend_script.clone();
                                    let symlink_protection = symlink_protection.clone();
                                    let acceptor = acceptor.clone();
                                    let client_tls = secure_client_tls.clone();
                                    tokio::spawn(serve_https_connection(
                                        stream, peer, router, resolver, login_tokens, login_prepend, acceptor, symlink_protection, client_tls,
                                    ));
                                }
                                Err(e) => {
                                    tracing::debug!(
                                        target: "kaarrot_proxy::accept",
                                        error = %e,
                                        "HTTPS accept failed",
                                    );
                                }
                            }
                        }
                    }
                }
            }))
        } else {
            None
        };

        let _ = http_accept.await;
        if let Some(h) = tls_accept {
            let _ = h.await;
        }
        let _ = shutdown_task.await;
        Ok(())
    }
}

#[allow(clippy::too_many_arguments)]
async fn serve_http_connection<R: BackendResolver, L: LoginTokenConsumer>(
    stream: tokio::net::TcpStream,
    peer: SocketAddr,
    router: SharedRouter,
    resolver: Arc<R>,
    login_tokens: Arc<L>,
    login_prepend_script: Option<std::path::PathBuf>,
    redirect_port: Option<Arc<AtomicU16>>,
    symlink_protection: Arc<AtomicBool>,
    client_tls: Arc<ProxyClientTls>,
) {
    let server_addr = stream
        .local_addr()
        .unwrap_or_else(|_| "0.0.0.0:0".parse().unwrap_or(([0, 0, 0, 0], 0).into()));
    let io = TokioIo::new(stream);
    let svc = service_fn(move |req| {
        handle_request(
            req,
            peer,
            server_addr,
            Listener::Http,
            router.clone(),
            resolver.clone(),
            login_tokens.clone(),
            login_prepend_script.clone(),
            redirect_port.clone(),
            symlink_protection.clone(),
            client_tls.clone(),
        )
    });
    let conn = hyper::server::conn::http1::Builder::new()
        .serve_connection(io, svc)
        .with_upgrades();
    let _ = conn.await;
}

#[allow(clippy::too_many_arguments)]
async fn serve_https_connection<R: BackendResolver, L: LoginTokenConsumer>(
    stream: tokio::net::TcpStream,
    peer: SocketAddr,
    router: SharedRouter,
    resolver: Arc<R>,
    login_tokens: Arc<L>,
    login_prepend_script: Option<std::path::PathBuf>,
    acceptor: TlsAcceptor,
    symlink_protection: Arc<AtomicBool>,
    client_tls: Arc<ProxyClientTls>,
) {
    let server_addr = stream
        .local_addr()
        .unwrap_or_else(|_| "0.0.0.0:0".parse().unwrap_or(([0, 0, 0, 0], 0).into()));
    let tls = match acceptor.accept(stream).await {
        Ok(t) => t,
        Err(e) => {
            tracing::debug!(
                target: "kaarrot_proxy::tls",
                error = %e,
                "TLS handshake failed"
            );
            return;
        }
    };
    let io = TokioIo::new(tls);
    let svc = service_fn(move |req| {
        handle_request(
            req,
            peer,
            server_addr,
            Listener::Https,
            router.clone(),
            resolver.clone(),
            login_tokens.clone(),
            login_prepend_script.clone(),
            None,
            symlink_protection.clone(),
            client_tls.clone(),
        )
    });
    let conn = hyper::server::conn::http1::Builder::new()
        .serve_connection(io, svc)
        .with_upgrades();
    let _ = conn.await;
}

#[allow(clippy::too_many_arguments)]
async fn handle_request<R: BackendResolver, L: LoginTokenConsumer>(
    req: Request<Incoming>,
    peer_addr: SocketAddr,
    server_addr: SocketAddr,
    listener: Listener,
    router: SharedRouter,
    resolver: Arc<R>,
    login_tokens: Arc<L>,
    login_prepend_script: Option<std::path::PathBuf>,
    redirect_port: Option<Arc<AtomicU16>>,
    symlink_protection: Arc<AtomicBool>,
    client_tls: Arc<ProxyClientTls>,
) -> Result<Response<BoxBody>, std::convert::Infallible> {
    match dispatch(
        req,
        peer_addr,
        server_addr,
        listener,
        router,
        resolver,
        login_tokens,
        login_prepend_script,
        redirect_port,
        symlink_protection,
        client_tls,
    )
    .await
    {
        Ok(resp) => Ok(resp),
        Err(e) => {
            tracing::warn!(
                target: "kaarrot_proxy::request",
                error = %e,
                "proxy request failed",
            );
            Ok(internal_error_response())
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn dispatch<R: BackendResolver, L: LoginTokenConsumer>(
    req: Request<Incoming>,
    peer_addr: SocketAddr,
    server_addr: SocketAddr,
    listener: Listener,
    router: SharedRouter,
    resolver: Arc<R>,
    login_tokens: Arc<L>,
    login_prepend_script: Option<std::path::PathBuf>,
    redirect_port: Option<Arc<AtomicU16>>,
    symlink_protection: Arc<AtomicBool>,
    client_tls: Arc<ProxyClientTls>,
) -> Result<Response<BoxBody>, ProxyError> {
    let redirect_port = redirect_port.map(|p| p.load(Ordering::Relaxed));
    let Some(host) = req
        .headers()
        .get(HOST)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
    else {
        return Ok(bad_request_response());
    };

    let https = matches!(listener, Listener::Https);

    let (site, unbound, matched, route) = match resolve_request(&router, &req, &host).await? {
        Routed::Site {
            site,
            unbound,
            matched,
            route,
        } => (site, unbound, matched, route),
        Routed::Proxy {
            forward,
            secure,
            unbound,
        } => {
            if matches!(listener, Listener::Http) && !unbound {
                if let (true, Some(port)) = (secure, redirect_port) {
                    return https_redirect(&host, &req, port);
                }
            }
            return proxy_fwd::forward(
                req,
                &forward.target,
                client_tls.as_ref(),
                &forward.tld,
                peer_addr.ip(),
                https,
                &host,
            )
            .await;
        }
        Routed::Respond(resp) => return Ok(resp),
    };

    if matches!(listener, Listener::Http) && !unbound {
        if let (true, Some(port)) = (site.secure(), redirect_port) {
            return https_redirect(&host, &req, port);
        }
    }

    if let Some(forward) = matched {
        return proxy_fwd::forward(
            req,
            &forward.target,
            client_tls.as_ref(),
            &forward.tld,
            peer_addr.ip(),
            https,
            &host,
        )
        .await;
    }

    let served_root = site.served_root();
    let allowed_root = site.document_root().to_path_buf();

    let backend = resolver.backend_for(&site).await.map_err(|e| match e {
        ProxyError::BackendResolver { .. }
        | ProxyError::BackendConnect { .. }
        | ProxyError::BackendProtocol { .. } => e,
        other => ProxyError::BackendResolver {
            host: host.clone(),
            source: Box::new(other),
        },
    })?;

    if upgrade::is_upgrade(req.headers()) {
        return match backend {
            Backend::FrankenPhp { addr } => upgrade::forward(req, addr).await,
            Backend::PhpFpm { .. } | Backend::PhpFpmTcp { .. } => Ok(fcgi::upgrade_not_supported()),
        };
    }

    match backend {
        Backend::FrankenPhp { addr } => http_fwd::forward(req, addr).await,
        bk @ (Backend::PhpFpm { .. } | Backend::PhpFpmTcp { .. }) => {
            serve_php_fpm(
                req,
                bk,
                resolver.as_ref(),
                &site,
                login_tokens.as_ref(),
                login_prepend_script.as_deref(),
                &served_root,
                &allowed_root,
                route.as_ref(),
                server_addr,
                peer_addr,
                https,
                symlink_protection.load(Ordering::Relaxed),
            )
            .await
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn serve_php_fpm<R: BackendResolver, L: LoginTokenConsumer>(
    mut req: Request<Incoming>,
    backend: Backend,
    resolver: &R,
    site: &kaarrot_core::domain::Site,
    login_tokens: &L,
    login_prepend_script: Option<&std::path::Path>,
    served_root: &std::path::Path,
    allowed_root: &std::path::Path,
    route: Option<&RouteRule>,
    server_addr: SocketAddr,
    peer_addr: SocketAddr,
    https: bool,
    symlink_protection: bool,
) -> Result<Response<BoxBody>, ProxyError> {
    let outcome = static_file::try_serve(
        req.method(),
        req.uri().path(),
        served_root,
        allowed_root,
        symlink_protection,
    )
    .await;
    if let Some(resp) = resolve_static_outcome(outcome) {
        return Ok(resp);
    }
    let outcome = static_file::try_serve_index(
        req.method(),
        req.uri().path(),
        served_root,
        allowed_root,
        symlink_protection,
    )
    .await;
    if let Some(resp) = resolve_static_outcome(outcome) {
        return Ok(resp);
    }
    let resolution = resolve_script_if_allowed(
        resolver,
        site,
        req.uri().path(),
        served_root,
        allowed_root,
        symlink_protection,
    )
    .await;
    let script_rel = match resolution {
        script_file::ScriptResolution::Script(rel) => Some(rel),
        script_file::ScriptResolution::DirectoryRedirect
            if *req.method() == Method::GET || *req.method() == Method::HEAD =>
        {
            return trailing_slash_redirect(&req);
        }
        script_file::ScriptResolution::DirectoryRedirect
        | script_file::ScriptResolution::Fallback => {
            match apply_route(&req, route, served_root, allowed_root, symlink_protection).await {
                RouteOutcome::Respond(resp) => return Ok(resp),
                RouteOutcome::Script(rel) => Some(rel),
                RouteOutcome::Fallback => None,
            }
        }
    };
    let login_target_user = consume_login_token_if_present(&mut req, site.name(), login_tokens);
    let auto_login = match (&login_target_user, login_prepend_script) {
        (Some(target_user), Some(prepend_script)) => Some(cgi_params::AutoLoginParams {
            prepend_script,
            target_user: target_user.as_str(),
        }),
        _ => None,
    };
    fcgi::forward(
        req,
        backend,
        served_root.to_path_buf(),
        script_rel,
        server_addr,
        peer_addr,
        https,
        auto_login,
    )
    .await
}

fn path_and_query_or_root(uri: &http::Uri) -> &str {
    uri.path_and_query()
        .map_or("/", http::uri::PathAndQuery::as_str)
}

enum RouteOutcome {
    Respond(Response<BoxBody>),
    Script(std::path::PathBuf),
    Fallback,
}

async fn apply_route(
    req: &Request<Incoming>,
    route: Option<&RouteRule>,
    served_root: &std::path::Path,
    allowed_root: &std::path::Path,
    symlink_protection: bool,
) -> RouteOutcome {
    let Some(rule) = route else {
        let outcome = static_file::try_serve_index(
            req.method(),
            "/",
            served_root,
            allowed_root,
            symlink_protection,
        )
        .await;
        return match resolve_static_outcome(outcome) {
            Some(resp) => RouteOutcome::Respond(resp),
            None => RouteOutcome::Fallback,
        };
    };

    let target = std::path::Path::new(rule.target());

    if is_php_source(target) {
        let resolved =
            script_file::resolve_rule_target(served_root, allowed_root, target, symlink_protection)
                .await;
        let Some(rel) = resolved else {
            warn_unusable_target(rule, req.uri().path());
            return RouteOutcome::Fallback;
        };
        return RouteOutcome::Script(rel);
    }

    if *req.method() != Method::GET && *req.method() != Method::HEAD {
        return RouteOutcome::Respond(method_not_allowed_response());
    }

    let outcome = static_file::serve_target_file(
        req.method(),
        req.uri().path(),
        served_root,
        allowed_root,
        target,
        symlink_protection,
    )
    .await;
    let Some(resp) = resolve_static_outcome(outcome) else {
        warn_unusable_target(rule, req.uri().path());
        return RouteOutcome::Fallback;
    };
    RouteOutcome::Respond(resp)
}

fn warn_unusable_target(rule: &RouteRule, requested_path: &str) {
    tracing::warn!(
        target: "kaarrot_proxy::route_rule",
        prefix = %rule.prefix(),
        rule_target = %rule.target(),
        requested_path = %requested_path,
        "routing rule target is missing, is not a regular file, or escapes the site root; \
    falling back to the site root's index.php",
    );
}

fn method_not_allowed_response() -> Response<BoxBody> {
    Response::builder()
        .status(StatusCode::METHOD_NOT_ALLOWED)
        .header(SERVER, server_header())
        .header(ALLOW, "GET, HEAD")
        .header(CACHE_CONTROL, "no-store")
        .header(CONTENT_TYPE, "text/plain; charset=utf-8")
        .body(bytes_body(
            b"405 Method Not Allowed\n\nThis path is served by a static routing rule target, \
which only answers GET and HEAD.\n",
        ))
        .unwrap_or_else(|_| Response::new(empty_body()))
}

async fn resolve_script_if_allowed<R: BackendResolver>(
    resolver: &R,
    site: &kaarrot_core::domain::Site,
    uri_path: &str,
    served_root: &std::path::Path,
    allowed_root: &std::path::Path,
    symlink_protection: bool,
) -> script_file::ScriptResolution {
    if !resolver.allows_direct_script_execution(site).await {
        return script_file::ScriptResolution::Fallback;
    }
    script_file::resolve_script(uri_path, served_root, allowed_root, symlink_protection).await
}

fn consume_login_token_if_present<B, L: LoginTokenConsumer>(
    req: &mut Request<B>,
    site_name: &str,
    login_tokens: &L,
) -> Option<String> {
    if !req.uri().path().starts_with("/wp-admin") {
        return None;
    }
    let token = query::get_param(req.uri().query(), LOGIN_TOKEN_PARAM).map(str::to_owned)?;
    let target_user = login_tokens.consume(site_name, &token)?;
    let stripped = query::strip_param(path_and_query_or_root(req.uri()), LOGIN_TOKEN_PARAM);
    if let Ok(new_uri) = stripped.parse::<http::Uri>() {
        *req.uri_mut() = new_uri;
    }
    Some(target_user)
}

fn resolve_static_outcome(outcome: static_file::StaticOutcome) -> Option<Response<BoxBody>> {
    match outcome {
        static_file::StaticOutcome::Served(resp) => Some(resp),
        static_file::StaticOutcome::SymlinkEscape {
            requested_path,
            resolved,
            allowed_root,
        } => Some(static_file::symlink_escape_response(
            &requested_path,
            &resolved,
            &allowed_root,
        )),
        static_file::StaticOutcome::NotFound => None,
    }
}

fn https_redirect(
    host: &str,
    req: &Request<Incoming>,
    port: u16,
) -> Result<Response<BoxBody>, ProxyError> {
    let pq = req
        .uri()
        .path_and_query()
        .map_or("/", http::uri::PathAndQuery::as_str);
    moved_permanently(&build_redirect_uri(host, pq, port))
}

fn trailing_slash_redirect(req: &Request<Incoming>) -> Result<Response<BoxBody>, ProxyError> {
    let mut resp = moved_permanently(&directory_redirect_location(path_and_query_or_root(
        req.uri(),
    )))?;
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(resp)
}

fn moved_permanently(location: &str) -> Result<Response<BoxBody>, ProxyError> {
    Response::builder()
        .status(StatusCode::MOVED_PERMANENTLY)
        .header(
            LOCATION,
            HeaderValue::from_str(location).map_err(|_| ProxyError::BackendProtocol {
                source: std::io::Error::other("invalid redirect URI"),
            })?,
        )
        .body(empty_body())
        .map_err(|_| ProxyError::BackendProtocol {
            source: std::io::Error::other("redirect response build failed"),
        })
}

struct ProxyTarget {
    target: UpstreamTarget,
    tld: String,
}

enum Routed {
    Site {
        site: Site,
        unbound: bool,
        matched: Option<ProxyTarget>,
        route: Option<RouteRule>,
    },
    Proxy {
        forward: ProxyTarget,
        secure: bool,
        unbound: bool,
    },
    Respond(Response<BoxBody>),
}

async fn resolve_request(
    router: &SharedRouter,
    req: &Request<Incoming>,
    host: &str,
) -> Result<Routed, ProxyError> {
    let guard = router.read().await;
    match guard.resolve_route(host) {
        Some(Route::Php(site)) => {
            let site = site.clone();
            let matched = match_rule(guard.rules_for(site.name()), req.uri().path()).map(|rule| {
                ProxyTarget {
                    target: rule.target().clone(),
                    tld: guard.config().tld().to_owned(),
                }
            });
            let route = match_route(guard.route_rules_for(site.name()), req.uri().path()).cloned();
            return Ok(Routed::Site {
                site,
                unbound: false,
                matched,
                route,
            });
        }
        Some(Route::Proxy(proxy)) => {
            return Ok(Routed::Proxy {
                forward: ProxyTarget {
                    target: proxy.target().clone(),
                    tld: guard.config().tld().to_owned(),
                },
                secure: proxy.secure(),
                unbound: false,
            });
        }
        None => {}
    }
    if !unbound::is_loopback_host(host) {
        return Ok(Routed::Respond(not_found_response()));
    }

    let site_header = site_header_value(req.headers());
    let cookie = req.headers().get(COOKIE).and_then(|v| v.to_str().ok());
    let accept = req.headers().get(ACCEPT).and_then(|v| v.to_str().ok());

    match classify_unbound(
        &guard,
        req.method(),
        req.uri().path(),
        req.uri().query(),
        site_header,
        cookie,
        accept,
    ) {
        UnboundDecision::Serve(site) => {
            let matched = match_rule(guard.rules_for(site.name()), req.uri().path()).map(|rule| {
                ProxyTarget {
                    target: rule.target().clone(),
                    tld: guard.config().tld().to_owned(),
                }
            });
            let route = match_route(guard.route_rules_for(site.name()), req.uri().path()).cloned();
            Ok(Routed::Site {
                site,
                unbound: true,
                matched,
                route,
            })
        }
        UnboundDecision::Switch { name, location } => {
            Ok(Routed::Respond(switch_response(&name, &location)?))
        }
        UnboundDecision::Picker { dest, clear } => {
            let tld = guard.config().tld();
            let summaries: Vec<(String, String, bool, &'static str)> = guard
                .iter()
                .map(|s| {
                    let primary = guard
                        .primary_domain(s.name())
                        .map_or_else(|| format!("{}.{tld}", s.name()), |d| d.to_fqdn(tld));
                    (
                        s.name().to_owned(),
                        primary,
                        s.secure(),
                        kind_label(s.kind()),
                    )
                })
                .collect();
            drop(guard);
            let picker_sites: Vec<PickerSite<'_>> = summaries
                .iter()
                .map(|(name, primary, secure, kind)| PickerSite {
                    name,
                    primary,
                    secure: *secure,
                    kind,
                })
                .collect();
            let body = unbound::render_picker(&picker_sites, &dest);
            Ok(Routed::Respond(picker_response(body, clear)?))
        }
        UnboundDecision::NotFound { clear } => Ok(Routed::Respond(unbound_not_found(clear)?)),
        UnboundDecision::ClearPin => Ok(Routed::Respond(clear_response()?)),
    }
}

enum UnboundDecision {
    Serve(Site),
    Switch { name: String, location: String },
    Picker { dest: String, clear: bool },
    NotFound { clear: bool },
    ClearPin,
}

fn classify_unbound(
    router: &SiteRouter,
    method: &Method,
    path: &str,
    query: Option<&str>,
    site_header: Option<&str>,
    cookie: Option<&str>,
    accept: Option<&str>,
) -> UnboundDecision {
    let is_html_get = *method == Method::GET && accept.is_some_and(|a| a.contains("text/html"));

    if let Some(value) = site_header.map(str::trim).filter(|v| !v.is_empty()) {
        return match router.resolve(value).or_else(|| router.get(value)) {
            Some(site) => UnboundDecision::Serve(site.clone()),
            None => UnboundDecision::NotFound { clear: false },
        };
    }

    if unbound::is_clear_switch(path) {
        return UnboundDecision::ClearPin;
    }

    if let Some(sw) = unbound::parse_switch(path) {
        if let Some(site) = router.resolve(sw.domain).or_else(|| router.get(sw.domain)) {
            return UnboundDecision::Switch {
                name: site.name().to_owned(),
                location: join_path_query(sw.remainder, query),
            };
        }
        return decide_picker(is_html_get, join_path_query(sw.remainder, query), false);
    }

    if let Some(name) = cookie.and_then(unbound::parse_cookie_site) {
        if let Some(site) = router.get(name) {
            return UnboundDecision::Serve(site.clone());
        }
        return decide_picker(is_html_get, join_path_query(path, query), true);
    }

    decide_picker(is_html_get, join_path_query(path, query), false)
}

fn decide_picker(is_html_get: bool, dest: String, clear: bool) -> UnboundDecision {
    if is_html_get {
        UnboundDecision::Picker { dest, clear }
    } else {
        UnboundDecision::NotFound { clear }
    }
}

fn join_path_query(path: &str, query: Option<&str>) -> String {
    let path = unbound::sanitize_dest(path);
    match query {
        Some(q) if !q.is_empty() => format!("{path}?{q}"),
        _ => path.into_owned(),
    }
}

fn site_header_value(headers: &http::HeaderMap) -> Option<&str> {
    headers
        .get(unbound::SITE_HEADER)
        .or_else(|| headers.get(unbound::SITE_HEADER_ALIAS))
        .and_then(|v| v.to_str().ok())
}

fn kind_label(kind: SiteKind) -> &'static str {
    match kind {
        SiteKind::Parked => "parked",
        SiteKind::Linked => "linked",
    }
}

fn synthetic_error(msg: &'static str) -> ProxyError {
    ProxyError::BackendProtocol {
        source: std::io::Error::other(msg),
    }
}

fn switch_response(name: &str, location: &str) -> Result<Response<BoxBody>, ProxyError> {
    let set_cookie = unbound::build_set_cookie(name);
    Response::builder()
        .status(StatusCode::SEE_OTHER)
        .header(
            LOCATION,
            HeaderValue::from_str(location)
                .map_err(|_| synthetic_error("invalid switch location"))?,
        )
        .header(
            SET_COOKIE,
            HeaderValue::from_str(&set_cookie)
                .map_err(|_| synthetic_error("invalid pin cookie"))?,
        )
        .header(CACHE_CONTROL, "no-store")
        .header(SERVER, server_header())
        .body(empty_body())
        .map_err(|_| synthetic_error("switch response build failed"))
}

fn clear_response() -> Result<Response<BoxBody>, ProxyError> {
    Response::builder()
        .status(StatusCode::SEE_OTHER)
        .header(LOCATION, HeaderValue::from_static("/"))
        .header(
            SET_COOKIE,
            HeaderValue::from_str(&unbound::build_clear_cookie())
                .map_err(|_| synthetic_error("invalid clear cookie"))?,
        )
        .header(CACHE_CONTROL, "no-store")
        .header(SERVER, server_header())
        .body(empty_body())
        .map_err(|_| synthetic_error("clear response build failed"))
}

fn picker_response(body_html: String, clear: bool) -> Result<Response<BoxBody>, ProxyError> {
    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(SERVER, server_header())
        .header(CACHE_CONTROL, "no-store")
        .header(CONTENT_TYPE, "text/html; charset=utf-8");
    if clear {
        builder = builder.header(
            SET_COOKIE,
            HeaderValue::from_str(&unbound::build_clear_cookie())
                .map_err(|_| synthetic_error("invalid clear cookie"))?,
        );
    }
    builder
        .body(owned_bytes_body(body_html.into_bytes()))
        .map_err(|_| synthetic_error("picker response build failed"))
}

fn unbound_not_found(clear: bool) -> Result<Response<BoxBody>, ProxyError> {
    let mut builder = Response::builder()
        .status(StatusCode::NOT_FOUND)
        .header(SERVER, server_header())
        .header(CACHE_CONTROL, "no-store")
        .header(CONTENT_TYPE, "text/plain; charset=utf-8");
    if clear {
        builder = builder.header(
            SET_COOKIE,
            HeaderValue::from_str(&unbound::build_clear_cookie())
                .map_err(|_| synthetic_error("invalid clear cookie"))?,
        );
    }
    builder
        .body(bytes_body(b"No site matches this Host.\n"))
        .map_err(|_| synthetic_error("not found response build failed"))
}

fn server_header() -> HeaderValue {
    HeaderValue::from_static(kaarrot_core::domain::SERVER_ID)
}

fn bad_request_response() -> Response<BoxBody> {
    Response::builder()
        .status(StatusCode::BAD_REQUEST)
        .header(SERVER, server_header())
        .header(CONTENT_TYPE, "text/plain; charset=utf-8")
        .body(bytes_body(b"Missing or invalid Host header.\n"))
        .unwrap_or_else(|_| Response::new(empty_body()))
}

fn not_found_response() -> Response<BoxBody> {
    Response::builder()
        .status(StatusCode::NOT_FOUND)
        .header(SERVER, server_header())
        .header(CONTENT_TYPE, "text/plain; charset=utf-8")
        .body(bytes_body(b"No site matches this Host.\n"))
        .unwrap_or_else(|_| Response::new(empty_body()))
}

fn internal_error_response() -> Response<BoxBody> {
    Response::builder()
        .status(StatusCode::INTERNAL_SERVER_ERROR)
        .header(SERVER, server_header())
        .header(CONTENT_TYPE, "text/plain; charset=utf-8")
        .body(bytes_body(b"Proxy internal error.\n"))
        .unwrap_or_else(|_| Response::new(empty_body()))
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod unbound_tests {
    use super::*;
    use kaarrot_core::domain::{PhpVersion, RouterConfig};

    const HTML: Option<&str> = Some("text/html,application/xhtml+xml");

    fn router() -> SiteRouter {
        let cfg = RouterConfig::new("test").unwrap();
        SiteRouter::from_sites(
            cfg,
            [
                Site::parked("app", "/srv/app", PhpVersion::new(8, 3)).unwrap(),
                Site::linked("blog", "/srv/blog", PhpVersion::new(8, 3)).unwrap(),
            ],
        )
        .unwrap()
    }

    fn classify(
        path: &str,
        query: Option<&str>,
        header: Option<&str>,
        cookie: Option<&str>,
        accept: Option<&str>,
    ) -> UnboundDecision {
        classify_unbound(&router(), &Method::GET, path, query, header, cookie, accept)
    }

    fn served_name(d: UnboundDecision) -> String {
        match d {
            UnboundDecision::Serve(s) => s.name().to_owned(),
            other => panic!("expected Serve, got {}", variant(&other)),
        }
    }

    fn variant(d: &UnboundDecision) -> &'static str {
        match d {
            UnboundDecision::Serve(_) => "Serve",
            UnboundDecision::Switch { .. } => "Switch",
            UnboundDecision::Picker { .. } => "Picker",
            UnboundDecision::NotFound { .. } => "NotFound",
            UnboundDecision::ClearPin => "ClearPin",
        }
    }

    #[test]
    fn header_routes_directly() {
        assert_eq!(
            served_name(classify("/", None, Some("app.test"), None, None)),
            "app"
        );
        assert_eq!(
            served_name(classify("/", None, Some("blog"), None, None)),
            "blog"
        );
    }

    #[test]
    fn header_unknown_is_404_not_picker() {
        match classify("/", None, Some("ghost.test"), None, HTML) {
            UnboundDecision::NotFound { clear } => assert!(!clear),
            other => panic!("expected NotFound, got {}", variant(&other)),
        }
    }

    #[test]
    fn switch_sets_cookie_and_location() {
        match classify("/~app.test", None, None, None, HTML) {
            UnboundDecision::Switch { name, location } => {
                assert_eq!(name, "app");
                assert_eq!(location, "/");
            }
            other => panic!("expected Switch, got {}", variant(&other)),
        }
        match classify("/~app.test/x", Some("y=1"), None, None, None) {
            UnboundDecision::Switch { name, location } => {
                assert_eq!(name, "app");
                assert_eq!(location, "/x?y=1");
            }
            other => panic!("expected Switch, got {}", variant(&other)),
        }
    }

    #[test]
    fn switch_works_for_any_method() {
        let d = classify_unbound(
            &router(),
            &Method::POST,
            "/~app.test/login",
            None,
            None,
            None,
            None,
        );
        assert!(matches!(d, UnboundDecision::Switch { .. }));
    }

    #[test]
    fn switch_beats_existing_cookie() {
        assert_eq!(
            match classify("/~blog.test/p", None, None, Some("kaarrot-site=app"), HTML) {
                UnboundDecision::Switch { name, .. } => name,
                other => panic!("expected Switch, got {}", variant(&other)),
            },
            "blog"
        );
    }

    #[test]
    fn bare_tilde_clears_pin() {
        for path in ["/~", "/~/"] {
            assert!(
                matches!(
                    classify(path, None, None, None, HTML),
                    UnboundDecision::ClearPin
                ),
                "path {path:?} with no cookie"
            );
            assert!(
                matches!(
                    classify(path, None, None, Some("kaarrot-site=app"), HTML),
                    UnboundDecision::ClearPin
                ),
                "path {path:?} should clear an existing pin"
            );
        }
    }

    #[test]
    fn header_beats_bare_clear() {
        assert_eq!(
            served_name(classify("/~", None, Some("app.test"), None, HTML)),
            "app"
        );
    }

    #[test]
    fn domain_switch_not_confused_with_clear() {
        for path in ["/~app.test", "/~app.test/"] {
            assert!(
                matches!(
                    classify(path, None, None, None, HTML),
                    UnboundDecision::Switch { .. }
                ),
                "path {path:?} should still switch"
            );
        }
    }

    #[test]
    fn unknown_switch_degrades_to_picker_for_browsers() {
        match classify("/~nope.test/p", None, None, None, HTML) {
            UnboundDecision::Picker { dest, clear } => {
                assert_eq!(dest, "/p");
                assert!(!clear);
            }
            other => panic!("expected Picker, got {}", variant(&other)),
        }
        assert!(matches!(
            classify("/~nope.test/p", None, None, None, Some("application/json")),
            UnboundDecision::NotFound { .. }
        ));
    }

    #[test]
    fn cookie_serves_pinned_site() {
        assert_eq!(
            served_name(classify(
                "/dashboard",
                None,
                None,
                Some("kaarrot-site=app"),
                None
            )),
            "app"
        );
    }

    #[test]
    fn stale_cookie_clears_and_picks_or_404s() {
        match classify("/x", None, None, Some("kaarrot-site=ghost"), HTML) {
            UnboundDecision::Picker { dest, clear } => {
                assert_eq!(dest, "/x");
                assert!(clear);
            }
            other => panic!("expected Picker, got {}", variant(&other)),
        }
        match classify(
            "/x.css",
            None,
            None,
            Some("kaarrot-site=ghost"),
            Some("text/css"),
        ) {
            UnboundDecision::NotFound { clear } => assert!(clear),
            other => panic!("expected NotFound, got {}", variant(&other)),
        }
    }

    #[test]
    fn no_cookie_navigation_shows_picker_with_dest() {
        match classify("/example", Some("x=1"), None, None, HTML) {
            UnboundDecision::Picker { dest, clear } => {
                assert_eq!(dest, "/example?x=1");
                assert!(!clear);
            }
            other => panic!("expected Picker, got {}", variant(&other)),
        }
    }

    #[test]
    fn no_cookie_asset_request_is_404() {
        assert!(matches!(
            classify("/app.css", None, None, None, Some("text/css,*/*;q=0.1")),
            UnboundDecision::NotFound { clear: false }
        ));
    }

    #[test]
    fn header_beats_switch() {
        assert_eq!(
            served_name(classify(
                "/~blog.test/p",
                None,
                Some("app.test"),
                None,
                HTML
            )),
            "app"
        );
    }

    #[test]
    fn blank_header_falls_through() {
        match classify("/", None, Some("   "), None, HTML) {
            UnboundDecision::Picker { dest, .. } => assert_eq!(dest, "/"),
            other => panic!("expected Picker, got {}", variant(&other)),
        }
    }

    #[test]
    fn switch_location_is_same_origin() {
        match classify("/~app.test//evil.com", None, None, None, HTML) {
            UnboundDecision::Switch { location, .. } => assert_eq!(location, "/evil.com"),
            other => panic!("expected Switch, got {}", variant(&other)),
        }
        match classify("//evil.com", None, None, None, HTML) {
            UnboundDecision::Picker { dest, .. } => assert_eq!(dest, "/evil.com"),
            other => panic!("expected Picker, got {}", variant(&other)),
        }
    }

    #[test]
    fn site_header_value_prefers_canonical_then_alias() {
        let mut h = http::HeaderMap::new();
        assert_eq!(site_header_value(&h), None);
        h.insert("x-kaarrotsite", "blog".parse().unwrap());
        assert_eq!(site_header_value(&h), Some("blog"));
        h.insert("x-kaarrot-site", "app.test".parse().unwrap());
        assert_eq!(site_header_value(&h), Some("app.test"));
    }

    fn header(resp: &Response<BoxBody>, name: http::header::HeaderName) -> Option<String> {
        resp.headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    }

    #[test]
    fn switch_response_shape() {
        let resp = switch_response("app", "/x?y=1").unwrap();
        assert_eq!(resp.status(), StatusCode::SEE_OTHER);
        assert_eq!(header(&resp, LOCATION).as_deref(), Some("/x?y=1"));
        assert_eq!(header(&resp, CACHE_CONTROL).as_deref(), Some("no-store"));
        assert!(header(&resp, SET_COOKIE).unwrap().contains("kaarrot-site=app"));
    }

    #[test]
    fn clear_response_shape() {
        let resp = clear_response().unwrap();
        assert_eq!(resp.status(), StatusCode::SEE_OTHER);
        assert_eq!(header(&resp, LOCATION).as_deref(), Some("/"));
        assert_eq!(header(&resp, CACHE_CONTROL).as_deref(), Some("no-store"));
        let set_cookie = header(&resp, SET_COOKIE).unwrap();
        assert!(set_cookie.contains("Max-Age=0"));
        assert!(set_cookie.contains("kaarrot-site=;"));
    }

    #[test]
    fn picker_response_shape() {
        let plain = picker_response("<html></html>".to_owned(), false).unwrap();
        assert_eq!(plain.status(), StatusCode::OK);
        assert_eq!(header(&plain, CACHE_CONTROL).as_deref(), Some("no-store"));
        assert!(header(&plain, CONTENT_TYPE).unwrap().contains("text/html"));
        assert!(header(&plain, SET_COOKIE).is_none());

        let cleared = picker_response("<html></html>".to_owned(), true).unwrap();
        assert!(header(&cleared, SET_COOKIE).unwrap().contains("Max-Age=0"));
    }

    #[test]
    fn unbound_not_found_clear_variant_carries_no_store_and_clear_cookie() {
        let cleared = unbound_not_found(true).unwrap();
        assert_eq!(cleared.status(), StatusCode::NOT_FOUND);
        assert_eq!(header(&cleared, CACHE_CONTROL).as_deref(), Some("no-store"));
        assert!(header(&cleared, SET_COOKIE).unwrap().contains("Max-Age=0"));

        let plain = unbound_not_found(false).unwrap();
        assert_eq!(plain.status(), StatusCode::NOT_FOUND);
        assert_eq!(header(&plain, CACHE_CONTROL).as_deref(), Some("no-store"));
        assert!(header(&plain, SET_COOKIE).is_none());
    }

    #[test]
    fn bare_label_switch_resolves_like_header() {
        match classify("/~app/dash", None, None, None, HTML) {
            UnboundDecision::Switch { name, location } => {
                assert_eq!(name, "app");
                assert_eq!(location, "/dash");
            }
            other => panic!("expected Switch, got {}", variant(&other)),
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
mod synthetic_response_tests {
    use super::*;

    fn header_val(resp: &Response<BoxBody>, name: http::header::HeaderName) -> Option<String> {
        resp.headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    }

    #[test]
    fn join_path_query_appends_non_empty_query() {
        assert_eq!(join_path_query("/x", Some("a=1")), "/x?a=1");
    }

    #[test]
    fn join_path_query_drops_empty_or_missing_query() {
        assert_eq!(join_path_query("/x", Some("")), "/x");
        assert_eq!(join_path_query("/x", None), "/x");
    }

    #[test]
    fn join_path_query_normalises_protocol_relative_path() {
        assert_eq!(join_path_query("//evil.com", None), "/evil.com");
        assert_eq!(join_path_query("//evil.com", Some("q=1")), "/evil.com?q=1");
    }

    #[test]
    fn kind_label_maps_each_variant() {
        assert_eq!(kind_label(SiteKind::Parked), "parked");
        assert_eq!(kind_label(SiteKind::Linked), "linked");
    }

    #[test]
    fn synthetic_error_is_backend_protocol() {
        let e = synthetic_error("boom");
        assert!(matches!(e, ProxyError::BackendProtocol { .. }));
        assert!(e.to_string().contains("backend protocol"));
    }

    #[test]
    fn server_header_is_proxy_id() {
        assert_eq!(
            server_header().to_str().unwrap(),
            kaarrot_core::domain::SERVER_ID
        );
    }

    #[test]
    fn decide_picker_picks_for_html_get() {
        match decide_picker(true, "/x".to_owned(), false) {
            UnboundDecision::Picker { dest, clear } => {
                assert_eq!(dest, "/x");
                assert!(!clear);
            }
            _ => panic!("expected Picker"),
        }
    }

    #[test]
    fn decide_picker_404s_for_non_html() {
        match decide_picker(false, "/x".to_owned(), true) {
            UnboundDecision::NotFound { clear } => assert!(clear),
            _ => panic!("expected NotFound"),
        }
    }

    #[test]
    fn bad_request_response_shape() {
        let resp = bad_request_response();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        assert_eq!(
            header_val(&resp, SERVER).as_deref(),
            Some(kaarrot_core::domain::SERVER_ID)
        );
        assert!(header_val(&resp, CONTENT_TYPE)
            .unwrap()
            .contains("text/plain"));
    }

    #[test]
    fn not_found_response_shape() {
        let resp = not_found_response();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        assert_eq!(
            header_val(&resp, SERVER).as_deref(),
            Some(kaarrot_core::domain::SERVER_ID)
        );
        assert!(header_val(&resp, CONTENT_TYPE)
            .unwrap()
            .contains("text/plain"));
    }

    #[test]
    fn internal_error_response_shape() {
        let resp = internal_error_response();
        assert_eq!(resp.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(
            header_val(&resp, SERVER).as_deref(),
            Some(kaarrot_core::domain::SERVER_ID)
        );
        assert!(header_val(&resp, CONTENT_TYPE)
            .unwrap()
            .contains("text/plain"));
    }

    #[test]
    fn switch_response_rejects_invalid_location() {
        let err = switch_response("app", "/bad\nlocation").unwrap_err();
        assert!(matches!(err, ProxyError::BackendProtocol { .. }));
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod login_token_tests {
    use super::*;

    struct FakeConsumer {
        valid: bool,
        target_user: &'static str,
    }
    impl LoginTokenConsumer for FakeConsumer {
        fn consume(&self, _site: &str, _token: &str) -> Option<String> {
            self.valid.then(|| self.target_user.to_owned())
        }
    }

    struct OnceConsumer(std::sync::atomic::AtomicBool);
    impl LoginTokenConsumer for OnceConsumer {
        fn consume(&self, _site: &str, _token: &str) -> Option<String> {
            self.0
                .swap(false, std::sync::atomic::Ordering::SeqCst)
                .then(String::new)
        }
    }

    fn get_req(uri: &str) -> Request<()> {
        Request::builder().uri(uri).body(()).unwrap()
    }

    fn path_and_query(req: &Request<()>) -> &str {
        req.uri()
            .path_and_query()
            .map_or("/", http::uri::PathAndQuery::as_str)
    }

    #[test]
    fn valid_token_strips_query_and_returns_target_user() {
        let mut req = get_req("/wp-admin/?a=1&kaarrot_login_token=abc&b=2");
        let consumer = FakeConsumer {
            valid: true,
            target_user: "",
        };
        assert!(consume_login_token_if_present(&mut req, "blog", &consumer).is_some());
        assert_eq!(path_and_query(&req), "/wp-admin/?a=1&b=2");
    }

    #[test]
    fn valid_token_with_configured_user_returns_that_username() {
        let mut req = get_req("/wp-admin/?kaarrot_login_token=abc");
        let consumer = FakeConsumer {
            valid: true,
            target_user: "editor",
        };
        assert_eq!(
            consume_login_token_if_present(&mut req, "blog", &consumer).as_deref(),
            Some("editor")
        );
    }

    #[test]
    fn path_outside_wp_admin_is_never_considered() {
        let mut req = get_req("/?kaarrot_login_token=abc");
        let consumer = FakeConsumer {
            valid: true,
            target_user: "",
        };
        assert!(consume_login_token_if_present(&mut req, "blog", &consumer).is_none());
        assert_eq!(path_and_query(&req), "/?kaarrot_login_token=abc");
    }

    #[test]
    fn missing_token_is_declined() {
        let mut req = get_req("/wp-admin/");
        let consumer = FakeConsumer {
            valid: true,
            target_user: "",
        };
        assert!(consume_login_token_if_present(&mut req, "blog", &consumer).is_none());
    }

    #[test]
    fn invalid_token_leaves_query_untouched() {
        let mut req = get_req("/wp-admin/?kaarrot_login_token=abc");
        let consumer = FakeConsumer {
            valid: false,
            target_user: "",
        };
        assert!(consume_login_token_if_present(&mut req, "blog", &consumer).is_none());
        assert_eq!(path_and_query(&req), "/wp-admin/?kaarrot_login_token=abc");
    }

    #[test]
    fn replayed_token_is_rejected_on_second_presentation() {
        let consumer = OnceConsumer(std::sync::atomic::AtomicBool::new(true));
        let mut req1 = get_req("/wp-admin/?kaarrot_login_token=abc");
        assert!(consume_login_token_if_present(&mut req1, "blog", &consumer).is_some());
        let mut req2 = get_req("/wp-admin/?kaarrot_login_token=abc");
        assert!(consume_login_token_if_present(&mut req2, "blog", &consumer).is_none());
        assert_eq!(
            path_and_query(&req2),
            "/wp-admin/?kaarrot_login_token=abc",
            "a rejected replay must leave the query untouched, not strip it"
        );
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod classify_fallthrough_tests {
    use super::*;
    use kaarrot_core::domain::{PhpVersion, RouterConfig, Site};

    const HTML: Option<&str> = Some("text/html");

    fn router() -> SiteRouter {
        let cfg = RouterConfig::new("test").unwrap();
        SiteRouter::from_sites(
            cfg,
            [Site::parked("app", "/srv/app", PhpVersion::new(8, 3)).unwrap()],
        )
        .unwrap()
    }

    #[test]
    fn unparseable_cookie_falls_through_to_normal_classification() {
        let d = classify_unbound(
            &router(),
            &Method::GET,
            "/dash",
            None,
            None,
            Some("session=abc; theme=dark"),
            HTML,
        );
        match d {
            UnboundDecision::Picker { dest, clear } => {
                assert_eq!(dest, "/dash");
                assert!(!clear);
            }
            other => panic!("expected Picker, got {other:?}"),
        }
    }

    #[test]
    fn non_get_navigation_without_pin_is_not_found() {
        let d = classify_unbound(&router(), &Method::POST, "/", None, None, None, HTML);
        assert!(matches!(d, UnboundDecision::NotFound { clear: false }));
    }

    #[test]
    fn header_domain_form_resolves_via_resolver() {
        let d = classify_unbound(
            &router(),
            &Method::GET,
            "/",
            None,
            Some("app.test"),
            None,
            None,
        );
        match d {
            UnboundDecision::Serve(s) => assert_eq!(s.name(), "app"),
            other => panic!("expected Serve, got {other:?}"),
        }
    }

    impl std::fmt::Debug for UnboundDecision {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            let label = match self {
                UnboundDecision::Serve(_) => "Serve",
                UnboundDecision::Switch { .. } => "Switch",
                UnboundDecision::Picker { .. } => "Picker",
                UnboundDecision::NotFound { .. } => "NotFound",
                UnboundDecision::ClearPin => "ClearPin",
            };
            f.write_str(label)
        }
    }
}
