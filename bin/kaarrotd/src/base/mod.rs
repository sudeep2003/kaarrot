#![allow(clippy::doc_markdown)]

pub mod ansi;
pub mod args;
pub mod entry;
pub mod backend_resolver;
pub mod cert_store;
pub mod create_site;
pub mod db_admin;
pub mod detect_cache;
pub mod dump_server;
pub mod error;
pub mod ext_install;
pub mod fs_watch;
pub mod ipc_server;
pub mod jobs;
pub mod lan_setup;
pub mod laravel_detect;
pub mod mutate;
pub mod php_install;
pub mod php_updates;
pub mod secure_fs;
pub mod self_update;
pub mod service_install;
pub mod services;
pub mod signals;
pub mod single_instance;
pub mod site_domains;
pub mod startup;
pub mod state;
pub mod tools;
pub mod tracing_init;
pub mod tunnel;
pub mod wordpress_detect;
pub mod wordpress_login;
pub mod wordpress_url_sync;
pub mod wordpress_users;
pub mod wordpress_versions;

#[cfg(test)]
pub mod test_support;

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;

use crate::base::args::ServeArgs;
use crate::base::backend_resolver::DaemonBackendResolver;
use crate::base::error::DaemonError;
use crate::base::startup::Daemon;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Exit,
    Restart,
}

fn build_proxy_client_tls() -> Result<Arc<kaarrot_proxy::ProxyClientTls>, rustls::Error> {
    use rustls::crypto::ring::default_provider;
    use rustls::{ClientConfig, RootCertStore};

    let local = kaarrot_proxy::ProxyClientTls::no_verify_config()?;

    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let public = ClientConfig::builder_with_provider(Arc::new(default_provider()))
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();

    Ok(Arc::new(kaarrot_proxy::ProxyClientTls::new(
        local,
        Arc::new(public),
    )))
}

pub async fn run(args: ServeArgs) -> Result<Outcome, DaemonError> {
    let daemon = startup::bring_up(&args).await?;
    run_with_daemon(daemon).await
}

#[doc(hidden)]
pub async fn run_with_daemon(daemon: Daemon) -> Result<Outcome, DaemonError> {
    let shutdown_tx = daemon.state.shutdown_tx.clone();
    let shutdown_rx = shutdown_tx.subscribe();
    let signal_task = tokio::spawn(signals::wait_for_shutdown(shutdown_tx));
    let result = run_until_shutdown(daemon, shutdown_rx).await;
    signal_task.abort();
    let _ = signal_task.await;
    result
}

const SELF_UPDATE_WAKE: Duration = Duration::from_secs(15 * 60);

