use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Instant;

use anyhow::{anyhow, Result};
use chrono::Utc;
use tokio::process::{Child, Command};
use tokio::sync::Mutex;

use super::logging::{self, pump, LogFollower, LogLevel, LogLine};
use super::ports::{describe_port_blockers, port_has_listener};
use super::readiness::{self, Readiness};
use super::base::config_render::{render_my_bootstrap_sql, render_my_cnf};
use super::procs::stop_service_processes;
use super::{
    adopted_status, executable_name, find_in_tree, status_if_port_held_by_us, ServiceStatus,
};
use kaarrot_platform::ctx::Ctx;
use kaarrot_ipc::Event;

const DISPLAY_NAME: &str = "MySQL";
const SERVICE_NAME: &str = "mysql";
const DEFAULT_PORT: u16 = 3306;

pub struct MysqlManager {
    install_root: Mutex<Option<PathBuf>>,
    child: Mutex<Option<Child>>,
    started_at: Mutex<Option<Instant>>,
    log_follower: Mutex<Option<LogFollower>>,
}

impl MysqlManager {
    pub fn new() -> Self {
        Self {
            install_root: Mutex::new(None),
            child: Mutex::new(None),
            started_at: Mutex::new(None),
            log_follower: Mutex::new(None),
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

    pub async fn tool_path(&self, tool: &str) -> Option<PathBuf> {
        let root = self.install_root.lock().await.clone()?;
        let exe = if cfg!(windows) {
            format!("{tool}.exe")
        } else {
            tool.to_string()
        };
        find_in_tree(&root, &exe, 4)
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
            .ok_or_else(|| anyhow!("MySQL binary not installed"))?;

        if port_has_listener("127.0.0.1", DEFAULT_PORT) {
            if let Some(status) =
                status_if_port_held_by_us(SERVICE_NAME, DISPLAY_NAME, DEFAULT_PORT, &root)
            {
                return Ok(status);
            }
            let who = describe_port_blockers("127.0.0.1", DEFAULT_PORT);
            let who = if who.is_empty() {
                "another MySQL server".to_string()
            } else {
                who
            };
            return Err(anyhow!(
                "Port 3306 is already in use by {who}. Kaarrot won't start a second MySQL — \
                 stop the other one (e.g. Laragon \u{2192} Stop All) and start MySQL again."
            ));
        }

        let mysqld = mysqld_binary_path(&root)?;
        if !mysqld.exists() {
            return Err(anyhow!(
                "mysqld executable not found at {}",
                mysqld.display()
            ));
        }

        let data_dir = ctx.app_data_dir()?.join("mysql-data");
        ensure_data_dir(ctx, &mysqld, &data_dir).await?;

        let error_log = logging::service_error_log_path(ctx, SERVICE_NAME)?;
        let cnf_path = write_option_file(ctx, &data_dir, &error_log).await?;

        let log_from = tokio::fs::metadata(&error_log)
            .await
            .map(|m| m.len())
            .unwrap_or(0);

        let mut child = Command::new(&mysqld)
            .arg(format!("--defaults-file={}", cnf_path.display()))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| anyhow!("Failed to spawn mysqld: {e}"))?;

        pump(ctx.clone(), "mysql", child.stdout.take(), child.stderr.take());
        let follower = logging::follow(ctx.clone(), SERVICE_NAME, error_log, log_from);
        if let Some(previous) = self.log_follower.lock().await.replace(follower) {
            previous.stop();
        }

        match readiness::wait_until_ready(SERVICE_NAME, &mut child, DEFAULT_PORT).await? {
            Readiness::Exited { reason, .. } => {
                *self.started_at.lock().await = None;
                self.stop_log_follower().await;
                return Err(anyhow!(
                    "MySQL exited immediately ({reason}). The data directory may be \
                     locked by another mysqld, port {DEFAULT_PORT} may be in use, or the Visual C++ \
                     runtime may be missing — see the MySQL log on the Services screen."
                ));
            }
            Readiness::TimedOut { waited } => {
                tracing::warn!(
                    "mysqld is running but did not answer on port {DEFAULT_PORT} within {waited:?}"
                );
            }
            Readiness::Ready { waited } => {
                tracing::debug!("MySQL accepted connections after {waited:?}");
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
                &[executable_name("mysql")],
            )
            .await;
        }
        self.stop_log_follower().await;
        *self.started_at.lock().await = None;
        Ok(ServiceStatus::stopped(SERVICE_NAME, DISPLAY_NAME, DEFAULT_PORT))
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

fn mysqld_binary_path(root: &PathBuf) -> Result<PathBuf> {
    let target = executable_name("mysql");
    find_in_tree(root, target, 4)
        .ok_or_else(|| anyhow!("{} not found under {}", target, root.display()))
}

fn config_dir(ctx: &Ctx) -> Result<PathBuf> {
    Ok(ctx.app_data_dir()?.join("mysql"))
}

async fn write_option_file(ctx: &Ctx, data_dir: &Path, error_log: &Path) -> Result<PathBuf> {
    let dir = config_dir(ctx)?;
    tokio::fs::create_dir_all(&dir).await?;
    if let Some(parent) = error_log.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }

    let init_file = dir.join("init.sql");
    tokio::fs::write(&init_file, render_my_bootstrap_sql()).await?;

    let cnf_path = dir.join("my.cnf");
    let body = render_my_cnf(
        DEFAULT_PORT,
        data_dir,
        &socket_value(data_dir),
        error_log,
        &init_file,
    );
    tokio::fs::write(&cnf_path, body).await?;
    Ok(cnf_path)
}

fn socket_value(data_dir: &Path) -> PathBuf {
    if cfg!(windows) {
        PathBuf::from("kaarrot-mysql")
    } else {
        data_dir.join("mysql.sock")
    }
}

async fn ensure_data_dir(ctx: &Ctx, mysqld: &PathBuf, data_dir: &PathBuf) -> Result<()> {
    if data_dir.join("mysql").exists() {
        return Ok(());
    }
    tokio::fs::create_dir_all(data_dir).await?;
    tracing::info!("Initializing MySQL data dir at {}", data_dir.display());

    emit_log(
        ctx,
        LogLevel::Info,
        format!(
            "Initializing data directory at {} (first start can take 10\u{2013}30 seconds)",
            data_dir.display()
        ),
    );

    let output = Command::new(mysqld)
        .arg("--no-defaults")
        .arg("--initialize-insecure")
        .arg(format!("--datadir={}", data_dir.display()))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        emit_log(
            ctx,
            LogLevel::Error,
            format!("Data directory init failed: {stderr}"),
        );
        return Err(anyhow!(
            "mysqld --initialize-insecure failed (exit {:?}). stderr: {stderr} stdout: {stdout}",
            output.status.code()
        ));
    }

    emit_log(ctx, LogLevel::Info, "Data directory initialized.".into());
    Ok(())
}

fn emit_log(ctx: &Ctx, level: LogLevel, message: String) {
    ctx.emit(Event::ServiceLog(LogLine {
        service: "mysql".into(),
        level,
        message,
        timestamp: Utc::now().to_rfc3339(),
    }));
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
    use kaarrot_platform::ctx::NullSink;
    use std::sync::Arc;

    async fn write_into(dir: &Path) -> (PathBuf, String) {
        let ctx = Ctx::with_dirs(dir.to_path_buf(), None, Arc::new(NullSink));
        let data_dir = dir.join("mysql-data");
        let error_log = logging::service_error_log_path(&ctx, SERVICE_NAME).unwrap();
        let cnf = write_option_file(&ctx, &data_dir, &error_log).await.unwrap();
        let body = tokio::fs::read_to_string(&cnf).await.unwrap();
        (cnf, body)
    }

    #[tokio::test]
    async fn option_file_carries_every_setting_the_command_line_used_to() {
        let dir = tempfile::tempdir().unwrap();
        let (cnf, body) = write_into(dir.path()).await;

        assert!(cnf.ends_with("my.cnf"));
        assert!(body.contains("[mysqld]"));
        assert!(body.contains(&format!("port = {DEFAULT_PORT}")), "{body}");
        assert!(body.contains("datadir = "), "{body}");
        assert!(body.contains("bind-address = 127.0.0.1"), "{body}");
        assert!(body.contains("\nloose-mysqlx-bind-address = 127.0.0.1\n"), "{body}");
        assert!(!body.contains("0.0.0.0"), "{body}");
        assert!(body.contains("log-error = "), "{body}");
        assert!(body.contains("pid-file = "), "{body}");
        assert!(body.contains("init-file = "), "{body}");
    }

    #[tokio::test]
    async fn bootstrap_sql_is_written_and_referenced_by_the_option_file() {
        let dir = tempfile::tempdir().unwrap();
        let (_cnf, body) = write_into(dir.path()).await;
        assert!(
            body.contains("skip-name-resolve"),
            "loopback-only hardening missing: {body}"
        );

        let init = dir.path().join("mysql").join("init.sql");
        assert!(init.exists(), "init-file target was not written");
        let sql = tokio::fs::read_to_string(&init).await.unwrap();
        assert!(sql.contains("'root'@'127.0.0.1'"), "{sql}");
        assert!(sql.contains("IF NOT EXISTS"), "must be re-runnable: {sql}");
        let quoted = init.display().to_string().replace('\\', "\\\\");
        assert!(
            body.contains(&format!("init-file = \"{quoted}\"")),
            "init-file does not name the written file:\n{body}"
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn windows_paths_are_backslash_escaped_in_the_option_file() {
        let dir = tempfile::tempdir().unwrap();
        let (_cnf, body) = write_into(dir.path()).await;
        let datadir_line = body
            .lines()
            .find(|l| l.starts_with("datadir = "))
            .unwrap_or_default();
        assert!(
            datadir_line.contains("\\\\"),
            "backslashes not doubled — mysqld would mis-parse this: {datadir_line}"
        );
        assert!(
            !datadir_line.contains("\\\\\\\\"),
            "over-escaped: {datadir_line}"
        );
        for key in ["datadir", "pid-file", "log-error", "init-file"] {
            let line = body
                .lines()
                .find(|l| l.starts_with(&format!("{key} = ")))
                .unwrap_or_default();
            assert!(line.contains('"'), "{key} value is unquoted: {line}");
        }
    }

    #[test]
    fn socket_value_matches_the_platform_meaning() {
        let data_dir = Path::new("some").join("data");
        let value = socket_value(&data_dir);
        if cfg!(windows) {
            assert_eq!(value, PathBuf::from("kaarrot-mysql"));
            let text = value.display().to_string();
            assert!(!text.contains(':'), "not a legal pipe name: {text}");
            assert!(!text.contains('\\'), "not a legal pipe name: {text}");
        } else {
            assert!(value.starts_with(&data_dir));
            assert!(value.ends_with("mysql.sock"));
        }
    }

    #[tokio::test]
    async fn option_file_is_regenerated_not_appended() {
        let dir = tempfile::tempdir().unwrap();
        let (_c1, first) = write_into(dir.path()).await;
        let (_c2, second) = write_into(dir.path()).await;
        assert_eq!(first, second);
        assert_eq!(second.matches("[mysqld]").count(), 1);
    }
}
