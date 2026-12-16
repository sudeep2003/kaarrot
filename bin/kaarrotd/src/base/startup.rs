use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;

use interprocess::local_socket::tokio::Listener as IpcListener;
use interprocess::local_socket::ListenerOptions;
use tokio::sync::{Mutex, RwLock};

use kaarrot_core::domain::{PhpVersion, Site, SiteRouter};
use kaarrot_php::base::{discover_bundled, io::FastCgiProbe, PhpManager, SystemClock, TokioProcessSpawner};
use kaarrot_platform::{
    ActivePaths, ActivePortBinder, ActiveTrustStore, LanIpProvider, Paths, PlatformDirs,
    PortBinder, TrustStore,
};
use kaarrot_tls::{CertAuthority, Validity};

use crate::base::args::ServeArgs;
use crate::base::backend_resolver::DaemonPhpManager;
use crate::base::cert_store::DaemonCertStore;
use crate::base::detect_cache::DetectCache;
use crate::base::error::DaemonError;
use crate::base::single_instance::InstanceLock;
use crate::base::state::DaemonState;

pub const DNS_IP: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

fn normalize_dns_advertise_addr(addr: SocketAddr) -> SocketAddr {
    match addr.ip() {
        IpAddr::V4(v4) if v4.is_unspecified() => {
            SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), addr.port())
        }
        _ => addr,
    }
}

pub struct Daemon {
    pub state: Arc<DaemonState>,
    pub dns_tld: kaarrot_core::domain::Tld,
    pub config_path: PathBuf,
    pub dirs: PlatformDirs,
    pub lock: InstanceLock,
    pub php_manager: Arc<Mutex<DaemonPhpManager>>,
    pub cert_store: Arc<DaemonCertStore>,
    pub http_listener: Option<tokio::net::TcpListener>,
    pub https_listener: Option<tokio::net::TcpListener>,
    pub ipc_listener: IpcListener,
    pub dns_bound: Option<kaarrot_dns::Bound>,
    pub dns_addr: SocketAddr,
    pub dns_answer: kaarrot_dns::AnswerAddrs,
    pub lan_ip: Option<Ipv4Addr>,
    pub mail_listener: Option<tokio::net::TcpListener>,
}

pub async fn bring_up(args: &ServeArgs) -> Result<Daemon, DaemonError> {
    let dirs = ActivePaths::new().resolve()?;
    let cfg_path = args
        .config
        .clone()
        .unwrap_or_else(|| dirs.config.join("kaarrot.toml"));
    let config = load_or_default_config(&cfg_path)?;
    bring_up_with_dirs(dirs, config, cfg_path).await
}

