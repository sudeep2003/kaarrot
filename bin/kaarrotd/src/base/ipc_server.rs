use std::path::{Path, PathBuf};
use std::sync::Arc;

use interprocess::local_socket::tokio::Listener;
use interprocess::local_socket::tokio::Stream as IpcStream;
use interprocess::local_socket::traits::tokio::Listener as _;
use interprocess::local_socket::traits::tokio::Stream as _;
use tokio::sync::watch;

use kaarrot_ipc::base::{
    read_message, write_message, ErrorCode, FrameDecoder, IpcError, Request, Response,
    DEFAULT_MAX_FRAME,
};

use crate::base::error::DaemonError;
use crate::base::state::DaemonState;
use crate::base::{mutate, startup};

pub async fn run(
    listener: Listener,
    state: Arc<DaemonState>,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    loop {
        tokio::select! {
            biased;
            _ = shutdown_rx.changed() => break,
            accepted = listener.accept() => {
                match accepted {
                    Ok(stream) => {
                        let state = state.clone();
                        tokio::spawn(handle_client(stream, state));
                    }
                    Err(e) => {
                        tracing::debug!(error = %e, "ipc accept failed");
                    }
                }
            }
        }
    }
}

async fn handle_client(stream: IpcStream, state: Arc<DaemonState>) {
    let (reader, writer) = stream.split();
    let mut reader = reader;
    let mut writer = writer;
    let mut decoder = FrameDecoder::new();
    loop {
        let req = match read_message::<_, Request>(&mut reader, &mut decoder).await {
            Ok(Some(r)) => r,
            Ok(None) => return,
            Err(e) => {
                if !matches!(e, IpcError::UnexpectedEof { .. }) {
                    tracing::debug!(error = %e, "ipc decode error");
                }
                return;
            }
        };
        let resp = match req {
            Request::CreateSite { spec } => crate::base::create_site::start(spec, state.clone()).await,
            Request::InstallToolStreamed { tool } => {
                install_tool_streamed(tool, state.clone()).await
            }
            Request::InstallCloudflaredStreamed => {
                crate::base::tunnel::install_cloudflared_streamed(state.clone()).await
            }
            Request::CloudflaredLogin => crate::base::tunnel::named::login_streamed(state.clone()).await,
            Request::InstallPhpStreamed {
                version,
                confirm_legacy,
            } => install_php_streamed(version, confirm_legacy, state.clone()).await,
            Request::JobStatus { job_id, cursor } => state.jobs.poll(&job_id, cursor).await,
            Request::JobCancel { job_id } => state.jobs.cancel(&job_id).await,
            other => dispatch(other, &state).await,
        };
        if let Err(e) = write_message(&mut writer, &resp, DEFAULT_MAX_FRAME).await {
            tracing::debug!(error = %e, "ipc write error");
            return;
        }
        if state
            .restart_requested
            .load(std::sync::atomic::Ordering::Acquire)
        {
            use tokio::io::AsyncWriteExt as _;
            let _ = writer.flush().await;
            let _ = state.shutdown_tx.send_replace(true);
            return;
        }
    }
}

#[allow(clippy::too_many_lines)]
async fn dispatch(req: Request, state: &DaemonState) -> Response {
    match req {
        Request::Ping => Response::Pong,
        Request::ListSites => {
            let router = state.router.read().await;
            let tld = router.config().tld().to_owned();
            let wordpress_sites = state.wordpress_sites.read().await;
            let laravel_sites = state.laravel_sites.read().await;
            let entries = router
                .iter()
                .map(|site| {
                    let name = site.name();
                    let is_wordpress = wordpress_sites.get(name).copied().unwrap_or(false);
                    let uses_front_controller = site.uses_front_controller(is_wordpress);
                    let (primary_domain, domains) = site_entry_domains(&router, name, &tld);
                    let apex_shadowed_by = router.apex_shadowed_by(name).map(str::to_owned);
                    let is_laravel = laravel_sites.get(name).copied().unwrap_or(false);
                    kaarrot_ipc::base::SiteEntry {
                        site: site.clone(),
                        is_wordpress,
                        primary_domain,
                        domains,
                        apex_shadowed_by,
                        uses_front_controller,
                        is_laravel,
                    }
                })
                .collect();
            Response::Sites { sites: entries }
        }
        Request::ListParked => Response::Parked {
            paths: state
                .config
                .lock()
                .await
                .parked
                .paths
                .iter()
                .cloned()
                .collect(),
        },
        Request::DaemonInfo => {
            let cfg = state.config.lock().await;
            Response::Info {
                dns_addr: state.dns_addr,
                tld: cfg.tld.as_str().to_owned(),
                ca_path: state.ca_path.clone(),
                ca_fingerprint: state.ca_fingerprint.to_hex(),
                http_port: state.http.bound,
                https_port: state.https.bound,
                fallback_http: cfg.ports.fallback_http,
                fallback_https: cfg.ports.fallback_https,
                dns_port: cfg.dns_port,
                lan_ip: state.lan_ip,
            }
        }
        Request::Park { .. }
        | Request::Link { .. }
        | Request::Unlink { .. }
        | Request::Unpark { .. }
        | Request::SetPhp { .. }
        | Request::SetSecure { .. }
        | Request::SetWebRoot { .. }
        | Request::SetWordpressAutoLogin { .. }
        | Request::SetFrontController { .. }
        | Request::AddDomain { .. }
        | Request::RemoveDomain { .. }
        | Request::SetPrimaryDomain { .. }
        | Request::ResetDomains { .. }
        | Request::RemoveProxy { .. }
        | Request::RemoveProxyRule { .. }
        | Request::AddRouteRule { .. }
        | Request::RemoveRouteRule { .. } => handle_mutation(req, state).await,
        Request::AddProxy { ref url, .. } | Request::AddProxyRule { ref url, .. } => {
            if is_self_forward(url, &[state.http.bound, state.https.bound]) {
                Response::Error {
                    code: ErrorCode::InvalidPath,
                    message: "proxy target points at kaarrot's own listening port (routing loop)"
                        .to_owned(),
                }
            } else {
                handle_mutation(req, state).await
            }
        }
        Request::ListProxies => list_proxies(state).await,
        Request::ListRoutes => list_routes(state).await,
        Request::ListGroups => {
            let cfg = state.config.lock().await;
            Response::Groups {
                order: cfg.groups.order.clone(),
                members: cfg.groups.members.clone(),
            }
        }
        Request::CreateGroup { .. }
        | Request::DeleteGroup { .. }
        | Request::SetGroupOrder { .. }
        | Request::SetSiteGroup { .. }
        | Request::RenameGroup { .. } => handle_group_mutation(req, state).await,
        Request::ListPhp => php_versions_response(state).await,
        Request::InstallPhp {
            version,
            confirm_legacy,
        } => install_php(version, confirm_legacy, state).await,
        Request::SetDefaultPhp { version } => set_default_php(version, state).await,
        Request::CheckPhpUpdates => {
            let dl = crate::base::php_install::ReqwestDownloader::new();
            crate::base::php_updates::poll_and_refresh(state, &dl, kaarrot_update::PHP_LISTING_PUBLIC_KEY)
                .await;
            php_versions_response(state).await
        }
        Request::UpdatePhp { version } => update_php(version, state).await,
        Request::AvailablePhp => available_php_response(state).await,
        Request::SetPhpSettings { settings } => set_php_settings(settings, state).await,
        Request::SetPhpVersionSettings { version, settings } => {
            set_php_version_settings(version, settings, state).await
        }
        Request::SetPhpDirectives {
            version,
            directives,
        } => set_php_directives(version, directives, state).await,
        Request::SetPhpPoolSettings { version, settings } => {
            set_php_pool_settings(version, settings, state).await
        }
        Request::AddPhpExtension {
            version,
            path,
            name,
            zend,
        } => add_php_extension(version, path, name, zend, state).await,
        Request::RemovePhpExtension { version, name } => {
            remove_php_extension(version, name, state).await
        }
        Request::ListPhpExtensions => list_php_extensions(state).await,
        Request::RestartPhp { version } => restart_php(version, state).await,
        Request::RestartAllPhp => restart_all_php(state).await,
        Request::UninstallPhp { version } => uninstall_php(version, state).await,
        Request::Status => Response::Status {
            report: Box::new(build_status_report(state).await),
        },
        Request::Diagnose => match to_doctor_report(&build_status_report(state).await) {
            Ok(report) => {
                let items = kaarrot_doctor::diagnose(
                    &report,
                    path_needs_setup(state),
                    &crate::base::services::local_override_files(&state.dirs),
                );
                match to_wire_diagnoses(&items) {
                    Ok(items) => Response::Diagnoses { items },
                    Err(e) => internal(e),
                }
            }
            Err(e) => internal(e),
        },
        Request::DoctorFix => run_doctor_fix(state).await,
        #[cfg(unix)]
        Request::RestartDaemon => {
            state
                .restart_requested
                .store(true, std::sync::atomic::Ordering::Release);
            Response::Ok
        }
        #[cfg(not(unix))]
        Request::RestartDaemon => Response::Error {
            code: ErrorCode::Internal,
            message: "daemon restart is not supported on this platform".into(),
        },
        Request::ListServices => crate::base::services::list_services(state).await,
        Request::AvailableServices => {
            let dl = crate::base::php_install::ReqwestDownloader::new();
            crate::base::services::available_services(state, &dl).await
        }
        Request::AvailableWordpressVersions => {
            let dl = crate::base::php_install::ReqwestDownloader::new();
            crate::base::wordpress_versions::available_versions(state, &dl).await
        }
        Request::MintWordpressLoginToken { site } => {
            crate::base::wordpress_login::mint_wordpress_login_token(&site, state).await
        }
        Request::WordpressAdminUsers { site } => {
            crate::base::wordpress_users::admin_users(&site, state).await
        }
        Request::InstallService { service, version } => {
            let dl = crate::base::php_install::ReqwestDownloader::new();
            crate::base::services::install_service(&service, &version, state, &dl).await
        }
        Request::UninstallService {
            service,
            version,
            purge,
        } => crate::base::services::uninstall_service(&service, &version, purge, state).await,
        Request::StartService { service } => crate::base::services::start_service(&service, state).await,
        Request::StopService { service } => crate::base::services::stop_service(&service, state).await,
        Request::RestartService { service } => {
            crate::base::services::restart_service(&service, state).await
        }
        Request::SetServicePort { service, port } => {
            crate::base::services::set_service_port(&service, port, state).await
        }
        Request::SetServiceOverrides { service, overrides } => {
            crate::base::services::set_service_overrides(&service, overrides, state).await
        }
        Request::ServiceOverrides { service } => {
            crate::base::services::service_overrides(&service, state).await
        }
        Request::ServiceLogs { service, lines } => {
            crate::base::services::service_logs(&service, lines, state)
        }
        Request::AddService {
            type_id,
            site,
            port,
            version,
            autostart,
        } => {
            let dl = crate::base::php_install::ReqwestDownloader::new();
            crate::base::services::add_service(
                &type_id,
                site.as_deref(),
                port,
                version.as_deref(),
                autostart,
                state,
                &dl,
            )
            .await
        }
        Request::RemoveService { service, purge } => {
            crate::base::services::remove_service(&service, purge, state).await
        }
        Request::SetServiceAutostart { service, enabled } => {
            crate::base::services::set_service_autostart(&service, enabled, state).await
        }
        Request::SetServiceSite { service, site } => {
            crate::base::services::set_service_site(&service, &site, state).await
        }
        Request::AddableServiceTypes => {
            let dl = crate::base::php_install::ReqwestDownloader::new();
            crate::base::services::addable_service_types(state, &dl).await
        }
        Request::CreateDatabase { service, name } => {
            crate::base::db_admin::create(&service, &name, state).await
        }
        Request::ListDatabases { service } => crate::base::db_admin::list(&service, state).await,
        Request::DropDatabase { service, name } => {
            crate::base::db_admin::drop(&service, &name, state).await
        }
        Request::BackupDatabase {
            service,
            name,
            path,
        } => crate::base::db_admin::backup(&service, &name, &path, state).await,
        Request::RestoreDatabase {
            service,
            name,
            path,
        } => crate::base::db_admin::restore(&service, &name, &path, state).await,
        Request::ChangeServiceVersion { service, version } => {
            let dl = crate::base::php_install::ReqwestDownloader::new();
            crate::base::services::change_service_version(&service, &version, state, &dl).await
        }
        Request::ListDumps { since_id } => crate::base::dump_server::list(state, since_id).await,
        Request::ClearDumps => crate::base::dump_server::clear(state).await,
        Request::DeleteDump { id } => crate::base::dump_server::delete(state, id).await,
        Request::SetDumpsEnabled { enabled } => {
            crate::base::dump_server::set_enabled(state, enabled).await
        }
        Request::SetDumpsPort { port } => crate::base::dump_server::set_port(state, port).await,
        Request::SetDumpFeature { feature, enabled } => {
            crate::base::dump_server::set_feature(state, feature, enabled).await
        }
        Request::SetDumpsPersist { persist } => {
            crate::base::dump_server::set_persist(state, persist).await
        }
        Request::DumpsStatus => crate::base::dump_server::status(state).await,
        Request::ListMails => match to_wire_mails(&state.mail_store.list().await) {
            Ok(mails) => Response::Mails { mails },
            Err(e) => internal(e),
        },
        Request::GetMail { id } => match state.mail_store.get(&id).await {
            Ok(Some(mail)) => match to_wire_mail(&mail) {
                Ok(mail) => Response::Mail {
                    mail: Box::new(mail),
                },
                Err(e) => internal(e),
            },
            Ok(None) => Response::Error {
                code: ErrorCode::NotFound,
                message: format!("no captured mail with id {id}"),
            },
            Err(e) => internal(format!("mail read failed: {e}")),
        },
        Request::ClearMails => match state.mail_store.clear().await {
            Ok(()) => Response::Ok,
            Err(e) => internal(format!("mail clear failed: {e}")),
        },
        Request::DeleteMails { ids } => match state.mail_store.delete_many(&ids).await {
            Ok(_removed) => Response::Ok,
            Err(e) => internal(format!("mail delete failed: {e}")),
        },
        Request::MarkMailsRead { ids } => match state.mail_store.mark_read(&ids).await {
            Ok(()) => Response::Ok,
            Err(e) => internal(format!("mail mark-read failed: {e}")),
        },
        Request::SetMailPort { port } => set_mail_port(port, state).await,
        Request::SetFallbackPorts { http, https } => set_fallback_ports(http, https, state).await,
        Request::SetDnsPort { port } => set_dns_port(port, state).await,
        Request::SetMailEnabled { enabled } => set_mail_enabled(enabled, state).await,
        Request::SetSymlinkProtection { enabled } => set_symlink_protection(enabled, state).await,
        Request::SetMcpEnabled { enabled } => set_mcp_enabled(enabled, state).await,
        Request::SetLanEnabled { enabled } => set_lan_enabled(enabled, state).await,
        Request::MintRemoteSetupCode => mint_remote_setup_code(state).await,
        Request::TrustBrowsers { uninstall } => trust_browsers(uninstall, state).await,
        Request::ListTools => Response::Tools {
            tools: list_tools_with_external(state).await,
        },
        Request::InstallTool { tool } => install_tool(&tool, state).await,
        Request::UninstallTool { tool } => uninstall_tool(&tool, state).await,
        Request::CheckUpdate { channel } => {
            let dl = crate::base::php_install::ReqwestDownloader::new();
            crate::base::self_update::check_update(channel, state, &dl, kaarrot_update::UPDATE_PUBLIC_KEY)
                .await
        }
        Request::CachedUpdateStatus => crate::base::self_update::cached_update_status(state).await,
        Request::SetUpdateChannel { channel } => {
            crate::base::self_update::set_update_channel(channel, state).await
        }
        Request::StageUpdate { channel } => {
            let dl = crate::base::php_install::ReqwestDownloader::new();
            crate::base::self_update::stage_update(channel, state, &dl, kaarrot_update::UPDATE_PUBLIC_KEY)
                .await
        }
        Request::StartQuickTunnel { site } => crate::base::tunnel::start_quick_tunnel(&site, state).await,
        Request::StopTunnel { site } => crate::base::tunnel::stop_tunnel(&site, state).await,
        Request::TunnelStatus => crate::base::tunnel::tunnel_status(state).await,
        Request::CreateNamedTunnel { name } => crate::base::tunnel::named::create(&name, state).await,
        Request::ListNamedTunnels => crate::base::tunnel::named::list(state).await,
        Request::RouteTunnelDns { tunnel, hostname } => {
            crate::base::tunnel::named::route_dns(&tunnel, &hostname, state).await
        }
        Request::SetSiteTunnel { site, hostname } => {
            crate::base::tunnel::named::set_site_hostname(&site, hostname.as_deref(), state).await
        }
        Request::StartNamedTunnel => crate::base::tunnel::named::start(state).await,
        Request::StopNamedTunnel => crate::base::tunnel::named::stop(state).await,
        Request::DeleteNamedTunnel { name } => crate::base::tunnel::named::delete(&name, state).await,
        _ => Response::Error {
            code: ErrorCode::Internal,
            message: "unsupported request".into(),
        },
    }
}

fn site_entry_domains(
    router: &kaarrot_core::domain::SiteRouter,
    name: &str,
    tld: &str,
) -> (Option<String>, Vec<String>) {
    let apex = kaarrot_core::domain::Domain::apex(name);
    let effective = router.effective_domains(name).unwrap_or(&[]);
    let primary = router.primary_domain(name);

    let is_default =
        effective.len() == 1 && effective.first() == Some(&apex) && primary == Some(&apex);
    if is_default {
        return (None, Vec::new());
    }

    let domains = effective.iter().map(|d| d.to_fqdn(tld)).collect();
    let primary_domain = match primary {
        Some(p) if *p != apex => Some(p.to_fqdn(tld)),
        _ => None,
    };
    (primary_domain, domains)
}

fn installed_versions(state: &DaemonState) -> Vec<kaarrot_core::domain::PhpVersion> {
    let mut installed: Vec<kaarrot_core::domain::PhpVersion> = Vec::new();
    if let Ok(bundled) = kaarrot_php::base::discover_bundled(&state.dirs) {
        installed.extend(bundled.into_iter().map(|(v, _)| v));
    }
    installed.sort_unstable();
    installed.dedup();
    installed
}

async fn php_versions_response(state: &DaemonState) -> Response {
    let (default, settings, version_settings, directives, pool) = {
        let cfg = state.config.lock().await;
        (
            cfg.php.default,
            cfg.php.settings.clone(),
            cfg.php.version_settings.clone(),
            cfg.php.directives.clone(),
            cfg.php.pool.clone(),
        )
    };
    Response::PhpVersions {
        installed: installed_versions(state),
        default,
        updates: crate::base::php_updates::cached_updates(state).await,
        settings,
        version_settings: Box::new(version_settings),
        directives: Box::new(directives),
        pool: Box::new(pool),
    }
}

async fn available_php_response(state: &DaemonState) -> Response {
    let dl = crate::base::php_install::ReqwestDownloader::new();
    available_php_with(state, &dl, kaarrot_update::PHP_LISTING_PUBLIC_KEY).await
}

async fn available_php_with(
    state: &DaemonState,
    dl: &dyn kaarrot_php::base::Downloader,
    public_key: &str,
) -> Response {
    let (os, arch) = match kaarrot_php::base::current_os_arch() {
        Ok(p) => p,
        Err(e) => {
            return Response::Error {
                code: php_error_code(&e),
                message: e.to_string(),
            }
        }
    };
    let listing =
        match crate::base::php_install::fetch_verified_listing(dl, public_key, kaarrot_php::base::Channel::Stable)
            .await
        {
            Ok(body) => body,
            Err(e) => return internal(format!("couldn't load the PHP listing: {e}")),
        };
    let legacy =
        crate::base::php_install::fetch_verified_listing(dl, public_key, kaarrot_php::base::Channel::Legacy)
            .await
            .ok()
            .map(|body| kaarrot_php::base::available_minors(&body, os, arch, kaarrot_php::base::Channel::Legacy))
            .unwrap_or_default();
    Response::AvailablePhp {
        available: kaarrot_php::base::available_minors(&listing, os, arch, kaarrot_php::base::Channel::Stable),
        installed: installed_versions(state),
        legacy,
    }
}

fn path_needs_setup(state: &DaemonState) -> Option<bool> {
    #[cfg(not(unix))]
    {
        let _ = state;
        None
    }
    #[cfg(unix)]
    {
        use kaarrot_platform::pure::shell_profile::{self, rc_relpaths, HostOs, Shell};

        let any_tool = crate::base::tools::list_status(&state.dirs)
            .iter()
            .any(|t| t.installed);
        if !any_tool {
            return Some(false);
        }
        let home = std::env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .map(std::path::PathBuf::from)?;
        let os = if cfg!(target_os = "macos") {
            HostOs::MacOs
        } else {
            HostOs::Linux
        };
        let present = [Shell::Zsh, Shell::Bash, Shell::Fish, Shell::Posix]
            .into_iter()
            .flat_map(|s| rc_relpaths(s, os))
            .any(|rel| {
                std::fs::read_to_string(home.join(rel))
                    .is_ok_and(|c| shell_profile::contains_block(&c))
            });
        Some(!present)
    }
}

async fn collect_rss_by_pid(
    metrics: kaarrot_platform::ActiveSystemMetrics,
    pids: Vec<u32>,
) -> std::collections::HashMap<u32, u64> {
    use kaarrot_platform::SystemMetrics;
    tokio::task::spawn_blocking(move || {
        let mut out = std::collections::HashMap::new();
        for pid in pids {
            if let Some(rss) = metrics.rss_bytes(pid) {
                out.insert(pid, rss);
            }
        }
        out
    })
    .await
    .unwrap_or_default()
}

fn domain_shadows(
    cfg: &kaarrot_config::Config,
    sites: Vec<kaarrot_core::domain::Site>,
) -> Vec<kaarrot_ipc::base::DomainShadow> {
    let mut out: Vec<kaarrot_ipc::base::DomainShadow> = Vec::new();
    for collision in crate::base::site_domains::collisions(cfg, sites) {
        for loser in collision.losers {
            let entry = kaarrot_ipc::base::DomainShadow {
                site: loser,
                shadowed_by: collision.winner.clone(),
            };
            if !out.contains(&entry) {
                out.push(entry);
            }
        }
    }
    out
}