#[allow(clippy::too_many_lines)]
async fn run_until_shutdown(
    daemon: Daemon,
    shutdown_rx: watch::Receiver<bool>,
) -> Result<Outcome, DaemonError> {
    let dns_handle = if let Some(bound) = daemon.dns_bound {
        let responder = kaarrot_dns::Responder::new(daemon.dns_tld.clone());
        let dns_answer = daemon.dns_answer;
        let mut rx = shutdown_rx.clone();
        Some(tokio::spawn(async move {
            bound
                .serve(responder, dns_answer, async move {
                    let _ = rx.changed().await;
                })
                .await
        }))
    } else {
        tracing::warn!(
            "DNS responder disabled (degraded): dns_port couldn't bind - .test names won't resolve until the port is fixed and the daemon restarts"
        );
        None
    };

    let (lan_enabled, lan_tld, lan_dns_port, lan_setup_port) = {
        let cfg = daemon.state.config.lock().await;
        (
            cfg.lan_enabled,
            cfg.tld.as_str().to_owned(),
            cfg.dns_port,
            cfg.lan_setup_port,
        )
    };

    let proxy_handle = if let (Some(http_listener), Some(tls_listener)) =
        (daemon.http_listener, daemon.https_listener)
    {
        let router = daemon.state.router.clone();
        let resolver = Arc::new(DaemonBackendResolver {
            php_manager: daemon.php_manager.clone(),
            wordpress_sites: daemon.state.wordpress_sites.clone(),
        });
        let https = kaarrot_proxy::HttpsBinding {
            listener: tls_listener,
            public_port: daemon.state.redirect_https_port.clone(),
            cert_store: daemon.cert_store.clone(),
        };
        let mut rx = shutdown_rx.clone();
        let login_tokens = daemon.state.wordpress_login_tokens.clone();
        let login_prepend_script = daemon.state.wordpress_login_prepend_script.clone();
        let symlink_protection = daemon.state.symlink_protection.clone();
        let client_tls = build_proxy_client_tls()?;
        Some(tokio::spawn(kaarrot_proxy::ProxyServer::serve(
            http_listener,
            Some(https),
            router,
            resolver,
            login_tokens,
            login_prepend_script,
            symlink_protection,
            client_tls,
            lan_enabled,
            async move {
                let _ = rx.changed().await;
            },
        )))
    } else {
        tracing::warn!(
            "web proxy disabled (degraded): no HTTP/HTTPS listeners - sites won't be served until the fallback ports are fixed and the daemon restarts"
        );
        None
    };

    let redirect_probe_handle =
        spawn_redirect_probe(proxy_handle.is_some(), &daemon.state, shutdown_rx.clone());

    let lan_setup_handle = spawn_lan_setup(
        lan_enabled,
        daemon.lan_ip,
        lan_tld,
        lan_dns_port,
        lan_setup_port,
        &daemon.state,
        shutdown_rx.clone(),
    )
    .await;

    let ipc_handle = tokio::spawn(ipc_server::run(
        daemon.ipc_listener,
        daemon.state.clone(),
        shutdown_rx.clone(),
    ));

    let dump_handle = {
        let state = daemon.state.clone();
        tokio::spawn(crate::base::dump_server::run(state, shutdown_rx.clone()))
    };

    let update_check_handle = {
        let state = daemon.state.clone();
        let mut rx = shutdown_rx.clone();
        tokio::spawn(async move {
            let dl = crate::base::php_install::ReqwestDownloader::new();
            let mut php_tick = tokio::time::interval(Duration::from_secs(12 * 60 * 60));
            let mut self_tick = tokio::time::interval(SELF_UPDATE_WAKE);
            loop {
                tokio::select! {
                    _ = php_tick.tick() => {
                        crate::base::php_updates::poll_and_refresh(
                            &state,
                            &dl,
                            kaarrot_update::PHP_LISTING_PUBLIC_KEY,
                        )
                        .await;
                    }
                    _ = self_tick.tick() => {
                        crate::base::self_update::poll_if_due(&state, &dl, kaarrot_update::UPDATE_PUBLIC_KEY)
                            .await;
                    }
                    _ = rx.changed() => break,
                }
            }
        })
    };

    let watch_handle = {
        let state = daemon.state.clone();
        let rx = shutdown_rx.clone();
        tokio::spawn(crate::base::fs_watch::run(state, rx))
    };

    let mail_handle = daemon.mail_listener.map(|listener| {
        let store = daemon.state.mail_store.clone();
        let mut rx = shutdown_rx.clone();
        tokio::spawn(kaarrot_mail::serve(listener, store, async move {
            let _ = rx.changed().await;
        }))
    });

    let _autostart = tokio::spawn(crate::base::services::auto_start_installed(daemon.state.clone()));

    let _ext_install = {
        let state = daemon.state.clone();
        tokio::spawn(async move {
            if state.config.lock().await.dumps.enabled {
                let dl = crate::base::php_install::ReqwestDownloader::new();
                crate::base::ext_install::ensure_for_installed(&state.dirs, &dl).await;
            }
        })
    };

    let _pcov_shims = {
        let state = daemon.state.clone();
        tokio::spawn(async move {
            crate::base::ipc_server::refresh_pcov_and_shims(&state).await;
            crate::base::ipc_server::write_cli_ini_now(&state).await;
        })
    };

    let _tool_shims = {
        let state = daemon.state.clone();
        tokio::spawn(async move {
            crate::base::ipc_server::reconcile_tool_shims_now(&state).await;
        })
    };

    let mut wait_rx = shutdown_rx;
    let _ = wait_rx.changed().await;

    if let Some(dns_handle) = dns_handle {
        let _ = tokio::time::timeout(Duration::from_secs(10), dns_handle).await;
    }
    if let Some(proxy_handle) = proxy_handle {
        let _ = tokio::time::timeout(Duration::from_secs(10), proxy_handle).await;
    }
    if let Some(redirect_probe_handle) = redirect_probe_handle {
        let _ = tokio::time::timeout(Duration::from_secs(5), redirect_probe_handle).await;
    }
    if let Some(lan_setup_handle) = lan_setup_handle {
        let _ = tokio::time::timeout(Duration::from_secs(5), lan_setup_handle).await;
    }
    let _ = tokio::time::timeout(Duration::from_secs(5), ipc_handle).await;
    let _ = tokio::time::timeout(Duration::from_secs(5), dump_handle).await;
    let _ = tokio::time::timeout(Duration::from_secs(5), update_check_handle).await;
    let _ = tokio::time::timeout(Duration::from_secs(5), watch_handle).await;
    if let Some(mail_handle) = mail_handle {
        let _ = tokio::time::timeout(Duration::from_secs(5), mail_handle).await;
    }

    {
        let mut mgr = daemon.php_manager.lock().await;
        let _ = mgr.shutdown().await;
    }
    {
        let mut mgr = daemon.state.service_manager.lock().await;
        let _ = mgr.shutdown().await;
    }
    {
        let mut mgr = daemon.state.tunnel_manager.lock().await;
        let _ = mgr.shutdown().await;
    }

    let outcome = if daemon.state.restart_requested.load(Ordering::Acquire) {
        Outcome::Restart
    } else {
        Outcome::Exit
    };
    drop(daemon.lock);
    Ok(outcome)
}

