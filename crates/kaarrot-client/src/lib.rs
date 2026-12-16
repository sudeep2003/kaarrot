use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Result};
use interprocess::local_socket::tokio::prelude::*;
use interprocess::local_socket::tokio::Stream;
use interprocess::local_socket::{GenericNamespaced, ToNsName};
use kaarrot_ipc::{addr, build_stamp, ClientMessage, Event, Request, ServerMessage};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{broadcast, mpsc, oneshot, watch, Mutex};

mod connection;
pub use connection::{
    explain_shutdown_error, BuildProbe, Connection, Connector, Link, RECONNECTING, STOPPED,
};

pub const CLIENT_VERSION: &str = env!("CARGO_PKG_VERSION");

type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>;

#[derive(Clone)]
pub struct DaemonClient {
    req_tx: mpsc::Sender<ClientMessage>,
    pending: Pending,
    next_id: Arc<AtomicU64>,
    events: broadcast::Sender<Event>,
    closed: Arc<AtomicBool>,
    closed_signal: watch::Receiver<bool>,
}

const CONNECTION_CLOSED: &str = "daemon connection closed";

impl DaemonClient {
    pub async fn call(&self, request: Request) -> Result<Value, String> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(CONNECTION_CLOSED.to_string());
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id, tx);
        if self.closed.load(Ordering::SeqCst) {
            self.pending.lock().await.remove(&id);
            return Err(CONNECTION_CLOSED.to_string());
        }
        self.req_tx
            .send(ClientMessage { id, request })
            .await
            .map_err(|_| CONNECTION_CLOSED.to_string())?;
        rx.await.map_err(|_| CONNECTION_CLOSED.to_string())?
    }

    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    pub async fn closed(&self) {
        let mut signal = self.closed_signal.clone();
        let _ = signal.wait_for(|closed| *closed).await;
    }

    pub async fn hello(&self) -> Result<kaarrot_ipc::types::HelloReply, String> {
        self.call_typed(Request::Hello {
            client_version: CLIENT_VERSION.to_owned(),
        })
        .await
    }

    pub async fn call_typed<T: serde::de::DeserializeOwned>(
        &self,
        request: Request,
    ) -> Result<T, String> {
        let value = self.call(request).await?;
        serde_json::from_value(value).map_err(|e| format!("decode failed: {e}"))
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.events.subscribe()
    }
}

pub async fn connect() -> Result<DaemonClient> {
    let name = addr::socket_name().to_ns_name::<GenericNamespaced>()?;
    let conn = Stream::connect(name).await?;
    #[cfg(windows)]
    verify_server_owner(&conn)?;
    let (read_half, write_half) = tokio::io::split(conn);

    let (req_tx, mut req_rx) = mpsc::channel::<ClientMessage>(256);
    let pending: Pending = Arc::new(Mutex::new(HashMap::new()));
    let (events, _) = broadcast::channel::<Event>(1024);

    tokio::spawn(async move {
        let mut w = write_half;
        while let Some(msg) = req_rx.recv().await {
            let Ok(mut line) = serde_json::to_string(&msg) else {
                continue;
            };
            line.push('\n');
            if w.write_all(line.as_bytes()).await.is_err() {
                break;
            }
            let _ = w.flush().await;
        }
    });

    let pending_r = pending.clone();
    let events_r = events.clone();
    let closed = Arc::new(AtomicBool::new(false));
    let closed_r = closed.clone();
    let (closed_tx, closed_signal) = watch::channel(false);
    tokio::spawn(async move {
        let mut reader = BufReader::new(read_half);
        loop {
            let line = match read_capped_line(&mut reader, kaarrot_ipc::MAX_FRAME_BYTES).await {
                Ok(Some(l)) => l,
                _ => break,
            };
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<ServerMessage>(&line) {
                Ok(ServerMessage::Response { id, ok, err }) => {
                    if let Some(tx) = pending_r.lock().await.remove(&id) {
                        let _ = tx.send(match err {
                            Some(e) => Err(e),
                            None => Ok(ok.unwrap_or(Value::Null)),
                        });
                    }
                }
                Ok(ServerMessage::Event { event }) => {
                    let _ = events_r.send(event);
                }
                Err(e) => tracing::warn!("malformed daemon message: {e}"),
            }
        }
        tracing::warn!("daemon reader loop ended — connection lost");
        closed_r.store(true, Ordering::SeqCst);
        pending_r.lock().await.clear();
        closed_tx.send_replace(true);
    });

    Ok(DaemonClient {
        req_tx,
        pending,
        next_id: Arc::new(AtomicU64::new(1)),
        events,
        closed,
        closed_signal,
    })
}

