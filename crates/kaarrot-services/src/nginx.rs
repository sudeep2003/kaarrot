use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Instant;

use anyhow::{anyhow, Result};
use sysinfo::{Pid, ProcessesToUpdate, System};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;

use super::logging::{self, pump, LogFollower};
use super::ports::{ensure_port_available, is_port_available};
use super::procs::{forest_roots, owned_processes, stop_service_processes};
use super::readiness::{self, Readiness};
use super::{
    adopted_status, executable_name, find_in_tree, status_if_port_held_by_us, ServiceStatus,
};
use kaarrot_platform::ctx::Ctx;
use kaarrot_vhost::nginx as vhost_nginx;

const DISPLAY_NAME: &str = "Nginx";
const SERVICE_NAME: &str = "nginx";
const DEFAULT_PORT: u16 = 8080;

const QUIT_GRACE: std::time::Duration = std::time::Duration::from_millis(1_500);

pub struct NginxManager {
    install_root: Mutex<Option<PathBuf>>,
    default_tls: Mutex<Option<(String, String)>>,
    last_launch: Mutex<Option<(PathBuf, PathBuf)>>,
    child: Mutex<Option<Child>>,
    started_at: Mutex<Option<Instant>>,
    log_follower: Mutex<Option<LogFollower>>,
}

impl NginxManager {
    pub fn new() -> Self {
        Self {
            install_root: Mutex::new(None),
            default_tls: Mutex::new(None),
            last_launch: Mutex::new(None),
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

    pub async fn install_root(&self) -> Option<PathBuf> {
        self.install_root.lock().await.clone()
    }

    pub async fn set_default_tls(&self, cert_path: String, key_path: String) {
        *self.default_tls.lock().await = Some((cert_path, key_path));
    }

    async fn write_main_config(&self, ctx: &Ctx, root: &Path) -> Result<()> {
        let default_tls = self.default_tls.lock().await.clone();
        let default_tls = default_tls.as_ref().map(|(c, k)| (c.as_str(), k.as_str()));
        vhost_nginx::ensure_config_files(ctx, root, default_tls).await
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
            .ok_or_else(|| anyhow!("Nginx binary not installed"))?;

        if !is_port_available("127.0.0.1", DEFAULT_PORT) {
            if let Some(status) =
                status_if_port_held_by_us(SERVICE_NAME, DISPLAY_NAME, DEFAULT_PORT, &root)
            {
                return Ok(status);
            }
        }

        let nginx_exe = nginx_binary_path(&root)?;
        if !nginx_exe.exists() {
            return Err(anyhow!(
                "nginx executable not found at {}",
                nginx_exe.display()
            ));
        }

        self.write_main_config(ctx, &root).await?;
        let config_path = vhost_nginx::main_config_path(ctx)?;
        let prefix = vhost_nginx::nginx_prefix(&root)?;

        try_quit_stale(&nginx_exe, &prefix, &config_path).await;
        cleanup_orphans(&root, Some(config_path.as_path())).await;

        ensure_port_available("127.0.0.1", 8080, "Nginx")?;

        let mut child = Command::new(&nginx_exe)
            .arg("-p")
            .arg(&prefix)
            .arg("-c")
            .arg(&config_path)
            .arg("-g")
            .arg("daemon off;")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| anyhow!("Failed to spawn Nginx: {e}"))?;

        pump(ctx.clone(), "nginx", child.stdout.take(), child.stderr.take());

        let follower = logging::follow_dir(ctx.clone(), SERVICE_NAME, vhost_nginx::logs_dir(ctx)?);
        if let Some(previous) = self.log_follower.lock().await.replace(follower) {
            previous.stop();
        }

        match readiness::wait_until_ready(SERVICE_NAME, &mut child, DEFAULT_PORT).await? {
            Readiness::Exited { reason, .. } => {
                *self.started_at.lock().await = None;
                self.stop_log_follower().await;
                return Err(anyhow!(
                    "Nginx exited immediately ({reason}). Port {DEFAULT_PORT} may be in use, or a \
                     site config may be invalid — see the Nginx log on the Services screen."
                ));
            }
            Readiness::TimedOut { waited } => {
                tracing::warn!(
                    "Nginx is running but did not accept a connection on port {DEFAULT_PORT} within {waited:?}"
                );
            }
            Readiness::Ready { waited } => {
                tracing::debug!("Nginx accepted connections after {waited:?}");
            }
        }

        *self.child.lock().await = Some(child);
        *self.started_at.lock().await = Some(Instant::now());
        *self.last_launch.lock().await = Some((prefix, config_path));

        self.status().await
    }

    pub async fn validate_config(&self, ctx: &Ctx) -> Result<()> {
        let root = self
            .install_root
            .lock()
            .await
            .clone()
            .ok_or_else(|| anyhow!("Nginx binary not installed"))?;
        let nginx_exe = nginx_binary_path(&root)?;
        self.write_main_config(ctx, &root).await?;
        let config_path = vhost_nginx::main_config_path(ctx)?;
        let prefix = vhost_nginx::nginx_prefix(&root)?;
        vhost_nginx::test_config(&nginx_exe, &prefix, &config_path).await
    }

    pub async fn reload(&self, ctx: &Ctx) -> Result<()> {
        let root = self
            .install_root
            .lock()
            .await
            .clone()
            .ok_or_else(|| anyhow!("Nginx binary not installed"))?;
        let nginx_exe = nginx_binary_path(&root)?;
        let (prefix, config_path) = match self.last_launch.lock().await.clone() {
            Some(paths) => paths,
            None => {
                self.write_main_config(ctx, &root).await?;
                (
                    vhost_nginx::nginx_prefix(&root)?,
                    vhost_nginx::main_config_path(ctx)?,
                )
            }
        };

        let output = Command::new(&nginx_exe)
            .arg("-s")
            .arg("reload")
            .arg("-p")
            .arg(&prefix)
            .arg("-c")
            .arg(&config_path)
            .output()
            .await
            .map_err(|e| anyhow!("Failed to reload Nginx: {e}"))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(anyhow!(
                "Nginx reload failed: {}",
                stderr.trim()
            ));
        }
        Ok(())
    }

