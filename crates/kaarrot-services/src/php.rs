use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Instant;

use anyhow::{anyhow, Result};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;

use super::logging::pump;
use super::ports::{ensure_port_available, is_port_available};
use super::procs::stop_service_processes;
use super::{adopted_status_from, executable_name, find_in_tree, ServiceStatus};
use kaarrot_platform::ctx::Ctx;
use kaarrot_php::php_port;
use kaarrot_vhost::php as vhost_php;

const DISPLAY_NAME: &str = "PHP";
const SERVICE_NAME: &str = "php";
const DEFAULT_PORT: u16 = 9000;

const WORKERS_PER_LISTENER: u32 = 8;

const REQUESTS_BEFORE_RECYCLE: u32 = 500;

const PHP_WORKER_ENV: &[&str] = &[
    "SystemRoot",
    "SystemDrive",
    "windir",
    "PATH",
    "PATHEXT",
    "ComSpec",
    "TEMP",
    "TMP",
    "USERPROFILE",
    "HOMEDRIVE",
    "HOMEPATH",
    "APPDATA",
    "LOCALAPPDATA",
    "ProgramData",
    "ALLUSERSPROFILE",
    "PUBLIC",
    "ProgramFiles",
    "ProgramFiles(x86)",
    "ProgramW6432",
    "CommonProgramFiles",
    "CommonProgramFiles(x86)",
    "CommonProgramW6432",
    "NUMBER_OF_PROCESSORS",
    "PROCESSOR_ARCHITECTURE",
    "PROCESSOR_IDENTIFIER",
    "PROCESSOR_LEVEL",
    "PROCESSOR_REVISION",
    "OS",
    "COMPUTERNAME",
    "USERNAME",
    "USERDOMAIN",
    "HTTPS_PROXY",
    "NO_PROXY",
];

fn php_worker_env(
    vars: impl Iterator<Item = (std::ffi::OsString, std::ffi::OsString)>,
) -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
    vars.filter(|(name, _)| PHP_WORKER_ENV.iter().any(|allowed| name.eq_ignore_ascii_case(allowed)))
        .collect()
}

const POOL_MIN_WORKERS: u32 = 2;

#[cfg(windows)]
const LISTENER_PROCESSES: &[&str] = &["php-cgi.exe", "kaarrot-pool.exe"];
#[cfg(not(windows))]
const LISTENER_PROCESSES: &[&str] = &["php-cgi", "kaarrot-pool", "php-fpm"];

pub struct PhpManager {
    install_root: Mutex<Option<PathBuf>>,
    child: Mutex<Option<Child>>,
    started_at: Mutex<Option<Instant>>,
    versions: Mutex<HashMap<String, PathBuf>>,
    pool: Mutex<HashMap<String, Child>>,
    required: Mutex<HashSet<String>>,
    use_pool_manager: Mutex<bool>,
}

impl PhpManager {
    pub fn new() -> Self {
        Self {
            install_root: Mutex::new(None),
            child: Mutex::new(None),
            started_at: Mutex::new(None),
            versions: Mutex::new(HashMap::new()),
            pool: Mutex::new(HashMap::new()),
            required: Mutex::new(HashSet::new()),
            use_pool_manager: Mutex::new(true),
        }
    }

    pub async fn set_pool_manager_enabled(&self, enabled: bool) {
        *self.use_pool_manager.lock().await = enabled;
    }

    pub async fn set_required_versions(&self, versions: HashSet<String>) {
        *self.required.lock().await = versions;
    }

    pub async fn ensure_version_running(&self, ctx: &Ctx, version: &str) -> Result<()> {
        self.required
            .lock()
            .await
            .insert(version.to_string());

        if self.child.lock().await.is_none() {
            return Ok(());
        }
        if self.pool.lock().await.contains_key(version) {
            return Ok(());
        }
        let Some(root) = self.versions.lock().await.get(version).cloned() else {
            return Err(anyhow!("PHP {version} is not installed"));
        };

        let use_manager = *self.use_pool_manager.lock().await;
        let port = php_port(version);
        let child = spawn_listener(ctx, &root, port, version, use_manager).await?;
        tracing::info!("PHP {version} listening on 127.0.0.1:{port}");
        self.pool.lock().await.insert(version.to_string(), child);
        Ok(())
    }

    pub async fn set_install_root(&self, path: PathBuf) {
        *self.install_root.lock().await = Some(path);
    }

    pub async fn register_version(&self, version: String, root: PathBuf) {
        self.versions.lock().await.insert(version, root);
    }