fn spawn_daemon() -> Result<Spawned> {
    use std::process::Stdio;

    let exe = std::env::current_exe()?;
    let daemon = daemon_beside(&exe)?;
    if !daemon.is_file() {
        return Err(anyhow!(
            "the background service is missing: {} was not found beside {} — reinstall Kaarrot",
            daemon.display(),
            exe.display()
        ));
    }

    if let (Some(log), Some(previous)) = (
        kaarrot_ipc::paths::daemon_log_file(),
        kaarrot_ipc::paths::previous_daemon_log_file(),
    ) {
        if let Err(e) = set_aside_if_larger(&log, &previous, MAX_DAEMON_LOG_BYTES) {
            tracing::warn!("could not set aside {}: {e}", log.display());
        }
    }

    let log_from = kaarrot_ipc::paths::daemon_log_file()
        .map(|log| std::fs::metadata(&log).map_or(0, |m| m.len()));

    let (stdout, stderr) = match (open_daemon_log(), open_daemon_log()) {
        (Some(out), Some(err)) => (Stdio::from(out), Stdio::from(err)),
        _ => (Stdio::null(), Stdio::null()),
    };

    tracing::info!("spawning daemon: {}", daemon.display());

    let launched = build_stamp_of(&daemon);

    #[cfg(windows)]
    if holds_redirected_stdio() {
        spawn_without_our_handles(&daemon, launched.as_deref())?;
        return Ok(Spawned { child: None, log_from: None });
    }

    let mut cmd = std::process::Command::new(&daemon);
    cmd.stdin(Stdio::null()).stdout(stdout).stderr(stderr);
    pass_launched_build(&mut cmd, launched.as_deref());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let child = cmd
        .spawn()
        .map_err(|e| anyhow!("failed to spawn {}: {e}", daemon.display()))?;
    Ok(Spawned {
        child: Some(child),
        log_from,
    })
}

struct Spawned {
    child: Option<std::process::Child>,
    log_from: Option<u64>,
}

fn reported_reason(log: &std::path::Path, from: u64) -> Option<String> {
    let bytes = std::fs::read(log).ok()?;
    let written = bytes.get(usize::try_from(from).ok()?..)?;
    String::from_utf8_lossy(written)
        .lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty())
        .map(|line| line.strip_prefix("kaarrotd: ").unwrap_or(line).to_owned())
}

#[cfg(windows)]
fn holds_redirected_stdio() -> bool {
    use std::io::IsTerminal;
    use std::os::windows::io::AsRawHandle;

    fn redirected(handle: std::os::windows::io::RawHandle, terminal: bool) -> bool {
        !handle.is_null() && handle as isize != -1 && !terminal
    }
    redirected(std::io::stdin().as_raw_handle(), std::io::stdin().is_terminal())
        || redirected(std::io::stdout().as_raw_handle(), std::io::stdout().is_terminal())
        || redirected(std::io::stderr().as_raw_handle(), std::io::stderr().is_terminal())
}

#[cfg(windows)]
fn spawn_without_our_handles(daemon: &std::path::Path, launched: Option<&str>) -> Result<()> {
    use std::os::windows::process::CommandExt;
    use std::process::Stdio;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const SCRIPT: &str = "$ErrorActionPreference = 'Stop'; \
        try { Start-Process -FilePath $env:KAARROT_DAEMON_EXE -WindowStyle Hidden } \
        catch { [Console]::Error.WriteLine($_.Exception.Message); exit 1 }";

    let root = std::env::var_os("SystemRoot")
        .filter(|v| !v.is_empty())
        .map_or_else(|| std::path::PathBuf::from(r"C:\Windows"), std::path::PathBuf::from);
    let powershell = root.join(r"System32\WindowsPowerShell\v1.0\powershell.exe");

    let mut cmd = std::process::Command::new(&powershell);
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
        .env("KAARROT_DAEMON_EXE", daemon)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    pass_launched_build(&mut cmd, launched);
    cmd.spawn()
        .map_err(|e| anyhow!("failed to start {} via PowerShell: {e}", daemon.display()))?;
    Ok(())
}