    pub async fn stop(&self) -> Result<ServiceStatus> {
        self.stop_log_follower().await;
        let root = self.install_root.lock().await.clone();
        let last = self.last_launch.lock().await.clone();

        let paths = match (&last, &root) {
            (Some(p), _) => Some(p.clone()),
            (None, Some(root)) => launch_paths_from_running_master(root),
            (None, None) => None,
        };

        if let (Some(root), Some((prefix, config))) = (&root, &paths) {
            if let Ok(exe) = nginx_binary_path(root) {
                signal_master_if_alive(&exe, prefix, config, "quit").await;
                wait_for_master_exit(root, config).await;
            }
        }

        if let Some(mut child) = self.child.lock().await.take() {
            let _ = child.kill().await;
            let _ = child.wait().await;
        }

        if let Some(root) = &root {
            stop_service_processes(
                SERVICE_NAME,
                DEFAULT_PORT,
                &[root.as_path()],
                &[executable_name("nginx")],
            )
            .await;
        }

        if let Some((_, config)) = paths {
            remove_pid_file_at(&config).await;
        }
        *self.started_at.lock().await = None;
        *self.last_launch.lock().await = None;
        Ok(ServiceStatus::stopped(SERVICE_NAME, DISPLAY_NAME, DEFAULT_PORT))
    }