    pub async fn reload_version(&self, ctx: &Ctx, version: &str) -> Result<bool> {
        if self.child.lock().await.is_none() {
            return Ok(false);
        }
        let Some(root) = self.versions.lock().await.get(version).cloned() else {
            return Ok(false);
        };

        if self.install_root.lock().await.as_ref() == Some(&root) {
            self.stop().await?;
            self.start(ctx).await?;
            return Ok(true);
        }

        let use_manager = *self.use_pool_manager.lock().await;
        let mut pool = self.pool.lock().await;
        let Some(mut child) = pool.remove(version) else {
            return Ok(false);
        };
        if let Some(pid) = child.id() {
            super::kill_pid_tree(pid);
        }
        let _ = child.kill().await;
        let _ = child.wait().await;
        let port = php_port(version);
        let child = spawn_listener(ctx, &root, port, version, use_manager).await?;
        tracing::info!("PHP {version} reloaded on 127.0.0.1:{port}");
        pool.insert(version.to_string(), child);
        Ok(true)
    }

    pub async fn stop_version(&self, version: &str) -> bool {
        let Some(mut child) = self.pool.lock().await.remove(version) else {
            return false;
        };
        if let Some(pid) = child.id() {
            super::kill_pid_tree(pid);
        }
        let _ = child.kill().await;
        let _ = child.wait().await;
        tracing::info!("PHP {version} listener stopped");
        true
    }

    pub async fn forget_version(&self, version: &str) {
        let root = self.versions.lock().await.remove(version);
        self.required.lock().await.remove(version);
        let mut active = self.install_root.lock().await;
        if root.is_some() && *active == root {
            *active = None;
        }
    }

    pub async fn install_root(&self) -> Option<PathBuf> {
        self.install_root.lock().await.clone()
    }

    pub async fn is_installed(&self) -> bool {
        self.install_root.lock().await.is_some()
    }

    pub async fn start(&self, ctx: &Ctx) -> Result<ServiceStatus> {
        let already_started = self.child.lock().await.is_some();
        if already_started {
            return self.status().await;
        }

        let root = self
            .install_root
            .lock()
            .await
            .clone()
            .ok_or_else(|| anyhow!("PHP binary not installed"))?;

        if !is_port_available("127.0.0.1", DEFAULT_PORT) {
            let roots = listener_roots(&root);
            let refs: Vec<&Path> = roots.iter().map(PathBuf::as_path).collect();
            if let Some(status) =
                adopted_status_from(SERVICE_NAME, DISPLAY_NAME, DEFAULT_PORT, &refs)
            {
                return Ok(status);
            }
        }

        ensure_port_available("127.0.0.1", DEFAULT_PORT, "PHP (FastCGI)")?;

        let use_manager = *self.use_pool_manager.lock().await;

        let child = spawn_listener(ctx, &root, DEFAULT_PORT, "default", use_manager).await?;

        *self.child.lock().await = Some(child);
        *self.started_at.lock().await = Some(Instant::now());

        self.start_pool(ctx).await;

        self.status().await
    }

    async fn start_pool(&self, ctx: &Ctx) {
        let versions = self.versions.lock().await.clone();
        let required = self.required.lock().await.clone();
        let use_manager = *self.use_pool_manager.lock().await;
        let mut pool = self.pool.lock().await;
        for (version, root) in versions {
            if pool.contains_key(&version) || !required.contains(&version) {
                continue;
            }
            let port = php_port(&version);
            match spawn_listener(ctx, &root, port, &version, use_manager).await {
                Ok(child) => {
                    tracing::info!("PHP {version} listening on 127.0.0.1:{port}");
                    pool.insert(version, child);
                }
                Err(e) => tracing::warn!("PHP {version} failed to start on {port}: {e}"),
            }
        }
    }

    pub async fn stop(&self) -> Result<ServiceStatus> {
        if let Some(mut child) = self.child.lock().await.take() {
            if let Some(pid) = child.id() {
                super::kill_pid_tree(pid);
            }
            let _ = child.kill().await;
            let _ = child.wait().await;
        }
        let mut pool = self.pool.lock().await;
        for (_version, mut child) in pool.drain() {
            if let Some(pid) = child.id() {
                super::kill_pid_tree(pid);
            }
            let _ = child.kill().await;
            let _ = child.wait().await;
        }
        drop(pool);

        let roots = self.all_listener_roots().await;
        let refs: Vec<&Path> = roots.iter().map(PathBuf::as_path).collect();
        stop_service_processes(SERVICE_NAME, DEFAULT_PORT, &refs, LISTENER_PROCESSES).await;

        *self.started_at.lock().await = None;
        Ok(ServiceStatus::stopped(SERVICE_NAME, DISPLAY_NAME, DEFAULT_PORT))
    }

