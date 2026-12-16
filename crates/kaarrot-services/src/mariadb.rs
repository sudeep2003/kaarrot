use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use chrono::Utc;
use tokio::process::{Child, Command};
use tokio::sync::Mutex;

use super::db_port::{self, DbPort};
use super::logging::{self, pump, LogFollower, LogLevel, LogLine};
use super::ports::{describe_port_blockers, port_has_listener};
use super::procs::stop_service_processes;
use super::readiness::{self, Readiness};
use super::base::config_render::{quote_conf_path, render_my_bootstrap_sql};
use super::{
    adopted_status, executable_name, find_in_tree, status_if_port_held_by_us, ServiceStatus,
};
use kaarrot_ipc::Event;
use kaarrot_platform::ctx::Ctx;

const DISPLAY_NAME: &str = "MariaDB";
const SERVICE_NAME: &str = "mariadb";
pub const DEFAULT_PORT: u16 = 3307;

const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(10);

pub struct MariadbManager {
    install_root: Mutex<Option<PathBuf>>,
    child: Mutex<Option<Child>>,
    started_at: Mutex<Option<Instant>>,
    log_follower: Mutex<Option<LogFollower>>,
    port: DbPort,
}

impl Default for MariadbManager {
    fn default() -> Self {
        Self::new()
    }
}

