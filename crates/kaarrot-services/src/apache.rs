use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU16, Ordering};
use std::time::Instant;

use anyhow::{anyhow, Result};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;

use super::logging::{self, pump, LogFollower};
use super::ports::{ensure_port_available, is_port_available};
use super::readiness::{self, Readiness};
use super::procs::stop_service_processes;
use super::{
    adopted_status, executable_name, find_in_tree, status_if_port_held_by_us, ServiceStatus,
};
use kaarrot_platform::ctx::Ctx;
use kaarrot_vhost::apache as vhost_apache;

const DISPLAY_NAME: &str = "Apache";
const SERVICE_NAME: &str = "apache";
const DEFAULT_PORT: u16 = 80;

pub struct ApacheManager {
    install_root: Mutex<Option<PathBuf>>,
    phpmyadmin_root: Mutex<Option<PathBuf>>,
    mariadb_port: AtomicU16,
    default_tls: Mutex<Option<(String, String)>>,
    child: Mutex<Option<Child>>,
    started_at: Mutex<Option<Instant>>,
    log_follower: Mutex<Option<LogFollower>>,
}

impl Default for ApacheManager {
    fn default() -> Self {
        Self::new()
    }
}

impl ApacheManager {
    pub fn new() -> Self {
        Self {
            install_root: Mutex::new(None),
            phpmyadmin_root: Mutex::new(None),
            mariadb_port: AtomicU16::new(crate::mariadb::DEFAULT_PORT),
            default_tls: Mutex::new(None),
            child: Mutex::new(None),
            started_at: Mutex::new(None),
            log_follower: Mutex::new(None),
        }
    }

    async fn stop_log_follower(&self) {
        if let Some(follower) = self.log_follower.lock().await.take() {
            follower.stop();
        }
    }

    pub async fn set_install_root(&self, path: PathBuf) {
        *self.install_root.lock().await = Some(path);
    }

    pub async fn clear_install_root(&self) {
        *self.install_root.lock().await = None;
    }

    pub async fn set_default_tls(&self, cert_path: String, key_path: String) {
        *self.default_tls.lock().await = Some((cert_path, key_path));
    }

    pub async fn set_phpmyadmin_root(&self, path: PathBuf) {
        *self.phpmyadmin_root.lock().await = Some(path);
    }

    pub async fn clear_phpmyadmin_root(&self) {
        *self.phpmyadmin_root.lock().await = None;
    }

    pub async fn phpmyadmin_docroot(&self) -> Option<PathBuf> {
        let guard = self.phpmyadmin_root.lock().await;
        guard
            .as_ref()
            .and_then(|root| vhost_apache::find_phpmyadmin_docroot(root))
    }

    pub fn set_mariadb_port(&self, port: u16) {
        self.mariadb_port.store(port, Ordering::Release);
    }

    pub async fn prepare_phpmyadmin(&self) -> Result<()> {
        if let Some(docroot) = self.phpmyadmin_docroot().await {
            let mariadb_port = self.mariadb_port.load(Ordering::Acquire);
            vhost_apache::ensure_phpmyadmin_config(&docroot, mariadb_port).await?;
        }
        Ok(())
    }

    pub async fn validate_config(&self, ctx: &Ctx) -> Result<(PathBuf, PathBuf)> {
        let root = self
            .install_root
            .lock()
            .await
            .clone()
            .ok_or_else(|| anyhow!("Apache binary not installed"))?;

        let httpd = httpd_binary_path(&root)?;
        if !httpd.exists() {
            return Err(anyhow!(
                "Apache executable not found at {}",
                httpd.display()
            ));
        }

        self.prepare_phpmyadmin().await?;
        let phpmyadmin = self.phpmyadmin_docroot().await;
        let default_tls = self.default_tls.lock().await.clone();
        let default_tls = default_tls.as_ref().map(|(c, k)| (c.as_str(), k.as_str()));
        vhost_apache::ensure_config_files(ctx, &root, phpmyadmin.as_deref(), default_tls).await?;
        let config_path = vhost_apache::main_config_path(ctx)?;
        vhost_apache::test_config(&httpd, &config_path).await?;
        Ok((httpd, config_path))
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
            .ok_or_else(|| anyhow!("Apache binary not installed"))?;

        if !is_port_available("127.0.0.1", 80) {
            if let Some(status) = status_if_port_held_by_us(SERVICE_NAME, DISPLAY_NAME, DEFAULT_PORT, &root) {
                return Ok(status);
            }
        }

        let (httpd, config_path) = self.validate_config(ctx).await?;

        ensure_port_available("127.0.0.1", 80, "Apache")?;
        ensure_port_available("127.0.0.1", 443, "Apache (HTTPS)")?;

        let mut child = Command::new(&httpd)
            .arg("-f")
            .arg(&config_path)
            .arg("-X")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| anyhow!("Failed to spawn Apache: {e}"))?;