    async fn all_listener_roots(&self) -> Vec<PathBuf> {
        let mut roots: Vec<PathBuf> = Vec::new();
        if let Some(root) = self.install_root.lock().await.clone() {
            roots.extend(listener_roots(&root));
        }
        for root in self.versions.lock().await.values() {
            roots.push(root.clone());
        }
        if let Some(manager) = pool_manager_path() {
            if let Some(dir) = manager.parent() {
                roots.push(dir.to_path_buf());
            }
        }
        roots.sort();
        roots.dedup();
        roots
    }

    pub async fn status(&self) -> Result<ServiceStatus> {
        let mut child_guard = self.child.lock().await;
        let running = match child_guard.as_mut() {
            Some(c) => match c.try_wait()? {
                Some(_) => {
                    *child_guard = None;
                    false
                }
                None => true,
            },
            None => false,
        };
        if !running {
            let root = self.install_root.lock().await.clone();
            let roots = root.as_deref().map(listener_roots).unwrap_or_default();
            let refs: Vec<&Path> = roots.iter().map(PathBuf::as_path).collect();
            if let Some(status) =
                adopted_status_from(SERVICE_NAME, DISPLAY_NAME, DEFAULT_PORT, &refs)
            {
                return Ok(status);
            }
            return Ok(ServiceStatus::stopped(SERVICE_NAME, DISPLAY_NAME, DEFAULT_PORT));
        }
        let pid = child_guard.as_ref().and_then(|c| c.id());
        let uptime_secs = self.started_at.lock().await.map(|t| t.elapsed().as_secs());

        Ok(ServiceStatus {
            name: SERVICE_NAME.into(),
            display_name: DISPLAY_NAME.into(),
            running: true,
            port: Some(DEFAULT_PORT),
            pid,
            memory_mb: None,
            uptime_secs,
            version: None,
            conflict: false,
        })
    }
}

fn pool_manager_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let path = exe.parent()?.join(executable_name("kaarrot-pool"));
    path.exists().then_some(path)
}

fn listener_roots(install_root: &Path) -> Vec<PathBuf> {
    let mut roots = vec![install_root.to_path_buf()];
    if let Some(manager) = pool_manager_path() {
        if let Some(dir) = manager.parent() {
            roots.push(dir.to_path_buf());
        }
    }
    roots
}

async fn spawn_listener(
    ctx: &Ctx,
    root: &Path,
    port: u16,
    label: &str,
    use_manager: bool,
) -> Result<Child> {
    if cfg!(unix) {
        match spawn_fpm(ctx, root, port, label).await {
            Ok(child) => return Ok(child),
            Err(e) => tracing::warn!("php-fpm unavailable on port {port}, falling back: {e}"),
        }
    }
    if use_manager {
        match pool_manager_path() {
            Some(manager) => match spawn_pool_manager(ctx, &manager, root, port).await {
                Ok(child) => return Ok(child),
                Err(e) => tracing::warn!(
                    "pool manager failed on port {port}, falling back to a fixed worker count: {e}"
                ),
            },
            None => tracing::debug!("no pool manager alongside the daemon; using a fixed count"),
        }
    }
    spawn_php_cgi(ctx, root, port).await
}

async fn spawn_pool_manager(ctx: &Ctx, manager: &Path, root: &Path, port: u16) -> Result<Child> {
    let ini = vhost_php::ensure_php_ini(ctx, root).await?;
    let target = executable_name("php-cgi");
    let cgi = find_in_tree(root, target, 4)
        .ok_or_else(|| anyhow!("{target} not found under {}", root.display()))?;

    let mut child = Command::new(manager)
        .env_clear()
        .envs(php_worker_env(std::env::vars_os()))
        .arg("--listen")
        .arg(format!("127.0.0.1:{port}"))
        .arg("--php-cgi")
        .arg(&cgi)
        .arg("--ini")
        .arg(&ini)
        .arg("--ini-scan-dir")
        .arg(vhost_php::conf_d_dir(ctx)?)
        .arg("--min")
        .arg(POOL_MIN_WORKERS.to_string())
        .arg("--max")
        .arg(WORKERS_PER_LISTENER.to_string())
        .arg("--max-requests")
        .arg(REQUESTS_BEFORE_RECYCLE.to_string())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| anyhow!("failed to start the pool manager on {port}: {e}"))?;

    pump(ctx.clone(), "php", child.stdout.take(), child.stderr.take());
    Ok(child)
}