fn pass_launched_build(cmd: &mut std::process::Command, launched: Option<&str>) {
    match launched {
        Some(stamp) => cmd.env(build_stamp::LAUNCHED_ENV, stamp),
        None => cmd.env_remove(build_stamp::LAUNCHED_ENV),
    };
}

fn daemon_beside(exe: &std::path::Path) -> Result<std::path::PathBuf> {
    let dir = exe
        .parent()
        .ok_or_else(|| anyhow!("cannot locate executable directory"))?;
    Ok(dir.join(if cfg!(windows) {
        "kaarrotd.exe"
    } else {
        "kaarrotd"
    }))
}

fn build_stamp_of(path: &std::path::Path) -> Option<String> {
    build_stamp::of(&std::fs::metadata(path).ok()?)
}

#[must_use]
pub fn expected_daemon_build() -> Option<String> {
    build_stamp_of(&daemon_beside(&std::env::current_exe().ok()?).ok()?)
}

#[must_use]
pub fn is_expected_build(daemon_build: Option<&str>) -> bool {
    build_stamp::same(expected_daemon_build().as_deref(), daemon_build)
}

const MAX_DAEMON_LOG_BYTES: u64 = 1024 * 1024;

fn set_aside_if_larger(
    log: &std::path::Path,
    previous: &std::path::Path,
    max: u64,
) -> std::io::Result<bool> {
    match std::fs::metadata(log) {
        Ok(meta) if meta.len() > max => {
            std::fs::rename(log, previous)?;
            Ok(true)
        }
        Ok(_) => Ok(false),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

fn open_daemon_log() -> Option<std::fs::File> {
    let path = kaarrot_ipc::paths::daemon_log_file()?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).ok()?;
    }
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .ok()
}

pub async fn connect_or_spawn() -> Result<DaemonClient> {
    match connect().await {
        Ok(client) => return Ok(client),
        Err(e) if e.is::<UntrustedDaemon>() => return Err(e),
        Err(_) => {}
    }
    tracing::info!("no running daemon found — starting one");
    let mut spawned = spawn_daemon()?;
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(150)).await;
        match connect().await {
            Ok(client) => return Ok(client),
            Err(e) if e.is::<UntrustedDaemon>() => return Err(e),
            Err(_) => {}
        }
        if let Some(Ok(Some(_))) = spawned.child.as_mut().map(std::process::Child::try_wait) {
            return Err(stopped_while_starting(&spawned));
        }
    }
    Err(stopped_while_starting(&spawned))
}

fn stopped_while_starting(spawned: &Spawned) -> anyhow::Error {
    let reason = spawned.log_from.and_then(|from| {
        kaarrot_ipc::paths::daemon_log_file().and_then(|log| reported_reason(&log, from))
    });
    match reason {
        Some(reason) => anyhow!("the background service stopped while starting: {reason}"),
        None => anyhow!("could not connect to kaarrotd after starting it"),
    }
}

#[derive(Debug)]
pub struct UntrustedDaemon {
    pub pid: u32,
}

impl std::fmt::Display for UntrustedDaemon {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Kaarrot's pipe is held by a process (pid {}) that is not running as you — \
             refusing to talk to it. Stop that process, then start Kaarrot again.",
            self.pid
        )
    }
}

impl std::error::Error for UntrustedDaemon {}

#[cfg(any(windows, test))]
fn decide_server_owner(
    server_pid: u32,
    own_pid: Option<u32>,
    owner_of: impl Fn(u32) -> Option<String>,
) -> Result<(), UntrustedDaemon> {
    let ours = own_pid.and_then(&owner_of);
    let theirs = owner_of(server_pid);
    match (ours, theirs) {
        (Some(ours), Some(theirs)) if ours == theirs => Ok(()),
        _ => Err(UntrustedDaemon { pid: server_pid }),
    }
}

#[cfg(windows)]
fn verify_server_owner(conn: &Stream) -> Result<()> {
    let server_pid = conn
        .peer_creds()
        .map_err(|e| anyhow!("could not identify the process serving Kaarrot's pipe: {e}"))?
        .pid()
        .ok_or_else(|| anyhow!("could not identify the process serving Kaarrot's pipe"))?;
    let own_pid = sysinfo::get_current_pid().ok().map(sysinfo::Pid::as_u32);
    decide_server_owner(server_pid, own_pid, process_owner_sid).map_err(anyhow::Error::new)
}

