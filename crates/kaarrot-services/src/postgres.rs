use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use chrono::Utc;
use tokio::process::{Child, Command};
use tokio::sync::Mutex;

use super::db_port::{self, DbPort};
use super::logging::{pump, LogLevel, LogLine};
use super::ports::{describe_port_blockers, port_has_listener};
use super::procs::stop_service_processes;
use super::readiness::{self, Readiness};
use super::base::database as sql;
use super::base::{Postgres, ServiceDefinition, SqlEngine};
use super::{
    adopted_status, executable_name, find_in_tree, status_if_port_held_by_us, ServiceStatus,
};
use kaarrot_ipc::Event;
use kaarrot_platform::ctx::Ctx;

const DISPLAY_NAME: &str = "PostgreSQL";
const SERVICE_NAME: &str = "postgres";
pub const DEFAULT_PORT: u16 = 5432;

const SHUTDOWN_TIMEOUT_SECS: u64 = 10;

const ACCEPT_WINDOW: Duration = Duration::from_secs(60);

const NOT_RUNNING: &str = "PostgreSQL isn't running — start it from the Services screen (or `kaarrot start postgres`), then try again.";

pub struct PostgresManager {
    install_root: Mutex<Option<PathBuf>>,
    child: Mutex<Option<Child>>,
    started_at: Mutex<Option<Instant>>,
    data_dir: Mutex<Option<PathBuf>>,
    port: DbPort,
}

impl Default for PostgresManager {
    fn default() -> Self {
        Self::new()
    }
}

impl PostgresManager {
    pub fn new() -> Self {
        Self {
            install_root: Mutex::new(None),
            child: Mutex::new(None),
            started_at: Mutex::new(None),
            data_dir: Mutex::new(None),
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
            .ok_or_else(|| anyhow!("PostgreSQL binary not installed"))?;

        let port = self.port();
        if port_has_listener("127.0.0.1", port) {
            if let Some(status) = status_if_port_held_by_us(SERVICE_NAME, DISPLAY_NAME, port, &root)
            {
                return Ok(status);
            }
            let who = describe_port_blockers("127.0.0.1", port);
            let who = if who.is_empty() {
                "another PostgreSQL server".to_string()
            } else {
                who
            };
            return Err(anyhow!(
                "Port {port} is already in use by {who}. Kaarrot won't start a second \
                 PostgreSQL — stop the other one and start PostgreSQL again."
            ));
        }

        let bin = bin_dir(&root)?;
        let server = bin.join(executable_name(SERVICE_NAME));
        let major = server_major(&server).await?;
        let data_dir = data_dir(ctx, &major)?;

        let initdb = bin.join("initdb.exe");
        let initialised = super::datadir::ensure_initialized(
            &data_dir,
            |dir| Postgres.is_initialized(dir),
            |staging| run_initdb(ctx, initdb, staging),
        )
        .await
        .inspect_err(|e| emit_log(ctx, LogLevel::Error, format!("{e:#}")))?;
        if initialised {
            emit_log(ctx, LogLevel::Info, "Data directory initialized.".into());
        }

        let conf = write_config(ctx, port, &data_dir).await?;
        *self.data_dir.lock().await = Some(data_dir.clone());

        let mut child = Command::new(&server)
            .args(launch_args(&data_dir, &conf))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| anyhow!("Failed to spawn postgres: {e}"))?;
        pump(ctx.clone(), SERVICE_NAME, child.stdout.take(), child.stderr.take());

        let exited = |reason: String| {
            anyhow!(
                "PostgreSQL exited immediately ({reason}). Port {port} may be in use, \
                 the data directory may be locked by another server, the Visual C++ runtime may \
                 be missing, or Kaarrot is running as administrator (PostgreSQL refuses to) — \
                 see the PostgreSQL log on the Services screen."
            )
        };

        match readiness::wait_until_ready(SERVICE_NAME, &mut child, port).await? {
            Readiness::Exited { reason, .. } => return Err(exited(reason.to_string())),
            Readiness::TimedOut { waited } => {
                tracing::warn!(
                    "postgres is running but did not answer on port {port} within {waited:?}"
                );
            }
            Readiness::Ready { .. } => {
                let pg_isready = bin.join("pg_isready.exe");
                if pg_isready.is_file() {
                    if let Some(reason) = wait_accepting(&pg_isready, port, &mut child).await? {
                        return Err(exited(reason));
                    }
                }
            }
        }

        *self.child.lock().await = Some(child);
        *self.started_at.lock().await = Some(Instant::now());
        self.status().await
    }