#[doc(hidden)]
#[allow(clippy::too_many_lines)]
pub async fn bring_up_with_dirs(
    dirs: PlatformDirs,
    config: kaarrot_config::Config,
    config_path: PathBuf,
) -> Result<Daemon, DaemonError> {
    let lock = InstanceLock::acquire(&dirs)?;

    let bundled = discover_bundled(&dirs).map_err(DaemonError::from)?;
    let binaries: BTreeMap<PhpVersion, PathBuf> = bundled.into_iter().collect();
    if binaries.is_empty() {
        tracing::warn!("no PHP versions discovered - bundled scan empty");
    }

    let ca = load_or_generate_ca(&dirs)?;
    let ca_path = dirs.data.join("ca.cert.pem");
    let ca_fingerprint = kaarrot_platform::CaFingerprint::new(ca.fingerprint_sha256());

    let host_roots = ActiveTrustStore
        .system_root_bundle()
        .unwrap_or_else(|e| {
            tracing::warn!(error = %e, "reading host CA roots failed; PHP keeps its default trust store");
            None
        });
    let php_ca_bundle = build_php_ca_bundle(&dirs, ca.cert_pem(), host_roots.as_deref());
    let wordpress_login_prepend_script = crate::base::wordpress_login::write_prepend_script(&dirs.data);

    let cert_store = Arc::new(DaemonCertStore::new(ca, dirs.data.join("leaves")));

    let detect_cache = Arc::new(DetectCache::new());
    let dns_tld = config.tld.clone();
    let (router, wordpress_sites, laravel_sites) = build_router(&config, &dirs, &detect_cache)?;
    if router.is_empty() {
        tracing::info!("no sites configured - every request will 404 until a site is added");
    }
    let router = Arc::new(RwLock::new(router));
    let wordpress_sites = Arc::new(RwLock::new(wordpress_sites));
    let laravel_sites = Arc::new(RwLock::new(laravel_sites));

    let cfg_http = config.ports.http;
    let cfg_https = config.ports.https;
    let fb_http = config.ports.fallback_http;
    let fb_https = config.ports.fallback_https;
    let binder = ActivePortBinder::new();
    let (http_listener, tls_listener, bound_http, bound_https, web_unbound) = match binder
        .bind_pair(
            config.lan_enabled,
            (cfg_http, cfg_https),
            (fb_http, fb_https),
        ) {
        Ok(pair) => {
            let bound_http = pair.http.port().map_err(|source| DaemonError::Io {
                path: PathBuf::from("<http listener>"),
                source,
            })?;
            let bound_https = pair.https.port().map_err(|source| DaemonError::Io {
                path: PathBuf::from("<https listener>"),
                source,
            })?;
            if (bound_http, bound_https) != (cfg_http, cfg_https) {
                tracing::warn!(
                        http = bound_http,
                        https = bound_https,
                        wanted_http = cfg_http,
                        wanted_https = cfg_https,
                        "bound rootless fallback ports; .test URLs will need explicit ports until setcap or a port-redirector is configured"
                    );
            }
            let http_listener = into_tokio_listener(pair.http.listener)?;
            let tls_listener = into_tokio_listener(pair.https.listener)?;
            (
                Some(http_listener),
                Some(tls_listener),
                bound_http,
                bound_https,
                None,
            )
        }
        Err(e) => {
            tracing::error!(
                error = %e,
                fallback_http = fb_http,
                fallback_https = fb_https,
                "could not bind web ports; serving disabled - free the ports or change the fallback ports in Settings, then restart"
            );
            (
                None,
                None,
                0,
                0,
                Some(kaarrot_ipc::base::UnboundWeb {
                    http: fb_http,
                    https: fb_https,
                }),
            )
        }
    };

    let mut php_manager = PhpManager::new(
        TokioProcessSpawner,
        SystemClock,
        FastCgiProbe,
        dirs.clone(),
        ActivePortBinder::new(),
        std::process::id(),
        binaries,
    );
    php_manager.set_ini_settings(config.php.settings.clone());
    php_manager.set_ini_overrides(config.php.version_settings.clone());
    php_manager.set_directives(config.php.directives.clone());
    php_manager.set_pool_overrides(config.php.pool.clone());
    php_manager.set_dump_ext(Some(kaarrot_php::base::DumpExtSettings {
        so_dir: dirs.data.join("php-ext"),
        ini_defines: vec![(
            "kaarrot_dump.state_path".to_string(),
            dirs.state
                .join("dumps")
                .join("state.json")
                .to_string_lossy()
                .into_owned(),
        )],
    }));
    php_manager.set_extensions(
        config
            .php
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
            .collect(),
    );
    php_manager.set_ca_bundle(php_ca_bundle.clone());
    let php_manager = Arc::new(Mutex::new(php_manager));

    let service_manager = Arc::new(Mutex::new(crate::base::services::new_manager(dirs.clone())));
    let tunnel_manager = Arc::new(Mutex::new(crate::base::tunnel::new_manager()));

    let ipc_listener = build_ipc_listener(&dirs)?;

    let lan_ip: Option<Ipv4Addr> = if config.lan_enabled {
        match kaarrot_platform::ActiveLanIpProvider::new().lan_ipv4() {
            Ok(ip) => Some(ip),
            Err(e) => {
                tracing::warn!(error = %e, "LAN IP discovery failed; .test answers fall back to loopback");
                None
            }
        }
    } else {
        None
    };
    let dns_answer = if config.lan_enabled {
        kaarrot_dns::AnswerAddrs::lan(lan_ip)
    } else {
        kaarrot_dns::AnswerAddrs::loopback()
    };

    let cfg_dns = config.dns_port;
    let dns_ip = if config.lan_enabled {
        IpAddr::V4(Ipv4Addr::UNSPECIFIED)
    } else {
        DNS_IP
    };
    let dns_want = SocketAddr::new(dns_ip, cfg_dns);
    let (dns_bound, dns_addr, dns_unbound) = match kaarrot_dns::Bound::bind(dns_want).await {
        Ok(bound) => {
            let addr = normalize_dns_advertise_addr(bound.local_addr());
            tracing::info!(dns = %addr, "DNS responder bound");
            (Some(bound), addr, None)
        }
        Err(e) => {
            tracing::error!(
                error = %e,
                dns = %dns_want,
                "could not bind DNS responder; name resolution disabled - free dns_port or change it in Settings, then restart"
            );
            (None, dns_want, Some(cfg_dns))
        }
    };

    let mail_enabled = config.mail.enabled;
    let mail_port = config.mail.port;
    let mail_store =
        Arc::new(
            kaarrot_mail::Store::open(dirs.data.join("mail")).map_err(|e| DaemonError::Io {
                path: dirs.data.join("mail"),
                source: std::io::Error::other(e.to_string()),
            })?,
        );
    let mail_listener = if mail_enabled {
        match kaarrot_mail::bind(mail_port).await {
            Ok(listener) => {
                tracing::info!(port = mail_port, "mail capture SMTP server bound");
                Some(listener)
            }
            Err(e) => {
                tracing::warn!(port = mail_port, error = %e, "mail capture disabled: could not bind port");
                None
            }
        }
    } else {
        None
    };
    let mail_listening = mail_listener.is_some();
    let symlink_protection_on = config.symlink_protection;

    let state = Arc::new(DaemonState {
        config: Mutex::new(config),
        router,
        dirs: dirs.clone(),
        config_path: config_path.clone(),
        dns_addr,
        ca_path,
        ca_fingerprint,
        php_ca_bundle,
        php_updates: tokio::sync::RwLock::new(std::collections::HashMap::new()),
        kaarrot_update: tokio::sync::RwLock::new(Vec::new()),
        update_snapshot: tokio::sync::RwLock::new(crate::base::self_update::load_snapshot(&dirs)),
        php_manager: php_manager.clone(),
        service_manager,
        tunnel_manager,
        cloudflared_resolution: tokio::sync::RwLock::new(None),
        mail_store,
        mail: crate::base::state::MailRuntime {
            listening: mail_listening,
        },
        http: kaarrot_ipc::base::PortStatus {
            requested: cfg_http,
            bound: bound_http,
            fell_back: bound_http != cfg_http,
        },
        https: kaarrot_ipc::base::PortStatus {
            requested: cfg_https,
            bound: bound_https,
            fell_back: bound_https != cfg_https,
        },
        redirect_https_port: Arc::new(std::sync::atomic::AtomicU16::new(bound_https)),
        symlink_protection: Arc::new(std::sync::atomic::AtomicBool::new(symlink_protection_on)),
        web_unbound,
        dns_unbound,
        boot_id: rand_boot_id(),
        started_at: std::time::Instant::now(),
        shutdown_tx: tokio::sync::watch::channel(false).0,
        restart_requested: std::sync::atomic::AtomicBool::new(false),
        detect_cache,
        watch_dirty: tokio::sync::Notify::new(),
        dumps: Arc::new(crate::base::dump_server::DumpStore::new()),
        shim_reconcile: tokio::sync::Mutex::new(()),
        tool_mutate: tokio::sync::Mutex::new(()),
        tunnel_mutate: tokio::sync::Mutex::new(()),
        php_mutate: tokio::sync::Mutex::new(()),
        php_settings_mutate: tokio::sync::Mutex::new(()),
        jobs: crate::base::jobs::JobRegistry::default(),
        reserved_names: tokio::sync::Mutex::new(std::collections::HashSet::new()),
        wordpress_versions: tokio::sync::RwLock::new(None),
        wordpress_login_tokens: Arc::new(crate::base::wordpress_login::LoginTokenRegistry::new()),
        wordpress_login_prepend_script,
        wordpress_sites,
        laravel_sites,
        lan_ip,
        lan_setup_bound: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        remote_setup_code: Mutex::new(None),
        lan_setup_script_sha256: Mutex::new(None),
    });

    {
        let dumps = state.config.lock().await.dumps.clone();
        state.dumps.set_persist(dumps.persist);
        if let Err(e) = crate::base::dump_server::write_state_file(&state.dirs, &dumps) {
            tracing::warn!(error = %e, "failed to write initial dump state file");
        }
    }

    Ok(Daemon {
        state,
        dns_tld,
        config_path,
        dirs,
        lock,
        php_manager,
        cert_store,
        http_listener,
        https_listener: tls_listener,
        ipc_listener,
        dns_bound,
        dns_addr,
        dns_answer,
        lan_ip,
        mail_listener,
    })
}

