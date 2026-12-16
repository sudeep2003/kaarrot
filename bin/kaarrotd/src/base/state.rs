use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU16};
use std::sync::Arc;
use std::time::Instant;

use tokio::sync::{watch, Mutex, Notify, RwLock};

use kaarrot_core::domain::PhpVersion;
use kaarrot_ipc::base::PortStatus;
use kaarrot_platform::{CaFingerprint, PlatformDirs};
use kaarrot_proxy::SharedRouter;

use crate::base::backend_resolver::DaemonPhpManager;
use crate::base::detect_cache::DetectCache;

#[derive(Debug, Clone, Copy)]
pub struct MailRuntime {
    pub listening: bool,
}

pub struct RemoteSetupCode {
    pub value: String,
    pub expires_at: Instant,
    pub used: bool,
}

pub struct DaemonState {
    pub config: Mutex<kaarrot_config::Config>,
    pub router: SharedRouter,
    pub dirs: PlatformDirs,
    pub config_path: PathBuf,
    pub dns_addr: SocketAddr,
    pub ca_path: PathBuf,
    pub ca_fingerprint: CaFingerprint,
    pub php_ca_bundle: Option<PathBuf>,
    pub php_updates: RwLock<HashMap<PhpVersion, (String, u32)>>,
    pub kaarrot_update: RwLock<Vec<kaarrot_update::ReleaseMeta>>,
    pub update_snapshot: RwLock<Option<crate::base::self_update::UpdateSnapshot>>,
    pub php_manager: Arc<Mutex<DaemonPhpManager>>,
    pub service_manager: Arc<Mutex<crate::base::services::DaemonServiceManager>>,
    pub tunnel_manager: Arc<Mutex<crate::base::tunnel::DaemonTunnelManager>>,
    pub cloudflared_resolution: RwLock<Option<crate::base::tunnel::install::Resolved>>,
    pub mail_store: Arc<kaarrot_mail::Store>,
    pub mail: MailRuntime,
    pub http: PortStatus,
    pub https: PortStatus,
    pub redirect_https_port: Arc<AtomicU16>,
    pub symlink_protection: Arc<AtomicBool>,
    pub web_unbound: Option<kaarrot_ipc::base::UnboundWeb>,
    pub dns_unbound: Option<u16>,
    pub boot_id: u64,
    pub started_at: Instant,
    pub shutdown_tx: watch::Sender<bool>,
    pub restart_requested: AtomicBool,
    pub detect_cache: Arc<DetectCache>,
    pub watch_dirty: Notify,
    pub dumps: Arc<crate::base::dump_server::DumpStore>,
    pub shim_reconcile: Mutex<()>,
    pub tool_mutate: Mutex<()>,
    pub tunnel_mutate: Mutex<()>,
    pub php_mutate: Mutex<()>,
    pub php_settings_mutate: Mutex<()>,
    pub jobs: crate::base::jobs::JobRegistry,
    pub reserved_names: Mutex<HashSet<String>>,
    pub wordpress_versions: RwLock<Option<(Instant, Vec<kaarrot_ipc::base::WordPressVersionInfo>)>>,
    pub wordpress_login_tokens: Arc<crate::base::wordpress_login::LoginTokenRegistry>,
    pub wordpress_login_prepend_script: Option<PathBuf>,
    pub wordpress_sites: Arc<RwLock<HashMap<String, bool>>>,
    pub laravel_sites: Arc<RwLock<HashMap<String, bool>>>,
    pub lan_ip: Option<std::net::Ipv4Addr>,
    pub lan_setup_bound: Arc<AtomicBool>,
    pub remote_setup_code: Mutex<Option<RemoteSetupCode>>,
    pub lan_setup_script_sha256: Mutex<Option<String>>,
}
