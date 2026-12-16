use std::path::PathBuf;
use std::process::Stdio;
use std::time::Instant;

use anyhow::{anyhow, Result};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;

use super::logging::pump;
use super::ports::{ensure_port_available, is_port_available};
use super::readiness::{self, Readiness};
use super::procs::stop_service_processes;
use super::{
    adopted_status, executable_name, find_in_tree, status_if_port_held_by_us, ServiceStatus,
};
use kaarrot_platform::ctx::Ctx;

const DISPLAY_NAME: &str = "Redis";
const SERVICE_NAME: &str = "redis";
const DEFAULT_PORT: u16 = 6379;

fn redis_data_dir(ctx: &Ctx) -> Result<PathBuf> {
    Ok(ctx.app_data_dir()?.join("redis"))
}

pub struct RedisManager {
    install_root: Mutex<Option<PathBuf>>,
    child: Mutex<Option<Child>>,
    started_at: Mutex<Option<Instant>>,
}

impl RedisManager {
    pub fn new() -> Self {
        Self {
            install_root: Mutex::new(None),
            child: Mutex::new(None),
            started_at: Mutex::new(None),
        }
    }

    pub async fn set_install_root(&self, path: PathBuf) {
        *self.install_root.lock().await = Some(path);
    }

    pub async fn clear_install_root(&self) {
        *self.install_root.lock().await = None;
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
            .ok_or_else(|| anyhow!("Redis binary not installed"))?;

        if !is_port_available("127.0.0.1", DEFAULT_PORT) {
            if let Some(status) =
                status_if_port_held_by_us(SERVICE_NAME, DISPLAY_NAME, DEFAULT_PORT, &root)
            {
                return Ok(status);
            }
        }
        ensure_port_available("127.0.0.1", DEFAULT_PORT, "Redis")?;

        let target = executable_name(SERVICE_NAME);
        let bin = find_in_tree(&root, target, 3)
            .ok_or_else(|| anyhow!("{} not found under {}", target, root.display()))?;

        let data_dir = redis_data_dir(ctx)?;
        tokio::fs::create_dir_all(&data_dir)
            .await
            .map_err(|e| anyhow!("could not create {}: {e}", data_dir.display()))?;

        let mut child = Command::new(&bin)
            .arg("--bind")
            .arg("127.0.0.1")
            .arg("--port")
            .arg(DEFAULT_PORT.to_string())
            .arg("--dir")
            .arg(&data_dir)
            .current_dir(&data_dir)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| anyhow!("Failed to spawn Redis: {e}"))?;

        pump(ctx.clone(), "redis", child.stdout.take(), child.stderr.take());

        match readiness::wait_until_ready(SERVICE_NAME, &mut child, DEFAULT_PORT).await? {
            Readiness::Exited { reason, .. } => {
                *self.started_at.lock().await = None;
                return Err(anyhow!(
                    "Redis exited immediately ({reason}). Port {DEFAULT_PORT} may be in use — \
                     see the Redis log on the Services screen."
                ));
            }
            Readiness::TimedOut { waited } => {
                tracing::warn!("Redis is running but did not answer PING within {waited:?}");
            }
            Readiness::Ready { waited } => {
                tracing::debug!("Redis answered PING after {waited:?}");
            }
        }

        *self.child.lock().await = Some(child);
        *self.started_at.lock().await = Some(Instant::now());
        self.status().await
    }

    pub async fn stop(&self) -> Result<ServiceStatus> {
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
                &[executable_name("redis")],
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

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod data_dir_tests {
    use std::sync::Arc;

    use kaarrot_platform::ctx::{Ctx, NullSink};

    use super::redis_data_dir;

    #[test]
    fn redis_keeps_its_data_in_kaarrots_data_folder() {
        let data = std::env::temp_dir().join("kaarrot-redis-dir-test");
        let ctx = Ctx::with_dirs(data.clone(), None, Arc::new(NullSink));
        assert_eq!(redis_data_dir(&ctx).unwrap(), data.join("redis"));
    }
}