pub(crate) type WordpressSites = std::collections::HashMap<String, bool>;

pub(crate) type LaravelSites = std::collections::HashMap<String, bool>;

pub(crate) fn build_router(
    cfg: &kaarrot_config::Config,
    dirs: &PlatformDirs,
    detect_cache: &DetectCache,
) -> Result<(SiteRouter, WordpressSites, LaravelSites), DaemonError> {
    let (router, wordpress_sites, laravel_sites, _watch_roots) =
        build_routing(cfg, dirs, detect_cache)?;
    Ok((router, wordpress_sites, laravel_sites))
}

pub(crate) fn build_routing(
    cfg: &kaarrot_config::Config,
    dirs: &PlatformDirs,
    detect_cache: &DetectCache,
) -> Result<(SiteRouter, WordpressSites, LaravelSites, Vec<PathBuf>), DaemonError> {
    let (sites, watch_roots) = scan_sites(cfg, cfg.php.default, dirs, detect_cache)?;
    let router = crate::base::site_domains::build(cfg, sites);
    let wordpress_sites = router
        .iter()
        .map(|site| {
            (
                site.name().to_owned(),
                crate::base::wordpress_detect::is_wordpress(&site.served_root()),
            )
        })
        .collect();
    let laravel_sites = router
        .iter()
        .map(|site| {
            (
                site.name().to_owned(),
                crate::base::laravel_detect::is_laravel(site.document_root()),
            )
        })
        .collect();
    Ok((router, wordpress_sites, laravel_sites, watch_roots))
}

fn load_or_default_config(cfg_path: &std::path::Path) -> Result<kaarrot_config::Config, DaemonError> {
    match kaarrot_config::Config::load(cfg_path) {
        Ok(c) => Ok(c),
        Err(kaarrot_config::ConfigError::Io { source, .. })
            if source.kind() == std::io::ErrorKind::NotFound =>
        {
            tracing::info!(
                config = %cfg_path.display(),
                "config file not found - using defaults for first-run boot"
            );
            Ok(kaarrot_config::Config::default())
        }
        Err(e) => {
            tracing::error!(
                config = %cfg_path.display(),
                error = %e,
                "invalid config file - refusing to start"
            );
            Err(DaemonError::from(e))
        }
    }
}

fn load_or_generate_ca(dirs: &PlatformDirs) -> Result<CertAuthority, DaemonError> {
    let ca_pem_path = dirs.data.join("ca.cert.pem");
    let ca_key_path = dirs.data.join("ca.key.pem");
    if ca_pem_path.exists() && ca_key_path.exists() {
        crate::base::secure_fs::restrict_writes_to_owner(&ca_pem_path).map_err(|source| {
            DaemonError::Io {
                path: ca_pem_path.clone(),
                source,
            }
        })?;
        crate::base::secure_fs::restrict_to_owner(&ca_key_path).map_err(|source| DaemonError::Io {
            path: ca_key_path.clone(),
            source,
        })?;
        let cert_pem = std::fs::read_to_string(&ca_pem_path).map_err(|source| DaemonError::Io {
            path: ca_pem_path.clone(),
            source,
        })?;
        let key_pem = std::fs::read_to_string(&ca_key_path).map_err(|source| DaemonError::Io {
            path: ca_key_path.clone(),
            source,
        })?;
        Ok(CertAuthority::from_pem(&cert_pem, &key_pem)?)
    } else {
        let validity = ca_validity()?;
        let ca = CertAuthority::generate(kaarrot_core::domain::CA_COMMON_NAME, validity)?;
        std::fs::create_dir_all(&dirs.data).map_err(|source| DaemonError::Io {
            path: dirs.data.clone(),
            source,
        })?;
        std::fs::write(&ca_pem_path, ca.cert_pem()).map_err(|source| DaemonError::Io {
            path: ca_pem_path.clone(),
            source,
        })?;
        std::fs::write(&ca_key_path, ca.key_pem()).map_err(|source| DaemonError::Io {
            path: ca_key_path.clone(),
            source,
        })?;
        crate::base::secure_fs::restrict_to_owner(&ca_key_path).map_err(|source| DaemonError::Io {
            path: ca_key_path.clone(),
            source,
        })?;
        crate::base::secure_fs::restrict_writes_to_owner(&ca_pem_path).map_err(|source| {
            DaemonError::Io {
                path: ca_pem_path.clone(),
                source,
            }
        })?;
        tracing::warn!(
            ca_pem = %ca_pem_path.display(),
            "generated new CA; trust-store install is deferred to a separate `kaarrotd install` (not in MVP)"
        );
        Ok(ca)
    }
}