    pub async fn status(&self) -> Result<ServiceStatus> {
        let root = self.install_root.lock().await.clone();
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

fn nginx_binary_path(root: &PathBuf) -> Result<PathBuf> {
    let prefix = vhost_nginx::nginx_prefix(root)?;
    let exe = if cfg!(target_os = "windows") {
        prefix.join("nginx.exe")
    } else {
        prefix.join("nginx")
    };
    if exe.exists() {
        return Ok(exe);
    }
    let target = if cfg!(target_os = "windows") {
        "nginx.exe"
    } else {
        "nginx"
    };
    find_in_tree(root, target, 4).ok_or_else(|| {
        anyhow!(
            "{target} not found anywhere under {} (depth 4)",
            root.display()
        )
    })
}

fn pid_file_path(config_path: &Path) -> PathBuf {
    config_path
        .parent()
        .unwrap_or(config_path)
        .join("nginx.pid")
}

async fn read_pid_file_at(config_path: &Path) -> Option<u32> {
    let text = tokio::fs::read_to_string(pid_file_path(config_path))
        .await
        .ok()?;
    text.trim().parse().ok()
}

async fn remove_pid_file_at(config_path: &Path) {
    let _ = tokio::fs::remove_file(pid_file_path(config_path)).await;
}

fn is_process_alive(pid: u32) -> bool {
    let mut sys = System::new();
    sys.refresh_processes(ProcessesToUpdate::Some(&[Pid::from_u32(pid)]), true);
    sys.process(Pid::from_u32(pid)).is_some()
}

async fn signal_master_if_alive(
    nginx_exe: &Path,
    prefix: &Path,
    config_path: &Path,
    signal: &str,
) {
    let pid_path = pid_file_path(config_path);
    if !pid_path.exists() {
        return;
    }
    if let Some(pid) = read_pid_file_at(config_path).await {
        if !is_process_alive(pid) {
            remove_pid_file_at(config_path).await;
            return;
        }
    } else {
        remove_pid_file_at(config_path).await;
        return;
    }
    let _ = Command::new(nginx_exe)
        .arg("-s")
        .arg(signal)
        .arg("-p")
        .arg(prefix)
        .arg("-c")
        .arg(config_path)
        .status()
        .await;
}

async fn try_quit_stale(nginx_exe: &PathBuf, prefix: &PathBuf, config_path: &PathBuf) {
    if !pid_file_path(config_path).exists() {
        return;
    }
    if let Some(pid) = read_pid_file_at(config_path).await {
        if !is_process_alive(pid) {
            remove_pid_file_at(config_path).await;
            return;
        }
    }
    signal_master_if_alive(nginx_exe, prefix, config_path, "quit").await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    remove_pid_file_at(config_path).await;
}

fn our_nginx_processes(install_root: &Path) -> Vec<super::procs::OwnedProcess> {
    owned_processes(&[install_root], &[executable_name("nginx")])
}

fn master_pid(install_root: &Path, from_pid_file: Option<u32>) -> Option<u32> {
    choose_master(&our_nginx_processes(install_root), from_pid_file)
}

fn choose_master(ours: &[super::procs::OwnedProcess], from_pid_file: Option<u32>) -> Option<u32> {
    if ours.is_empty() {
        return None;
    }
    if let Some(pid) = from_pid_file {
        if ours.iter().any(|p| p.pid == pid) {
            return Some(pid);
        }
    }
    forest_roots(ours).first().copied()
}

fn launch_paths_from_running_master(install_root: &Path) -> Option<(PathBuf, PathBuf)> {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

    let pid = master_pid(install_root, None)?;
    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[Pid::from_u32(pid)]),
        true,
        ProcessRefreshKind::everything(),
    );
    let cmd: Vec<String> = sys
        .process(Pid::from_u32(pid))?
        .cmd()
        .iter()
        .map(|s| s.to_string_lossy().to_string())
        .collect();
    let prefix = flag_value(&cmd, "-p")?;
    let config = flag_value(&cmd, "-c")?;
    Some((PathBuf::from(prefix), PathBuf::from(config)))
}

fn flag_value(cmd: &[String], flag: &str) -> Option<String> {
    let mut it = cmd.iter();
    while let Some(arg) = it.next() {
        if arg == flag {
            return it.next().cloned();
        }
        if let Some(rest) = arg.strip_prefix(flag) {
            if !rest.is_empty() {
                return Some(rest.to_string());
            }
        }
    }
    None
}