#[allow(clippy::too_many_lines)]
async fn build_status_report(state: &DaemonState) -> kaarrot_ipc::base::StatusReport {
    use kaarrot_platform::SystemMetrics;

    let (
        sites,
        tld,
        default_php,
        mail_enabled,
        mail_port,
        symlink_protection,
        mcp_enabled,
        lan_enabled,
        shadows,
    ) = {
        let cfg = state.config.lock().await;
        let router = state.router.read().await;
        let mut counts = kaarrot_ipc::base::SiteCounts::default();
        for s in router.iter() {
            match s.kind() {
                kaarrot_core::domain::SiteKind::Parked => counts.parked += 1,
                kaarrot_core::domain::SiteKind::Linked => counts.linked += 1,
            }
            if s.secure() {
                counts.secured += 1;
            }
        }
        let site_snapshot: Vec<kaarrot_core::domain::Site> = router.iter().cloned().collect();
        let shadows = domain_shadows(&cfg, site_snapshot);
        (
            counts,
            cfg.tld.as_str().to_owned(),
            cfg.php.default,
            cfg.mail.enabled,
            cfg.mail.port,
            cfg.symlink_protection,
            cfg.mcp_enabled,
            cfg.lan_enabled,
            shadows,
        )
    };

    let (lan_ip, lan_setup_bound) = if lan_enabled {
        let bound = state
            .lan_setup_bound
            .load(std::sync::atomic::Ordering::Relaxed);
        (state.lan_ip, Some(bound))
    } else {
        (None, None)
    };

    let snapshots = {
        let mut mgr = state.php_manager.lock().await;
        mgr.snapshots()
    };

    let installed = installed_versions(state);
    let updates = crate::base::php_updates::cached_updates(state).await;

    let metrics = kaarrot_platform::ActiveSystemMetrics::new();

    let daemon_pid = std::process::id();
    let pids: Vec<u32> = installed
        .iter()
        .filter_map(|v| {
            snapshots
                .iter()
                .find(|s| s.version == *v)
                .and_then(|s| s.pid)
        })
        .chain(std::iter::once(daemon_pid))
        .collect();
    let rss_by_pid = collect_rss_by_pid(metrics, pids).await;

    let php: Vec<kaarrot_ipc::base::PhpPoolStatus> = installed
        .iter()
        .map(|v| {
            let snap = snapshots.iter().find(|s| s.version == *v);
            let (run_state, pid, listen) = match snap {
                Some(s) => (
                    map_pool_state(s.state),
                    s.pid,
                    s.listen.as_ref().map(ToString::to_string),
                ),
                None => (kaarrot_ipc::base::PoolRunState::Stopped, None, None),
            };
            kaarrot_ipc::base::PhpPoolStatus {
                version: *v,
                installed_patch: crate::base::php_install::installed_patch(&state.dirs, *v),
                state: run_state,
                pid,
                listen,
                rss_bytes: pid.and_then(|p| rss_by_pid.get(&p).copied()),
                update_available: updates
                    .iter()
                    .find(|u| u.version == *v)
                    .map(|u| u.latest.clone()),
            }
        })
        .collect();

    let fp = state.ca_fingerprint;
    let ca_path = state.ca_path.clone();
    let trusted_system = tokio::task::spawn_blocking(move || {
        use kaarrot_platform::TrustStore;
        kaarrot_platform::ActiveTrustStore::new()
            .is_trusted(&ca_path, &fp)
            .ok()
    })
    .await
    .ok()
    .flatten();

    let browser_fp = state.ca_fingerprint;
    let browser_trust = tokio::task::spawn_blocking(move || {
        use kaarrot_platform::TrustStore;
        kaarrot_platform::ActiveTrustStore::new()
            .browser_ca_trust(&browser_fp)
            .ok()
            .map(map_browser_trust)
    })
    .await
    .ok()
    .flatten();

    let tld_probe = tld.clone();
    let dns_addr = state.dns_addr;
    let resolver_installed = tokio::task::spawn_blocking(move || {
        use kaarrot_platform::ResolverInstaller;
        kaarrot_platform::ActiveResolverInstaller::new()
            .is_installed(&tld_probe, dns_addr)
            .ok()
    })
    .await
    .ok()
    .flatten();

    let (port_redirect, foreign_web_listener, port_redirect_targets, lan_redirect_targets) =
        tokio::task::spawn_blocking(|| {
            use kaarrot_platform::PortRedirector;
            let r = kaarrot_platform::ActivePortRedirector::new();
            (
                r.is_active(),
                r.foreign_web_listener(),
                r.redirect_targets().map(redirect_targets_to_wire),
                r.lan_redirect_targets().map(redirect_targets_to_wire),
            )
        })
        .await
        .unwrap_or((None, None, None, None));

    let backup_tld = tld.clone();
    let resolver_backup = tokio::task::spawn_blocking(move || latest_resolver_backup(&backup_tld))
        .await
        .ok()
        .flatten();

    let load_avg = metrics
        .load_average()
        .map(|[a, b, c]| [load_to_centi(a), load_to_centi(b), load_to_centi(c)]);

    let (mail_count, mail_unread) = state.mail_store.counts().await;
    let shared_sites = crate::base::tunnel::shared_site_count(state).await;

    kaarrot_ipc::base::StatusReport {
        daemon_pid: std::process::id(),
        uptime_secs: state.started_at.elapsed().as_secs(),
        daemon_rss_bytes: rss_by_pid.get(&daemon_pid).copied(),
        tld,
        http: state.http,
        https: state.https,
        dns_addr: state.dns_addr,
        ca: kaarrot_ipc::base::CaStatus {
            path: state.ca_path.clone(),
            fingerprint: state.ca_fingerprint.to_hex(),
            trusted_system,
            php_trusts_ca: php_trusts_ca(state).await,
            browser_trust,
        },
        resolver_installed,
        port_redirect,
        foreign_web_listener,
        port_redirect_targets,
        lan_redirect_targets,
        resolver_backup,
        default_php,
        php,
        sites,
        load_avg,
        daemon_version: env!("CARGO_PKG_VERSION").to_string(),
        services: crate::base::services::service_statuses(state).await,
        mail: Some(kaarrot_ipc::base::MailStatus {
            enabled: mail_enabled,
            port: mail_port,
            listening: state.mail.listening,
            count: mail_count,
            unread: mail_unread,
        }),
        web_unbound: state.web_unbound,
        dns_unbound: state.dns_unbound,
        boot_id: Some(state.boot_id),
        shared_sites,
        symlink_protection,
        shadows,
        mcp_enabled,
        lan_enabled,
        lan_ip,
        lan_setup_bound,
    }
}

fn redirect_targets_to_wire((http, https): (u16, u16)) -> kaarrot_ipc::base::PortRedirectTargets {
    kaarrot_ipc::base::PortRedirectTargets { http, https }
}

#[cfg(target_os = "macos")]
fn latest_resolver_backup(tld: &str) -> Option<String> {
    use kaarrot_platform::pure::resolver_file;
    const MAX_AGE_SECS: u64 = 7 * 24 * 60 * 60;

    let dir = resolver_file::macos_backup_dir();
    let names: Vec<String> = std::fs::read_dir(&dir)
        .ok()?
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    let latest = resolver_file::latest_backup(&names, tld)?;
    let secs = resolver_file::parse_backup_secs(latest, tld)?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    (now.saturating_sub(secs) <= MAX_AGE_SECS)
        .then(|| dir.join(latest).to_string_lossy().into_owned())
}

#[cfg(not(target_os = "macos"))]
#[allow(clippy::missing_const_for_fn)]
fn latest_resolver_backup(_tld: &str) -> Option<String> {
    None
}

fn map_pool_state(s: kaarrot_php::base::PoolRunState) -> kaarrot_ipc::base::PoolRunState {
    match s {
        kaarrot_php::base::PoolRunState::Running => kaarrot_ipc::base::PoolRunState::Running,
        kaarrot_php::base::PoolRunState::Failed => kaarrot_ipc::base::PoolRunState::Failed,
    }
}

#[allow(clippy::cast_sign_loss, clippy::cast_possible_truncation)]
fn load_to_centi(x: f64) -> u32 {
    let v = (x * 100.0).round();
    if v <= 0.0 {
        0
    } else if v >= f64::from(u32::MAX) {
        u32::MAX
    } else {
        v as u32
    }
}

async fn run_doctor_fix(state: &DaemonState) -> Response {
    let report = match to_doctor_report(&build_status_report(state).await) {
        Ok(r) => r,
        Err(e) => return internal(e),
    };
    let mut performed: Vec<kaarrot_ipc::base::FixResult> = Vec::new();

    for action in kaarrot_doctor::plan_auto_fixes(&report) {
        match action {
            kaarrot_doctor::FixAction::RestartFpm(v) => {
                let outcome = {
                    let mut mgr = state.php_manager.lock().await;
                    mgr.restart(v).await
                };
                performed.push(match outcome {
                    Ok(_) => kaarrot_ipc::base::FixResult {
                        code: kaarrot_ipc::base::DiagnosisCode::FpmPoolFailed,
                        ok: true,
                        message: format!("restarted PHP {v} FPM pool"),
                    },
                    Err(e) => kaarrot_ipc::base::FixResult {
                        code: kaarrot_ipc::base::DiagnosisCode::FpmPoolFailed,
                        ok: false,
                        message: format!("failed to restart PHP {v}: {e}"),
                    },
                });
            }
            kaarrot_doctor::FixAction::RebuildPhpCaBundle => {
                let rebuilt = rebuild_php_ca_bundle(state).await;
                performed.push(kaarrot_ipc::base::FixResult {
                    code: kaarrot_ipc::base::DiagnosisCode::PhpCaNotTrusted,
                    ok: rebuilt,
                    message: if rebuilt {
                        "rebuilt the PHP CA bundle".to_owned()
                    } else {
                        "could not rebuild the PHP CA bundle; see the daemon logs for details"
                            .to_owned()
                    },
                });
            }
            other => {
                tracing::warn!(?other, "unhandled doctor auto-fix action");
            }
        }
    }

    let after = match to_doctor_report(&build_status_report(state).await) {
        Ok(r) => r,
        Err(e) => return internal(e),
    };
    let remaining: Vec<kaarrot_doctor::Diagnosis> = kaarrot_doctor::diagnose(
        &after,
        path_needs_setup(state),
        &crate::base::services::local_override_files(&state.dirs),
    )
    .into_iter()
    .filter(|d| {
        matches!(
            d.severity,
            kaarrot_doctor::Severity::Warn | kaarrot_doctor::Severity::Fail
        )
    })
    .collect();
    let manual = match to_wire_diagnoses(&remaining) {
        Ok(items) => items,
        Err(e) => return internal(e),
    };

    Response::DoctorFix {
        report: kaarrot_ipc::base::FixReport { performed, manual },
    }
}

#[allow(clippy::too_many_lines)]
async fn update_php(version: Option<kaarrot_core::domain::PhpVersion>, state: &DaemonState) -> Response {
    let dl = crate::base::php_install::ReqwestDownloader::new();
    let (os, arch) = match kaarrot_php::base::current_os_arch() {
        Ok(p) => p,
        Err(e) => {
            return Response::Error {
                code: php_error_code(&e),
                message: e.to_string(),
            }
        }
    };
    let targets: Vec<kaarrot_core::domain::PhpVersion> = match version {
        Some(v) => {
            if crate::base::php_install::installed_patch(&state.dirs, v).is_none() {
                return Response::Error {
                    code: ErrorCode::NotFound,
                    message: format!("PHP {v} is not installed - run `kaarrot install php {v}`"),
                };
            }
            vec![v]
        }
        None => crate::base::php_updates::installed_minors(state),
    };
    let key = kaarrot_update::PHP_LISTING_PUBLIC_KEY;
    let has_stable = targets.iter().any(|v| !v.is_legacy());
    let has_legacy = targets.iter().any(|v| v.is_legacy());
    let stable = if has_stable {
        match crate::base::php_install::fetch_verified_listing(&dl, key, kaarrot_php::base::Channel::Stable).await
        {
            Ok(body) => Some(body),
            Err(e) => return internal(format!("listing fetch/verify failed: {e}")),
        }
    } else {
        None
    };
    let legacy = if has_legacy {
        crate::base::php_install::fetch_verified_listing(&dl, key, kaarrot_php::base::Channel::Legacy)
            .await
            .ok()
    } else {
        None
    };
    let _guard = state.php_mutate.lock().await;
    let mut updated: Vec<kaarrot_core::domain::PhpVersion> = Vec::new();
    let mut pending_error: Option<kaarrot_php::base::PhpError> = None;
    for minor in targets {
        let Some(installed) = crate::base::php_install::installed_patch(&state.dirs, minor) else {
            continue;
        };
        let installed_rev = crate::base::php_install::installed_revision(&state.dirs, minor);
        let channel = kaarrot_php::base::Channel::of(minor);
        let listing = match channel {
            kaarrot_php::base::Channel::Stable => stable.as_deref().unwrap_or_default(),
            kaarrot_php::base::Channel::Legacy => match legacy.as_deref() {
                Some(body) => body,
                None if version.is_some() => {
                    return internal(
                        "couldn't load the legacy PHP listing; try again later".to_owned(),
                    )
                }
                None => continue,
            },
        };
        let artifact = match kaarrot_php::base::resolve_from_listing(listing, minor, os, arch, channel) {
            Ok(a) => a,
            Err(kaarrot_php::base::PhpError::VersionUnavailable { .. }) if version.is_none() => continue,
            Err(e) => {
                pending_error = Some(e);
                break;
            }
        };
        if kaarrot_php::base::is_newer_build(
            &installed,
            installed_rev,
            &artifact.full_version,
            artifact.revision,
        ) {
            if let Err(e) = crate::base::php_install::install(
                minor,
                &state.dirs,
                &dl,
                kaarrot_update::PHP_LISTING_PUBLIC_KEY,
                None,
            )
            .await
            {
                tracing::error!(version = %minor, error = %e, "PHP update failed");
                pending_error = Some(e);
                break;
            }
            tracing::info!(version = %minor, from = %installed, to = %artifact.full_version, "updated PHP");
            updated.push(minor);
        }
    }
    restart_updated_pools(state, &updated).await;
    crate::base::php_updates::poll_and_refresh(state, &dl, kaarrot_update::PHP_LISTING_PUBLIC_KEY).await;
    if let Some(e) = pending_error {
        return Response::Error {
            code: php_error_code(&e),
            message: e.to_string(),
        };
    }
    php_versions_response(state).await
}

async fn restart_updated_pools(state: &DaemonState, updated: &[kaarrot_core::domain::PhpVersion]) {
    if updated.is_empty() {
        return;
    }
    let mut mgr = state.php_manager.lock().await;
    let active: std::collections::HashSet<kaarrot_core::domain::PhpVersion> =
        mgr.snapshots().into_iter().map(|s| s.version).collect();
    for minor in pools_needing_restart(&active, updated) {
        match mgr.restart(minor).await {
            Ok(_) => tracing::info!(version = %minor, "restarted FPM pool after PHP update"),
            Err(e) => {
                tracing::warn!(version = %minor, error = %e, "failed to restart FPM pool after PHP update");
            }
        }
    }
}

fn pools_needing_restart(
    active: &std::collections::HashSet<kaarrot_core::domain::PhpVersion>,
    updated: &[kaarrot_core::domain::PhpVersion],
) -> Vec<kaarrot_core::domain::PhpVersion> {
    updated
        .iter()
        .copied()
        .filter(|m| active.contains(m))
        .collect()
}

fn legacy_install_gate(version: kaarrot_core::domain::PhpVersion, confirm_legacy: bool) -> Option<Response> {
    if version.is_legacy() && !confirm_legacy {
        return Some(Response::Error {
            code: ErrorCode::LegacyRestricted,
            message: format!(
                "PHP {version} is an out-of-support legacy version. Re-run with explicit \
                 confirmation (CLI `--legacy`, or tick the confirmation box in the GUI). \
                 Legacy versions get no security support, no code coverage (phpcover), and \
                 no kaarrot-dumps, and cannot be set as the default."
            ),
        });
    }
    None
}

async fn install_php(
    version: kaarrot_core::domain::PhpVersion,
    confirm_legacy: bool,
    state: &DaemonState,
) -> Response {
    if let Some(rejection) = legacy_install_gate(version, confirm_legacy) {
        return rejection;
    }
    let dl = crate::base::php_install::ReqwestDownloader::new();
    let _guard = state.php_mutate.lock().await;
    match crate::base::php_install::install(
        version,
        &state.dirs,
        &dl,
        kaarrot_update::PHP_LISTING_PUBLIC_KEY,
        None,
    )
    .await
    {
        Ok(()) => {
            finalize_php_install(version, state).await;
            Response::Ok
        }
        Err(e) => {
            tracing::error!(%version, error = %e, "PHP install failed");
            Response::Error {
                code: php_error_code(&e),
                message: e.to_string(),
            }
        }
    }
}

async fn finalize_php_install(version: kaarrot_core::domain::PhpVersion, state: &DaemonState) {
    refresh_php_binaries(state).await;
    adopt_default_if_unset(version, state).await;
    refresh_pcov_and_shims(state).await;
}

pub(crate) async fn install_php_streamed(
    version: kaarrot_core::domain::PhpVersion,
    confirm_legacy: bool,
    state: Arc<DaemonState>,
) -> Response {
    if let Some(rejection) = legacy_install_gate(version, confirm_legacy) {
        return rejection;
    }
    let (job_id, mut cancel) = state.jobs.create().await;
    let id = job_id.clone();
    tokio::spawn(async move {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        let drain = {
            let state = state.clone();
            let id = id.clone();
            tokio::spawn(async move {
                while let Some(line) = rx.recv().await {
                    state.jobs.push_log(&id, line).await;
                }
            })
        };

        state
            .jobs
            .set_phase(&id, format!("Installing PHP {version}"))
            .await;
        let dl = crate::base::php_install::ReqwestDownloader::new();
        let guard = tokio::select! {
            g = state.php_mutate.lock() => g,
            _ = cancel.changed() => {
                drop(tx);
                let _ = drain.await;
                state
                    .jobs
                    .finish(&id, kaarrot_ipc::base::JobState::Cancelled, None)
                    .await;
                return;
            }
        };
        let result = tokio::select! {
            r = crate::base::php_install::install(version, &state.dirs, &dl, kaarrot_update::PHP_LISTING_PUBLIC_KEY, Some(&tx)) => Some(r),
            _ = cancel.changed() => None,
        };

        match result {
            Some(Ok(())) => {
                finalize_php_install(version, &state).await;
                drop(guard);
                drop(tx);
                let _ = drain.await;
                state
                    .jobs
                    .finish(&id, kaarrot_ipc::base::JobState::Succeeded, None)
                    .await;
            }
            Some(Err(e)) => {
                drop(guard);
                drop(tx);
                let _ = drain.await;
                tracing::error!(%version, error = %e, "PHP install failed");
                state
                    .jobs
                    .finish(&id, kaarrot_ipc::base::JobState::Failed, Some(e.to_string()))
                    .await;
            }
            None => {
                drop(guard);
                drop(tx);
                let _ = drain.await;
                state
                    .jobs
                    .finish(&id, kaarrot_ipc::base::JobState::Cancelled, None)
                    .await;
            }
        }
    });
    Response::JobStarted { job_id }
}

async fn adopt_default_if_unset(version: kaarrot_core::domain::PhpVersion, state: &DaemonState) {
    if version.is_legacy() {
        return;
    }
    let mut cfg_guard = state.config.lock().await;
    if crate::base::php_install::cli_binary_path(&state.dirs, cfg_guard.php.default).exists() {
        return;
    }
    let mut new = cfg_guard.clone();
    new.php.default = version;
    if let Some(kaarrot_bin) = kaarrot_sibling() {
        if let Err(e) = crate::base::php_install::set_default_shim(&state.dirs, &kaarrot_bin) {
            tracing::warn!(error = %e, "auto-default shim update failed");
        }
    } else {
        tracing::warn!("cannot locate the `kaarrot` binary; skipping php shim update");
    }
    if let Err(e) = new.save(&state.config_path) {
        tracing::warn!(error = %e, "auto-default config save failed");
        return;
    }
    *cfg_guard = new;
    tracing::info!(version = %version, "adopted first installed PHP as the default");
}

async fn refresh_php_binaries(state: &DaemonState) {
    let binaries: std::collections::BTreeMap<kaarrot_core::domain::PhpVersion, std::path::PathBuf> =
        match kaarrot_php::base::discover_bundled(&state.dirs) {
            Ok(b) => b.into_iter().collect(),
            Err(e) => {
                tracing::warn!(error = %e, "bundled PHP re-discovery failed after install");
                return;
            }
        };
    state.php_manager.lock().await.set_binaries(binaries);
}

fn kaarrot_sibling() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    Some(exe.parent()?.join("kaarrot"))
}

async fn reconcile_shims_for(state: &DaemonState) {
    let Some(kaarrot_bin) = kaarrot_sibling() else {
        tracing::warn!("cannot locate the `kaarrot` binary; skipping PHP-shim reconcile");
        return;
    };
    let _guard = state.shim_reconcile.lock().await;
    if let Err(e) = crate::base::php_install::reconcile_shims(&state.dirs, &kaarrot_bin) {
        tracing::warn!(error = %e, "PHP-shim reconcile failed");
    }
}

async fn rebuild_php_ca_bundle(state: &DaemonState) -> bool {
    let dirs = state.dirs.clone();
    let ca_path = state.ca_path.clone();
    tokio::task::spawn_blocking(move || {
        use kaarrot_platform::TrustStore;
        let Ok(ca_pem) = std::fs::read_to_string(&ca_path) else {
            return false;
        };
        let roots = kaarrot_platform::ActiveTrustStore
            .system_root_bundle()
            .ok()
            .flatten();
        crate::base::startup::build_php_ca_bundle(&dirs, &ca_pem, roots.as_deref()).is_some()
    })
    .await
    .unwrap_or(false)
}

fn map_browser_trust(t: kaarrot_platform::BrowserCaTrust) -> kaarrot_ipc::base::BrowserTrust {
    match t {
        kaarrot_platform::BrowserCaTrust::Trusted => kaarrot_ipc::base::BrowserTrust::Trusted,
        kaarrot_platform::BrowserCaTrust::Untrusted => kaarrot_ipc::base::BrowserTrust::Untrusted,
        kaarrot_platform::BrowserCaTrust::ToolMissing => kaarrot_ipc::base::BrowserTrust::ToolMissing,
    }
}