pub(crate) fn build_php_ca_bundle(
    dirs: &PlatformDirs,
    ca_cert_pem: &str,
    roots: Option<&str>,
) -> Option<PathBuf> {
    let path = dirs.data.join("cacert.pem");
    let Some(roots_pem) = roots.filter(|r| r.contains("-----BEGIN CERTIFICATE-----")) else {
        return reuse_existing_php_ca_bundle(&path, ca_cert_pem);
    };
    let bundle = kaarrot_tls::compose_ca_bundle(roots_pem, ca_cert_pem);

    if let Err(e) = std::fs::create_dir_all(&dirs.data) {
        tracing::warn!(error = %e, "could not create data dir for PHP CA bundle");
        return None;
    }
    if let Err(e) = kaarrot_php::base::io::atomic_write::write(&path, bundle.as_bytes()) {
        tracing::warn!(error = %e, path = %path.display(), "could not write PHP CA bundle");
        return None;
    }
    if let Err(e) = crate::base::secure_fs::restrict_writes_to_owner(&path) {
        tracing::warn!(error = %e, path = %path.display(), "could not set PHP CA bundle permissions");
    }
    tracing::info!(path = %path.display(), "wrote PHP CA bundle (host roots + Kaarrot CA)");
    Some(path)
}

fn reuse_existing_php_ca_bundle(path: &std::path::Path, ca_cert_pem: &str) -> Option<PathBuf> {
    let ca = ca_cert_pem.trim();
    let existing = std::fs::read_to_string(path).ok()?;
    let cert_blocks = existing.matches("-----BEGIN CERTIFICATE-----").count();
    if !ca.is_empty() && existing.contains(ca) && cert_blocks >= 2 {
        tracing::warn!(
            path = %path.display(),
            "host CA roots unavailable; reusing existing PHP CA bundle (already has public roots + Kaarrot CA)"
        );
        return Some(path.to_path_buf());
    }
    tracing::warn!(
        "no host CA roots and no reusable bundle; leaving PHP's default trust store in place to avoid breaking public HTTPS"
    );
    None
}

fn ca_validity() -> Result<Validity, DaemonError> {
    let now = time::OffsetDateTime::now_utc();
    Ok(Validity::new(
        now - time::Duration::days(1),
        now + time::Duration::days(10 * 365),
    )?)
}

pub(crate) fn scan_sites(
    cfg: &kaarrot_config::Config,
    default_php: PhpVersion,
    _dirs: &PlatformDirs,
    detect_cache: &DetectCache,
) -> Result<(Vec<Site>, Vec<PathBuf>), DaemonError> {
    let mut parked: Vec<Site> = Vec::new();
    let mut watch_roots: Vec<PathBuf> = Vec::new();
    let linked_names: std::collections::HashSet<&str> =
        cfg.linked.iter().map(kaarrot_core::domain::Site::name).collect();

    for parked_root in &cfg.parked.paths {
        let entries = match std::fs::read_dir(parked_root) {
            Ok(it) => it,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                tracing::warn!(path = %parked_root, "parked path does not exist; skipping");
                continue;
            }
            Err(source) => {
                return Err(DaemonError::Io {
                    path: PathBuf::from(parked_root),
                    source,
                });
            }
        };
        for entry in entries.flatten() {
            let Some(site_name) = parked_site_name(&entry, &linked_names) else {
                continue;
            };
            let doc_root = entry.path();
            if let Some(site) = build_parked_site(
                &site_name,
                &doc_root,
                default_php,
                cfg,
                detect_cache,
                &mut watch_roots,
            ) {
                parked.push(site);
            }
        }
    }

    parked.extend(cfg.linked.iter().cloned());
    Ok((parked, watch_roots))
}

fn parked_site_name(
    entry: &std::fs::DirEntry,
    linked_names: &std::collections::HashSet<&str>,
) -> Option<String> {
    let file_name = entry.file_name();
    let Some(name) = file_name.to_str() else {
        tracing::debug!(
            path = %entry.path().display(),
            "skipping non-UTF-8 directory name"
        );
        return None;
    };
    if name.starts_with('.') {
        return None;
    }
    if !entry.metadata().ok()?.is_dir() {
        return None;
    }
    let Some(site_name) = kaarrot_core::domain::normalize_site_name(name) else {
        tracing::debug!(name = %name, "skipping parked dir with no valid site name");
        return None;
    };
    if linked_names.contains(site_name.as_str()) {
        return None;
    }
    Some(site_name)
}