const REDIRECT_PROBE_INTERVAL: Duration = Duration::from_secs(60);

async fn spawn_lan_setup(
    lan_enabled: bool,
    lan_ip: Option<std::net::Ipv4Addr>,
    tld: String,
    dns_port: u16,
    setup_port: u16,
    state: &Arc<crate::base::state::DaemonState>,
    shutdown_rx: watch::Receiver<bool>,
) -> Option<tokio::task::JoinHandle<()>> {
    if !lan_enabled {
        return None;
    }
    let Some(lan_ip) = lan_ip else {
        tracing::warn!(
            "LAN on but no LAN IP discovered - remote-setup bootstrap disabled this boot"
        );
        return None;
    };

    let ca_path = &state.ca_path;
    if ca_path.file_name().and_then(|s| s.to_str()) != Some("ca.cert.pem") {
        tracing::error!(path = %ca_path.display(), "refusing to serve a non-`ca.cert.pem` file");
        return None;
    }
    let ca_pem = match std::fs::read(ca_path) {
        Ok(b) => b,
        Err(e) => {
            tracing::warn!(error = %e, "LAN setup: could not read CA - bootstrap disabled");
            return None;
        }
    };
    let Ok(ca_str) = std::str::from_utf8(&ca_pem) else {
        tracing::warn!("LAN setup: CA is not valid UTF-8 PEM - bootstrap disabled");
        return None;
    };
    let script = crate::base::lan_setup::pure::installer_script(lan_ip, &tld, dns_port, ca_str);
    let script_sha256 = crate::base::ext_install::sha256_hex(script.as_bytes());

    let bind = std::net::SocketAddr::from((std::net::Ipv4Addr::UNSPECIFIED, setup_port));
    let listener = match tokio::net::TcpListener::bind(bind).await {
        Ok(l) => l,
        Err(e) => {
            tracing::warn!(error = %e, port = setup_port, "LAN setup: bootstrap port busy - bootstrap disabled");
            return None;
        }
    };

    *state.lan_setup_script_sha256.lock().await = Some(script_sha256);
    state
        .lan_setup_bound
        .store(true, std::sync::atomic::Ordering::Relaxed);
    tracing::info!(port = setup_port, lan_ip = %lan_ip, "LAN remote-setup endpoint bound");

    let ctx = Arc::new(crate::base::lan_setup::SetupContext {
        script: script.into_bytes(),
        state: state.clone(),
    });
    Some(tokio::spawn(crate::base::lan_setup::serve(
        listener,
        ctx,
        shutdown_rx,
    )))
}

fn spawn_redirect_probe(
    proxy_running: bool,
    state: &Arc<crate::base::state::DaemonState>,
    mut shutdown_rx: watch::Receiver<bool>,
) -> Option<tokio::task::JoinHandle<()>> {
    if !proxy_running || !state.https.fell_back {
        return None;
    }
    let state = state.clone();
    Some(tokio::spawn(async move {
        let mut tick = tokio::time::interval(REDIRECT_PROBE_INTERVAL);
        loop {
            tokio::select! {
                _ = tick.tick() => {
                    let active = tokio::task::spawn_blocking(|| {
                        use kaarrot_platform::PortRedirector;
                        kaarrot_platform::ActivePortRedirector::new().is_active()
                    })
                    .await
                    .unwrap_or(None);
                    let port = effective_redirect_port(state.https, active);
                    state.redirect_https_port.store(port, Ordering::Relaxed);
                }
                _ = shutdown_rx.changed() => break,
            }
        }
    }))
}

fn effective_redirect_port(https: kaarrot_ipc::base::PortStatus, redirect_active: Option<bool>) -> u16 {
    if !https.fell_back || redirect_active == Some(true) {
        https.requested
    } else {
        https.bound
    }
}

#[cfg(test)]
mod redirect_port_tests {
    use super::effective_redirect_port;

    fn status(requested: u16, bound: u16) -> kaarrot_ipc::base::PortStatus {
        kaarrot_ipc::base::PortStatus {
            requested,
            bound,
            fell_back: requested != bound,
        }
    }

    #[test]
    fn bound_on_well_known_port_ignores_the_probe() {
        assert_eq!(effective_redirect_port(status(443, 443), None), 443);
        assert_eq!(effective_redirect_port(status(443, 443), Some(false)), 443);
        assert_eq!(effective_redirect_port(status(443, 443), Some(true)), 443);
    }

    #[test]
    fn fallback_with_a_live_redirect_advertises_the_well_known_port() {
        assert_eq!(effective_redirect_port(status(443, 8443), Some(true)), 443);
    }

    #[test]
    fn fallback_without_a_live_redirect_advertises_the_bound_port() {
        assert_eq!(
            effective_redirect_port(status(443, 8443), Some(false)),
            8443
        );
        assert_eq!(effective_redirect_port(status(443, 8443), None), 8443);
    }
}