async fn trust_browsers(uninstall: bool, state: &DaemonState) -> Response {
    let ca_path = state.ca_path.clone();
    let joined = tokio::task::spawn_blocking(move || {
        use kaarrot_platform::TrustStore;
        let ts = kaarrot_platform::ActiveTrustStore::new();
        if uninstall {
            ts.uninstall_firefox_nss()
        } else {
            ts.install_firefox_nss(&ca_path)
        }
    })
    .await;

    match joined {
        Ok(Ok(o)) => Response::BrowserTrust {
            attempted: o.profiles_attempted,
            succeeded: o.profiles_succeeded,
            certutil_missing: o.certutil_missing,
        },
        Ok(Err(e)) => Response::Error {
            code: kaarrot_ipc::base::ErrorCode::Internal,
            message: format!("browser NSS trust failed: {e}"),
        },
        Err(e) => Response::Error {
            code: kaarrot_ipc::base::ErrorCode::Internal,
            message: format!("browser NSS trust task panicked: {e}"),
        },
    }
}

async fn php_trusts_ca(state: &DaemonState) -> Option<bool> {
    let bundle = state.php_ca_bundle.clone()?;
    let ca_path = state.ca_path.clone();
    tokio::task::spawn_blocking(move || {
        match (
            std::fs::read_to_string(&ca_path),
            std::fs::read_to_string(&bundle),
        ) {
            (Ok(ca), Ok(b)) => bundle_contains_ca(&ca, &b),
            _ => false,
        }
    })
    .await
    .ok()
}

fn bundle_contains_ca(ca_pem: &str, bundle_pem: &str) -> bool {
    let ca = ca_pem.trim();
    !ca.is_empty() && bundle_pem.contains(ca)
}

pub(crate) async fn write_cli_ini_now(state: &DaemonState) {
    let (settings, extensions, version_settings, directives) = {
        let cfg = state.config.lock().await;
        (
            cfg.php.settings.clone(),
            cfg.php.extensions.clone(),
            cfg.php.version_settings.clone(),
            cfg.php.directives.clone(),
        )
    };
    if let Err(e) = crate::base::php_install::write_cli_ini(
        &state.dirs,
        &settings,
        state.php_ca_bundle.as_deref(),
        &extensions,
        &version_settings,
        &directives,
    ) {
        tracing::warn!(error = %e, "failed to write CLI php.ini");
    }
}

async fn reconcile_shims_now(state: &DaemonState) {
    reconcile_shims_for(state).await;
}

pub(crate) async fn reconcile_tool_shims_now(state: &DaemonState) {
    let Some(kaarrot_bin) = kaarrot_sibling() else {
        tracing::warn!("cannot locate the `kaarrot` binary; skipping tool-shim reconcile");
        return;
    };
    let _guard = state.shim_reconcile.lock().await;
    if let Err(e) = crate::base::tools::reconcile_tool_shims(&state.dirs, &kaarrot_bin) {
        tracing::warn!(error = %e, "tool-shim reconcile failed");
    }
}

async fn list_tools_with_external(state: &DaemonState) -> Vec<kaarrot_ipc::base::ToolStatus> {
    let mut tools = crate::base::tools::list_status(&state.dirs);
    let taggable = |t: &kaarrot_ipc::base::ToolStatus| {
        !t.installed
            && crate::base::tools::Tool::parse(&t.id).is_some_and(crate::base::tools::Tool::accepts_external)
    };
    if !tools.iter().any(taggable) {
        return tools;
    }
    let Some(dirs) = crate::base::tools::external::resolve_user_path().await else {
        return tools;
    };
    let data_bin = crate::base::tools::bin_dir(&state.dirs);
    let data_root = &state.dirs.data;
    for t in &mut tools {
        if !taggable(t) {
            continue;
        }
        if let Some(tool) = crate::base::tools::Tool::parse(&t.id) {
            let found = crate::base::tools::external::external_tool(&dirs, tool, &data_bin, data_root);
            t.external = found.is_some();
            t.external_path = found.map(|p| p.display().to_string());
        }
    }
    tools
}

async fn install_tool(tool: &str, state: &DaemonState) -> Response {
    let Some(t) = crate::base::tools::Tool::parse(tool) else {
        return Response::Error {
            code: ErrorCode::NotFound,
            message: format!("unknown tool {tool:?}"),
        };
    };
    let dl = crate::base::php_install::ReqwestDownloader::new();
    let _mutate = state.tool_mutate.lock().await;
    match crate::base::tools::install(t, &state.dirs, &dl, None).await {
        Ok(()) => {
            reconcile_tool_shims_now(state).await;
            Response::Ok
        }
        Err(e) => Response::Error {
            code: tool_error_code(&e),
            message: e.to_string(),
        },
    }
}

pub(crate) async fn install_tool_streamed(tool: String, state: Arc<DaemonState>) -> Response {
    let Some(t) = crate::base::tools::Tool::parse(&tool) else {
        return Response::Error {
            code: ErrorCode::NotFound,
            message: format!("unknown tool {tool:?}"),
        };
    };
    let (job_id, mut cancel) = state.jobs.create().await;
    let id = job_id.clone();
    tokio::spawn(async move {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        let drain = {
            let state = state.clone();
            let id = id.clone();
            tokio::spawn(async move {
                while let Some(line) = rx.recv().await {
                    state.jobs.push_log(&id, line).await;
                }
            })
        };

        state
            .jobs
            .set_phase(&id, format!("Installing {}", t.display_name()))
            .await;
        let dl = crate::base::php_install::ReqwestDownloader::new();
        let guard = state.tool_mutate.lock().await;
        let result = tokio::select! {
            r = crate::base::tools::install(t, &state.dirs, &dl, Some(&tx)) => Some(r),
            _ = cancel.changed() => None,
        };
        drop(guard);
        drop(tx);
        let _ = drain.await;

        match result {
            Some(Ok(())) => {
                reconcile_tool_shims_now(&state).await;
                state
                    .jobs
                    .finish(&id, kaarrot_ipc::base::JobState::Succeeded, None)
                    .await;
            }
            Some(Err(e)) => {
                state
                    .jobs
                    .finish(&id, kaarrot_ipc::base::JobState::Failed, Some(e.to_string()))
                    .await;
            }
            None => {
                state
                    .jobs
                    .finish(&id, kaarrot_ipc::base::JobState::Cancelled, None)
                    .await;
            }
        }
    });
    Response::JobStarted { job_id }
}

async fn uninstall_tool(tool: &str, state: &DaemonState) -> Response {
    let Some(t) = crate::base::tools::Tool::parse(tool) else {
        return Response::Error {
            code: ErrorCode::NotFound,
            message: format!("unknown tool {tool:?}"),
        };
    };
    let _mutate = state.tool_mutate.lock().await;
    match crate::base::tools::uninstall(&state.dirs, t) {
        Ok(()) => {
            reconcile_tool_shims_now(state).await;
            Response::Ok
        }
        Err(e) => Response::Error {
            code: tool_error_code(&e),
            message: e.to_string(),
        },
    }
}

fn tool_error_code(e: &crate::base::tools::ToolError) -> ErrorCode {
    use crate::base::tools::ToolError;
    match e {
        ToolError::Unknown(_) => ErrorCode::NotFound,
        ToolError::UnsupportedHost(_) => ErrorCode::InvalidPath,
        _ => ErrorCode::Internal,
    }
}

pub(crate) async fn refresh_pcov_and_shims(state: &DaemonState) {
    let dl = crate::base::php_install::ReqwestDownloader::new();
    crate::base::ext_install::ensure_pcov_for_installed(&state.dirs, &dl).await;
    reconcile_shims_now(state).await;
}

async fn restart_php(version: kaarrot_core::domain::PhpVersion, state: &DaemonState) -> Response {
    let outcome = {
        let mut mgr = state.php_manager.lock().await;
        mgr.restart(version).await
    };
    match outcome {
        Ok(_) => Response::Ok,
        Err(kaarrot_php::base::PhpError::VersionNotInstalled { version }) => Response::Error {
            code: ErrorCode::NotFound,
            message: format!("PHP {version} is not installed"),
        },
        Err(e) => internal(format!("restart of PHP {version} failed: {e}")),
    }
}

async fn restart_all_php(state: &DaemonState) -> Response {
    let mut mgr = state.php_manager.lock().await;
    for snap in mgr.snapshots() {
        if let Err(e) = mgr.restart(snap.version).await {
            tracing::warn!(version = %snap.version, error = %e, "failed to restart FPM pool");
        }
    }
    Response::Ok
}

async fn uninstall_php(version: kaarrot_core::domain::PhpVersion, state: &DaemonState) -> Response {
    let installed = installed_versions(state);
    if !installed.contains(&version) {
        return Response::Error {
            code: ErrorCode::NotFound,
            message: format!("PHP {version} is not installed"),
        };
    }

    let default = state.config.lock().await.php.default;
    let (sites_using, total_sites) = {
        let router = state.router.read().await;
        let using: Vec<String> = router
            .iter()
            .filter(|s| s.php() == version)
            .map(|s| s.name().to_owned())
            .collect();
        (using, router.iter().count())
    };

    if !sites_using.is_empty() {
        return Response::Error {
            code: ErrorCode::InvalidPath,
            message: format!(
                "PHP {version} is assigned to site(s): {} - reassign them first",
                sites_using.join(", ")
            ),
        };
    }
    if installed.len() <= 1 && total_sites > 0 {
        return Response::Error {
            code: ErrorCode::InvalidPath,
            message: format!(
                "can't uninstall PHP {version}: it's the last installed version and sites still exist"
            ),
        };
    }
    if version == default && installed.len() > 1 {
        return Response::Error {
            code: ErrorCode::InvalidPath,
            message: format!("PHP {version} is the default - set another version as default first"),
        };
    }

    let _ = state.php_manager.lock().await.stop(version).await;
    let version_dir = state
        .dirs
        .data
        .join("php")
        .join(format!("php-{}.{}", version.major, version.minor));
    if let Err(e) = std::fs::remove_dir_all(&version_dir) {
        return internal(format!("failed to remove PHP {version}: {e}"));
    }
    let _ = std::fs::remove_file(crate::base::ext_install::pcov_so_path(&state.dirs, version));
    refresh_php_binaries(state).await;
    reconcile_shims_now(state).await;
    tracing::info!(version = %version, "uninstalled PHP");
    php_versions_response(state).await
}

async fn set_default_php(version: kaarrot_core::domain::PhpVersion, state: &DaemonState) -> Response {
    if version.is_legacy() {
        return Response::Error {
            code: ErrorCode::LegacyRestricted,
            message: format!(
                "PHP {version} is an out-of-support legacy version and cannot be the global \
                 default. It can still serve individual sites and run via `php{version}`."
            ),
        };
    }
    if !crate::base::php_install::cli_binary_path(&state.dirs, version).exists() {
        return Response::Error {
            code: ErrorCode::NotFound,
            message: format!("PHP {version} is not installed - run `kaarrot install php {version}`"),
        };
    }
    {
        let mut cfg_guard = state.config.lock().await;
        let mut new = cfg_guard.clone();
        new.php.default = version;
        if let Some(kaarrot_bin) = kaarrot_sibling() {
            if let Err(e) = crate::base::php_install::set_default_shim(&state.dirs, &kaarrot_bin) {
                return internal(format!("update php shim failed: {e}"));
            }
        } else {
            tracing::warn!("cannot locate the `kaarrot` binary; skipping php shim update");
        }
        if let Err(e) = new.save(&state.config_path) {
            return internal(format!("config save failed: {e}"));
        }
        *cfg_guard = new;
    }
    reconcile_shims_for(state).await;
    tracing::info!(version = %version, "set default PHP");
    Response::Ok
}

async fn set_mail_port(port: u16, state: &DaemonState) -> Response {
    let mut cfg_guard = state.config.lock().await;
    let mut new = cfg_guard.clone();
    new.mail.port = port;
    if let Err(e) = new.validate() {
        return internal(format!("config validation failed: {e}"));
    }
    if let Err(e) = new.save(&state.config_path) {
        return internal(format!("config save failed: {e}"));
    }
    *cfg_guard = new;
    tracing::info!(port, "set mail port (effective on next restart)");
    Response::Ok
}

async fn set_fallback_ports(http: u16, https: u16, state: &DaemonState) -> Response {
    let redirect_active = tokio::task::spawn_blocking(|| {
        use kaarrot_platform::PortRedirector;
        kaarrot_platform::ActivePortRedirector::new().is_active()
    })
    .await
    .unwrap_or(None);
    if redirect_active == Some(true) {
        return internal(
            "ports are elevated - remove the privileged-port redirect first (un-elevate ports), \
             change the ports, then re-elevate"
                .to_owned(),
        );
    }

    let mut cfg_guard = state.config.lock().await;
    let mut new = cfg_guard.clone();
    new.ports.fallback_http = http;
    new.ports.fallback_https = https;
    if let Err(e) = new.validate() {
        return internal(format!("config validation failed: {e}"));
    }
    if let Err(e) = new.save(&state.config_path) {
        return internal(format!("config save failed: {e}"));
    }
    *cfg_guard = new;
    tracing::info!(
        http,
        https,
        "set fallback ports (effective on next restart)"
    );
    Response::Ok
}

async fn set_dns_port(port: u16, state: &DaemonState) -> Response {
    if port == 0 {
        return Response::Error {
            code: kaarrot_ipc::base::ErrorCode::Internal,
            message: "DNS port must be non-zero".to_owned(),
        };
    }
    let mut cfg_guard = state.config.lock().await;
    let mut new = cfg_guard.clone();
    new.dns_port = port;
    if let Err(e) = new.validate() {
        return internal(format!("config validation failed: {e}"));
    }
    if let Err(e) = new.save(&state.config_path) {
        return internal(format!("config save failed: {e}"));
    }
    *cfg_guard = new;
    tracing::info!(port, "set DNS port (effective on next restart)");
    Response::Ok
}

async fn set_mail_enabled(enabled: bool, state: &DaemonState) -> Response {
    let mut cfg_guard = state.config.lock().await;
    let mut new = cfg_guard.clone();
    new.mail.enabled = enabled;
    if let Err(e) = new.save(&state.config_path) {
        return internal(format!("config save failed: {e}"));
    }
    *cfg_guard = new;
    tracing::info!(enabled, "set mail enabled (effective on next restart)");
    Response::Ok
}

async fn set_symlink_protection(enabled: bool, state: &DaemonState) -> Response {
    let mut cfg_guard = state.config.lock().await;
    let mut new = cfg_guard.clone();
    new.symlink_protection = enabled;
    if let Err(e) = new.save(&state.config_path) {
        return internal(format!("config save failed: {e}"));
    }
    *cfg_guard = new;
    state
        .symlink_protection
        .store(enabled, std::sync::atomic::Ordering::Relaxed);
    tracing::info!(enabled, "set symlink protection");
    Response::Ok
}

async fn set_mcp_enabled(enabled: bool, state: &DaemonState) -> Response {
    let mut cfg_guard = state.config.lock().await;
    let mut new = cfg_guard.clone();
    new.mcp_enabled = enabled;
    if let Err(e) = new.save(&state.config_path) {
        return internal(format!("config save failed: {e}"));
    }
    *cfg_guard = new;
    tracing::info!(enabled, "set mcp enabled");
    Response::Ok
}

async fn set_lan_enabled(enabled: bool, state: &DaemonState) -> Response {
    let mut cfg_guard = state.config.lock().await;
    let mut new = cfg_guard.clone();
    new.lan_enabled = enabled;
    if let Err(e) = new.save(&state.config_path) {
        return internal(format!("config save failed: {e}"));
    }
    *cfg_guard = new;
    if !enabled {
        *state.remote_setup_code.lock().await = None;
    }
    drop(cfg_guard);
    tracing::info!(enabled, "set lan enabled");
    Response::Ok
}

const REMOTE_SETUP_CODE_TTL: std::time::Duration = std::time::Duration::from_secs(900);

async fn mint_remote_setup_code(state: &DaemonState) -> Response {
    let cfg_guard = state.config.lock().await;
    if !cfg_guard.lan_enabled {
        return lan_not_ready("LAN mode is off - run `kaarrot lan enable` first".to_owned());
    }
    let lan_setup_port = cfg_guard.lan_setup_port;
    if !state
        .lan_setup_bound
        .load(std::sync::atomic::Ordering::Relaxed)
    {
        return lan_not_ready(
            "the remote-setup listener isn't bound (restart the daemon after enabling LAN)"
                .to_owned(),
        );
    }
    let Some(lan_ip) = state.lan_ip else {
        return lan_not_ready("the LAN IP isn't known (restart the daemon)".to_owned());
    };

    let Some(script_sha256) = state.lan_setup_script_sha256.lock().await.clone() else {
        return lan_not_ready(
            "the installer hash isn't ready (restart the daemon after enabling LAN)".to_owned(),
        );
    };

    let mut bytes = [0u8; 16];
    {
        use rand::Rng as _;
        rand::rng().fill_bytes(&mut bytes);
    }
    let code = hex::encode(bytes);

    *state.remote_setup_code.lock().await = Some(crate::base::state::RemoteSetupCode {
        value: code.clone(),
        expires_at: std::time::Instant::now() + REMOTE_SETUP_CODE_TTL,
        used: false,
    });
    drop(cfg_guard);

    let url = format!("http://{lan_ip}:{lan_setup_port}/remote-setup?code={code}");
    Response::RemoteSetup {
        code,
        url,
        script_sha256,
        expires_in_secs: REMOTE_SETUP_CODE_TTL.as_secs(),
    }
}

async fn set_php_settings(
    settings: std::collections::BTreeMap<String, String>,
    state: &DaemonState,
) -> Response {
    let _mutate_guard = state.php_settings_mutate.lock().await;
    let mut cfg_guard = state.config.lock().await;
    let mut new = cfg_guard.clone();
    for (key, value) in settings {
        if value.is_empty() {
            new.php.settings.remove(&key);
            continue;
        }
        if let Err(e) = kaarrot_core::domain::php_settings::validate_value(&key, &value) {
            return Response::Error {
                code: ErrorCode::InvalidPath,
                message: e.to_string(),
            };
        }
        let canonical = kaarrot_core::domain::php_settings::canonical_value(&key, &value);
        new.php.settings.insert(key, canonical);
    }

    if new.php.settings == cfg_guard.php.settings {
        drop(cfg_guard);
        return php_versions_response(state).await;
    }

    if let Err(e) = new.validate() {
        return internal(format!("config validation failed: {e}"));
    }
    if let Err(e) = new.save(&state.config_path) {
        return internal(format!("config save failed: {e}"));
    }
    let applied = new.php.settings.clone();
    *cfg_guard = new;
    drop(cfg_guard);

    {
        let mut mgr = state.php_manager.lock().await;
        mgr.set_ini_settings(applied);
        for snap in mgr.snapshots() {
            if let Err(e) = mgr.restart(snap.version).await {
                tracing::warn!(version = %snap.version, error = %e, "failed to restart FPM pool after settings change");
            }
        }
    }
    write_cli_ini_now(state).await;
    tracing::info!("applied global PHP settings");
    php_versions_response(state).await
}

async fn set_php_version_settings(
    version: kaarrot_core::domain::PhpVersion,
    settings: std::collections::BTreeMap<String, String>,
    state: &DaemonState,
) -> Response {
    if let Some(resp) = require_installed(version, state) {
        return resp;
    }
    let _mutate_guard = state.php_settings_mutate.lock().await;
    let mut cfg_guard = state.config.lock().await;
    let mut new = cfg_guard.clone();
    for (key, value) in settings {
        if value.is_empty() {
            if let Some(map) = new.php.version_settings.get_mut(&version) {
                map.remove(&key);
            }
            continue;
        }
        if let Err(e) = kaarrot_core::domain::php_settings::validate_value(&key, &value) {
            return Response::Error {
                code: ErrorCode::InvalidPath,
                message: e.to_string(),
            };
        }
        let canonical = kaarrot_core::domain::php_settings::canonical_value(&key, &value);
        new.php
            .version_settings
            .entry(version)
            .or_default()
            .insert(key, canonical);
    }
    if new
        .php
        .version_settings
        .get(&version)
        .is_some_and(std::collections::BTreeMap::is_empty)
    {
        new.php.version_settings.remove(&version);
    }

    if new.php.version_settings == cfg_guard.php.version_settings {
        drop(cfg_guard);
        return php_versions_response(state).await;
    }

    if let Err(e) = new.validate() {
        return internal(format!("config validation failed: {e}"));
    }
    if let Err(e) = new.save(&state.config_path) {
        return internal(format!("config save failed: {e}"));
    }
    *cfg_guard = new;
    drop(cfg_guard);

    apply_version_php_config(state, version).await;
    tracing::info!(version = %version, "applied per-version PHP settings");
    php_versions_response(state).await
}

async fn set_php_directives(
    version: kaarrot_core::domain::PhpVersion,
    directives: std::collections::BTreeMap<String, String>,
    state: &DaemonState,
) -> Response {
    if let Some(resp) = require_installed(version, state) {
        return resp;
    }
    let _mutate_guard = state.php_settings_mutate.lock().await;
    let mut cfg_guard = state.config.lock().await;
    let mut new = cfg_guard.clone();
    for (key, value) in directives {
        if let Err(e) = kaarrot_core::domain::php_directives::validate_name(&key) {
            return Response::Error {
                code: ErrorCode::InvalidPath,
                message: e.to_string(),
            };
        }
        if let Some(hint) = kaarrot_core::domain::php_directives::reserved(&key) {
            return Response::Error {
                code: ErrorCode::InvalidPath,
                message: format!("{key} is managed by Kaarrot: {hint}"),
            };
        }
        if value.is_empty() {
            if let Some(map) = new.php.directives.get_mut(&version) {
                map.remove(&key);
            }
            continue;
        }
        if let Err(e) = kaarrot_core::domain::php_directives::validate_value(&value) {
            return Response::Error {
                code: ErrorCode::InvalidPath,
                message: e.to_string(),
            };
        }
        new.php
            .directives
            .entry(version)
            .or_default()
            .insert(key, value.trim().to_owned());
    }
    if new
        .php
        .directives
        .get(&version)
        .is_some_and(std::collections::BTreeMap::is_empty)
    {
        new.php.directives.remove(&version);
    }

    if new.php.directives == cfg_guard.php.directives {
        drop(cfg_guard);
        return php_versions_response(state).await;
    }

    if let Err(e) = new.validate() {
        return internal(format!("config validation failed: {e}"));
    }
    if let Err(e) = new.save(&state.config_path) {
        return internal(format!("config save failed: {e}"));
    }
    *cfg_guard = new;
    drop(cfg_guard);

    apply_version_php_config(state, version).await;
    tracing::info!(version = %version, "applied per-version PHP ini directives");
    php_versions_response(state).await
}