fn build_parked_site(
    site_name: &str,
    doc_root: &std::path::Path,
    default_php: PhpVersion,
    cfg: &kaarrot_config::Config,
    detect_cache: &DetectCache,
    watch_roots: &mut Vec<PathBuf>,
) -> Option<Site> {
    let mut site = match Site::parked(site_name, doc_root, default_php) {
        Ok(site) => site,
        Err(e) => {
            tracing::debug!(
                name = %site_name,
                error = %e,
                "skipping invalid parked-site name"
            );
            return None;
        }
    };

    let key = doc_root.to_string_lossy().into_owned();
    let ov = cfg.overrides.get(&key);
    if let Some(ov) = ov {
        if let Some(php) = ov.php {
            site.set_php(php);
        }
        if let Some(secure) = ov.secure {
            site.set_secure(secure);
        }
        if let Some(wp_auto_login) = ov.wp_auto_login {
            site.set_wp_auto_login(wp_auto_login);
        }
        if ov.wp_auto_login_user.is_some() {
            site.set_wp_auto_login_user(ov.wp_auto_login_user.clone());
        }
        if ov.front_controller.is_some() {
            site.set_front_controller(ov.front_controller);
        }
    }

    if let Some(rel) = ov.and_then(|o| o.web_root.as_deref()) {
        site.set_web_subpath(rel);
    } else {
        let det = detect_cache.detect(doc_root);
        site.set_web_subpath(det.subpath);
        if !det.resolved {
            watch_roots.push(doc_root.to_path_buf());
        }
    }

    Some(site)
}

fn rand_boot_id() -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    std::process::id().hash(&mut h);
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos())
        .hash(&mut h);
    h.finish() & ((1u64 << 52) - 1)
}

fn into_tokio_listener(
    std_listener: std::net::TcpListener,
) -> Result<tokio::net::TcpListener, DaemonError> {
    std_listener
        .set_nonblocking(true)
        .map_err(|source| DaemonError::Io {
            path: PathBuf::from("<tcp listener>"),
            source,
        })?;
    tokio::net::TcpListener::from_std(std_listener).map_err(|source| DaemonError::Io {
        path: PathBuf::from("<tcp listener>"),
        source,
    })
}