#[cfg(windows)]
fn process_owner_sid(pid: u32) -> Option<String> {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

    let pid = Pid::from_u32(pid);
    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        false,
        ProcessRefreshKind::nothing().with_user(UpdateKind::Always),
    );
    sys.process(pid)?.user_id().map(|uid| (**uid).to_string())
}

async fn read_capped_line<R: tokio::io::AsyncRead + Unpin>(
    reader: &mut R,
    max: usize,
) -> std::io::Result<Option<String>> {
    let mut line: Vec<u8> = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        let n = reader.read(&mut byte).await?;
        if n == 0 {
            return Ok(if line.is_empty() {
                None
            } else {
                Some(String::from_utf8_lossy(&line).into_owned())
            });
        }
        if byte[0] == b'\n' {
            return Ok(Some(String::from_utf8_lossy(&line).into_owned()));
        }
        line.push(byte[0]);
        if line.len() > max {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "message exceeds maximum frame size",
            ));
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn the_reason_is_the_last_line_this_daemon_wrote() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("kaarrotd.log");
        std::fs::write(&log, "kaarrotd: an earlier run's reason\n").unwrap();
        let from = std::fs::metadata(&log).unwrap().len();
        assert_eq!(reported_reason(&log, from), None, "nothing new yet");

        let mut body = std::fs::read_to_string(&log).unwrap();
        body.push_str("\nkaarrotd: this Kaarrot is older than its data\n\n");
        std::fs::write(&log, body).unwrap();
        assert_eq!(
            reported_reason(&log, from).as_deref(),
            Some("this Kaarrot is older than its data")
        );
        assert_eq!(reported_reason(&tmp.path().join("missing.log"), 0), None);
    }

    #[test]
    fn a_daemon_log_past_its_cap_is_set_aside_and_a_small_one_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("kaarrotd.log");
        let previous = tmp.path().join("kaarrotd.old.log");

        assert!(!set_aside_if_larger(&log, &previous, 10).unwrap());

        std::fs::write(&log, b"0123456789").unwrap();
        assert!(!set_aside_if_larger(&log, &previous, 10).unwrap(), "at the cap is kept");
        assert!(log.exists() && !previous.exists());

        std::fs::write(&previous, b"older").unwrap();
        std::fs::write(&log, b"0123456789-and-more").unwrap();
        assert!(set_aside_if_larger(&log, &previous, 10).unwrap());
        assert!(!log.exists(), "the next daemon starts a fresh file");
        assert_eq!(
            std::fs::read(&previous).unwrap(),
            b"0123456789-and-more",
            "the latest replaces the one set aside before"
        );
    }

    fn owners(map: &'static [(u32, &'static str)]) -> impl Fn(u32) -> Option<String> {
        move |pid| map.iter().find(|(p, _)| *p == pid).map(|(_, sid)| (*sid).to_owned())
    }

    #[test]
    fn a_server_running_as_this_user_is_accepted() {
        let lookup = owners(&[(10, "S-1-5-21-1-1001"), (20, "S-1-5-21-1-1001")]);
        assert!(decide_server_owner(20, Some(10), lookup).is_ok());
    }

    #[test]
    fn a_server_running_as_another_account_is_refused() {
        let lookup = owners(&[(10, "S-1-5-21-1-1001"), (20, "S-1-5-21-1-1002")]);
        let err = decide_server_owner(20, Some(10), lookup).unwrap_err();
        assert_eq!(err.pid, 20);
    }

    #[test]
    fn an_owner_that_cannot_be_read_is_refused() {
        assert!(decide_server_owner(20, Some(10), owners(&[(10, "S-1-5-21-1-1001")])).is_err());
        assert!(decide_server_owner(20, None, owners(&[(20, "S-1-5-21-1-1001")])).is_err());
        assert!(decide_server_owner(20, Some(10), owners(&[])).is_err());
    }

    #[test]
    fn the_refusal_is_recognisable_through_anyhow() {
        let e = anyhow::Error::new(UntrustedDaemon { pid: 7 });
        assert!(e.is::<UntrustedDaemon>());
        assert!(e.to_string().contains("pid 7"));
    }
}