    pub async fn stop(&self) -> Result<ServiceStatus> {
        let root = self.install_root.lock().await.clone();
        let port = self.port();

        if let (Some(pg_ctl), Some(data_dir)) =
            (self.tool_path("pg_ctl").await, self.current_data_dir().await)
        {
            if data_dir.join("postmaster.pid").is_file() {
                fast_shutdown(&pg_ctl, &data_dir).await;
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
        *self.started_at.lock().await = None;
        Ok(ServiceStatus::stopped(SERVICE_NAME, DISPLAY_NAME, port))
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

    async fn current_data_dir(&self) -> Option<PathBuf> {
        if let Some(dir) = self.data_dir.lock().await.clone() {
            return Some(dir);
        }
        let root = self.install_root.lock().await.clone()?;
        let major = server_major(&bin_dir(&root).ok()?.join(executable_name(SERVICE_NAME)))
            .await
            .ok()?;
        Some(app_data_root(&root)?.join("postgres-data").join(major))
    }

    pub async fn list_databases(&self) -> Result<Vec<String>> {
        let out = self.run_sql(sql::list_sql(SqlEngine::Postgres)).await?;
        sql::parse_db_list(SqlEngine::Postgres, &out).map_err(|e| anyhow!(e))
    }

    pub async fn create_database(&self, name: &str) -> Result<()> {
        sql::validate_db_name(name)?;
        self.run_sql(&sql::create_sql(SqlEngine::Postgres, name))
            .await
            .map(|_| ())
    }

    pub async fn drop_database(&self, name: &str) -> Result<()> {
        sql::validate_existing_db_name(name)?;
        if sql::is_system_database(SqlEngine::Postgres, name) {
            return Err(anyhow!("Cannot drop system database `{name}`"));
        }
        self.run_sql(&sql::drop_sql(SqlEngine::Postgres, name))
            .await
            .map(|_| ())
    }

    async fn run_sql(&self, statement: &str) -> Result<String> {
        let psql = self
            .tool_path("psql")
            .await
            .ok_or_else(|| anyhow!("psql not found — is PostgreSQL installed?"))?;
        let port = self.port();
        if !port_has_listener("127.0.0.1", port) {
            return Err(anyhow!(NOT_RUNNING));
        }
        let args = admin_args(port, statement);
        let output = Command::new(&psql)
            .args(&args)
            .env("PGCONNECT_TIMEOUT", "5")
            .env_remove("PGPASSWORD")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .output()
            .await
            .map_err(|e| anyhow!("failed to run psql: {e}"))?;
        if output.status.success() {
            return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
        }
        Err(anyhow!(
            "{}",
            String::from_utf8_lossy(&output.stderr)
                .trim()
                .trim_start_matches("psql:")
                .trim()
        ))
    }
}

fn admin_args(port: u16, statement: &str) -> Vec<String> {
    sql::client_args(SqlEngine::Postgres, Path::new(""), port, statement)
}

#[must_use]
pub fn is_database_exists_error(err: &anyhow::Error) -> bool {
    let text = err.to_string();
    text.contains("already exists")
}

fn bin_dir(root: &Path) -> Result<PathBuf> {
    let target = executable_name(SERVICE_NAME);
    find_in_tree(root, target, 4)
        .and_then(|server| server.parent().map(Path::to_path_buf))
        .ok_or_else(|| anyhow!("{target} not found under {}", root.display()))
}

fn app_data_root(install_root: &Path) -> Option<PathBuf> {
    install_root.ancestors().nth(3).map(Path::to_path_buf)
}

fn data_dir(ctx: &Ctx, major: &str) -> Result<PathBuf> {
    Ok(ctx.app_data_dir()?.join("postgres-data").join(major))
}

fn config_dir(ctx: &Ctx) -> Result<PathBuf> {
    Ok(ctx.app_data_dir()?.join("postgres"))
}

fn parse_major(version_output: &str) -> Option<String> {
    let version = version_output.split_whitespace().last()?;
    let major = version.split('.').next()?;
    (!major.is_empty() && major.bytes().all(|b| b.is_ascii_digit())).then(|| major.to_string())
}

async fn server_major(server: &Path) -> Result<String> {
    let output = Command::new(server)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|e| anyhow!("could not run {}: {e}", server.display()))?;
    let text = String::from_utf8_lossy(&output.stdout);
    parse_major(&text).ok_or_else(|| {
        anyhow!(
            "could not read PostgreSQL's version from {:?} — the Visual C++ runtime may be missing",
            text.trim()
        )
    })
}

fn initdb_args(staging: &Path) -> Vec<std::ffi::OsString> {
    let mut args = Postgres.init_args(staging);
    args.push("--no-instructions".into());
    args
}

async fn run_initdb(ctx: &Ctx, initdb: PathBuf, staging: PathBuf) -> Result<()> {
    if !initdb.is_file() {
        return Err(anyhow!("initdb.exe not found at {}", initdb.display()));
    }
    tracing::info!("Initializing PostgreSQL data dir at {}", staging.display());
    emit_log(
        ctx,
        LogLevel::Info,
        "Initializing the data directory (first start can take 10\u{2013}30 seconds)".into(),
    );
    let output = Command::new(&initdb)
        .args(initdb_args(&staging))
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
        "initdb failed (exit {:?}). stderr: {} stdout: {}",
        output.status.code(),
        stderr.trim(),
        stdout.trim()
    ))
}