fn build_ipc_listener(dirs: &PlatformDirs) -> Result<IpcListener, DaemonError> {
    #[cfg(unix)]
    let socket_path = dirs.runtime.join("kaarrot.sock");
    #[cfg(unix)]
    let name = {
        use interprocess::local_socket::{GenericFilePath, ToFsName};
        let _ = std::fs::remove_file(&socket_path);
        let err_path = socket_path.clone();
        socket_path
            .clone()
            .to_fs_name::<GenericFilePath>()
            .map_err(|source| DaemonError::Io {
                path: err_path,
                source,
            })?
    };
    #[cfg(windows)]
    let name = {
        use interprocess::local_socket::{GenericNamespaced, ToNsName};
        let pipe = format!("kaarrot-{}", std::process::id());
        pipe.clone()
            .to_ns_name::<GenericNamespaced>()
            .map_err(|source| DaemonError::Io {
                path: PathBuf::from(&pipe),
                source,
            })?
    };
    let listener = ListenerOptions::new()
        .name(name)
        .create_tokio()
        .map_err(|source| DaemonError::Io {
            path: dirs.runtime.clone(),
            source,
        })?;
    #[cfg(unix)]
    crate::base::secure_fs::restrict_to_owner(&socket_path).map_err(|source| DaemonError::Io {
        path: socket_path,
        source,
    })?;
    Ok(listener)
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

    fn make_dirs(tmp: &std::path::Path) -> PlatformDirs {
        PlatformDirs {
            config: tmp.join("c"),
            data: tmp.join("d"),
            state: tmp.join("s"),
            cache: tmp.join("ca"),
            runtime: tmp.join("r"),
        }
    }

    #[test]
    fn scan_sites_walks_parked_dirs() {
        let tmp = tempfile::tempdir().unwrap();
        let parked_root = tmp.path().join("Sites");
        std::fs::create_dir_all(parked_root.join("app1")).unwrap();
        std::fs::create_dir_all(parked_root.join("app2")).unwrap();
        std::fs::create_dir_all(parked_root.join(".hidden")).unwrap();

        let mut cfg = kaarrot_config::Config::default();
        cfg.parked
            .paths
            .insert(parked_root.to_string_lossy().into_owned());

        let dirs = make_dirs(tmp.path());
        let (sites, _) =
            scan_sites(&cfg, PhpVersion::new(8, 3), &dirs, &DetectCache::new()).unwrap();
        let mut names: Vec<&str> = sites.iter().map(kaarrot_core::domain::Site::name).collect();
        names.sort_unstable();
        assert_eq!(names, vec!["app1", "app2"]);
    }

    #[test]
    fn scan_sites_slugifies_underscored_parked_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let parked_root = tmp.path().join("Sites");
        std::fs::create_dir_all(parked_root.join("foo_bar")).unwrap();

        let mut cfg = kaarrot_config::Config::default();
        cfg.parked
            .paths
            .insert(parked_root.to_string_lossy().into_owned());

        let dirs = make_dirs(tmp.path());
        let (sites, _) =
            scan_sites(&cfg, PhpVersion::new(8, 3), &dirs, &DetectCache::new()).unwrap();
        let names: Vec<&str> = sites.iter().map(kaarrot_core::domain::Site::name).collect();
        assert_eq!(names, vec!["foo-bar"]);
    }

    #[test]
    fn scan_sites_detects_web_root_and_collects_unresolved() {
        let tmp = tempfile::tempdir().unwrap();
        let parked_root = tmp.path().join("Sites");
        let laravel = parked_root.join("app");
        std::fs::create_dir_all(laravel.join("public")).unwrap();
        std::fs::write(laravel.join("artisan"), b"").unwrap();
        std::fs::write(laravel.join("public/index.php"), b"").unwrap();
        std::fs::create_dir_all(parked_root.join("empty")).unwrap();

        let mut cfg = kaarrot_config::Config::default();
        cfg.parked
            .paths
            .insert(parked_root.to_string_lossy().into_owned());
        let dirs = make_dirs(tmp.path());
        let (sites, watch_roots) =
            scan_sites(&cfg, PhpVersion::new(8, 3), &dirs, &DetectCache::new()).unwrap();

        let app = sites.iter().find(|s| s.name() == "app").unwrap();
        assert_eq!(app.web_subpath(), std::path::Path::new("public"));
        let empty = sites.iter().find(|s| s.name() == "empty").unwrap();
        assert_eq!(empty.web_subpath(), std::path::Path::new(""));
        assert_eq!(watch_roots, vec![parked_root.join("empty")]);
    }

    #[test]
    fn scan_sites_web_root_override_pins_and_skips_watching() {
        let tmp = tempfile::tempdir().unwrap();
        let parked_root = tmp.path().join("Sites");
        std::fs::create_dir_all(parked_root.join("app")).unwrap();
        let mut cfg = kaarrot_config::Config::default();
        cfg.parked
            .paths
            .insert(parked_root.to_string_lossy().into_owned());
        cfg.overrides.insert(
            parked_root.join("app").to_string_lossy().into_owned(),
            kaarrot_config::SiteOverride {
                php: None,
                secure: None,
                web_root: Some("public".to_string()),
                wp_auto_login: None,
                wp_auto_login_user: None,
                front_controller: None,
            },
        );
        let dirs = make_dirs(tmp.path());
        let (sites, watch_roots) =
            scan_sites(&cfg, PhpVersion::new(8, 3), &dirs, &DetectCache::new()).unwrap();
        let app = sites.iter().find(|s| s.name() == "app").unwrap();
        assert_eq!(app.web_subpath(), std::path::Path::new("public"));
        assert!(watch_roots.is_empty());
    }

    #[test]
    fn scan_sites_missing_parked_root_is_warning_not_error() {
        let tmp = tempfile::tempdir().unwrap();
        let mut cfg = kaarrot_config::Config::default();
        cfg.parked.paths.insert(
            tmp.path()
                .join("does-not-exist")
                .to_string_lossy()
                .into_owned(),
        );
        let dirs = make_dirs(tmp.path());
        let (sites, _) =
            scan_sites(&cfg, PhpVersion::new(8, 3), &dirs, &DetectCache::new()).unwrap();
        assert!(sites.is_empty());
    }

    #[test]
    fn scan_sites_linked_wins_over_parked_collision() {
        let tmp = tempfile::tempdir().unwrap();
        let parked_root = tmp.path().join("Sites");
        std::fs::create_dir_all(parked_root.join("collide")).unwrap();

        let linked = Site::linked(
            "collide",
            tmp.path().join("linked-collide"),
            PhpVersion::new(8, 3),
        )
        .unwrap();
        let mut cfg = kaarrot_config::Config::default();
        cfg.linked.push(linked);
        cfg.parked
            .paths
            .insert(parked_root.to_string_lossy().into_owned());

        let dirs = make_dirs(tmp.path());
        let (sites, _) =
            scan_sites(&cfg, PhpVersion::new(8, 3), &dirs, &DetectCache::new()).unwrap();
        assert_eq!(sites.len(), 1);
        assert_eq!(
            sites[0].document_root(),
            tmp.path().join("linked-collide").as_path()
        );
    }

    fn cfg_with_parked_blog_override(
        tmp: &std::path::Path,
        ov: kaarrot_config::SiteOverride,
    ) -> kaarrot_config::Config {
        let parked_root = tmp.join("Sites");
        std::fs::create_dir_all(parked_root.join("blog")).unwrap();
        let mut cfg = kaarrot_config::Config::default();
        cfg.parked
            .paths
            .insert(parked_root.to_string_lossy().into_owned());
        let key = parked_root.join("blog").to_string_lossy().into_owned();
        cfg.overrides.insert(key, ov);
        cfg
    }

    #[test]
    fn scan_sites_applies_php_override() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = cfg_with_parked_blog_override(
            tmp.path(),
            kaarrot_config::SiteOverride {
                php: Some(PhpVersion::new(8, 5)),
                secure: None,
                web_root: None,
                wp_auto_login: None,
                wp_auto_login_user: None,
                front_controller: None,
            },
        );
        let dirs = make_dirs(tmp.path());
        let (sites, _) =
            scan_sites(&cfg, PhpVersion::new(8, 3), &dirs, &DetectCache::new()).unwrap();
        let blog = sites.iter().find(|s| s.name() == "blog").unwrap();
        assert_eq!(blog.php(), PhpVersion::new(8, 5));
        assert!(!blog.secure());
        assert_eq!(blog.kind(), kaarrot_core::domain::SiteKind::Parked);
    }

    #[test]
    fn scan_sites_applies_secure_override() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = cfg_with_parked_blog_override(
            tmp.path(),
            kaarrot_config::SiteOverride {
                php: None,
                secure: Some(true),
                web_root: None,
                wp_auto_login: None,
                wp_auto_login_user: None,
                front_controller: None,
            },
        );
        let dirs = make_dirs(tmp.path());
        let (sites, _) =
            scan_sites(&cfg, PhpVersion::new(8, 3), &dirs, &DetectCache::new()).unwrap();
        let blog = sites.iter().find(|s| s.name() == "blog").unwrap();
        assert!(blog.secure());
        assert_eq!(blog.php(), PhpVersion::new(8, 3));
        assert_eq!(blog.kind(), kaarrot_core::domain::SiteKind::Parked);
    }

    #[test]
    fn scan_sites_orphan_override_is_ignored() {
        let tmp = tempfile::tempdir().unwrap();
        let parked_root = tmp.path().join("Sites");
        std::fs::create_dir_all(parked_root.join("blog")).unwrap();
        let mut cfg = kaarrot_config::Config::default();
        cfg.parked
            .paths
            .insert(parked_root.to_string_lossy().into_owned());
        cfg.overrides.insert(
            parked_root.join("ghost").to_string_lossy().into_owned(),
            kaarrot_config::SiteOverride {
                php: Some(PhpVersion::new(8, 5)),
                secure: Some(true),
                web_root: None,
                wp_auto_login: None,
                wp_auto_login_user: None,
                front_controller: None,
            },
        );
        let dirs = make_dirs(tmp.path());
        let (sites, _) =
            scan_sites(&cfg, PhpVersion::new(8, 3), &dirs, &DetectCache::new()).unwrap();
        let blog = sites.iter().find(|s| s.name() == "blog").unwrap();
        assert_eq!(blog.php(), PhpVersion::new(8, 3));
        assert!(!blog.secure());
    }

    #[test]
    fn scan_sites_linked_collision_leaves_override_dormant() {
        let tmp = tempfile::tempdir().unwrap();
        let parked_root = tmp.path().join("Sites");
        std::fs::create_dir_all(parked_root.join("blog")).unwrap();
        let linked =
            Site::linked("blog", tmp.path().join("real-blog"), PhpVersion::new(7, 4)).unwrap();
        let mut cfg = kaarrot_config::Config::default();
        cfg.linked.push(linked);
        cfg.parked
            .paths
            .insert(parked_root.to_string_lossy().into_owned());
        cfg.overrides.insert(
            parked_root.join("blog").to_string_lossy().into_owned(),
            kaarrot_config::SiteOverride {
                php: Some(PhpVersion::new(8, 5)),
                secure: Some(true),
                web_root: None,
                wp_auto_login: None,
                wp_auto_login_user: None,
                front_controller: None,
            },
        );
        let dirs = make_dirs(tmp.path());
        let (sites, _) =
            scan_sites(&cfg, PhpVersion::new(8, 3), &dirs, &DetectCache::new()).unwrap();
        let blog = sites.iter().find(|s| s.name() == "blog").unwrap();
        assert_eq!(blog.kind(), kaarrot_core::domain::SiteKind::Linked);
        assert_eq!(blog.php(), PhpVersion::new(7, 4));
        assert!(!blog.secure());
    }

    #[test]
    fn rand_boot_id_fits_52_bits() {
        let id = rand_boot_id();
        assert!(id < (1u64 << 52), "boot id {id} exceeds 52 bits");
    }

    #[test]
    fn build_router_and_routing_empty_config_is_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = make_dirs(tmp.path());
        let cfg = kaarrot_config::Config::default();
        let cache = DetectCache::new();
        let (router, wordpress_sites, laravel_sites) = build_router(&cfg, &dirs, &cache).unwrap();
        assert!(router.is_empty());
        assert!(wordpress_sites.is_empty());
        assert!(laravel_sites.is_empty());
        let (router2, wordpress_sites2, laravel_sites2, watch_roots) =
            build_routing(&cfg, &dirs, &cache).unwrap();
        assert!(router2.is_empty());
        assert!(wordpress_sites2.is_empty());
        assert!(laravel_sites2.is_empty());
        assert!(watch_roots.is_empty());
    }

    #[test]
    fn build_routing_includes_parked_site() {
        let tmp = tempfile::tempdir().unwrap();
        let parked_root = tmp.path().join("Sites");
        std::fs::create_dir_all(parked_root.join("shop")).unwrap();
        let mut cfg = kaarrot_config::Config::default();
        cfg.parked
            .paths
            .insert(parked_root.to_string_lossy().into_owned());
        let dirs = make_dirs(tmp.path());
        let (router, wordpress_sites, _laravel_sites, watch_roots) =
            build_routing(&cfg, &dirs, &DetectCache::new()).unwrap();
        assert!(!router.is_empty());
        assert_eq!(wordpress_sites.get("shop"), Some(&false));
        assert_eq!(watch_roots, vec![parked_root.join("shop")]);
    }

    #[test]
    fn build_routing_detects_wordpress_site() {
        let tmp = tempfile::tempdir().unwrap();
        let parked_root = tmp.path().join("Sites");
        std::fs::create_dir_all(parked_root.join("blog")).unwrap();
        std::fs::write(parked_root.join("blog").join("wp-config.php"), b"<?php").unwrap();
        let mut cfg = kaarrot_config::Config::default();
        cfg.parked
            .paths
            .insert(parked_root.to_string_lossy().into_owned());
        let dirs = make_dirs(tmp.path());
        let (router, wordpress_sites, _laravel_sites, _watch_roots) =
            build_routing(&cfg, &dirs, &DetectCache::new()).unwrap();
        assert!(!router.is_empty());
        assert_eq!(wordpress_sites.get("blog"), Some(&true));
    }

    #[test]
    fn parked_site_name_filters_and_slugifies() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join("MyApp")).unwrap();
        std::fs::create_dir_all(root.join("foo_bar")).unwrap();
        std::fs::create_dir_all(root.join("ex.com")).unwrap();
        std::fs::create_dir_all(root.join("keep--me")).unwrap();
        std::fs::create_dir_all(root.join(".hidden")).unwrap();
        std::fs::create_dir_all(root.join("linked")).unwrap();
        std::fs::write(root.join("afile"), b"x").unwrap();

        let mut linked = std::collections::HashSet::new();
        linked.insert("linked");

        let mut got: std::collections::BTreeMap<String, Option<String>> =
            std::collections::BTreeMap::default();
        for entry in std::fs::read_dir(root).unwrap().flatten() {
            let key = entry.file_name().to_string_lossy().into_owned();
            got.insert(key, parked_site_name(&entry, &linked));
        }
        assert_eq!(got.get("MyApp").unwrap().as_deref(), Some("myapp"));
        assert_eq!(got.get("foo_bar").unwrap().as_deref(), Some("foo-bar"));
        assert_eq!(got.get("ex.com").unwrap().as_deref(), Some("ex-com"));
        assert_eq!(got.get("keep--me").unwrap().as_deref(), Some("keep--me"));
        assert_eq!(got.get(".hidden").unwrap().as_deref(), None);
        assert_eq!(got.get("afile").unwrap().as_deref(), None);
        assert_eq!(got.get("linked").unwrap().as_deref(), None);
    }

    #[test]
    fn load_or_default_config_uses_defaults_when_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("absent").join("kaarrot.toml");
        let cfg = load_or_default_config(&path).unwrap();
        assert_eq!(cfg.tld, kaarrot_config::Config::default().tld);
    }

    #[test]
    fn load_or_default_config_loads_existing_then_rejects_invalid() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("kaarrot.toml");
        kaarrot_config::Config::default().save(&path).unwrap();
        assert!(load_or_default_config(&path).is_ok());
        std::fs::write(&path, b"this is = not valid = toml {{{").unwrap();
        assert!(load_or_default_config(&path).is_err());
    }

    #[test]
    fn load_or_generate_ca_generates_then_reloads() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = make_dirs(tmp.path());
        std::fs::create_dir_all(&dirs.data).unwrap();
        let ca = load_or_generate_ca(&dirs).unwrap();
        let fp1 = ca.fingerprint_sha256();
        assert!(dirs.data.join("ca.cert.pem").is_file());
        assert!(dirs.data.join("ca.key.pem").is_file());
        let ca2 = load_or_generate_ca(&dirs).unwrap();
        assert_eq!(ca2.fingerprint_sha256(), fp1);
    }

    #[tokio::test]
    async fn into_tokio_listener_converts_a_bound_socket() {
        let std_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let local = std_listener.local_addr().unwrap();
        let tokio_listener = into_tokio_listener(std_listener).unwrap();
        assert_eq!(tokio_listener.local_addr().unwrap(), local);
    }

    #[test]
    fn ca_validity_spans_the_past_into_the_future() {
        let v = ca_validity().unwrap();
        let now = time::OffsetDateTime::now_utc();
        assert!(v.not_before() < now);
        assert!(v.not_after() > now);
    }

    fn test_ca() -> CertAuthority {
        CertAuthority::generate(kaarrot_core::domain::CA_COMMON_NAME, ca_validity().unwrap()).unwrap()
    }

    const FAKE_ROOT_PEM: &str =
        "-----BEGIN CERTIFICATE-----\nMIIFAKEROOTBLOCK\n-----END CERTIFICATE-----\n";

    #[test]
    fn build_php_ca_bundle_with_roots_returns_path_and_writes_bundle() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = make_dirs(tmp.path());
        let ca = test_ca();
        let out = build_php_ca_bundle(&dirs, ca.cert_pem(), Some(FAKE_ROOT_PEM));
        let path = dirs.data.join("cacert.pem");
        assert_eq!(out.as_deref(), Some(path.as_path()));
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(written.contains("MIIFAKEROOTBLOCK"));
        assert!(written.contains(ca.cert_pem().trim()));
        assert!(written.matches("BEGIN CERTIFICATE").count() >= 2);
    }

    #[test]
    fn build_php_ca_bundle_without_roots_returns_none_and_does_not_write() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = make_dirs(tmp.path());
        let ca = test_ca();
        let out = build_php_ca_bundle(&dirs, ca.cert_pem(), None);
        assert!(out.is_none());
        assert!(
            !dirs.data.join("cacert.pem").exists(),
            "must not write a rootless bundle"
        );
    }

    #[test]
    fn build_php_ca_bundle_with_rootless_content_returns_none_and_does_not_write() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = make_dirs(tmp.path());
        let ca = test_ca();
        let out = build_php_ca_bundle(&dirs, ca.cert_pem(), Some("garbage, no cert block"));
        assert!(out.is_none());
        assert!(!dirs.data.join("cacert.pem").exists());
    }

    #[test]
    fn build_php_ca_bundle_no_roots_reuses_existing_good_bundle_unchanged() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = make_dirs(tmp.path());
        let ca = test_ca();
        let good = build_php_ca_bundle(&dirs, ca.cert_pem(), Some(FAKE_ROOT_PEM)).unwrap();
        let before = std::fs::read_to_string(&good).unwrap();
        let reused = build_php_ca_bundle(&dirs, ca.cert_pem(), None);
        assert_eq!(reused.as_deref(), Some(good.as_path()));
        assert_eq!(std::fs::read_to_string(&good).unwrap(), before);
    }

    #[test]
    fn build_php_ca_bundle_no_roots_does_not_reuse_ca_only_or_stale_bundle() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = make_dirs(tmp.path());
        let ca = test_ca();
        std::fs::create_dir_all(&dirs.data).unwrap();
        let path = dirs.data.join("cacert.pem");

        std::fs::write(&path, format!("{}\n", ca.cert_pem().trim())).unwrap();
        assert!(
            build_php_ca_bundle(&dirs, ca.cert_pem(), None).is_none(),
            "a CA-only bundle (one block, no public roots) must not be reused"
        );

        let other = test_ca();
        std::fs::write(
            &path,
            format!("{}\n{}\n", FAKE_ROOT_PEM.trim(), other.cert_pem().trim()),
        )
        .unwrap();
        assert!(
            build_php_ca_bundle(&dirs, ca.cert_pem(), None).is_none(),
            "a bundle missing the current CA must not be reused"
        );
    }
}