        pump(ctx.clone(), "apache", child.stdout.take(), child.stderr.take());

        let follower = logging::follow_dir(ctx.clone(), SERVICE_NAME, vhost_apache::logs_dir(ctx)?);
        if let Some(previous) = self.log_follower.lock().await.replace(follower) {
            previous.stop();
        }

        match readiness::wait_until_ready(SERVICE_NAME, &mut child, DEFAULT_PORT).await? {
            Readiness::Exited { reason, .. } => {
                *self.started_at.lock().await = None;
                self.stop_log_follower().await;
                let log_hint = vhost_apache::error_log_tail(ctx, 5)
                    .await
                    .unwrap_or_default();
                let msg = if log_hint.is_empty() {
                    format!(
                        "Apache exited immediately ({reason}). \
                         Port 80 or 443 may be in use — check apache/logs/error.log."
                    )
                } else {
                    format!("Apache exited immediately ({reason}):\n{log_hint}")
                };
                return Err(anyhow!(msg));
            }
            Readiness::TimedOut { waited } => {
                tracing::warn!(
                    "Apache is running but did not accept a connection on port {DEFAULT_PORT} within {waited:?}"
                );
            }
            Readiness::Ready { waited } => {
                tracing::debug!("Apache accepted connections after {waited:?}");
            }
        }

        *self.child.lock().await = Some(child);
        *self.started_at.lock().await = Some(Instant::now());

        self.status().await
    }

    pub async fn stop(&self) -> Result<ServiceStatus> {
        self.stop_log_follower().await;
        if let Some(mut child) = self.child.lock().await.take() {
            if let Some(pid) = child.id() {
                super::kill_pid_tree(pid);
            }
            let _ = child.kill().await;
            let _ = child.wait().await;
        }

        if let Some(root) = self.install_root.lock().await.clone() {
            stop_service_processes(
                SERVICE_NAME,
                DEFAULT_PORT,
                &[root.as_path()],
                &[executable_name("apache")],
            )
            .await;
        }

        *self.started_at.lock().await = None;
        Ok(ServiceStatus::stopped(SERVICE_NAME, DISPLAY_NAME, DEFAULT_PORT))
    }

    pub async fn status(&self) -> Result<ServiceStatus> {
        let mut child_guard = self.child.lock().await;
        let running = match child_guard.as_mut() {
            Some(c) => match c.try_wait()? {
                Some(_) => {
                    *child_guard = None;
                    *self.started_at.lock().await = None;
                    false
                }
                None => true,
            },
            None => false,
        };

        if !running {
            let root = self.install_root.lock().await.clone();
            if let Some(status) =
                adopted_status(SERVICE_NAME, DISPLAY_NAME, DEFAULT_PORT, root.as_deref())
            {
                return Ok(status);
            }
            return Ok(ServiceStatus::stopped(SERVICE_NAME, DISPLAY_NAME, DEFAULT_PORT));
        }

        let pid = child_guard.as_ref().and_then(|c| c.id());
        let uptime_secs = self
            .started_at
            .lock()
            .await
            .map(|t| t.elapsed().as_secs());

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

fn httpd_binary_path(root: &Path) -> Result<PathBuf> {
    let target = executable_name("apache");
    find_in_tree(root, target, 4).ok_or_else(|| {
        anyhow!(
            "{} not found anywhere under {} (depth 4)",
            target,
            root.display()
        )
    })
}