fn conf_path(path: &Path) -> String {
    let s = path.display().to_string().replace('\\', "/");
    format!("'{}'", s.replace('\'', "''"))
}

fn render_conf(port: u16, data_dir: &Path) -> String {
    let hba = conf_path(&data_dir.join("pg_hba.conf"));
    let ident = conf_path(&data_dir.join("pg_ident.conf"));
    format!(
        "# Managed by Kaarrot — do not edit by hand.\n\
         # Local development database (PostgreSQL).\n\
         listen_addresses = '127.0.0.1'\n\
         port = {port}\n\
         unix_socket_directories = ''\n\
         logging_collector = off\n\
         lc_messages = 'C'\n\
         hba_file = {hba}\n\
         ident_file = {ident}\n"
    )
}

async fn write_config(ctx: &Ctx, port: u16, data_dir: &Path) -> Result<PathBuf> {
    let dir = config_dir(ctx)?;
    tokio::fs::create_dir_all(&dir).await?;
    let path = dir.join("postgresql.conf");
    tokio::fs::write(&path, render_conf(port, data_dir)).await?;
    Ok(path)
}

fn launch_args(data_dir: &Path, conf: &Path) -> Vec<std::ffi::OsString> {
    vec![
        "-D".into(),
        data_dir.as_os_str().to_os_string(),
        "-c".into(),
        format!("config_file={}", conf.display()).into(),
    ]
}

fn isready_args(port: u16) -> Vec<String> {
    vec![
        "--host=127.0.0.1".into(),
        format!("--port={port}"),
        "--username=postgres".into(),
        "--dbname=postgres".into(),
        "--timeout=2".into(),
        "--quiet".into(),
    ]
}