async fn spawn_fpm(ctx: &Ctx, root: &Path, port: u16, label: &str) -> Result<Child> {
    let ini = vhost_php::ensure_php_ini(ctx, root).await?;
    let fpm = find_in_tree(root, "php-fpm", 4)
        .ok_or_else(|| anyhow!("php-fpm not found under {} (depth 4)", root.display()))?;

    let config = vhost_php::ensure_fpm_config(
        ctx,
        label,
        port,
        WORKERS_PER_LISTENER,
        POOL_MIN_WORKERS,
        REQUESTS_BEFORE_RECYCLE,
    )
    .await?;

    let dir = fpm
        .parent()
        .map(PathBuf::from)
        .unwrap_or_else(|| root.to_path_buf());

    let mut child = Command::new(&fpm)
        .current_dir(&dir)
        .env("PHPRC", ini.to_string_lossy().to_string())
        .env("PHP_INI_SCAN_DIR", vhost_php::conf_d_dir(ctx)?)
        .arg("-c")
        .arg(&ini)
        .arg("--fpm-config")
        .arg(&config)
        .arg("--nodaemonize")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| anyhow!("Failed to spawn php-fpm: {e}"))?;

    pump(ctx.clone(), "php", child.stdout.take(), child.stderr.take());
    Ok(child)
}

async fn spawn_php_cgi(ctx: &Ctx, root: &Path, port: u16) -> Result<Child> {
    let ini = vhost_php::ensure_php_ini(ctx, root).await?;
    let target = executable_name("php-cgi");
    let cgi = find_in_tree(root, target, 4)
        .ok_or_else(|| anyhow!("{} not found under {}", target, root.display()))?;
    let php_dir = cgi
        .parent()
        .map(PathBuf::from)
        .unwrap_or_else(|| root.to_path_buf());

    let mut child = Command::new(&cgi)
        .current_dir(&php_dir)
        .env_clear()
        .envs(php_worker_env(std::env::vars_os()))
        .env("PHPRC", ini.to_string_lossy().to_string())
        .env("PHP_INI_SCAN_DIR", vhost_php::conf_d_dir(ctx)?)
        .env("PHP_FCGI_CHILDREN", WORKERS_PER_LISTENER.to_string())
        .env("PHP_FCGI_MAX_REQUESTS", REQUESTS_BEFORE_RECYCLE.to_string())
        .arg("-c")
        .arg(&ini)
        .arg("-b")
        .arg(format!("127.0.0.1:{port}"))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| anyhow!("Failed to spawn php-cgi on {port}: {e}"))?;

    pump(ctx.clone(), "php", child.stdout.take(), child.stderr.take());
    Ok(child)
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {

    #[test]
    fn php_workers_get_only_the_basic_environment() {
        let vars = [
            ("SystemRoot", r"C:\Windows"),
            ("Path", r"C:\Windows\System32"),
            ("TEMP", r"C:\Temp"),
            ("https_proxy", "http://proxy:3128"),
            ("GITHUB_TOKEN", "ghp_secret"),
            ("AWS_SECRET_ACCESS_KEY", "secret"),
            ("KAARROT_HOME", r"D:\Kaarrot"),
            ("HTTP_PROXY", "http://proxy:3128"),
        ]
        .map(|(k, v)| (std::ffi::OsString::from(k), std::ffi::OsString::from(v)));
        let kept: Vec<String> = super::php_worker_env(vars.into_iter())
            .into_iter()
            .map(|(k, _)| k.to_string_lossy().into_owned())
            .collect();
        assert_eq!(kept, vec!["SystemRoot", "Path", "TEMP", "https_proxy"]);
    }
    use super::*;

    #[test]
    fn the_sweep_allowlist_covers_everything_a_listener_can_be() {
        assert!(LISTENER_PROCESSES.contains(&executable_name("php-cgi")));
        assert!(LISTENER_PROCESSES.contains(&executable_name("kaarrot-pool")));
    }

    #[test]
    fn the_sweep_can_never_match_the_daemon_itself() {
        for forbidden in ["kaarrotd", "kaarrotd.exe", "kaarrot", "kaarrot.exe"] {
            assert!(
                !LISTENER_PROCESSES.contains(&forbidden),
                "{forbidden} must never be swept as a PHP listener"
            );
        }
        assert!(!LISTENER_PROCESSES.is_empty(), "an empty list sweeps nothing");
    }

    #[tokio::test]
    async fn the_stop_sweep_covers_every_registered_version_root() {
        let php = PhpManager::new();
        let active = std::env::temp_dir().join("kaarrot-test-php-8.4");
        let other = std::env::temp_dir().join("kaarrot-test-php-8.1");
        php.set_install_root(active.clone()).await;
        php.register_version("8.4".into(), active.clone()).await;
        php.register_version("8.1".into(), other.clone()).await;

        let roots = php.all_listener_roots().await;
        assert!(roots.contains(&active), "the active version's root is missing");
        assert!(
            roots.contains(&other),
            "a version with its own listener port was left out of the sweep"
        );
        if let Some(manager) = pool_manager_path() {
            let dir = manager.parent().unwrap().to_path_buf();
            assert!(roots.contains(&dir), "the pool manager's directory is missing");
        }
    }
}