async fn set_php_pool_settings(
    version: kaarrot_core::domain::PhpVersion,
    settings: std::collections::BTreeMap<String, String>,
    state: &DaemonState,
) -> Response {
    if let Some(resp) = require_installed(version, state) {
        return resp;
    }
    let _mutate_guard = state.php_settings_mutate.lock().await;
    let mut cfg_guard = state.config.lock().await;
    let mut new = cfg_guard.clone();
    for (key, value) in settings {
        if let Err(e) = kaarrot_core::domain::php_pool::validate_name(&key) {
            return Response::Error {
                code: ErrorCode::InvalidPath,
                message: e.to_string(),
            };
        }
        if value.is_empty() {
            if let Some(map) = new.php.pool.get_mut(&version) {
                map.remove(&key);
            }
            continue;
        }
        let parsed = match kaarrot_core::domain::php_pool::validate_value(&value) {
            Ok(n) => n,
            Err(e) => {
                return Response::Error {
                    code: ErrorCode::InvalidPath,
                    message: e.to_string(),
                }
            }
        };
        new.php
            .pool
            .entry(version)
            .or_default()
            .insert(key, parsed.to_string());
    }
    if new
        .php
        .pool
        .get(&version)
        .is_some_and(std::collections::BTreeMap::is_empty)
    {
        new.php.pool.remove(&version);
    }

    if new.php.pool == cfg_guard.php.pool {
        drop(cfg_guard);
        return php_versions_response(state).await;
    }

    if let Err(e) = new.validate() {
        return internal(format!("config validation failed: {e}"));
    }
    if let Err(e) = new.save(&state.config_path) {
        return internal(format!("config save failed: {e}"));
    }
    *cfg_guard = new;
    drop(cfg_guard);

    apply_version_php_config(state, version).await;
    tracing::info!(version = %version, "applied per-version FPM pool settings");
    php_versions_response(state).await
}

fn require_installed(version: kaarrot_core::domain::PhpVersion, state: &DaemonState) -> Option<Response> {
    let php_bin = crate::base::php_install::cli_binary_path(&state.dirs, version);
    if php_bin.exists() {
        return None;
    }
    Some(Response::Error {
        code: ErrorCode::NotFound,
        message: format!("PHP {version} is not installed - run `kaarrot install php {version}`"),
    })
}

async fn apply_version_php_config(state: &DaemonState, affected: kaarrot_core::domain::PhpVersion) {
    let (version_settings, directives, pool) = {
        let cfg = state.config.lock().await;
        (
            cfg.php.version_settings.clone(),
            cfg.php.directives.clone(),
            cfg.php.pool.clone(),
        )
    };
    {
        let mut mgr = state.php_manager.lock().await;
        mgr.set_ini_overrides(version_settings);
        mgr.set_directives(directives);
        mgr.set_pool_overrides(pool);
        if mgr.snapshots().iter().any(|s| s.version == affected) {
            if let Err(e) = mgr.restart(affected).await {
                tracing::warn!(version = %affected, error = %e, "failed to restart FPM pool after per-version PHP config change");
            }
        }
    }
    write_cli_ini_now(state).await;
}

async fn add_php_extension(
    version: kaarrot_core::domain::PhpVersion,
    path: String,
    name: Option<String>,
    zend: bool,
    state: &DaemonState,
) -> Response {
    let php_bin = crate::base::php_install::cli_binary_path(&state.dirs, version);
    if !php_bin.exists() {
        return Response::Error {
            code: ErrorCode::NotFound,
            message: format!("PHP {version} is not installed - run `kaarrot install php {version}`"),
        };
    }
    let name = name
        .or_else(|| kaarrot_core::domain::php_extensions::default_name_from_path(&path))
        .unwrap_or_default();
    if let Err(e) = kaarrot_core::domain::php_extensions::validate_entry(&name, &path, zend) {
        return Response::Error {
            code: ErrorCode::InvalidPath,
            message: e.to_string(),
        };
    }

    if state
        .config
        .lock()
        .await
        .php
        .extensions
        .get(&version)
        .is_some_and(|list| list.iter().any(|e| e.name == name))
    {
        return Response::Error {
            code: ErrorCode::AlreadyExists,
            message: format!("an extension named {name} is already registered for PHP {version}"),
        };
    }

    let runner = kaarrot_php::base::TokioCommandRunner;
    if let Err(e) =
        kaarrot_php::base::probe_extension(&runner, &php_bin, std::path::Path::new(&path), zend).await
    {
        return Response::Error {
            code: ErrorCode::ExtensionLoadFailed,
            message: format!("extension failed to load into PHP {version}: {e}"),
        };
    }

    {
        let mut cfg_guard = state.config.lock().await;
        let mut new = cfg_guard.clone();
        let list = new.php.extensions.entry(version).or_default();
        if list.iter().any(|e| e.name == name) {
            return Response::Error {
                code: ErrorCode::AlreadyExists,
                message: format!(
                    "an extension named {name} is already registered for PHP {version}"
                ),
            };
        }
        list.push(kaarrot_config::ExtEntry { name, path, zend });
        if let Err(e) = new.validate() {
            return internal(format!("config validation failed: {e}"));
        }
        if let Err(e) = new.save(&state.config_path) {
            return internal(format!("config save failed: {e}"));
        }
        *cfg_guard = new;
    }
    apply_extensions(state, version).await;
    list_php_extensions(state).await
}

async fn remove_php_extension(
    version: kaarrot_core::domain::PhpVersion,
    name: String,
    state: &DaemonState,
) -> Response {
    {
        let mut cfg_guard = state.config.lock().await;
        let mut new = cfg_guard.clone();
        let Some(list) = new.php.extensions.get_mut(&version) else {
            return Response::Error {
                code: ErrorCode::NotFound,
                message: format!("no extension named {name} registered for PHP {version}"),
            };
        };
        let before = list.len();
        list.retain(|e| e.name != name);
        if list.len() == before {
            return Response::Error {
                code: ErrorCode::NotFound,
                message: format!("no extension named {name} registered for PHP {version}"),
            };
        }
        if list.is_empty() {
            new.php.extensions.remove(&version);
        }
        if let Err(e) = new.save(&state.config_path) {
            return internal(format!("config save failed: {e}"));
        }
        *cfg_guard = new;
    }
    apply_extensions(state, version).await;
    list_php_extensions(state).await
}

async fn list_php_extensions(state: &DaemonState) -> Response {
    let cfg = state.config.lock().await;
    let by_version = cfg
        .php
        .extensions
        .iter()
        .map(|(v, entries)| {
            let infos = entries
                .iter()
                .map(|e| kaarrot_ipc::base::PhpExtInfo {
                    name: e.name.clone(),
                    path: e.path.clone(),
                    zend: e.zend,
                    present: std::path::Path::new(&e.path).is_file(),
                })
                .collect();
            (*v, infos)
        })
        .collect();
    Response::PhpExtensions { by_version }
}

async fn apply_extensions(state: &DaemonState, affected: kaarrot_core::domain::PhpVersion) {
    let ext_map = extension_load_map(state).await;
    {
        let mut mgr = state.php_manager.lock().await;
        mgr.set_extensions(ext_map);
        if mgr.snapshots().iter().any(|s| s.version == affected) {
            if let Err(e) = mgr.restart(affected).await {
                tracing::warn!(version = %affected, error = %e, "failed to restart FPM pool after extension change");
            }
        }
    }
    write_cli_ini_now(state).await;
}

async fn extension_load_map(
    state: &DaemonState,
) -> std::collections::BTreeMap<kaarrot_core::domain::PhpVersion, Vec<kaarrot_php::base::ExtLoad>> {
    let cfg = state.config.lock().await;
    cfg.php
        .extensions
        .iter()
        .map(|(v, entries)| {
            let loads = entries
                .iter()
                .map(|e| kaarrot_php::base::ExtLoad {
                    path: std::path::PathBuf::from(&e.path),
                    zend: e.zend,
                })
                .collect();
            (*v, loads)
        })
        .collect()
}

fn php_error_code(e: &kaarrot_php::base::PhpError) -> ErrorCode {
    use kaarrot_php::base::PhpError;
    match e {
        PhpError::UnsupportedPlatform { .. } | PhpError::VersionUnavailable { .. } => {
            ErrorCode::InvalidPath
        }
        _ => ErrorCode::Internal,
    }
}

pub(crate) async fn handle_mutation(req: Request, state: &DaemonState) -> Response {
    let canonical = match &req {
        Request::Park { path } | Request::Link { path, .. } => match canonicalize_dir(path) {
            Ok(p) => Some(p),
            Err(resp) => return resp,
        },
        _ => None,
    };
    let link_web_subpath = match &req {
        Request::Link { .. } => canonical.as_deref().map(detect_web_subpath),
        _ => None,
    };

    let mut cfg_guard = state.config.lock().await;
    let mut new = cfg_guard.clone();

    let live_default = new.php.default;
    let applied = match &req {
        Request::SetWebRoot { name, path } => {
            match resolve_web_root_mutation(
                &mut new,
                &*state.router.read().await,
                name,
                path.as_deref(),
            ) {
                Ok(a) => a,
                Err(resp) => return resp,
            }
        }
        _ => match mutate::apply(
            &mut new,
            &*state.router.read().await,
            &req,
            canonical,
            live_default,
        ) {
            Ok(a) => a,
            Err(e) => {
                return Response::Error {
                    code: mutate::error_code(&e),
                    message: e.to_string(),
                }
            }
        },
    };

    if let (Request::Link { name, .. }, Some(subpath)) = (&req, &link_web_subpath) {
        let name_lc = name.to_ascii_lowercase();
        if let Some(site) = new.linked.iter_mut().find(|s| s.name() == name_lc) {
            site.set_web_subpath(subpath);
        }
    }

    if let Err(e) = new.validate() {
        return internal(format!("config validation failed: {e}"));
    }

    let (candidate, candidate_wordpress, candidate_laravel) =
        match startup::build_router(&new, &state.dirs, &state.detect_cache) {
            Ok(r) => r,
            Err(DaemonError::Core(kaarrot_core::domain::DomainError::DuplicateSite { name })) => {
                return Response::Error {
                    code: ErrorCode::AlreadyExists,
                    message: format!("duplicate site: {name}"),
                }
            }
            Err(e) => return internal(format!("router rebuild failed: {e}")),
        };

    if let Err(e) = new.save(&state.config_path) {
        return internal(format!("config save failed: {e}"));
    }

    *cfg_guard = new;
    let site_after = site_needing_url_sync(&req, &candidate);
    *state.router.write().await = candidate;
    *state.wordpress_sites.write().await = candidate_wordpress;
    *state.laravel_sites.write().await = candidate_laravel;
    drop(cfg_guard);

    state.watch_dirty.notify_one();

    if let Some(site) = site_after {
        crate::base::wordpress_url_sync::sync_site_url(&site, state).await;
    }

    tracing::info!(summary = %applied.summary, "applied mutation");
    Response::Ok
}

fn site_needing_url_sync(
    req: &Request,
    candidate: &kaarrot_core::domain::SiteRouter,
) -> Option<kaarrot_core::domain::Site> {
    let (Request::SetSecure { name, .. }
    | Request::AddDomain { name, .. }
    | Request::RemoveDomain { name, .. }
    | Request::SetPrimaryDomain { name, .. }
    | Request::ResetDomains { name }) = req
    else {
        return None;
    };
    candidate.get(&name.to_ascii_lowercase()).cloned()
}

fn is_self_forward(url: &str, bound_ports: &[u16]) -> bool {
    let Ok(target) = kaarrot_core::domain::UpstreamTarget::from_url_str(url) else {
        return false;
    };
    let loopback = target.host() == "localhost"
        || target
            .host()
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    loopback && bound_ports.contains(&target.port())
}

async fn list_proxies(state: &DaemonState) -> Response {
    let cfg = state.config.lock().await;
    let router = state.router.read().await;
    let proxies = cfg
        .proxies
        .iter()
        .map(|p| {
            let (primary_domain, domains) = if router.proxy(p.name()).is_some() {
                site_entry_domains(&router, p.name(), cfg.tld.as_str())
            } else {
                (None, Vec::new())
            };
            kaarrot_ipc::base::ProxyEntry {
                name: p.name().to_owned(),
                target: p.target().to_string(),
                secure: p.secure(),
                primary_domain,
                domains,
            }
        })
        .collect();
    let mut rules = Vec::new();
    for (site, site_rules) in &cfg.proxy_rules.linked {
        for r in site_rules {
            rules.push(kaarrot_ipc::base::ProxyRuleEntry {
                site: site.clone(),
                prefix: r.prefix().to_owned(),
                target: r.target().to_string(),
            });
        }
    }
    for (docroot, site_rules) in &cfg.proxy_rules.parked {
        let site_name = router
            .iter()
            .find(|s| s.document_root().to_string_lossy().as_ref() == docroot.as_str())
            .map_or_else(|| docroot.clone(), |s| s.name().to_owned());
        for r in site_rules {
            rules.push(kaarrot_ipc::base::ProxyRuleEntry {
                site: site_name.clone(),
                prefix: r.prefix().to_owned(),
                target: r.target().to_string(),
            });
        }
    }
    Response::Proxies { proxies, rules }
}

async fn list_routes(state: &DaemonState) -> Response {
    let cfg = state.config.lock().await;
    let router = state.router.read().await;
    let mut rules = Vec::new();
    for (site, site_rules) in &cfg.route_rules.linked {
        for r in site_rules {
            rules.push(kaarrot_ipc::base::RouteRuleEntry {
                site: site.clone(),
                prefix: r.prefix().to_owned(),
                target: r.target().to_owned(),
            });
        }
    }
    for (docroot, site_rules) in &cfg.route_rules.parked {
        let site_name = router
            .iter()
            .find(|s| s.document_root().to_string_lossy().as_ref() == docroot.as_str())
            .map_or_else(|| docroot.clone(), |s| s.name().to_owned());
        for r in site_rules {
            rules.push(kaarrot_ipc::base::RouteRuleEntry {
                site: site_name.clone(),
                prefix: r.prefix().to_owned(),
                target: r.target().to_owned(),
            });
        }
    }
    Response::Routes { rules }
}

async fn handle_group_mutation(req: Request, state: &DaemonState) -> Response {
    let mut cfg_guard = state.config.lock().await;
    let mut new = cfg_guard.clone();

    let live_default = new.php.default;
    let applied = match mutate::apply(
        &mut new,
        &*state.router.read().await,
        &req,
        None,
        live_default,
    ) {
        Ok(a) => a,
        Err(e) => {
            return Response::Error {
                code: mutate::error_code(&e),
                message: e.to_string(),
            }
        }
    };

    if let Err(e) = new.validate() {
        return internal(format!("config validation failed: {e}"));
    }
    if let Err(e) = new.save(&state.config_path) {
        return internal(format!("config save failed: {e}"));
    }

    *cfg_guard = new;
    tracing::info!(summary = %applied.summary, "applied group mutation");
    Response::Ok
}

fn detect_web_subpath(doc_root: &Path) -> String {
    kaarrot_core::domain::detect(&kaarrot_platform::gather_project_signals(doc_root))
        .subpath
        .to_string_lossy()
        .into_owned()
}

#[allow(clippy::result_large_err)]
fn resolve_web_root_mutation(
    new: &mut kaarrot_config::Config,
    router: &kaarrot_core::domain::SiteRouter,
    name: &str,
    path: Option<&str>,
) -> Result<mutate::Applied, Response> {
    let name_lc = name.to_ascii_lowercase();

    if let Some(site) = new.linked.iter_mut().find(|s| s.name() == name_lc) {
        let doc_root = site.document_root().to_path_buf();
        let rel = if let Some(p) = path {
            resolve_web_root_within(&doc_root, p)?
        } else {
            detect_web_subpath(&doc_root)
        };
        site.set_web_subpath(&rel);
        return Ok(mutate::Applied {
            summary: web_root_summary(&name_lc, &rel),
        });
    }

    if let Some(parked) = router.get(&name_lc) {
        let key = parked.document_root().to_string_lossy().into_owned();
        if let Some(p) = path {
            let rel = resolve_web_root_within(parked.document_root(), p)?;
            new.overrides.entry(key).or_default().web_root = Some(rel.clone());
            return Ok(mutate::Applied {
                summary: web_root_summary(&name_lc, &rel),
            });
        }
        if let Some(ov) = new.overrides.get_mut(&key) {
            ov.web_root = None;
            if ov.php.is_none() && ov.secure.is_none() {
                new.overrides.remove(&key);
            }
        }
        return Ok(mutate::Applied {
            summary: format!("{name_lc} web root reset to auto-detect"),
        });
    }

    Err(Response::Error {
        code: ErrorCode::NotFound,
        message: mutate::not_found_site(new, &name_lc).to_string(),
    })
}

fn web_root_summary(name: &str, rel: &str) -> String {
    if rel.is_empty() {
        format!("{name} now served from its project root")
    } else {
        format!("{name} now served from {rel}")
    }
}

#[allow(clippy::result_large_err)]
fn resolve_web_root_within(doc_root: &Path, input: &str) -> Result<String, Response> {
    let candidate = {
        let p = Path::new(input);
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            doc_root.join(p)
        }
    };
    let canon_candidate = std::fs::canonicalize(&candidate)
        .map_err(|e| invalid_path(format!("cannot resolve {}: {e}", candidate.display())))?;
    if !canon_candidate.is_dir() {
        return Err(invalid_path(format!(
            "served path is not a directory: {}",
            canon_candidate.display()
        )));
    }
    let canon_root = std::fs::canonicalize(doc_root)
        .map_err(|e| invalid_path(format!("cannot resolve {}: {e}", doc_root.display())))?;
    let rel = canon_candidate.strip_prefix(&canon_root).map_err(|_| {
        invalid_path(format!(
            "served path must be inside the site directory ({})",
            canon_root.display()
        ))
    })?;
    Ok(rel.to_string_lossy().into_owned())
}

#[allow(clippy::result_large_err)]
fn canonicalize_dir(path: &Path) -> Result<PathBuf, Response> {
    match std::fs::canonicalize(path) {
        Ok(p) if p.is_dir() => Ok(p),
        Ok(p) => Err(invalid_path(format!("not a directory: {}", p.display()))),
        Err(e) => Err(invalid_path(format!(
            "cannot resolve {}: {e}",
            path.display()
        ))),
    }
}

fn invalid_path(message: String) -> Response {
    Response::Error {
        code: ErrorCode::InvalidPath,
        message,
    }
}

pub(crate) fn internal(message: String) -> Response {
    tracing::warn!(%message, "mutation failed");
    Response::Error {
        code: ErrorCode::Internal,
        message,
    }
}

fn lan_not_ready(message: String) -> Response {
    Response::Error {
        code: ErrorCode::LanNotReady,
        message,
    }
}

fn transcode<S, D>(src: &S, what: &'static str) -> Result<D, String>
where
    S: serde::Serialize,
    D: serde::de::DeserializeOwned,
{
    let value = serde_json::to_value(src).map_err(|e| format!("{what}: encode failed: {e}"))?;
    serde_json::from_value(value).map_err(|e| {
        format!("{what}: the two copies of this type have drifted apart: {e}")
    })
}

fn to_doctor_report(
    report: &kaarrot_ipc::base::StatusReport,
) -> Result<kaarrot_doctor::StatusReport, String> {
    transcode(report, "StatusReport (kaarrot-ipc -> kaarrot-doctor)")
}

fn to_wire_diagnoses(
    items: &[kaarrot_doctor::Diagnosis],
) -> Result<Vec<kaarrot_ipc::base::Diagnosis>, String> {
    transcode(&items, "Diagnosis (kaarrot-doctor -> kaarrot-ipc)")
}

fn to_wire_mails(
    mails: &[kaarrot_mail::MailSummary],
) -> Result<Vec<kaarrot_ipc::base::MailSummary>, String> {
    transcode(&mails, "MailSummary (kaarrot-mail -> kaarrot-ipc)")
}

fn to_wire_mail(
    mail: &kaarrot_mail::MailDetail,
) -> Result<kaarrot_ipc::base::MailDetail, String> {
    transcode(mail, "MailDetail (kaarrot-mail -> kaarrot-ipc)")
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::case_sensitive_file_extension_comparisons
)]
mod tests {
    use super::*;
    use kaarrot_core::domain::{PhpVersion, RouterConfig, SiteRouter, Tld};
    use kaarrot_platform::PlatformDirs;

    use crate::base::test_support::state_in;

    #[test]
    fn self_forward_matches_only_loopback_on_bound_ports() {
        let bound = [8080, 8443];
        assert!(is_self_forward("http://127.0.0.1:8080", &bound));
        assert!(is_self_forward("https://localhost:8443", &bound));
        assert!(is_self_forward("http://[::1]:8080", &bound));
        assert!(!is_self_forward("http://127.0.0.1:3000", &bound));
        assert!(!is_self_forward("http://192.168.1.5:8080", &bound));
        assert!(!is_self_forward("http://example.com:8080", &bound));
        assert!(!is_self_forward("not-a-url", &bound));
    }

    #[test]
    fn bundle_contains_ca_matches_embedded_ca() {
        let ca = "-----BEGIN CERTIFICATE-----\nCA\n-----END CERTIFICATE-----";
        let bundle =
            format!("-----BEGIN CERTIFICATE-----\nROOT\n-----END CERTIFICATE-----\n{ca}\n");
        assert!(bundle_contains_ca(ca, &bundle));
        assert!(bundle_contains_ca(&format!("{ca}\n\n"), &bundle));
    }

    #[test]
    fn bundle_contains_ca_false_when_absent() {
        let ca = "-----BEGIN CERTIFICATE-----\nCA\n-----END CERTIFICATE-----";
        let bundle = "-----BEGIN CERTIFICATE-----\nOTHER\n-----END CERTIFICATE-----\n";
        assert!(!bundle_contains_ca(ca, bundle));
    }