async fn wait_for_master_exit(install_root: &Path, config_path: &Path) {
    let deadline = Instant::now() + QUIT_GRACE;
    while Instant::now() < deadline {
        let from_file = read_pid_file_at(config_path).await;
        if master_pid(install_root, from_file).is_none() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

async fn cleanup_orphans(install_root: &Path, config_path: Option<&Path>) {
    let leftovers = super::procs::stop_owned(&[install_root], &[executable_name("nginx")]).await;
    if !leftovers.is_empty() {
        tracing::warn!("nginx: {leftovers:?} survived the pre-start sweep");
    }
    if let Some(config) = config_path {
        remove_pid_file_at(config).await;
    }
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
    use crate::procs::OwnedProcess;

    #[cfg(windows)]
    #[tokio::test]
    async fn starting_a_server_that_is_already_held_returns() {
        let nginx = NginxManager::new();
        let child = Command::new("cmd")
            .args(["/C", "ping -n 30 127.0.0.1 >NUL"])
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        *nginx.child.lock().await = Some(child);
        let ctx = Ctx::with_dirs(
            std::env::temp_dir().join("kaarrot-nginx-test"),
            None,
            std::sync::Arc::new(kaarrot_platform::ctx::NullSink),
        );
        let started =
            tokio::time::timeout(std::time::Duration::from_secs(20), nginx.start(&ctx)).await;
        assert!(started.is_ok(), "start waited on its own lock");
    }

    fn proc(pid: u32, parent: Option<u32>) -> OwnedProcess {
        OwnedProcess {
            pid,
            parent,
            name: "nginx.exe".into(),
        }
    }

    #[test]
    fn the_master_is_chosen_not_the_worker_holding_the_port() {
        let ours = [proc(23400, Some(17384)), proc(9776, Some(23400))];
        assert_eq!(choose_master(&ours, None), Some(23400));
        assert_eq!(choose_master(&ours, Some(23400)), Some(23400));
    }

    #[test]
    fn a_stale_pid_file_never_selects_a_process_that_is_not_ours() {
        let ours = [proc(23400, Some(17384)), proc(9776, Some(23400))];
        assert_eq!(choose_master(&ours, Some(4242)), Some(23400));
        assert_eq!(choose_master(&ours, Some(9776)), Some(9776));
        assert_eq!(choose_master(&[], Some(23400)), None);
        assert_eq!(choose_master(&[], None), None);
    }

    #[test]
    fn launch_flags_are_recovered_from_a_command_line() {
        let cmd: Vec<String> = [
            "C:\\install\\nginx\\nginx.exe",
            "-p",
            "C:\\install\\nginx\\",
            "-c",
            "C:\\data\\nginx\\nginx.conf",
            "-g",
            "daemon off;",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();

        assert_eq!(flag_value(&cmd, "-p").as_deref(), Some("C:\\install\\nginx\\"));
        assert_eq!(
            flag_value(&cmd, "-c").as_deref(),
            Some("C:\\data\\nginx\\nginx.conf")
        );
        assert_eq!(flag_value(&cmd, "-s"), None, "an absent flag has no value");
    }

    #[test]
    fn the_joined_flag_form_is_understood_and_a_trailing_flag_is_not_a_value() {
        let joined = vec!["nginx.exe".to_string(), "-cC:\\data\\nginx.conf".to_string()];
        assert_eq!(
            flag_value(&joined, "-c").as_deref(),
            Some("C:\\data\\nginx.conf")
        );
        let dangling = vec!["nginx.exe".to_string(), "-c".to_string()];
        assert_eq!(flag_value(&dangling, "-c"), None);
        assert_eq!(flag_value(&[], "-c"), None);
    }

    #[test]
    fn the_pid_file_is_resolved_from_the_config_path() {
        let config = Path::new("C:\\data\\nginx\\nginx.conf");
        assert_eq!(pid_file_path(config), Path::new("C:\\data\\nginx\\nginx.pid"));
    }
}