async fn wait_accepting(pg_isready: &Path, port: u16, child: &mut Child) -> Result<Option<String>> {
    let deadline = Instant::now() + ACCEPT_WINDOW;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status.to_string()));
        }
        let ready = Command::new(pg_isready)
            .args(isready_args(port))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .status()
            .await
            .map(|s| s.success())
            .unwrap_or(false);
        if ready {
            return Ok(None);
        }
        if Instant::now() >= deadline {
            tracing::warn!("postgres did not accept sessions within {ACCEPT_WINDOW:?}");
            return Ok(None);
        }
        tokio::time::sleep(readiness::POLL_INTERVAL * 3).await;
    }
}

fn stop_args(data_dir: &Path) -> Vec<std::ffi::OsString> {
    vec![
        "stop".into(),
        "-D".into(),
        data_dir.as_os_str().to_os_string(),
        "-m".into(),
        "fast".into(),
        "-w".into(),
        "-t".into(),
        SHUTDOWN_TIMEOUT_SECS.to_string().into(),
    ]
}

async fn fast_shutdown(pg_ctl: &Path, data_dir: &Path) {
    let run = Command::new(pg_ctl)
        .args(stop_args(data_dir))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .output();
    let limit = Duration::from_secs(SHUTDOWN_TIMEOUT_SECS + 2);
    match tokio::time::timeout(limit, run).await {
        Ok(Ok(out)) if out.status.success() => {}
        Ok(Ok(out)) => tracing::warn!(
            "pg_ctl stop failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ),
        Ok(Err(e)) => tracing::warn!("could not run pg_ctl: {e}"),
        Err(_) => tracing::warn!("pg_ctl stop did not finish in {limit:?}"),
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

    fn strings(args: &[std::ffi::OsString]) -> Vec<String> {
        args.iter().map(|a| a.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn the_major_is_read_from_the_version_banner() {
        assert_eq!(parse_major("postgres (PostgreSQL) 18.6\n").as_deref(), Some("18"));
        assert_eq!(parse_major("postgres (PostgreSQL) 19beta1").as_deref(), None);
        assert_eq!(parse_major("postgres (PostgreSQL) 17.11").as_deref(), Some("17"));
        assert_eq!(parse_major(""), None);
        assert_eq!(parse_major("garbage"), None);
    }

    #[test]
    fn initdb_makes_a_trusting_utf8_postgres_superuser() {
        let staging = Path::new("C:\\kaarrot\\postgres-data\\18.init");
        let args = strings(&initdb_args(staging));
        assert_eq!(&args[..2], ["-D".to_string(), staging.display().to_string()]);
        for want in ["--auth=trust", "postgres", "UTF8", "--no-instructions"] {
            assert!(args.iter().any(|a| a == want), "{want} missing: {args:?}");
        }
        let user = args.iter().position(|a| a == "-U").unwrap();
        assert_eq!(args[user + 1], "postgres");
    }

    #[test]
    fn config_is_loopback_only_with_no_socket() {
        let conf = render_conf(DEFAULT_PORT, Path::new("C:\\data\\pg"));
        assert!(conf.contains("listen_addresses = '127.0.0.1'\n"), "{conf}");
        assert!(conf.contains("port = 5432\n"), "{conf}");
        assert!(conf.contains("unix_socket_directories = ''\n"), "{conf}");
        assert!(conf.contains("lc_messages = 'C'\n"), "{conf}");
        assert!(!conf.contains('*'), "{conf}");
        assert!(!conf.contains("0.0.0.0"), "{conf}");
    }

    #[test]
    fn config_paths_use_forward_slashes_and_double_quotes() {
        let conf = render_conf(DEFAULT_PORT, Path::new("C:\\new\\it's"));
        let hba = conf.lines().find(|l| l.starts_with("hba_file")).unwrap();
        assert!(!hba.contains('\\'), "{hba}");
        assert!(hba.contains("'C:/new/it''s/pg_hba.conf'"), "{hba}");
        let ident = conf.lines().find(|l| l.starts_with("ident_file")).unwrap();
        assert!(ident.ends_with("pg_ident.conf'"), "{ident}");
    }

    #[test]
    fn launch_names_the_data_dir_and_our_config() {
        let args = strings(&launch_args(Path::new("D:\\pg"), Path::new("D:\\cfg\\postgresql.conf")));
        assert_eq!(args[0], "-D");
        assert_eq!(args[1], "D:\\pg");
        assert_eq!(args[2], "-c");
        assert!(args[3].starts_with("config_file="), "{args:?}");
    }

    #[test]
    fn readiness_and_stop_go_to_our_server_only() {
        let ready = isready_args(DEFAULT_PORT);
        assert!(ready.contains(&"--host=127.0.0.1".to_string()));
        assert!(ready.contains(&"--port=5432".to_string()));
        assert!(ready.contains(&"--username=postgres".to_string()));
        assert!(ready.contains(&"--dbname=postgres".to_string()));

        let stop = strings(&stop_args(Path::new("D:\\pg")));
        assert_eq!(stop[0], "stop");
        let mode = stop.iter().position(|a| a == "-m").unwrap();
        assert_eq!(stop[mode + 1], "fast");
        assert!(stop.contains(&"-w".to_string()), "must wait for the stop: {stop:?}");
    }

    #[test]
    fn data_lives_beside_the_binaries_root() {
        let root = Path::new("C:\\k").join("binaries").join("postgres").join("18.6");
        assert_eq!(app_data_root(&root).unwrap(), Path::new("C:\\k"));
    }

    #[test]
    fn tools_come_from_beside_the_server_not_the_admin_app() {
        let tmp = tempfile::tempdir().unwrap();
        let other = tmp.path().join("pgsql").join("aaa admin").join("runtime");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("psql.exe"), b"").unwrap();
        let bin = tmp.path().join("pgsql").join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join(executable_name(SERVICE_NAME)), b"").unwrap();
        std::fs::write(bin.join("psql.exe"), b"").unwrap();
        assert_eq!(bin_dir(tmp.path()).unwrap(), bin);
    }

    #[test]
    fn an_existing_database_is_recognised_from_the_server_message() {
        let err = anyhow!("ERROR:  database \"shop\" already exists");
        assert!(is_database_exists_error(&err));
        assert!(!is_database_exists_error(&anyhow!("ERROR:  permission denied")));
    }

    #[test]
    fn admin_sql_goes_over_tcp_without_a_password() {
        let args = admin_args(DEFAULT_PORT, "SELECT 1");
        assert!(args.contains(&"--host=127.0.0.1".to_string()));
        assert!(args.contains(&"--port=5432".to_string()));
        assert!(args.contains(&"--username=postgres".to_string()));
        assert!(args.contains(&"--no-password".to_string()));
        assert!(!args.iter().any(|a| a.starts_with("--socket")));
        assert_eq!(
            sql::drop_sql(SqlEngine::Postgres, "a\"b"),
            "DROP DATABASE \"a\"\"b\" WITH (FORCE);"
        );
    }

    #[tokio::test]
    async fn the_settled_port_is_the_one_used_everywhere() {
        let pg = PostgresManager::new();
        pg.port_state().settle(5433);
        assert_eq!(pg.port(), 5433);
        assert_eq!(pg.status().await.unwrap().port, Some(5433));
        assert!(pg.stop().await.unwrap().port == Some(5433));

        let conf = render_conf(pg.port(), Path::new("C:\\data\\pg"));
        assert!(conf.contains("port = 5433\n"), "{conf}");
        assert!(isready_args(pg.port()).contains(&"--port=5433".to_string()));
        let admin = admin_args(pg.port(), "SELECT 1");
        assert!(admin.contains(&"--port=5433".to_string()), "{admin:?}");
        assert!(!admin.contains(&"--port=5432".to_string()), "{admin:?}");
    }

    #[tokio::test]
    async fn admin_reports_a_missing_install_plainly() {
        let pg = PostgresManager::new();
        let err = pg.list_databases().await.unwrap_err();
        assert!(err.to_string().contains("psql not found"), "{err}");
        assert!(pg.create_database("3d").await.is_err(), "strict policy applies");
        assert!(pg.drop_database("template1").await.is_err());
    }
}