    #[test]
    fn bundle_contains_ca_empty_ca_is_never_trusted() {
        assert!(!bundle_contains_ca("", "anything"));
        assert!(!bundle_contains_ca("   \n", "anything"));
    }

    #[test]
    fn site_needing_url_sync_finds_mixed_case_name() {
        let mut router = SiteRouter::new(RouterConfig::with_tld(Tld::new("test").unwrap()));
        router
            .insert(
                kaarrot_core::domain::Site::linked("myblog", "/srv/myblog", PhpVersion::new(8, 3)).unwrap(),
            )
            .unwrap();
        let req = Request::SetSecure {
            name: "MyBlog".into(),
            secure: true,
        };
        let site = site_needing_url_sync(&req, &router);
        assert_eq!(site.map(|s| s.name().to_owned()), Some("myblog".to_owned()));
    }

    #[test]
    fn site_needing_url_sync_covers_all_domain_mutations() {
        let mut router = SiteRouter::new(RouterConfig::with_tld(Tld::new("test").unwrap()));
        router
            .insert(
                kaarrot_core::domain::Site::linked("myblog", "/srv/myblog", PhpVersion::new(8, 3)).unwrap(),
            )
            .unwrap();
        for req in [
            Request::AddDomain {
                name: "MyBlog".into(),
                domain: "api.myblog.test".into(),
            },
            Request::RemoveDomain {
                name: "myblog".into(),
                domain: "corp.test".into(),
            },
            Request::SetPrimaryDomain {
                name: "MyBlog".into(),
                domain: "corp.test".into(),
            },
            Request::ResetDomains {
                name: "myblog".into(),
            },
        ] {
            assert_eq!(
                site_needing_url_sync(&req, &router).map(|s| s.name().to_owned()),
                Some("myblog".to_owned()),
                "{req:?} should trigger the WordPress URL sync"
            );
        }
    }

    #[test]
    fn site_needing_url_sync_none_for_non_domain_requests() {
        let router = SiteRouter::new(RouterConfig::with_tld(Tld::new("test").unwrap()));
        assert!(site_needing_url_sync(
            &Request::SetPhp {
                name: "myblog".into(),
                version: PhpVersion::new(8, 3),
            },
            &router
        )
        .is_none());
    }