impl MariadbManager {
    pub fn new() -> Self {
        Self {
            install_root: Mutex::new(None),
            child: Mutex::new(None),
            started_at: Mutex::new(None),
            log_follower: Mutex::new(None),
            port: DbPort::new(DEFAULT_PORT),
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

    #[must_use]
    pub fn port(&self) -> u16 {
        self.port.get()
    }

    #[must_use]
    pub const fn port_state(&self) -> &DbPort {
        &self.port
    }

    pub async fn first_start_port(&self, reserved: &std::collections::BTreeSet<u16>) -> Option<u16> {
        let root = self.install_root.lock().await.clone();
        db_port::first_start_port(DEFAULT_PORT, reserved, |port| {
            db_port::port_is_usable(port, root.as_deref())
        })
    }

    pub async fn tool_path(&self, tool: &str) -> Option<PathBuf> {
        let root = self.install_root.lock().await.clone()?;
        let path = bin_dir(&root).ok()?.join(format!("{tool}.exe"));
        path.is_file().then_some(path)
    }

    pub async fn start(&self, ctx: &Ctx) -> Result<ServiceStatus> {
        if self.child.lock().await.is_some() {
            return self.status().await;
        }

        let root = self
            .install_root
            .lock()
            .await
            .clone()
            .ok_or_else(|| anyhow!("MariaDB binary not installed"))?;

        let port = self.port();
        if port_has_listener("127.0.0.1", port) {
            if let Some(status) = status_if_port_held_by_us(SERVICE_NAME, DISPLAY_NAME, port, &root)
            {
                return Ok(status);
            }
            let who = describe_port_blockers("127.0.0.1", port);
            let who = if who.is_empty() {
                "another program".to_string()
            } else {
                who
            };
            return Err(anyhow!(
                "Port {port} is already in use by {who}. Kaarrot won't start MariaDB \
                 on top of it — stop the other program and start MariaDB again."
            ));
        }

        let bin = bin_dir(&root)?;
        let server = bin.join(executable_name(SERVICE_NAME));

        let data_dir = data_dir(ctx)?;
        let installer = bin.join("mariadb-install-db.exe");
        let initialised =
            super::datadir::ensure_initialized(&data_dir, is_initialized, |staging| {
                run_install_db(ctx, installer, staging)
            })
            .await
            .inspect_err(|e| emit_log(ctx, LogLevel::Error, format!("{e:#}")))?;
        if initialised {
            emit_log(ctx, LogLevel::Info, "Data directory initialized.".into());
        }

        let error_log = logging::service_error_log_path(ctx, SERVICE_NAME)?;
        let cnf_path = write_option_file(ctx, port, &data_dir, &error_log).await?;
        let log_from = tokio::fs::metadata(&error_log)
            .await
            .map(|m| m.len())
            .unwrap_or(0);

        let mut child = Command::new(&server)
            .arg(format!("--defaults-file={}", cnf_path.display()))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| anyhow!("Failed to spawn mariadbd: {e}"))?;

        pump(ctx.clone(), SERVICE_NAME, child.stdout.take(), child.stderr.take());
        let follower = logging::follow(ctx.clone(), SERVICE_NAME, error_log, log_from);
        if let Some(previous) = self.log_follower.lock().await.replace(follower) {
            previous.stop();
        }

        match readiness::wait_until_ready(SERVICE_NAME, &mut child, port).await? {
            Readiness::Exited { reason, .. } => {
                *self.started_at.lock().await = None;
                self.stop_log_follower().await;
                return Err(anyhow!(
                    "MariaDB exited immediately ({reason}). The data directory may be \
                     locked by another server, or port {port} may be in use — see \
                     the MariaDB log on the Services screen."
                ));
            }
            Readiness::TimedOut { waited } => {
                tracing::warn!(
                    "mariadbd is running but did not answer on port {port} within {waited:?}"
                );
            }
            Readiness::Ready { waited } => {
                tracing::debug!("MariaDB accepted connections after {waited:?}");
            }
        }

        *self.child.lock().await = Some(child);
        *self.started_at.lock().await = Some(Instant::now());
        self.status().await
    }

    pub async fn stop(&self) -> Result<ServiceStatus> {
        let root = self.install_root.lock().await.clone();
        let port = self.port();

        if let Some(admin) = self.tool_path("mariadb-admin").await {
            if port_has_listener("127.0.0.1", port) {
                graceful_shutdown(&admin, port).await;
            }
        }

        if let Some(mut child) = self.child.lock().await.take() {
            if let Some(pid) = child.id() {
                super::kill_pid_tree(pid);
            }
            let _ = child.kill().await;
            let _ = child.wait().await;
        }

        if let Some(root) = root {
            stop_service_processes(
                SERVICE_NAME,
                port,
                &[root.as_path()],
                &[executable_name(SERVICE_NAME)],
            )
            .await;
        }
        self.stop_log_follower().await;
        *self.started_at.lock().await = None;
        Ok(ServiceStatus::stopped(SERVICE_NAME, DISPLAY_NAME, port))
    }

    async fn stop_log_follower(&self) {
        if let Some(follower) = self.log_follower.lock().await.take() {
            follower.stop();
        }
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
        let port = self.port();
        if !running {
            let root = self.install_root.lock().await.clone();
            if let Some(status) = adopted_status(SERVICE_NAME, DISPLAY_NAME, port, root.as_deref()) {
                return Ok(status);
            }
            return Ok(ServiceStatus::stopped(SERVICE_NAME, DISPLAY_NAME, port));
        }

        let pid = child_guard.as_ref().and_then(|c| c.id());
        let uptime_secs = self.started_at.lock().await.map(|t| t.elapsed().as_secs());

        Ok(ServiceStatus {
            name: SERVICE_NAME.into(),
            display_name: DISPLAY_NAME.into(),
            running: true,
            port: Some(port),
            pid,
            memory_mb: None,
            uptime_secs,
            version: None,
            conflict: false,
        })
    }
}

fn bin_dir(root: &Path) -> Result<PathBuf> {
    let target = executable_name(SERVICE_NAME);
    find_in_tree(root, target, 4)
        .and_then(|server| server.parent().map(Path::to_path_buf))
        .ok_or_else(|| anyhow!("{target} not found under {}", root.display()))
}

fn data_dir(ctx: &Ctx) -> Result<PathBuf> {
    Ok(ctx.app_data_dir()?.join("mariadb-data"))
}

fn config_dir(ctx: &Ctx) -> Result<PathBuf> {
    Ok(ctx.app_data_dir()?.join("mariadb"))
}

fn is_initialized(dir: &Path) -> bool {
    dir.join("mysql").is_dir()
}

fn install_db_args(staging: &Path) -> Vec<String> {
    vec![format!("--datadir={}", staging.display())]
}

async fn run_install_db(ctx: &Ctx, installer: PathBuf, staging: PathBuf) -> Result<()> {
    if !installer.is_file() {
        return Err(anyhow!(
            "mariadb-install-db.exe not found at {}",
            installer.display()
        ));
    }
    tracing::info!("Initializing MariaDB data dir at {}", staging.display());
    emit_log(
        ctx,
        LogLevel::Info,
        "Initializing the data directory (first start can take 10\u{2013}30 seconds)".into(),
    );
    let output = Command::new(&installer)
        .args(install_db_args(&staging))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    Err(anyhow!(
        "mariadb-install-db failed (exit {:?}). stderr: {} stdout: {}",
        output.status.code(),
        stderr.trim(),
        stdout.trim()
    ))
}

fn render_cnf(
    port: u16,
    data_dir: &Path,
    socket: &str,
    error_log: &Path,
    init_file: &Path,
) -> String {
    let dir = quote_conf_path(data_dir);
    let pid = quote_conf_path(&data_dir.join("mariadbd.pid"));
    let log = quote_conf_path(error_log);
    let init = quote_conf_path(init_file);
    format!(
        "# Managed by Kaarrot — do not edit by hand.\n\
         # Local development database (MariaDB).\n\
         [mysqld]\n\
         bind-address = 127.0.0.1\n\
         skip-name-resolve\n\
         port = {port}\n\
         datadir = {dir}\n\
         socket = {socket}\n\
         pid-file = {pid}\n\
         log-error = {log}\n\
         init-file = {init}\n\
         local-infile = 0\n"
    )
}

async fn write_option_file(
    ctx: &Ctx,
    port: u16,
    data_dir: &Path,
    error_log: &Path,
) -> Result<PathBuf> {
    let dir = config_dir(ctx)?;
    tokio::fs::create_dir_all(&dir).await?;
    if let Some(parent) = error_log.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }

    let init_file = dir.join("init.sql");
    tokio::fs::write(&init_file, render_my_bootstrap_sql()).await?;

    let cnf_path = dir.join("my.cnf");
    let body = render_cnf(port, data_dir, "kaarrot-mariadb", error_log, &init_file);
    tokio::fs::write(&cnf_path, body).await?;
    Ok(cnf_path)
}

fn shutdown_args(port: u16) -> Vec<String> {
    vec![
        "--host=127.0.0.1".into(),
        format!("--port={port}"),
        "--user=root".into(),
        "--connect-timeout=3".into(),
        "shutdown".into(),
    ]
}

async fn graceful_shutdown(admin: &Path, port: u16) {
    let run = Command::new(admin)
        .args(shutdown_args(port))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .output();
    match tokio::time::timeout(SHUTDOWN_TIMEOUT, run).await {
        Ok(Ok(out)) if out.status.success() => {}
        Ok(Ok(out)) => tracing::warn!(
            "mariadb-admin shutdown failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ),
        Ok(Err(e)) => tracing::warn!("could not run mariadb-admin: {e}"),
        Err(_) => tracing::warn!("mariadb-admin shutdown did not finish in {SHUTDOWN_TIMEOUT:?}"),
    }
}

fn emit_log(ctx: &Ctx, level: LogLevel, message: String) {
    ctx.emit(Event::ServiceLog(LogLine {
        service: SERVICE_NAME.into(),
        level,
        message,
        timestamp: Utc::now().to_rfc3339(),
    }));
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use kaarrot_platform::ctx::NullSink;
    use std::sync::Arc;

    async fn write_into(dir: &Path) -> (PathBuf, String) {
        write_on(dir, DEFAULT_PORT).await
    }

    async fn write_on(dir: &Path, port: u16) -> (PathBuf, String) {
        let ctx = Ctx::with_dirs(dir.to_path_buf(), None, Arc::new(NullSink));
        let data_dir = dir.join("mariadb-data");
        let error_log = logging::service_error_log_path(&ctx, SERVICE_NAME).unwrap();
        let cnf = write_option_file(&ctx, port, &data_dir, &error_log).await.unwrap();
        let body = tokio::fs::read_to_string(&cnf).await.unwrap();
        (cnf, body)
    }

    #[test]
    fn mariadb_does_not_take_mysqls_port() {
        assert_eq!(DEFAULT_PORT, 3307);
        assert_eq!(MariadbManager::new().port(), 3307);
        assert_eq!(kaarrot_db::mysql::MyServer::MariaDb.default_port(), DEFAULT_PORT);
        assert_eq!(super::super::manifest::mariadb_manifest().default_port, DEFAULT_PORT);
    }

    #[tokio::test]
    async fn the_settled_port_is_the_one_used_everywhere() {
        let maria = MariadbManager::new();
        maria.port_state().settle(3308);
        assert_eq!(maria.port(), 3308);
        assert_eq!(maria.status().await.unwrap().port, Some(3308));

        let dir = tempfile::tempdir().unwrap();
        let (_cnf, body) = write_on(dir.path(), maria.port()).await;
        assert!(body.contains("port = 3308\n"), "{body}");
        assert!(!body.contains("3307"), "{body}");
        assert!(shutdown_args(maria.port()).contains(&"--port=3308".to_string()));
    }

    #[tokio::test]
    async fn option_file_is_loopback_only_on_its_own_port() {
        let dir = tempfile::tempdir().unwrap();
        let (cnf, body) = write_into(dir.path()).await;
        assert!(cnf.ends_with("my.cnf"));
        assert!(cnf.parent().unwrap().ends_with("mariadb"), "{}", cnf.display());
        assert!(body.contains("[mysqld]\n"), "{body}");
        assert!(body.contains("port = 3307\n"), "{body}");
        assert!(body.contains("bind-address = 127.0.0.1\n"), "{body}");
        assert!(body.contains("skip-name-resolve\n"), "{body}");
        assert!(body.contains("local-infile = 0\n"), "{body}");
        assert!(!body.contains("0.0.0.0"), "{body}");
        for key in ["datadir", "pid-file", "log-error", "init-file"] {
            assert!(body.contains(&format!("\n{key} = \"")), "{key} missing or unquoted: {body}");
        }
    }

    #[tokio::test]
    async fn option_file_leaves_out_what_only_mysql_understands() {
        let dir = tempfile::tempdir().unwrap();
        let (_cnf, body) = write_into(dir.path()).await;
        assert!(!body.contains("mysqlx"), "{body}");
        assert!(!body.contains("secure-file-priv"), "{body}");
    }

    #[tokio::test]
    async fn bootstrap_sql_makes_root_reachable_over_tcp() {
        let dir = tempfile::tempdir().unwrap();
        let (_cnf, body) = write_into(dir.path()).await;
        let init = dir.path().join("mariadb").join("init.sql");
        let sql = tokio::fs::read_to_string(&init).await.unwrap();
        assert!(sql.contains("'root'@'127.0.0.1'"), "{sql}");
        assert!(sql.contains("IF NOT EXISTS"), "must be re-runnable: {sql}");
        let quoted = init.display().to_string().replace('\\', "\\\\");
        assert!(body.contains(&format!("init-file = \"{quoted}\"")), "{body}");
    }

    #[tokio::test]
    async fn option_file_is_regenerated_not_appended() {
        let dir = tempfile::tempdir().unwrap();
        let (_c1, first) = write_into(dir.path()).await;
        let (_c2, second) = write_into(dir.path()).await;
        assert_eq!(first, second);
    }

    #[test]
    fn install_db_is_given_only_the_staging_datadir() {
        let staging = Path::new("C:\\data\\mariadb-data.init");
        let args = install_db_args(staging);
        assert_eq!(args, vec![format!("--datadir={}", staging.display())]);
        for flag in ["--no-defaults", "--basedir", "--auth-root", "--service", "--allow-remote"] {
            assert!(!args.iter().any(|a| a.starts_with(flag)), "{flag}");
        }
    }

    #[test]
    fn shutdown_goes_over_tcp_to_our_port_never_a_socket() {
        let args = shutdown_args(DEFAULT_PORT);
        assert!(args.contains(&"--host=127.0.0.1".to_string()));
        assert!(args.contains(&"--port=3307".to_string()));
        assert_eq!(args.last().map(String::as_str), Some("shutdown"));
        assert!(!args.iter().any(|a| a.starts_with("--socket")));
    }

    #[test]
    fn tools_come_from_the_servers_own_bin_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let bin = tmp.path().join("mariadb-11.8.9-winx64").join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join(executable_name(SERVICE_NAME)), b"").unwrap();
        assert_eq!(bin_dir(tmp.path()).unwrap(), bin);
        assert!(bin_dir(&tmp.path().join("missing")).is_err());
    }

    #[test]
    fn an_initialised_data_dir_has_the_system_schema() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(!is_initialized(tmp.path()));
        std::fs::create_dir(tmp.path().join("mysql")).unwrap();
        assert!(is_initialized(tmp.path()));
    }
}