    #[tokio::test]
    async fn dispatch_ping_returns_pong() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        assert!(matches!(
            dispatch(Request::Ping, &state).await,
            Response::Pong
        ));
    }

    #[tokio::test]
    async fn list_proxies_reports_domains_only_for_a_customised_proxy() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        let target = kaarrot_core::domain::UpstreamTarget::from_url_str("http://127.0.0.1:9011").unwrap();
        let plain = kaarrot_core::domain::ProxySite::new("reverb", target.clone()).unwrap();
        let custom = kaarrot_core::domain::ProxySite::new("app", target).unwrap();
        {
            let mut cfg = state.config.lock().await;
            cfg.proxies.push(plain.clone());
            cfg.proxies.push(custom.clone());
        }
        {
            let corp = kaarrot_core::domain::Domain::parse_subpart("corp").unwrap();
            let mut router = state.router.write().await;
            router.insert_proxy(plain).unwrap();
            router
                .insert_proxy_with_domains(
                    custom,
                    vec![kaarrot_core::domain::Domain::apex("app"), corp.clone()],
                    corp,
                )
                .unwrap();
        }

        match dispatch(Request::ListProxies, &state).await {
            Response::Proxies { proxies, .. } => {
                let plain = proxies.iter().find(|p| p.name == "reverb").unwrap();
                assert_eq!(plain.primary_domain, None);
                assert!(plain.domains.is_empty());
                let custom = proxies.iter().find(|p| p.name == "app").unwrap();
                assert_eq!(custom.primary_domain.as_deref(), Some("corp.test"));
                assert_eq!(custom.domains, ["app.test", "corp.test"]);
            }
            other => panic!("expected Proxies, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn list_proxies_reports_nothing_for_a_name_shadowed_proxy() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        let target = kaarrot_core::domain::UpstreamTarget::from_url_str("http://127.0.0.1:9011").unwrap();
        let shadowed = kaarrot_core::domain::ProxySite::new("app", target).unwrap();
        {
            let mut cfg = state.config.lock().await;
            cfg.proxies.push(shadowed);
        }
        {
            let corp = kaarrot_core::domain::Domain::parse_subpart("corp").unwrap();
            let site = kaarrot_core::domain::Site::parked("app", "/srv/app", kaarrot_core::domain::PhpVersion::new(8, 3))
                .unwrap();
            let mut router = state.router.write().await;
            router
                .insert_with_domains(
                    site,
                    vec![kaarrot_core::domain::Domain::apex("app"), corp.clone()],
                    corp,
                )
                .unwrap();
        }

        match dispatch(Request::ListProxies, &state).await {
            Response::Proxies { proxies, .. } => {
                let shadowed = proxies.iter().find(|p| p.name == "app").unwrap();
                assert_eq!(shadowed.primary_domain, None);
                assert!(shadowed.domains.is_empty());
            }
            other => panic!("expected Proxies, got {other:?}"),
        }
    }

    const SAMPLE_EML: &[u8] = b"From: Example <hello@example.com>\r\n\
To: test@test.com\r\n\
Subject: Captured\r\n\r\nhi\r\n";

    #[tokio::test]
    async fn dispatch_list_mails_empty_then_populated_then_cleared() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());

        match dispatch(Request::ListMails, &state).await {
            Response::Mails { mails } => assert!(mails.is_empty()),
            other => panic!("expected Mails, got {other:?}"),
        }

        state.mail_store.append(SAMPLE_EML).await.unwrap();
        let id = match dispatch(Request::ListMails, &state).await {
            Response::Mails { mails } => {
                assert_eq!(mails.len(), 1);
                assert_eq!(mails[0].subject, "Captured");
                mails[0].id.clone()
            }
            other => panic!("expected Mails, got {other:?}"),
        };

        match dispatch(Request::GetMail { id: id.clone() }, &state).await {
            Response::Mail { mail } => assert_eq!(mail.subject, "Captured"),
            other => panic!("expected Mail, got {other:?}"),
        }

        match dispatch(
            Request::GetMail {
                id: "999999".into(),
            },
            &state,
        )
        .await
        {
            Response::Error { code, .. } => assert!(matches!(code, ErrorCode::NotFound)),
            other => panic!("expected NotFound, got {other:?}"),
        }

        assert!(matches!(
            dispatch(Request::ClearMails, &state).await,
            Response::Ok
        ));
        match dispatch(Request::ListMails, &state).await {
            Response::Mails { mails } => assert!(mails.is_empty()),
            other => panic!("expected empty Mails, got {other:?}"),
        }
    }

    async fn status_mail(state: &DaemonState) -> kaarrot_ipc::base::MailStatus {
        match dispatch(Request::Status, state).await {
            Response::Status { report } => report.mail.expect("status should carry mail"),
            other => panic!("expected Status, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn dispatch_status_includes_mail() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());

        let empty = status_mail(&state).await;
        assert!(empty.enabled);
        assert_eq!(empty.port, kaarrot_config::DEFAULT_MAIL_PORT);
        assert!(!empty.listening);
        assert_eq!(empty.count, 0);
        assert_eq!(empty.unread, 0);

        state
            .mail_store
            .append(b"From: a@b.c\r\nTo: d@e.f\r\nSubject: Hi\r\n\r\nbody\r\n")
            .await
            .unwrap();
        let seeded = status_mail(&state).await;
        assert_eq!(seeded.count, 1);
        assert_eq!(seeded.unread, 1);

        state
            .mail_store
            .mark_read(&["000000".to_string()])
            .await
            .unwrap();
        let read = status_mail(&state).await;
        assert_eq!(read.count, 1);
        assert_eq!(read.unread, 0);
    }

    #[tokio::test]
    async fn dispatch_set_mail_port_persists_and_rejects_zero() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());

        match dispatch(Request::SetMailPort { port: 0 }, &state).await {
            Response::Error { code, .. } => assert!(matches!(code, ErrorCode::Internal)),
            other => panic!("expected Error, got {other:?}"),
        }

        assert!(matches!(
            dispatch(Request::SetMailPort { port: 3030 }, &state).await,
            Response::Ok
        ));
        assert_eq!(state.config.lock().await.mail.port, 3030);

        assert!(matches!(
            dispatch(Request::SetMailEnabled { enabled: true }, &state).await,
            Response::Ok
        ));
        assert!(state.config.lock().await.mail.enabled);

        let reloaded = kaarrot_config::Config::load(&state.config_path).unwrap();
        assert_eq!(reloaded.mail.port, 3030);
        assert!(reloaded.mail.enabled);
    }

    #[tokio::test]
    async fn dispatch_list_sites_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        match dispatch(Request::ListSites, &state).await {
            Response::Sites { sites } => assert!(sites.is_empty()),
            other => panic!("expected Sites, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn park_lists_child_and_persists() {
        let tmp = tempfile::tempdir().unwrap();
        let sites_root = tmp.path().join("sites");
        std::fs::create_dir_all(sites_root.join("blog")).unwrap();
        let state = state_in(tmp.path());

        let resp = dispatch(
            Request::Park {
                path: sites_root.clone(),
            },
            &state,
        )
        .await;
        assert!(matches!(resp, Response::Ok), "got {resp:?}");

        match dispatch(Request::ListSites, &state).await {
            Response::Sites { sites } => {
                let names: Vec<&str> = sites.iter().map(|e| e.site.name()).collect();
                assert_eq!(names, vec!["blog"]);
            }
            other => panic!("expected Sites, got {other:?}"),
        }
        assert!(state.config_path.exists());
        assert!(!state.config.lock().await.parked.paths.is_empty());
    }

    #[tokio::test]
    async fn link_then_duplicate_is_already_exists() {
        let tmp = tempfile::tempdir().unwrap();
        let docroot = tmp.path().join("foo");
        std::fs::create_dir_all(&docroot).unwrap();
        let state = state_in(tmp.path());

        let ok = dispatch(
            Request::Link {
                name: "foo".into(),
                path: docroot.clone(),
            },
            &state,
        )
        .await;
        assert!(matches!(ok, Response::Ok), "got {ok:?}");

        let dup = dispatch(
            Request::Link {
                name: "foo".into(),
                path: docroot,
            },
            &state,
        )
        .await;
        match dup {
            Response::Error { code, .. } => assert_eq!(code, ErrorCode::AlreadyExists),
            other => panic!("expected AlreadyExists error, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn link_auto_detects_web_root_for_laravel() {
        let tmp = tempfile::tempdir().unwrap();
        let docroot = tmp.path().join("app");
        std::fs::create_dir_all(docroot.join("public")).unwrap();
        std::fs::write(docroot.join("artisan"), b"").unwrap();
        std::fs::write(docroot.join("public/index.php"), b"").unwrap();
        let state = state_in(tmp.path());

        let ok = dispatch(
            Request::Link {
                name: "app".into(),
                path: docroot,
            },
            &state,
        )
        .await;
        assert!(matches!(ok, Response::Ok), "got {ok:?}");
        assert_eq!(
            web_subpath_of(&state, "app").await,
            std::path::PathBuf::from("public")
        );
    }

    #[tokio::test]
    async fn link_plain_php_serves_document_root() {
        let tmp = tempfile::tempdir().unwrap();
        let docroot = tmp.path().join("plain");
        std::fs::create_dir_all(&docroot).unwrap();
        let state = state_in(tmp.path());

        let ok = dispatch(
            Request::Link {
                name: "plain".into(),
                path: docroot,
            },
            &state,
        )
        .await;
        assert!(matches!(ok, Response::Ok), "got {ok:?}");
        assert_eq!(
            web_subpath_of(&state, "plain").await,
            std::path::PathBuf::new()
        );
    }

    #[tokio::test]
    async fn set_web_root_explicit_then_auto_on_linked_site() {
        let tmp = tempfile::tempdir().unwrap();
        let docroot = tmp.path().join("app");
        std::fs::create_dir_all(docroot.join("public")).unwrap();
        std::fs::write(docroot.join("artisan"), b"").unwrap();
        std::fs::write(docroot.join("public/index.php"), b"").unwrap();
        let state = state_in(tmp.path());

        dispatch(
            Request::Link {
                name: "app".into(),
                path: docroot.clone(),
            },
            &state,
        )
        .await;

        let ok = dispatch(
            Request::SetWebRoot {
                name: "app".into(),
                path: Some("public".into()),
            },
            &state,
        )
        .await;
        assert!(matches!(ok, Response::Ok), "got {ok:?}");
        let subpath = web_subpath_of(&state, "app").await;
        assert_eq!(subpath, std::path::PathBuf::from("public"));

        let ok = dispatch(
            Request::SetWebRoot {
                name: "app".into(),
                path: None,
            },
            &state,
        )
        .await;
        assert!(matches!(ok, Response::Ok), "got {ok:?}");
        assert_eq!(
            web_subpath_of(&state, "app").await,
            std::path::PathBuf::from("public")
        );
    }

    #[tokio::test]
    async fn set_web_root_outside_document_root_is_invalid_path() {
        let tmp = tempfile::tempdir().unwrap();
        let docroot = tmp.path().join("app");
        std::fs::create_dir_all(&docroot).unwrap();
        std::fs::create_dir_all(tmp.path().join("outside")).unwrap();
        let state = state_in(tmp.path());
        dispatch(
            Request::Link {
                name: "app".into(),
                path: docroot,
            },
            &state,
        )
        .await;

        let resp = dispatch(
            Request::SetWebRoot {
                name: "app".into(),
                path: Some(tmp.path().join("outside").to_string_lossy().into_owned()),
            },
            &state,
        )
        .await;
        match resp {
            Response::Error { code, .. } => assert_eq!(code, ErrorCode::InvalidPath),
            other => panic!("expected InvalidPath, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn set_web_root_unknown_site_is_not_found() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        let resp = dispatch(
            Request::SetWebRoot {
                name: "ghost".into(),
                path: None,
            },
            &state,
        )
        .await;
        match resp {
            Response::Error { code, .. } => assert_eq!(code, ErrorCode::NotFound),
            other => panic!("expected NotFound, got {other:?}"),
        }
    }

    async fn web_subpath_of(state: &DaemonState, name: &str) -> std::path::PathBuf {
        match dispatch(Request::ListSites, state).await {
            Response::Sites { sites } => sites
                .iter()
                .find(|s| s.site.name() == name)
                .unwrap_or_else(|| panic!("site {name} not found"))
                .site
                .web_subpath()
                .to_path_buf(),
            other => panic!("expected Sites, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn park_nonexistent_is_invalid_path() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        match dispatch(
            Request::Park {
                path: tmp.path().join("does-not-exist"),
            },
            &state,
        )
        .await
        {
            Response::Error { code, .. } => assert_eq!(code, ErrorCode::InvalidPath),
            other => panic!("expected InvalidPath, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn unlink_unknown_is_not_found() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        match dispatch(
            Request::Unlink {
                name: "ghost".into(),
            },
            &state,
        )
        .await
        {
            Response::Error { code, .. } => assert_eq!(code, ErrorCode::NotFound),
            other => panic!("expected NotFound, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn use_overrides_parked_site_keeping_kind_mixed_case() {
        let tmp = tempfile::tempdir().unwrap();
        let sites_root = tmp.path().join("sites");
        std::fs::create_dir_all(sites_root.join("blog")).unwrap();
        let state = state_in(tmp.path());
        dispatch(Request::Park { path: sites_root }, &state).await;

        let resp = dispatch(
            Request::SetPhp {
                name: "Blog".into(),
                version: PhpVersion::new(8, 4),
            },
            &state,
        )
        .await;
        assert!(matches!(resp, Response::Ok), "got {resp:?}");

        match dispatch(Request::ListSites, &state).await {
            Response::Sites { sites } => {
                let blog = sites.iter().find(|s| s.site.name() == "blog").unwrap();
                assert_eq!(blog.site.php(), PhpVersion::new(8, 4));
                assert_eq!(blog.site.kind(), kaarrot_core::domain::SiteKind::Parked);
            }
            other => panic!("expected Sites, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn list_parked_and_unpark_roundtrip() {
        let tmp = tempfile::tempdir().unwrap();
        let populated = tmp.path().join("populated");
        std::fs::create_dir_all(populated.join("blog")).unwrap();
        let empty = tmp.path().join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        let state = state_in(tmp.path());
        dispatch(Request::Park { path: populated }, &state).await;
        dispatch(Request::Park { path: empty }, &state).await;

        let parked = match dispatch(Request::ListParked, &state).await {
            Response::Parked { paths } => paths,
            other => panic!("expected Parked, got {other:?}"),
        };
        assert_eq!(parked.len(), 2, "both roots registered: {parked:?}");
        let mut sorted = parked.clone();
        sorted.sort();
        assert_eq!(parked, sorted, "ListParked must be sorted");
        let populated_root = parked
            .iter()
            .find(|p| p.ends_with("populated"))
            .unwrap()
            .clone();

        let resp = dispatch(
            Request::Unpark {
                path: populated_root.clone(),
            },
            &state,
        )
        .await;
        assert!(matches!(resp, Response::Ok), "got {resp:?}");

        match dispatch(Request::ListParked, &state).await {
            Response::Parked { paths } => {
                assert_eq!(paths.len(), 1);
                assert!(paths[0].ends_with("empty"));
            }
            other => panic!("expected Parked, got {other:?}"),
        }
        match dispatch(Request::ListSites, &state).await {
            Response::Sites { sites } => {
                assert!(
                    sites.iter().all(|s| s.site.name() != "blog"),
                    "blog should be gone after un-park: {sites:?}"
                );
            }
            other => panic!("expected Sites, got {other:?}"),
        }

        let resp = dispatch(
            Request::Unpark {
                path: populated_root,
            },
            &state,
        )
        .await;
        assert!(matches!(resp, Response::Ok), "absent un-park: got {resp:?}");
    }

    #[tokio::test]
    async fn set_secure_overrides_parked_keeping_kind_and_flips_flag() {
        let tmp = tempfile::tempdir().unwrap();
        let sites_root = tmp.path().join("sites");
        std::fs::create_dir_all(sites_root.join("blog")).unwrap();
        let state = state_in(tmp.path());
        dispatch(Request::Park { path: sites_root }, &state).await;

        let resp = dispatch(
            Request::SetSecure {
                name: "Blog".into(),
                secure: true,
            },
            &state,
        )
        .await;
        assert!(matches!(resp, Response::Ok), "got {resp:?}");

        match dispatch(Request::ListSites, &state).await {
            Response::Sites { sites } => {
                let blog = sites.iter().find(|s| s.site.name() == "blog").unwrap();
                assert!(blog.site.secure());
                assert_eq!(blog.site.kind(), kaarrot_core::domain::SiteKind::Parked);
            }
            other => panic!("expected Sites, got {other:?}"),
        }

        let resp = dispatch(
            Request::SetSecure {
                name: "blog".into(),
                secure: false,
            },
            &state,
        )
        .await;
        assert!(matches!(resp, Response::Ok), "got {resp:?}");
        match dispatch(Request::ListSites, &state).await {
            Response::Sites { sites } => {
                let blog = sites.iter().find(|s| s.site.name() == "blog").unwrap();
                assert!(!blog.site.secure());
            }
            other => panic!("expected Sites, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn dispatch_daemon_info_reports_runtime_facts() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        match dispatch(Request::DaemonInfo, &state).await {
            Response::Info {
                dns_addr,
                tld,
                ca_path,
                ca_fingerprint,
                http_port,
                https_port,
                fallback_http,
                fallback_https,
                dns_port,
                lan_ip,
            } => {
                assert_eq!(dns_addr, state.dns_addr);
                assert_eq!(tld, "test");
                assert_eq!(ca_path, state.ca_path);
                assert_eq!(ca_fingerprint, state.ca_fingerprint.to_hex());
                assert_eq!(ca_fingerprint.len(), 64);
                assert_eq!(http_port, state.http.bound);
                assert_eq!(https_port, state.https.bound);
                assert_eq!(fallback_http, 8080);
                assert_eq!(fallback_https, 8443);
                assert_eq!(dns_port, state.config.lock().await.dns_port);
                assert_eq!(lan_ip, None, "LAN off by default -> no LAN IP");
            }
            other => panic!("expected Info, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn dispatch_set_dns_port_rejects_zero_and_persists_valid() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());

        match dispatch(Request::SetDnsPort { port: 0 }, &state).await {
            Response::Error { code, .. } => assert!(matches!(code, ErrorCode::Internal)),
            other => panic!("expected Error, got {other:?}"),
        }

        assert!(matches!(
            dispatch(Request::SetDnsPort { port: 5354 }, &state).await,
            Response::Ok
        ));
        assert_eq!(state.config.lock().await.dns_port, 5354);
        let reloaded = kaarrot_config::Config::load(&state.config_path).unwrap();
        assert_eq!(reloaded.dns_port, 5354);
    }

    #[tokio::test]
    async fn dispatch_group_mutations_persist_without_router_churn() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());

        for name in ["Blog", "Shop"] {
            assert!(matches!(
                dispatch(Request::CreateGroup { name: name.into() }, &state).await,
                Response::Ok
            ));
        }
        assert!(matches!(
            dispatch(
                Request::SetSiteGroup {
                    site: "api".into(),
                    group: Some("Blog".into()),
                },
                &state,
            )
            .await,
            Response::Ok
        ));

        match dispatch(Request::ListGroups, &state).await {
            Response::Groups { order, members } => {
                assert_eq!(order, vec!["Blog".to_string(), "Shop".to_string()]);
                assert_eq!(members.get("api").map(String::as_str), Some("Blog"));
            }
            other => panic!("expected Groups, got {other:?}"),
        }
        let reloaded = kaarrot_config::Config::load(&state.config_path).unwrap();
        assert_eq!(
            reloaded.groups.order,
            vec!["Blog".to_string(), "Shop".to_string()]
        );
        assert_eq!(
            reloaded.groups.members.get("api").map(String::as_str),
            Some("Blog")
        );

        let not_notified = tokio::time::timeout(
            std::time::Duration::from_millis(50),
            state.watch_dirty.notified(),
        )
        .await;
        assert!(
            not_notified.is_err(),
            "a group mutation must not notify watch_dirty"
        );

        let dir = tmp.path().join("sites");
        std::fs::create_dir_all(&dir).unwrap();
        assert!(matches!(
            dispatch(Request::Park { path: dir }, &state).await,
            Response::Ok
        ));
        let notified = tokio::time::timeout(
            std::time::Duration::from_millis(50),
            state.watch_dirty.notified(),
        )
        .await;
        assert!(
            notified.is_ok(),
            "a site mutation should notify watch_dirty"
        );
    }

    #[tokio::test]
    async fn dispatch_cached_update_status_uncached_reports_running_version() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());

        match dispatch(Request::CachedUpdateStatus, &state).await {
            Response::UpdateStatus {
                source,
                available,
                target,
                checked_at_epoch,
                ..
            } => {
                assert!(matches!(source, kaarrot_ipc::base::UpdateSource::Cached));
                assert!(!available);
                assert!(target.is_none());
                assert!(checked_at_epoch.is_none());
            }
            other => panic!("expected UpdateStatus, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn dispatch_status_reports_runtime_facts() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        match dispatch(Request::Status, &state).await {
            Response::Status { report } => {
                assert_eq!(report.tld, "test");
                assert_eq!(report.default_php, PhpVersion::new(8, 3));
                assert_eq!(report.daemon_pid, std::process::id());
                assert!(report.http.fell_back);
                assert_eq!(report.http.requested, 80);
                assert_eq!(report.http.bound, 8080);
                assert!(report.php.is_empty());
            }
            other => panic!("expected Status, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn dispatch_diagnose_flags_missing_php() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        match dispatch(Request::Diagnose, &state).await {
            Response::Diagnoses { items } => {
                assert!(items
                    .iter()
                    .any(|d| d.code == kaarrot_ipc::base::DiagnosisCode::NoPhpInstalled));
            }
            other => panic!("expected Diagnoses, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn dispatch_diagnose_flags_a_reserved_key_in_the_local_override_file() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        let path = kaarrot_services::base::version::local_override_path(&state.dirs, "mysql", "cnf");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"[mysqld]\nbind-address = 0.0.0.0\n").unwrap();

        match dispatch(Request::Diagnose, &state).await {
            Response::Diagnoses { items } => {
                let finding = items
                    .iter()
                    .find(|d| d.code == kaarrot_ipc::base::DiagnosisCode::ServiceOverrideInvalid)
                    .expect("override finding present");
                assert!(finding.detail.contains("bind-address"), "{finding:?}");
                assert!(finding.detail.contains("50-local.cnf"), "{finding:?}");
            }
            other => panic!("expected Diagnoses, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn dispatch_doctor_fix_with_no_pools_is_noop_but_reports_manual() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        match dispatch(Request::DoctorFix, &state).await {
            Response::DoctorFix { report } => {
                assert!(report.performed.is_empty());
                assert!(report
                    .manual
                    .iter()
                    .any(|d| d.severity == kaarrot_ipc::base::Severity::Fail));
            }
            other => panic!("expected DoctorFix, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn dispatch_doctor_fix_rebuilds_missing_php_ca_bundle() {
        let tmp = tempfile::tempdir().unwrap();
        let mut state = state_in(tmp.path());
        std::fs::create_dir_all(&state.dirs.data).unwrap();
        let validity = kaarrot_tls::Validity::new(
            time::OffsetDateTime::now_utc() - time::Duration::days(1),
            time::OffsetDateTime::now_utc() + time::Duration::days(365),
        )
        .unwrap();
        let ca = kaarrot_tls::CertAuthority::generate(kaarrot_core::domain::CA_COMMON_NAME, validity).unwrap();
        std::fs::write(&state.ca_path, ca.cert_pem()).unwrap();
        state.php_ca_bundle = Some(state.dirs.data.join("cacert.pem"));

        match dispatch(Request::DoctorFix, &state).await {
            Response::DoctorFix { report } => {
                let fix = report
                    .performed
                    .iter()
                    .find(|r| r.code == kaarrot_ipc::base::DiagnosisCode::PhpCaNotTrusted)
                    .expect("rebuild fix should have run");
                if fix.ok {
                    let bundle =
                        std::fs::read_to_string(state.dirs.data.join("cacert.pem")).unwrap();
                    assert!(bundle.contains(ca.cert_pem().trim()));
                }
            }
            other => panic!("expected DoctorFix, got {other:?}"),
        }
    }

    fn fake_install(dirs: &PlatformDirs, v: PhpVersion) {
        fake_install_patch(dirs, v, &format!("{}.{}.0", v.major, v.minor));
    }

    fn fake_install_patch(dirs: &PlatformDirs, v: PhpVersion, full: &str) {
        let base = dirs
            .data
            .join("php")
            .join(format!("php-{}.{}", v.major, v.minor));
        std::fs::create_dir_all(base.join("sbin")).unwrap();
        std::fs::create_dir_all(base.join("bin")).unwrap();
        std::fs::write(base.join("sbin").join("php-fpm"), b"x").unwrap();
        std::fs::write(base.join("bin").join("php"), b"x").unwrap();
        std::fs::write(base.join("php-fpm.exe"), b"x").unwrap();
        std::fs::write(base.join("php.exe"), b"x").unwrap();
        std::fs::write(base.join(".kaarrot-version"), full).unwrap();
    }

    #[tokio::test]
    async fn dispatch_list_php_reports_installed_and_default() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        fake_install(&state.dirs, PhpVersion::new(8, 4));
        match dispatch(Request::ListPhp, &state).await {
            Response::PhpVersions {
                installed, default, ..
            } => {
                assert!(
                    installed.contains(&PhpVersion::new(8, 4)),
                    "got {installed:?}"
                );
                assert_eq!(default, PhpVersion::new(8, 3));
            }
            other => panic!("expected PhpVersions, got {other:?}"),
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn dispatch_restart_daemon_arms_flag_and_oks() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        assert!(!state
            .restart_requested
            .load(std::sync::atomic::Ordering::Acquire));
        let resp = dispatch(Request::RestartDaemon, &state).await;
        assert!(matches!(resp, Response::Ok), "got {resp:?}");
        assert!(state
            .restart_requested
            .load(std::sync::atomic::Ordering::Acquire));
    }

    #[tokio::test]
    async fn dispatch_set_default_php_requires_installed() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        match dispatch(
            Request::SetDefaultPhp {
                version: PhpVersion::new(8, 5),
            },
            &state,
        )
        .await
        {
            Response::Error { code, .. } => assert_eq!(code, ErrorCode::NotFound),
            other => panic!("expected NotFound, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn dispatch_set_default_php_sets_config_and_shim() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        fake_install(&state.dirs, PhpVersion::new(8, 4));
        let resp = dispatch(
            Request::SetDefaultPhp {
                version: PhpVersion::new(8, 4),
            },
            &state,
        )
        .await;
        assert!(matches!(resp, Response::Ok), "got {resp:?}");
        assert_eq!(state.config.lock().await.php.default, PhpVersion::new(8, 4));

        #[cfg(unix)]
        {
            let shim = state.dirs.data.join("bin").join("php");
            assert_eq!(
                std::fs::read_link(shim).unwrap(),
                kaarrot_sibling().expect("kaarrot sibling resolves in tests")
            );
        }
    }

    #[tokio::test]
    async fn restart_php_not_installed_is_not_found() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        match dispatch(
            Request::RestartPhp {
                version: PhpVersion::new(8, 5),
            },
            &state,
        )
        .await
        {
            Response::Error { code, .. } => assert_eq!(code, ErrorCode::NotFound),
            other => panic!("expected NotFound, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn uninstall_php_not_installed_is_not_found() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        match dispatch(
            Request::UninstallPhp {
                version: PhpVersion::new(8, 5),
            },
            &state,
        )
        .await
        {
            Response::Error { code, .. } => assert_eq!(code, ErrorCode::NotFound),
            other => panic!("expected NotFound, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn uninstall_php_blocked_when_in_use_by_site() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        fake_install(&state.dirs, PhpVersion::new(8, 4));
        fake_install(&state.dirs, PhpVersion::new(8, 5));
        let app_dir = tmp.path().join("app");
        std::fs::create_dir_all(&app_dir).unwrap();
        dispatch(
            Request::Link {
                name: "app".into(),
                path: app_dir,
            },
            &state,
        )
        .await;
        dispatch(
            Request::SetPhp {
                name: "app".into(),
                version: PhpVersion::new(8, 5),
            },
            &state,
        )
        .await;

        match dispatch(
            Request::UninstallPhp {
                version: PhpVersion::new(8, 5),
            },
            &state,
        )
        .await
        {
            Response::Error { code, message } => {
                assert_eq!(code, ErrorCode::InvalidPath);
                assert!(message.contains("app"), "{message}");
            }
            other => panic!("expected InvalidPath (in use), got {other:?}"),
        }
    }

    #[tokio::test]
    async fn uninstall_php_blocked_when_default_with_others() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        fake_install(&state.dirs, PhpVersion::new(8, 4));
        fake_install(&state.dirs, PhpVersion::new(8, 5));
        dispatch(
            Request::SetDefaultPhp {
                version: PhpVersion::new(8, 4),
            },
            &state,
        )
        .await;
        match dispatch(
            Request::UninstallPhp {
                version: PhpVersion::new(8, 4),
            },
            &state,
        )
        .await
        {
            Response::Error { code, message } => {
                assert_eq!(code, ErrorCode::InvalidPath);
                assert!(message.contains("default"), "{message}");
            }
            other => panic!("expected InvalidPath (is default), got {other:?}"),
        }
    }

    #[tokio::test]
    async fn uninstall_php_succeeds_and_removes_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        fake_install(&state.dirs, PhpVersion::new(8, 4));
        fake_install(&state.dirs, PhpVersion::new(8, 5));
        dispatch(
            Request::SetDefaultPhp {
                version: PhpVersion::new(8, 4),
            },
            &state,
        )
        .await;

        let dir = state.dirs.data.join("php").join("php-8.5");
        assert!(dir.exists());
        match dispatch(
            Request::UninstallPhp {
                version: PhpVersion::new(8, 5),
            },
            &state,
        )
        .await
        {
            Response::PhpVersions { installed, .. } => {
                assert!(!installed.contains(&PhpVersion::new(8, 5)), "{installed:?}");
                assert!(installed.contains(&PhpVersion::new(8, 4)));
            }
            other => panic!("expected PhpVersions, got {other:?}"),
        }
        assert!(!dir.exists(), "version dir should be removed");
    }

    #[tokio::test]
    async fn set_default_php_changes_fallback_for_new_sites() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        fake_install(&state.dirs, PhpVersion::new(8, 4));
        let app_dir = tmp.path().join("app");
        std::fs::create_dir_all(&app_dir).unwrap();

        assert!(matches!(
            dispatch(
                Request::SetDefaultPhp {
                    version: PhpVersion::new(8, 4)
                },
                &state
            )
            .await,
            Response::Ok
        ));
        assert!(matches!(
            dispatch(
                Request::Link {
                    name: "app".into(),
                    path: app_dir,
                },
                &state
            )
            .await,
            Response::Ok
        ));
        match dispatch(Request::ListSites, &state).await {
            Response::Sites { sites } => {
                let app = sites.iter().find(|s| s.site.name() == "app").unwrap();
                assert_eq!(app.site.php(), PhpVersion::new(8, 4));
            }
            other => panic!("expected Sites, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn set_php_settings_persists_validates_and_resets() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());

        let resp = dispatch(
            Request::SetPhpSettings {
                settings: std::collections::BTreeMap::from([
                    ("memory_limit".to_string(), "512M".to_string()),
                    ("display_errors".to_string(), "on".to_string()),
                ]),
            },
            &state,
        )
        .await;
        match resp {
            Response::PhpVersions { settings, .. } => {
                assert_eq!(
                    settings.get("memory_limit").map(String::as_str),
                    Some("512M")
                );
                assert_eq!(
                    settings.get("display_errors").map(String::as_str),
                    Some("On")
                );
            }
            other => panic!("expected PhpVersions, got {other:?}"),
        }
        assert_eq!(
            state
                .config
                .lock()
                .await
                .php
                .settings
                .get("memory_limit")
                .map(String::as_str),
            Some("512M")
        );

        assert!(matches!(
            dispatch(
                Request::SetPhpSettings {
                    settings: std::collections::BTreeMap::from([(
                        "memory_limit".to_string(),
                        "bogus".to_string()
                    )]),
                },
                &state,
            )
            .await,
            Response::Error { .. }
        ));
        assert_eq!(
            state
                .config
                .lock()
                .await
                .php
                .settings
                .get("memory_limit")
                .map(String::as_str),
            Some("512M")
        );

        let resp = dispatch(
            Request::SetPhpSettings {
                settings: std::collections::BTreeMap::from([(
                    "memory_limit".to_string(),
                    String::new(),
                )]),
            },
            &state,
        )
        .await;
        match resp {
            Response::PhpVersions { settings, .. } => {
                assert!(!settings.contains_key("memory_limit"));
                assert!(settings.contains_key("display_errors"));
            }
            other => panic!("expected PhpVersions, got {other:?}"),
        }
    }

    async fn set_version_setting(
        state: &DaemonState,
        version: PhpVersion,
        name: &str,
        value: &str,
    ) -> Response {
        dispatch(
            Request::SetPhpVersionSettings {
                version,
                settings: std::collections::BTreeMap::from([(name.to_string(), value.to_string())]),
            },
            state,
        )
        .await
    }

    async fn set_directive(
        state: &DaemonState,
        version: PhpVersion,
        name: &str,
        value: &str,
    ) -> Response {
        dispatch(
            Request::SetPhpDirectives {
                version,
                directives: std::collections::BTreeMap::from([(
                    name.to_string(),
                    value.to_string(),
                )]),
            },
            state,
        )
        .await
    }

    #[tokio::test]
    async fn set_php_version_settings_persists_canonicalises_and_falls_back() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        let v83 = PhpVersion::new(8, 3);
        fake_install(&state.dirs, v83);

        assert!(matches!(
            set_version_setting(&state, PhpVersion::new(8, 5), "memory_limit", "1G").await,
            Response::Error {
                code: ErrorCode::NotFound,
                ..
            }
        ));

        let _ = set_version_setting(&state, v83, "memory_limit", "1G").await;
        match set_version_setting(&state, v83, "display_errors", "off").await {
            Response::PhpVersions {
                version_settings, ..
            } => {
                let map = version_settings.get(&v83).expect("8.3 overrides present");
                assert_eq!(map.get("memory_limit").map(String::as_str), Some("1G"));
                assert_eq!(map.get("display_errors").map(String::as_str), Some("Off"));
            }
            other => panic!("expected PhpVersions, got {other:?}"),
        }

        assert!(matches!(
            set_version_setting(&state, v83, "memory_limit", "bogus").await,
            Response::Error { .. }
        ));
        assert!(matches!(
            set_version_setting(&state, v83, "allow_url_fopen", "1").await,
            Response::Error { .. }
        ));
        assert_eq!(
            state
                .config
                .lock()
                .await
                .php
                .version_settings
                .get(&v83)
                .and_then(|m| m.get("memory_limit"))
                .map(String::as_str),
            Some("1G")
        );

        let _ = set_version_setting(&state, v83, "memory_limit", "").await;
        match set_version_setting(&state, v83, "display_errors", "").await {
            Response::PhpVersions {
                version_settings, ..
            } => {
                assert!(
                    !version_settings.contains_key(&v83),
                    "emptied override map must drop the version key"
                );
            }
            other => panic!("expected PhpVersions, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn set_php_directives_persists_rejects_reserved_and_removes() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        let v83 = PhpVersion::new(8, 3);
        fake_install(&state.dirs, v83);

        assert!(matches!(
            set_directive(&state, PhpVersion::new(8, 5), "xdebug.mode", "debug").await,
            Response::Error {
                code: ErrorCode::NotFound,
                ..
            }
        ));

        match set_directive(&state, v83, "xdebug.mode", "debug").await {
            Response::PhpVersions { directives, .. } => {
                assert_eq!(
                    directives
                        .get(&v83)
                        .and_then(|m| m.get("xdebug.mode"))
                        .map(String::as_str),
                    Some("debug")
                );
            }
            other => panic!("expected PhpVersions, got {other:?}"),
        }

        for (name, value) in [
            ("memory_limit", "1G"),
            ("extension", "/evil.so"),
            ("zend_extension", "/evil.so"),
            ("openssl.cafile", "/evil.pem"),
            ("1bad", "x"),
            ("bad name", "x"),
            ("xdebug.mode", "debug; evil"),
        ] {
            assert!(
                matches!(
                    set_directive(&state, v83, name, value).await,
                    Response::Error {
                        code: ErrorCode::InvalidPath,
                        ..
                    }
                ),
                "{name}={value} should be rejected"
            );
        }
        assert_eq!(
            state
                .config
                .lock()
                .await
                .php
                .directives
                .get(&v83)
                .map(std::collections::BTreeMap::len),
            Some(1)
        );

        match set_directive(&state, v83, "xdebug.mode", "").await {
            Response::PhpVersions { directives, .. } => {
                assert!(
                    !directives.contains_key(&v83),
                    "emptied directive map must drop the version key"
                );
            }
            other => panic!("expected PhpVersions, got {other:?}"),
        }
    }

    async fn set_pool(
        state: &DaemonState,
        version: PhpVersion,
        name: &str,
        value: &str,
    ) -> Response {
        dispatch(
            Request::SetPhpPoolSettings {
                version,
                settings: std::collections::BTreeMap::from([(name.to_string(), value.to_string())]),
            },
            state,
        )
        .await
    }

    #[tokio::test]
    async fn set_php_pool_settings_persists_validates_and_removes() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        let v83 = PhpVersion::new(8, 3);
        fake_install(&state.dirs, v83);

        assert!(matches!(
            set_pool(&state, PhpVersion::new(8, 5), "max_children", "32").await,
            Response::Error {
                code: ErrorCode::NotFound,
                ..
            }
        ));

        match set_pool(&state, v83, "max_children", "32").await {
            Response::PhpVersions { pool, .. } => {
                assert_eq!(
                    pool.get(&v83)
                        .and_then(|m| m.get("max_children"))
                        .map(String::as_str),
                    Some("32")
                );
            }
            other => panic!("expected PhpVersions, got {other:?}"),
        }

        for (name, value) in [
            ("max_children", "0"),
            ("max_children", "1025"),
            ("max_children", "abc"),
            ("max_children", "-1"),
            ("start_servers", "4"),
            ("pm.max_children", "32"),
        ] {
            assert!(
                matches!(
                    set_pool(&state, v83, name, value).await,
                    Response::Error {
                        code: ErrorCode::InvalidPath,
                        ..
                    }
                ),
                "{name}={value} should be rejected"
            );
        }
        assert_eq!(
            state
                .config
                .lock()
                .await
                .php
                .pool
                .get(&v83)
                .and_then(|m| m.get("max_children"))
                .map(String::as_str),
            Some("32")
        );

        match set_pool(&state, v83, "max_children", "064").await {
            Response::PhpVersions { pool, .. } => {
                assert_eq!(
                    pool.get(&v83)
                        .and_then(|m| m.get("max_children"))
                        .map(String::as_str),
                    Some("64"),
                    "value must persist canonically"
                );
            }
            other => panic!("expected PhpVersions, got {other:?}"),
        }

        match set_pool(&state, v83, "max_children", "").await {
            Response::PhpVersions { pool, .. } => {
                assert!(
                    !pool.contains_key(&v83),
                    "emptied pool map must drop the version key"
                );
            }
            other => panic!("expected PhpVersions, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn pool_settings_are_refused_through_the_directives_path() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        let v83 = PhpVersion::new(8, 3);
        fake_install(&state.dirs, v83);

        match set_directive(&state, v83, "pm.max_children", "32").await {
            Response::Error {
                code: ErrorCode::InvalidPath,
                message,
            } => assert!(message.contains("kaarrot php pool"), "got: {message}"),
            other => panic!("expected InvalidPath, got {other:?}"),
        }
        assert!(state.config.lock().await.php.directives.is_empty());
    }

    #[tokio::test]
    async fn add_php_extension_uninstalled_version_is_not_found() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        let resp = dispatch(
            Request::AddPhpExtension {
                version: PhpVersion::new(8, 5),
                path: "/a/scrypt.so".to_string(),
                name: None,
                zend: false,
            },
            &state,
        )
        .await;
        assert!(matches!(
            resp,
            Response::Error {
                code: ErrorCode::NotFound,
                ..
            }
        ));
    }

    #[tokio::test]
    async fn add_php_extension_invalid_path_rejected_before_probe() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        fake_install(&state.dirs, PhpVersion::new(8, 5));
        let resp = dispatch(
            Request::AddPhpExtension {
                version: PhpVersion::new(8, 5),
                path: "relative/scrypt.so".to_string(),
                name: None,
                zend: false,
            },
            &state,
        )
        .await;
        assert!(matches!(
            resp,
            Response::Error {
                code: ErrorCode::InvalidPath,
                ..
            }
        ));
        assert!(state.config.lock().await.php.extensions.is_empty());
    }

    #[tokio::test]
    async fn remove_and_list_php_extensions() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        {
            let mut cfg = state.config.lock().await;
            let mut new = cfg.clone();
            new.php.extensions.insert(
                PhpVersion::new(8, 5),
                vec![kaarrot_config::ExtEntry {
                    name: "scrypt".to_string(),
                    path: "/a/scrypt.so".to_string(),
                    zend: false,
                }],
            );
            new.save(&state.config_path).unwrap();
            *cfg = new;
        }

        match dispatch(Request::ListPhpExtensions, &state).await {
            Response::PhpExtensions { by_version } => {
                let list = by_version.get(&PhpVersion::new(8, 5)).unwrap();
                assert_eq!(list.len(), 1);
                assert_eq!(list[0].name, "scrypt");
                assert!(!list[0].present, "missing .so should read as not present");
            }
            other => panic!("expected PhpExtensions, got {other:?}"),
        }

        match dispatch(
            Request::RemovePhpExtension {
                version: PhpVersion::new(8, 5),
                name: "nope".to_string(),
            },
            &state,
        )
        .await
        {
            Response::Error {
                code: ErrorCode::NotFound,
                ..
            } => {}
            other => panic!("expected NotFound, got {other:?}"),
        }

        match dispatch(
            Request::RemovePhpExtension {
                version: PhpVersion::new(8, 5),
                name: "scrypt".to_string(),
            },
            &state,
        )
        .await
        {
            Response::PhpExtensions { by_version } => assert!(by_version.is_empty()),
            other => panic!("expected empty PhpExtensions, got {other:?}"),
        }
        assert!(state.config.lock().await.php.extensions.is_empty());
    }

    #[tokio::test]
    async fn dispatch_list_php_surfaces_cached_update() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        fake_install_build(&state.dirs, PhpVersion::new(8, 5), "8.5.6", 1);
        state
            .php_updates
            .write()
            .await
            .insert(PhpVersion::new(8, 5), ("8.5.7".to_owned(), 1));

        match dispatch(Request::ListPhp, &state).await {
            Response::PhpVersions { updates, .. } => {
                assert_eq!(updates.len(), 1);
                assert_eq!(updates[0].version, PhpVersion::new(8, 5));
                assert_eq!(updates[0].installed, "8.5.6-1");
                assert_eq!(updates[0].latest, "8.5.7-1");
            }
            other => panic!("expected PhpVersions, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn dispatch_list_php_surfaces_revision_autoheal() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        fake_install_patch(&state.dirs, PhpVersion::new(8, 5), "8.5.7");
        state
            .php_updates
            .write()
            .await
            .insert(PhpVersion::new(8, 5), ("8.5.7".to_owned(), 1));

        match dispatch(Request::ListPhp, &state).await {
            Response::PhpVersions { updates, .. } => {
                assert_eq!(updates.len(), 1);
                assert_eq!(updates[0].installed, "8.5.7");
                assert_eq!(updates[0].latest, "8.5.7-1");
            }
            other => panic!("expected PhpVersions, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn dispatch_list_php_no_update_when_cache_not_newer() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        fake_install_build(&state.dirs, PhpVersion::new(8, 5), "8.5.6", 1);
        state
            .php_updates
            .write()
            .await
            .insert(PhpVersion::new(8, 5), ("8.5.6".to_owned(), 1));

        match dispatch(Request::ListPhp, &state).await {
            Response::PhpVersions { updates, .. } => assert!(updates.is_empty()),
            other => panic!("expected PhpVersions, got {other:?}"),
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[tokio::test]
    async fn dispatch_update_php_unknown_is_not_found() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        match dispatch(
            Request::UpdatePhp {
                version: Some(PhpVersion::new(8, 5)),
            },
            &state,
        )
        .await
        {
            Response::Error { code, .. } => assert_eq!(code, ErrorCode::NotFound),
            other => panic!("expected NotFound, got {other:?}"),
        }
    }

    struct ListingDl {
        manifest: String,
        minisig: String,
    }
    impl ListingDl {
        fn new(signed: &crate::base::test_support::SignedManifest) -> Self {
            Self {
                manifest: signed.manifest.clone(),
                minisig: signed.minisig.clone(),
            }
        }
    }
    #[async_trait::async_trait]
    impl kaarrot_php::base::Downloader for ListingDl {
        async fn download(&self, url: &str) -> Result<Vec<u8>, kaarrot_php::base::DownloadError> {
            if url.ends_with(".minisig") {
                Ok(self.minisig.clone().into_bytes())
            } else if url.contains(".json") {
                Ok(self.manifest.clone().into_bytes())
            } else {
                Err(kaarrot_php::base::DownloadError::Transport {
                    url: url.to_owned(),
                    reason: "unexpected".into(),
                })
            }
        }
    }

    #[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]
    fn listing_body(builds: &[(&str, &str, u32)]) -> String {
        let (os, arch) = kaarrot_php::base::current_os_arch().unwrap();
        let entries: Vec<String> = builds
            .iter()
            .map(|(php, minor, rev)| {
                format!(
                    r#"{{ "php": "{php}", "minor": "{minor}", "os": "{os}", "arch": "{arch}", "revision": {rev},
                       "cli": {{ "file": "php-{php}-{rev}-cli-{os}-{arch}.tar.gz", "sha256": "00", "size": 1 }},
                       "fpm": {{ "file": "php-{php}-{rev}-fpm-{os}-{arch}.tar.gz", "sha256": "00", "size": 1 }} }}"#,
                    os = os.as_str(),
                    arch = arch.as_str(),
                )
            })
            .collect();
        format!("{{ \"schema\": 1, \"builds\": [{}] }}", entries.join(","))
    }

    #[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]
    fn signed_listing(builds: &[(&str, &str, u32)]) -> crate::base::test_support::SignedManifest {
        crate::base::test_support::sign_manifest(&listing_body(builds))
    }

    #[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]
    struct TwoChannelDl {
        stable: ListingDl,
        legacy: ListingDl,
    }
    #[async_trait::async_trait]
    impl kaarrot_php::base::Downloader for TwoChannelDl {
        async fn download(&self, url: &str) -> Result<Vec<u8>, kaarrot_php::base::DownloadError> {
            if url.contains("php-legacy.json") {
                self.legacy.download(url).await
            } else {
                self.stable.download(url).await
            }
        }
    }

    fn fake_install_build(dirs: &PlatformDirs, v: PhpVersion, full: &str, revision: u32) {
        fake_install_patch(dirs, v, full);
        let base = dirs
            .data
            .join("php")
            .join(format!("php-{}.{}", v.major, v.minor));
        std::fs::write(base.join(".kaarrot-revision"), revision.to_string()).unwrap();
    }

    struct FailingDl;
    #[async_trait::async_trait]
    impl kaarrot_php::base::Downloader for FailingDl {
        async fn download(&self, url: &str) -> Result<Vec<u8>, kaarrot_php::base::DownloadError> {
            Err(kaarrot_php::base::DownloadError::Transport {
                url: url.to_owned(),
                reason: "boom".into(),
            })
        }
    }

    #[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]
    struct LegacyOnlyDl {
        legacy: ListingDl,
    }
    #[async_trait::async_trait]
    impl kaarrot_php::base::Downloader for LegacyOnlyDl {
        async fn download(&self, url: &str) -> Result<Vec<u8>, kaarrot_php::base::DownloadError> {
            if url.contains("php-legacy.json") {
                self.legacy.download(url).await
            } else {
                Err(kaarrot_php::base::DownloadError::Transport {
                    url: url.to_owned(),
                    reason: "stable unreachable".into(),
                })
            }
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[tokio::test]
    async fn poll_and_refresh_populates_cache_from_listing() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        fake_install_build(&state.dirs, PhpVersion::new(8, 5), "8.5.6", 1);
        let signed = signed_listing(&[("8.5.9", "8.5", 1)]);

        crate::base::php_updates::poll_and_refresh(&state, &ListingDl::new(&signed), &signed.public_key)
            .await;

        assert_eq!(
            state
                .php_updates
                .read()
                .await
                .get(&PhpVersion::new(8, 5))
                .cloned(),
            Some(("8.5.9".to_owned(), 1))
        );
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[tokio::test]
    async fn poll_and_refresh_is_channel_aware_for_legacy() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        fake_install_build(&state.dirs, PhpVersion::new(8, 5), "8.5.6", 1);
        fake_install_build(&state.dirs, PhpVersion::new(7, 4), "7.4.20", 1);
        let (stable, legacy) = crate::base::test_support::sign_manifest_pair(
            &listing_body(&[("8.5.9", "8.5", 1)]),
            &listing_body(&[("7.4.33", "7.4", 1)]),
        );
        let dl = TwoChannelDl {
            stable: ListingDl::new(&stable),
            legacy: ListingDl::new(&legacy),
        };

        crate::base::php_updates::poll_and_refresh(&state, &dl, &stable.public_key).await;

        let cache = state.php_updates.read().await;
        assert_eq!(
            cache.get(&PhpVersion::new(8, 5)).cloned(),
            Some(("8.5.9".to_owned(), 1)),
            "stable minor resolved from php.json"
        );
        assert_eq!(
            cache.get(&PhpVersion::new(7, 4)).cloned(),
            Some(("7.4.33".to_owned(), 1)),
            "legacy minor resolved from php-legacy.json"
        );
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[tokio::test]
    async fn poll_and_refresh_tolerates_untrusted_legacy_manifest() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        fake_install_build(&state.dirs, PhpVersion::new(8, 5), "8.5.6", 1);
        fake_install_build(&state.dirs, PhpVersion::new(7, 4), "7.4.20", 1);
        let stable = signed_listing(&[("8.5.9", "8.5", 1)]);
        let legacy = signed_listing(&[("7.4.33", "7.4", 1)]);
        let dl = TwoChannelDl {
            stable: ListingDl::new(&stable),
            legacy: ListingDl::new(&legacy),
        };

        crate::base::php_updates::poll_and_refresh(&state, &dl, &stable.public_key).await;

        let cache = state.php_updates.read().await;
        assert_eq!(
            cache.get(&PhpVersion::new(8, 5)).cloned(),
            Some(("8.5.9".to_owned(), 1)),
            "stable minor still refreshed when the legacy manifest is unreachable"
        );
        assert!(
            !cache.contains_key(&PhpVersion::new(7, 4)),
            "legacy minor is skipped, not errored"
        );
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[tokio::test]
    async fn poll_and_refresh_preserves_cached_legacy_update_when_legacy_fetch_fails() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        fake_install_build(&state.dirs, PhpVersion::new(8, 5), "8.5.6", 1);
        fake_install_build(&state.dirs, PhpVersion::new(7, 4), "7.4.20", 1);
        state
            .php_updates
            .write()
            .await
            .insert(PhpVersion::new(7, 4), ("7.4.33".to_owned(), 1));
        let stable = signed_listing(&[("8.5.9", "8.5", 1)]);
        let legacy = signed_listing(&[("7.4.40", "7.4", 1)]);
        let dl = TwoChannelDl {
            stable: ListingDl::new(&stable),
            legacy: ListingDl::new(&legacy),
        };

        crate::base::php_updates::poll_and_refresh(&state, &dl, &stable.public_key).await;

        let cache = state.php_updates.read().await;
        assert_eq!(
            cache.get(&PhpVersion::new(8, 5)).cloned(),
            Some(("8.5.9".to_owned(), 1)),
            "stable minor is refreshed"
        );
        assert_eq!(
            cache.get(&PhpVersion::new(7, 4)).cloned(),
            Some(("7.4.33".to_owned(), 1)),
            "a legacy fetch failure preserves the previously-cached legacy update"
        );
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[tokio::test]
    async fn poll_and_refresh_checks_legacy_when_stable_is_unreachable() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        fake_install_build(&state.dirs, PhpVersion::new(7, 4), "7.4.20", 1);
        let legacy = signed_listing(&[("7.4.33", "7.4", 1)]);
        let dl = LegacyOnlyDl {
            legacy: ListingDl::new(&legacy),
        };

        crate::base::php_updates::poll_and_refresh(&state, &dl, &legacy.public_key).await;

        let cache = state.php_updates.read().await;
        assert_eq!(
            cache.get(&PhpVersion::new(7, 4)).cloned(),
            Some(("7.4.33".to_owned(), 1)),
            "a legacy-only install still gets update checks when stable is unreachable"
        );
    }

    #[tokio::test]
    async fn poll_and_refresh_is_failure_tolerant() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        fake_install_build(&state.dirs, PhpVersion::new(8, 5), "8.5.6", 1);
        state
            .php_updates
            .write()
            .await
            .insert(PhpVersion::new(8, 5), ("8.5.6".to_owned(), 1));

        crate::base::php_updates::poll_and_refresh(
            &state,
            &FailingDl,
            kaarrot_update::PHP_LISTING_PUBLIC_KEY,
        )
        .await;

        assert_eq!(
            state
                .php_updates
                .read()
                .await
                .get(&PhpVersion::new(8, 5))
                .cloned(),
            Some(("8.5.6".to_owned(), 1))
        );
    }

    #[tokio::test]
    async fn poll_and_refresh_keeps_cache_on_unknown_schema() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        fake_install_build(&state.dirs, PhpVersion::new(8, 5), "8.5.6", 1);
        state
            .php_updates
            .write()
            .await
            .insert(PhpVersion::new(8, 5), ("8.5.7".to_owned(), 1));
        let signed = crate::base::test_support::sign_manifest(r#"{ "schema": 2, "builds": [] }"#);

        crate::base::php_updates::poll_and_refresh(&state, &ListingDl::new(&signed), &signed.public_key)
            .await;

        assert_eq!(
            state
                .php_updates
                .read()
                .await
                .get(&PhpVersion::new(8, 5))
                .cloned(),
            Some(("8.5.7".to_owned(), 1)),
            "a bad-schema manifest must not clear the previously-cached update"
        );
    }

    const LATEST_MANIFEST: &str = r#"{
        "schema": 1,
        "stable": {"tag_name":"v99.0.1","prerelease":false,"draft":false,"assets":[]},
        "rc": {"tag_name":"v99.1.0-rc.1","prerelease":true,"draft":false,"assets":[]}
    }"#;

    struct ManifestDl(crate::base::test_support::SignedManifest);
    impl ManifestDl {
        fn new(manifest: &str) -> Self {
            Self(crate::base::test_support::sign_manifest(manifest))
        }
        fn key(&self) -> &str {
            &self.0.public_key
        }
    }
    #[async_trait::async_trait]
    impl kaarrot_php::base::Downloader for ManifestDl {
        async fn download(&self, url: &str) -> Result<Vec<u8>, kaarrot_php::base::DownloadError> {
            if url.ends_with(".minisig") {
                Ok(self.0.minisig.clone().into_bytes())
            } else {
                Ok(self.0.manifest.clone().into_bytes())
            }
        }
    }

    #[tokio::test]
    async fn check_update_reports_both_channel_latests_live() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        let dl = ManifestDl::new(LATEST_MANIFEST);
        let resp = crate::base::self_update::check_update(None, &state, &dl, dl.key()).await;
        match resp {
            Response::UpdateStatus {
                latest_stable,
                latest_edge,
                channel,
                source,
                ..
            } => {
                assert_eq!(latest_stable.as_deref(), Some("99.0.1"));
                assert_eq!(latest_edge.as_deref(), Some("99.1.0-rc.1"));
                assert_eq!(channel, kaarrot_ipc::base::Channel::Stable);
                assert_eq!(source, kaarrot_ipc::base::UpdateSource::Live);
            }
            other => panic!("expected UpdateStatus, got {other:?}"),
        }
        assert_eq!(state.kaarrot_update.read().await.len(), 2);
    }

    #[tokio::test]
    async fn check_update_edge_override_selects_prerelease_target() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        let dl = ManifestDl::new(LATEST_MANIFEST);
        let resp =
            crate::base::self_update::check_update(Some(kaarrot_ipc::base::Channel::Edge), &state, &dl, dl.key())
                .await;
        match resp {
            Response::UpdateStatus {
                channel,
                target,
                available,
                ..
            } => {
                assert_eq!(channel, kaarrot_ipc::base::Channel::Edge);
                assert_eq!(target.as_deref(), Some("99.1.0-rc.1"));
                assert!(available);
            }
            other => panic!("expected UpdateStatus, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn check_update_rejects_tampered_manifest_signature() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        let dl = ManifestDl::new(LATEST_MANIFEST);
        let other = crate::base::test_support::sign_manifest(LATEST_MANIFEST);
        let resp = crate::base::self_update::check_update(None, &state, &dl, &other.public_key).await;
        match resp {
            Response::UpdateStatus {
                latest_stable,
                source,
                ..
            } => {
                assert_eq!(source, kaarrot_ipc::base::UpdateSource::Cached);
                assert_eq!(
                    latest_stable, None,
                    "a bad-signature manifest must not be trusted"
                );
            }
            other => panic!("expected UpdateStatus, got {other:?}"),
        }
        assert!(state.kaarrot_update.read().await.is_empty());
    }

    #[tokio::test]
    async fn check_update_falls_back_to_cache_when_offline() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        let dl = ManifestDl::new(LATEST_MANIFEST);
        crate::base::self_update::poll_and_refresh(&state, &dl, dl.key()).await;
        let resp = crate::base::self_update::check_update(None, &state, &FailingDl, dl.key()).await;
        match resp {
            Response::UpdateStatus {
                latest_stable,
                source,
                ..
            } => {
                assert_eq!(source, kaarrot_ipc::base::UpdateSource::Cached);
                assert_eq!(latest_stable.as_deref(), Some("99.0.1"));
            }
            other => panic!("expected UpdateStatus, got {other:?}"),
        }
    }

    struct StageDl {
        manifest: crate::base::test_support::SignedManifest,
        artifact_sig: String,
        sums: String,
    }
    impl StageDl {
        fn new(stable: &str, sums: String) -> Self {
            let manifest = format!(r#"{{"schema":1,"stable":{stable},"rc":null}}"#);
            let (manifest, artifact) = crate::base::test_support::sign_manifest_pair(&manifest, "test");
            Self {
                manifest,
                artifact_sig: artifact.minisig,
                sums,
            }
        }
        fn key(&self) -> &str {
            &self.manifest.public_key
        }
    }
    #[async_trait::async_trait]
    impl kaarrot_php::base::Downloader for StageDl {
        async fn download(&self, url: &str) -> Result<Vec<u8>, kaarrot_php::base::DownloadError> {
            if url.contains("latest.json.minisig") {
                Ok(self.manifest.minisig.clone().into_bytes())
            } else if url.contains("latest.json") {
                Ok(self.manifest.manifest.clone().into_bytes())
            } else if url.ends_with("SHA256SUMS") {
                Ok(self.sums.clone().into_bytes())
            } else if url.ends_with(".minisig") || url.ends_with(".sig") {
                Ok(self.artifact_sig.clone().into_bytes())
            } else {
                Ok(b"test".to_vec())
            }
        }
    }

    #[tokio::test]
    async fn stage_update_downloads_verifies_and_writes_artifact() {
        if !matches!(
            kaarrot_update::Platform::current(),
            kaarrot_update::Platform::MacOsAarch64
                | kaarrot_update::Platform::LinuxX86_64
                | kaarrot_update::Platform::LinuxAarch64
        ) {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());

        let mac = "Kaarrot_MacOS_AppleSilicon_v99-0-1.app.tar.gz";
        let deb = "Kaarrot_Linux_x86_64_v99-0-1.deb";
        let arm = "Kaarrot_Linux_Arm64_v99-0-1.deb";
        let pkg = "Kaarrot_Linux_x86_64_v99-0-1.pkg.tar.zst";
        let pkg_arm = "Kaarrot_Linux_Arm64_v99-0-1.pkg.tar.zst";
        let rpm = "Kaarrot_Linux_x86_64_v99-0-1.rpm";
        let rpm_arm = "Kaarrot_Linux_Arm64_v99-0-1.rpm";
        let stable = format!(
            r#"{{"tag_name":"v99.0.1","prerelease":false,"draft":false,"assets":[
                {{"name":"{mac}","browser_download_url":"https://h/{mac}","size":4}},
                {{"name":"{mac}.minisig","browser_download_url":"https://h/{mac}.minisig","size":1}},
                {{"name":"{deb}","browser_download_url":"https://h/{deb}","size":4}},
                {{"name":"{deb}.minisig","browser_download_url":"https://h/{deb}.minisig","size":1}},
                {{"name":"{arm}","browser_download_url":"https://h/{arm}","size":4}},
                {{"name":"{arm}.minisig","browser_download_url":"https://h/{arm}.minisig","size":1}},
                {{"name":"{pkg}","browser_download_url":"https://h/{pkg}","size":4}},
                {{"name":"{pkg}.minisig","browser_download_url":"https://h/{pkg}.minisig","size":1}},
                {{"name":"{pkg_arm}","browser_download_url":"https://h/{pkg_arm}","size":4}},
                {{"name":"{pkg_arm}.minisig","browser_download_url":"https://h/{pkg_arm}.minisig","size":1}},
                {{"name":"{rpm}","browser_download_url":"https://h/{rpm}","size":4}},
                {{"name":"{rpm}.minisig","browser_download_url":"https://h/{rpm}.minisig","size":1}},
                {{"name":"{rpm_arm}","browser_download_url":"https://h/{rpm_arm}","size":4}},
                {{"name":"{rpm_arm}.minisig","browser_download_url":"https://h/{rpm_arm}.minisig","size":1}},
                {{"name":"SHA256SUMS","browser_download_url":"https://h/SHA256SUMS","size":1}}
            ]}}"#
        );
        let h = kaarrot_update::sha256_hex(b"test");
        let sums = format!(
            "{h}  {mac}\n{h}  {deb}\n{h}  {arm}\n{h}  {pkg}\n{h}  {pkg_arm}\n{h}  {rpm}\n{h}  {rpm_arm}\n"
        );
        let dl = StageDl::new(&stable, sums);

        let resp = crate::base::self_update::stage_update(None, &state, &dl, dl.key()).await;
        match resp {
            Response::Staged {
                path,
                version,
                kind,
            } => {
                assert_eq!(version, "99.0.1");
                let p = std::path::Path::new(&path);
                assert!(p.exists(), "staged file should exist at {path}");
                assert_eq!(std::fs::read(p).unwrap(), b"test");
                let sibling = p.with_file_name(format!(
                    "{}.minisig",
                    p.file_name().and_then(|n| n.to_str()).unwrap()
                ));
                assert!(
                    sibling.exists(),
                    "staged .minisig sibling should exist at {}",
                    sibling.display()
                );
                let (expected_kind, expected_name) = match (
                    kaarrot_update::Platform::current(),
                    kaarrot_update::PkgFormat::current(),
                ) {
                    (kaarrot_update::Platform::MacOsAarch64, _) => {
                        (kaarrot_ipc::base::StagedArtifact::AppTarGz, mac)
                    }
                    (kaarrot_update::Platform::LinuxX86_64, kaarrot_update::PkgFormat::Deb) => {
                        (kaarrot_ipc::base::StagedArtifact::Deb, deb)
                    }
                    (kaarrot_update::Platform::LinuxX86_64, kaarrot_update::PkgFormat::Pacman) => {
                        (kaarrot_ipc::base::StagedArtifact::Pacman, pkg)
                    }
                    (kaarrot_update::Platform::LinuxAarch64, kaarrot_update::PkgFormat::Deb) => {
                        (kaarrot_ipc::base::StagedArtifact::Deb, arm)
                    }
                    (kaarrot_update::Platform::LinuxAarch64, kaarrot_update::PkgFormat::Pacman) => {
                        (kaarrot_ipc::base::StagedArtifact::Pacman, pkg_arm)
                    }
                    (kaarrot_update::Platform::LinuxX86_64, kaarrot_update::PkgFormat::Rpm) => {
                        (kaarrot_ipc::base::StagedArtifact::Rpm, rpm)
                    }
                    (kaarrot_update::Platform::LinuxAarch64, kaarrot_update::PkgFormat::Rpm) => {
                        (kaarrot_ipc::base::StagedArtifact::Rpm, rpm_arm)
                    }
                    (other, _) => panic!("unexpected platform for fixture: {other:?}"),
                };
                assert_eq!(kind, expected_kind);
                assert_eq!(
                    p.file_name().and_then(|n| n.to_str()),
                    Some(expected_name),
                    "staged basename should be the current platform+format's asset"
                );
            }
            other => panic!("expected Staged, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn stage_update_stages_from_legacy_sig_only_layout() {
        if !matches!(
            kaarrot_update::Platform::current(),
            kaarrot_update::Platform::MacOsAarch64
                | kaarrot_update::Platform::LinuxX86_64
                | kaarrot_update::Platform::LinuxAarch64
        ) {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());

        let mac = "Kaarrot_MacOS_AppleSilicon_v99-0-1.app.tar.gz";
        let deb = "Kaarrot_Linux_x86_64_v99-0-1.deb";
        let arm = "Kaarrot_Linux_Arm64_v99-0-1.deb";
        let pkg = "Kaarrot_Linux_x86_64_v99-0-1.pkg.tar.zst";
        let pkg_arm = "Kaarrot_Linux_Arm64_v99-0-1.pkg.tar.zst";
        let rpm = "Kaarrot_Linux_x86_64_v99-0-1.rpm";
        let rpm_arm = "Kaarrot_Linux_Arm64_v99-0-1.rpm";
        let stable = format!(
            r#"{{"tag_name":"v99.0.1","prerelease":false,"draft":false,"assets":[
                {{"name":"{mac}","browser_download_url":"https://h/{mac}","size":4}},
                {{"name":"{mac}.sig","browser_download_url":"https://h/{mac}.sig","size":1}},
                {{"name":"{deb}","browser_download_url":"https://h/{deb}","size":4}},
                {{"name":"{deb}.sig","browser_download_url":"https://h/{deb}.sig","size":1}},
                {{"name":"{arm}","browser_download_url":"https://h/{arm}","size":4}},
                {{"name":"{arm}.sig","browser_download_url":"https://h/{arm}.sig","size":1}},
                {{"name":"{pkg}","browser_download_url":"https://h/{pkg}","size":4}},
                {{"name":"{pkg}.sig","browser_download_url":"https://h/{pkg}.sig","size":1}},
                {{"name":"{pkg_arm}","browser_download_url":"https://h/{pkg_arm}","size":4}},
                {{"name":"{pkg_arm}.sig","browser_download_url":"https://h/{pkg_arm}.sig","size":1}},
                {{"name":"{rpm}","browser_download_url":"https://h/{rpm}","size":4}},
                {{"name":"{rpm}.sig","browser_download_url":"https://h/{rpm}.sig","size":1}},
                {{"name":"{rpm_arm}","browser_download_url":"https://h/{rpm_arm}","size":4}},
                {{"name":"{rpm_arm}.sig","browser_download_url":"https://h/{rpm_arm}.sig","size":1}},
                {{"name":"SHA256SUMS","browser_download_url":"https://h/SHA256SUMS","size":1}}
            ]}}"#
        );
        let h = kaarrot_update::sha256_hex(b"test");
        let sums = format!(
            "{h}  {mac}\n{h}  {deb}\n{h}  {arm}\n{h}  {pkg}\n{h}  {pkg_arm}\n{h}  {rpm}\n{h}  {rpm_arm}\n"
        );
        let dl = StageDl::new(&stable, sums);

        match crate::base::self_update::stage_update(None, &state, &dl, dl.key()).await {
            Response::Staged { path, .. } => {
                let p = std::path::Path::new(&path);
                assert!(p.exists(), "staged file should exist at {path}");
                let sibling = p.with_file_name(format!(
                    "{}.minisig",
                    p.file_name().and_then(|n| n.to_str()).unwrap()
                ));
                assert!(
                    sibling.exists(),
                    "staged sibling should be written as .minisig even from a .sig layout"
                );
            }
            other => panic!("expected Staged from legacy .sig layout, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn stage_update_rejects_verification_failure_and_writes_nothing() {
        if !matches!(
            kaarrot_update::Platform::current(),
            kaarrot_update::Platform::MacOsAarch64
                | kaarrot_update::Platform::LinuxX86_64
                | kaarrot_update::Platform::LinuxAarch64
        ) {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        let mac = "Kaarrot_MacOS_AppleSilicon_v99-0-1.app.tar.gz";
        let deb = "Kaarrot_Linux_x86_64_v99-0-1.deb";
        let arm = "Kaarrot_Linux_Arm64_v99-0-1.deb";
        let pkg = "Kaarrot_Linux_x86_64_v99-0-1.pkg.tar.zst";
        let pkg_arm = "Kaarrot_Linux_Arm64_v99-0-1.pkg.tar.zst";
        let rpm = "Kaarrot_Linux_x86_64_v99-0-1.rpm";
        let rpm_arm = "Kaarrot_Linux_Arm64_v99-0-1.rpm";
        let stable = format!(
            r#"{{"tag_name":"v99.0.1","prerelease":false,"draft":false,"assets":[
                {{"name":"{mac}","browser_download_url":"https://h/{mac}","size":4}},
                {{"name":"{mac}.minisig","browser_download_url":"https://h/{mac}.minisig","size":1}},
                {{"name":"{deb}","browser_download_url":"https://h/{deb}","size":4}},
                {{"name":"{deb}.minisig","browser_download_url":"https://h/{deb}.minisig","size":1}},
                {{"name":"{arm}","browser_download_url":"https://h/{arm}","size":4}},
                {{"name":"{arm}.minisig","browser_download_url":"https://h/{arm}.minisig","size":1}},
                {{"name":"{pkg}","browser_download_url":"https://h/{pkg}","size":4}},
                {{"name":"{pkg}.minisig","browser_download_url":"https://h/{pkg}.minisig","size":1}},
                {{"name":"{pkg_arm}","browser_download_url":"https://h/{pkg_arm}","size":4}},
                {{"name":"{pkg_arm}.minisig","browser_download_url":"https://h/{pkg_arm}.minisig","size":1}},
                {{"name":"{rpm}","browser_download_url":"https://h/{rpm}","size":4}},
                {{"name":"{rpm}.minisig","browser_download_url":"https://h/{rpm}.minisig","size":1}},
                {{"name":"{rpm_arm}","browser_download_url":"https://h/{rpm_arm}","size":4}},
                {{"name":"{rpm_arm}.minisig","browser_download_url":"https://h/{rpm_arm}.minisig","size":1}},
                {{"name":"SHA256SUMS","browser_download_url":"https://h/SHA256SUMS","size":1}}
            ]}}"#
        );
        let bad = "0".repeat(64);
        let sums = format!(
            "{bad}  {mac}\n{bad}  {deb}\n{bad}  {arm}\n{bad}  {pkg}\n{bad}  {pkg_arm}\n{bad}  {rpm}\n{bad}  {rpm_arm}\n"
        );
        let dl = StageDl::new(&stable, sums);
        match crate::base::self_update::stage_update(None, &state, &dl, dl.key()).await {
            Response::Error { message, .. } => assert!(
                message.contains("checksum verification failed"),
                "expected a checksum verification failure, got: {message}"
            ),
            other => panic!("expected Error on checksum mismatch, got {other:?}"),
        }
        assert!(
            !state.dirs.cache.join("update").join(mac).exists()
                && !state.dirs.cache.join("update").join(deb).exists()
                && !state.dirs.cache.join("update").join(arm).exists()
                && !state.dirs.cache.join("update").join(pkg).exists()
                && !state.dirs.cache.join("update").join(pkg_arm).exists()
                && !state.dirs.cache.join("update").join(rpm).exists()
                && !state.dirs.cache.join("update").join(rpm_arm).exists(),
            "must not write an artifact when verification fails"
        );
    }

    #[tokio::test]
    async fn set_update_channel_persists_to_config() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        assert_eq!(
            dispatch(
                Request::SetUpdateChannel {
                    channel: kaarrot_ipc::base::Channel::Edge,
                },
                &state,
            )
            .await,
            Response::Ok
        );
        assert_eq!(state.config.lock().await.update_channel, "edge");
        let reloaded = kaarrot_config::Config::load(&state.config_path).unwrap();
        assert_eq!(reloaded.update_channel, "edge");
    }

    #[tokio::test]
    async fn set_symlink_protection_persists_config_and_updates_live_atomic() {
        use std::sync::atomic::Ordering::Relaxed;
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        assert!(state.symlink_protection.load(Relaxed), "seeded protected");

        assert_eq!(
            dispatch(Request::SetSymlinkProtection { enabled: false }, &state,).await,
            Response::Ok
        );
        assert!(
            !state.config.lock().await.symlink_protection,
            "in-memory config off"
        );
        assert!(!state.symlink_protection.load(Relaxed), "live atomic off");
        let reloaded = kaarrot_config::Config::load(&state.config_path).unwrap();
        assert!(!reloaded.symlink_protection, "persisted config off");
        assert!(
            !build_status_report(&state).await.symlink_protection,
            "status report off"
        );

        assert_eq!(
            dispatch(Request::SetSymlinkProtection { enabled: true }, &state).await,
            Response::Ok
        );
        assert!(
            state.symlink_protection.load(Relaxed),
            "live atomic back on"
        );
        let reloaded = kaarrot_config::Config::load(&state.config_path).unwrap();
        assert!(reloaded.symlink_protection, "persisted config back on");
        assert!(
            build_status_report(&state).await.symlink_protection,
            "status report back on"
        );
    }

    #[tokio::test]
    async fn set_mcp_enabled_persists_config_and_appears_in_status() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        assert!(
            !state.config.lock().await.mcp_enabled,
            "seeded opt-in default off"
        );
        assert!(
            !build_status_report(&state).await.mcp_enabled,
            "status report starts off"
        );

        assert_eq!(
            dispatch(Request::SetMcpEnabled { enabled: true }, &state).await,
            Response::Ok
        );
        assert!(state.config.lock().await.mcp_enabled, "in-memory config on");
        let reloaded = kaarrot_config::Config::load(&state.config_path).unwrap();
        assert!(reloaded.mcp_enabled, "persisted config on");
        assert!(
            build_status_report(&state).await.mcp_enabled,
            "status report on"
        );

        assert_eq!(
            dispatch(Request::SetMcpEnabled { enabled: false }, &state).await,
            Response::Ok
        );
        let reloaded = kaarrot_config::Config::load(&state.config_path).unwrap();
        assert!(!reloaded.mcp_enabled, "persisted config back off");
        assert!(
            !build_status_report(&state).await.mcp_enabled,
            "status report back off"
        );
    }

    #[tokio::test]
    async fn set_lan_enabled_persists_config_and_appears_in_status() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        assert!(!state.config.lock().await.lan_enabled, "seeded off");
        assert!(!build_status_report(&state).await.lan_enabled);

        assert_eq!(
            dispatch(Request::SetLanEnabled { enabled: true }, &state).await,
            Response::Ok
        );
        assert!(state.config.lock().await.lan_enabled, "in-memory config on");
        let reloaded = kaarrot_config::Config::load(&state.config_path).unwrap();
        assert!(reloaded.lan_enabled, "persisted config on");
        assert!(build_status_report(&state).await.lan_enabled);

        assert_eq!(
            dispatch(Request::SetLanEnabled { enabled: false }, &state).await,
            Response::Ok
        );
        assert!(!state.config.lock().await.lan_enabled, "back off");
    }

    #[tokio::test]
    async fn disabling_lan_revokes_a_pending_remote_setup_code() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        *state.remote_setup_code.lock().await = Some(crate::base::state::RemoteSetupCode {
            value: "abc".to_owned(),
            expires_at: std::time::Instant::now() + std::time::Duration::from_secs(60),
            used: false,
        });
        assert_eq!(
            dispatch(Request::SetLanEnabled { enabled: false }, &state).await,
            Response::Ok
        );
        assert!(
            state.remote_setup_code.lock().await.is_none(),
            "disabling LAN clears any pending one-time code"
        );
    }

    #[tokio::test]
    async fn mint_remote_setup_code_rejects_when_lan_off() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        match dispatch(Request::MintRemoteSetupCode, &state).await {
            Response::Error { code, .. } => {
                assert_eq!(code, kaarrot_ipc::base::ErrorCode::LanNotReady);
            }
            other => panic!("expected LanNotReady error, got {other:?}"),
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[tokio::test]
    async fn available_php_lists_distribution_minors_and_installed() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        fake_install_patch(&state.dirs, PhpVersion::new(8, 5), "8.5.6");
        let signed = signed_listing(&[("8.3.20", "8.3", 1), ("8.5.9", "8.5", 1)]);

        match available_php_with(&state, &ListingDl::new(&signed), &signed.public_key).await {
            Response::AvailablePhp {
                available,
                installed,
                legacy,
            } => {
                assert_eq!(
                    available,
                    vec![PhpVersion::new(8, 3), PhpVersion::new(8, 5)]
                );
                assert_eq!(installed, vec![PhpVersion::new(8, 5)]);
                assert!(
                    legacy.is_empty(),
                    "legacy manifest unreachable via ListingDl → empty"
                );
            }
            other => panic!("expected AvailablePhp, got {other:?}"),
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[tokio::test]
    async fn available_php_lists_legacy_from_second_manifest() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        let (stable, legacy) = crate::base::test_support::sign_manifest_pair(
            &listing_body(&[("8.4.21", "8.4", 1), ("8.5.9", "8.5", 1)]),
            &listing_body(&[("7.4.33", "7.4", 1), ("8.1.33", "8.1", 1)]),
        );
        let dl = TwoChannelDl {
            stable: ListingDl::new(&stable),
            legacy: ListingDl::new(&legacy),
        };

        match available_php_with(&state, &dl, &stable.public_key).await {
            Response::AvailablePhp {
                available, legacy, ..
            } => {
                assert_eq!(
                    available,
                    vec![PhpVersion::new(8, 4), PhpVersion::new(8, 5)]
                );
                assert_eq!(legacy, vec![PhpVersion::new(7, 4), PhpVersion::new(8, 1)]);
            }
            other => panic!("expected AvailablePhp, got {other:?}"),
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[tokio::test]
    async fn available_php_errors_on_fetch_failure() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());

        match available_php_with(&state, &FailingDl, kaarrot_update::PHP_LISTING_PUBLIC_KEY).await {
            Response::Error { code, .. } => assert_eq!(code, ErrorCode::Internal),
            other => panic!("expected Error, got {other:?}"),
        }
    }

    #[test]
    fn legacy_install_gate_blocks_only_unconfirmed_legacy() {
        assert!(legacy_install_gate(PhpVersion::new(8, 5), false).is_none());
        assert!(legacy_install_gate(PhpVersion::new(7, 4), true).is_none());
        match legacy_install_gate(PhpVersion::new(7, 4), false) {
            Some(Response::Error { code, .. }) => assert_eq!(code, ErrorCode::LegacyRestricted),
            other => panic!("expected LegacyRestricted, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn install_php_legacy_without_confirm_is_rejected() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        match install_php(PhpVersion::new(7, 4), false, &state).await {
            Response::Error { code, .. } => assert_eq!(code, ErrorCode::LegacyRestricted),
            other => panic!("expected LegacyRestricted, got {other:?}"),
        }
        assert!(!state.dirs.data.join("php").join("php-7.4").exists());
    }

    #[tokio::test]
    async fn install_php_streamed_legacy_without_confirm_creates_no_job() {
        let tmp = tempfile::tempdir().unwrap();
        let state = Arc::new(state_in(tmp.path()));
        match install_php_streamed(PhpVersion::new(8, 0), false, state.clone()).await {
            Response::Error { code, .. } => assert_eq!(code, ErrorCode::LegacyRestricted),
            other => panic!("expected synchronous LegacyRestricted, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn set_default_php_rejects_legacy_even_when_installed() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        fake_install_patch(&state.dirs, PhpVersion::new(7, 4), "7.4.33");
        match set_default_php(PhpVersion::new(7, 4), &state).await {
            Response::Error { code, .. } => assert_eq!(code, ErrorCode::LegacyRestricted),
            other => panic!("expected LegacyRestricted, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn adopt_default_if_unset_never_adopts_legacy() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        let before = state.config.lock().await.php.default;
        adopt_default_if_unset(PhpVersion::new(7, 4), &state).await;
        assert_eq!(state.config.lock().await.php.default, before);
    }

    #[test]
    fn pools_needing_restart_only_targets_active_updated_minors() {
        let active: std::collections::HashSet<PhpVersion> =
            [PhpVersion::new(8, 4), PhpVersion::new(8, 5)]
                .into_iter()
                .collect();
        let updated = [PhpVersion::new(8, 5), PhpVersion::new(8, 3)];
        assert_eq!(
            pools_needing_restart(&active, &updated),
            vec![PhpVersion::new(8, 5)]
        );
        assert!(pools_needing_restart(&active, &[]).is_empty());
        assert!(pools_needing_restart(&std::collections::HashSet::new(), &updated).is_empty());
    }

    #[test]
    fn map_pool_state_maps_both_variants() {
        assert_eq!(
            map_pool_state(kaarrot_php::base::PoolRunState::Running),
            kaarrot_ipc::base::PoolRunState::Running
        );
        assert_eq!(
            map_pool_state(kaarrot_php::base::PoolRunState::Failed),
            kaarrot_ipc::base::PoolRunState::Failed
        );
    }

    #[test]
    fn load_to_centi_clamps_and_rounds() {
        assert_eq!(load_to_centi(0.0), 0);
        assert_eq!(load_to_centi(-5.0), 0, "negative clamps to 0");
        assert_eq!(load_to_centi(1.234), 123, "rounded to hundredths");
        assert_eq!(load_to_centi(f64::from(u32::MAX)), u32::MAX, "saturates");
    }

    #[tokio::test]
    async fn installed_versions_empty_then_lists_fake_install() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        assert!(installed_versions(&state).is_empty());
        fake_install(&state.dirs, PhpVersion::new(8, 4));
        fake_install(&state.dirs, PhpVersion::new(8, 3));
        let versions = installed_versions(&state);
        assert_eq!(versions, vec![PhpVersion::new(8, 3), PhpVersion::new(8, 4)]);
    }

    #[test]
    fn path_needs_setup_no_tools_is_some_false() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        #[cfg(unix)]
        assert_eq!(path_needs_setup(&state), Some(false));
        #[cfg(not(unix))]
        assert_eq!(path_needs_setup(&state), None);
    }

    #[tokio::test]
    async fn dispatch_list_services_reports_all_engines_uninstalled() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        match dispatch(Request::ListServices, &state).await {
            Response::Services { services } => {
                assert!(!services.is_empty(), "all engines enumerated");
                assert!(
                    services.iter().all(|s| s.installed_versions.is_empty()),
                    "{services:?}"
                );
            }
            other => panic!("expected Services, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn dispatch_restart_all_php_no_pools_is_ok() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        assert!(matches!(
            dispatch(Request::RestartAllPhp, &state).await,
            Response::Ok
        ));
    }

    #[tokio::test]
    async fn dispatch_set_fallback_ports_validates_and_persists() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());

        match dispatch(
            Request::SetFallbackPorts {
                http: 9000,
                https: 9000,
            },
            &state,
        )
        .await
        {
            Response::Error { code, .. } => assert!(matches!(code, ErrorCode::Internal)),
            other => panic!("expected Error, got {other:?}"),
        }

        match dispatch(
            Request::SetFallbackPorts {
                http: 8081,
                https: 8444,
            },
            &state,
        )
        .await
        {
            Response::Ok => {
                {
                    let cfg = state.config.lock().await;
                    assert_eq!(cfg.ports.fallback_http, 8081);
                    assert_eq!(cfg.ports.fallback_https, 8444);
                }
                let reloaded = kaarrot_config::Config::load(&state.config_path).unwrap();
                assert_eq!(reloaded.ports.fallback_http, 8081);
                assert_eq!(reloaded.ports.fallback_https, 8444);
            }
            Response::Error { code, message } => {
                assert!(matches!(code, ErrorCode::Internal));
                assert!(message.contains("elevated"), "{message}");
                let cfg = state.config.lock().await;
                assert_eq!(cfg.ports.fallback_http, 8080);
                assert_eq!(cfg.ports.fallback_https, 8443);
            }
            other => panic!("expected Ok or elevated Error, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn dispatch_delete_mails_empty_is_ok() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        assert!(matches!(
            dispatch(Request::DeleteMails { ids: vec![] }, &state).await,
            Response::Ok
        ));
    }

    #[tokio::test]
    async fn dispatch_dumps_status_lifecycle() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());

        assert!(matches!(
            dispatch(Request::SetDumpsPersist { persist: true }, &state).await,
            Response::Ok
        ));
        assert!(state.config.lock().await.dumps.persist);

        assert!(matches!(
            dispatch(
                Request::SetDumpFeature {
                    feature: "queries".into(),
                    enabled: false,
                },
                &state,
            )
            .await,
            Response::Ok
        ));
        match dispatch(
            Request::SetDumpFeature {
                feature: "nope".into(),
                enabled: true,
            },
            &state,
        )
        .await
        {
            Response::Error { code, .. } => assert_eq!(code, ErrorCode::NotFound),
            other => panic!("expected NotFound, got {other:?}"),
        }

        match dispatch(Request::DumpsStatus, &state).await {
            Response::DumpsStatus {
                persist, features, ..
            } => {
                assert!(persist);
                assert_eq!(features.get("queries"), Some(&false));
            }
            other => panic!("expected DumpsStatus, got {other:?}"),
        }

        match dispatch(Request::ListDumps { since_id: 0 }, &state).await {
            Response::Dumps { events, .. } => assert!(events.is_empty()),
            other => panic!("expected Dumps, got {other:?}"),
        }
        assert!(matches!(
            dispatch(Request::ClearDumps, &state).await,
            Response::Ok
        ));
        assert!(matches!(
            dispatch(Request::DeleteDump { id: 42 }, &state).await,
            Response::Ok
        ));
    }
}
