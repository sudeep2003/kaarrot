use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use interprocess::local_socket::tokio::prelude::*;
use interprocess::local_socket::tokio::Stream;
use interprocess::local_socket::{GenericNamespaced, ListenerOptions, ToNsName};
use kaarrot_platform::ctx::{Ctx, EventSink};
use kaarrot_platform::{ActivePaths, Paths as _};
use kaarrotd::state::AppState;
use kaarrot_ipc::{addr, ClientMessage, Event, ServerMessage};
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{broadcast, mpsc};

use kaarrotd::instance::{InstanceError, InstanceLock};
use kaarrotd::{dispatch, handlers, logging, monitor, signals, startup};

const EXIT_ALREADY_RUNNING: u8 = 75;

const EXIT_LOCK_IO: u8 = 74;

const EXIT_FAILURE: u8 = 70;

const TEARDOWN_BUDGET: Duration = Duration::from_secs(20);

const REDIS_STOP_BUDGET: Duration = Duration::from_secs(5);

const BACKGROUND_JOIN_BUDGET: Duration = Duration::from_secs(3);

const WORKERS_STOP_BUDGET: Duration = Duration::from_secs(10);

const MAX_IN_FLIGHT_PER_CONNECTION: usize = 32;

struct BroadcastSink {
    tx: broadcast::Sender<Event>,
}

impl EventSink for BroadcastSink {
    fn emit(&self, event: Event) {
        let _ = self.tx.send(event);
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    let dirs = match ActivePaths::new().resolve() {
        Ok(d) => Some(d),
        Err(e) => {
            eprintln!("kaarrotd: could not resolve platform directories: {e}");
            None
        }
    };

    let log_dir = dirs
        .as_ref()
        .map(|d| logging::log_dir_under(&d.data))
        .filter(|d| ensure_dir(d));
    let logging = logging::init(log_dir.as_deref());

    tracing::info!("kaarrotd {} starting", env!("CARGO_PKG_VERSION"));
    let _ = kaarrotd::build_stamp::own();
    kaarrotd::crash::install(logging.dir().map(std::path::Path::to_path_buf));
    match logging.dir() {
        Some(d) => tracing::info!("logging to {}", d.display()),
        None => tracing::warn!("no writable log directory — logging to stderr only"),
    }

    let _lock = match dirs.as_ref().map(|d| InstanceLock::acquire_in(&d.runtime)) {
        Some(Ok(lock)) => {
            tracing::debug!("single-instance lock held at {}", lock.path().display());
            Some(lock)
        }
        Some(Err(e @ InstanceError::AlreadyRunning { .. })) => {
            tracing::error!("{e}");
            report_to_stderr(&logging, &e);
            return ExitCode::from(EXIT_ALREADY_RUNNING);
        }
        Some(Err(e)) => {
            tracing::error!("{e}");
            report_to_stderr(&logging, &e);
            return ExitCode::from(EXIT_LOCK_IO);
        }
        None => {
            tracing::warn!("no runtime directory — running without a single-instance lock");
            None
        }
    };

    match run().await {
        Ok(()) => {
            tracing::info!("kaarrotd stopped");
            ExitCode::SUCCESS
        }
        Err(e) => {
            tracing::error!("kaarrotd exiting with error: {e:#}");
            report_to_stderr(&logging, &format!("{e:#}"));
            ExitCode::from(EXIT_FAILURE)
        }
    }
}

fn report_to_stderr(logging: &logging::Logging, reason: &dyn std::fmt::Display) {
    if !logging.lines_reach_stderr() {
        eprintln!("kaarrotd: {reason}");
    }
}

fn ensure_dir(dir: &std::path::Path) -> bool {
    match std::fs::create_dir_all(dir) {
        Ok(()) => true,
        Err(e) => {
            eprintln!("kaarrotd: cannot create log dir {}: {e}", dir.display());
            false
        }
    }
}

#[cfg(windows)]
async fn make_data_folder_private(ctx: &Ctx) {
    use kaarrot_platform::data_privacy::{ensure_private, system_dirs, DataFolderPrivacy};

    let (Ok(data), Ok(profile)) = (ctx.app_data_dir(), ctx.home_dir()) else {
        return;
    };
    let Some(sid) = kaarrotd::pipe_security::current_user_sid() else {
        tracing::warn!("could not read this account's SID; the data folder's permissions are unchanged");
        return;
    };
    let shown = data.display().to_string();
    let outcome = tokio::task::spawn_blocking(move || {
        ensure_private(&data, &profile, &sid, &system_dirs())
    })
    .await;
    match outcome {
        Ok(Ok(DataFolderPrivacy::MadePrivate)) => {
            tracing::info!("made the data folder private to this account: {shown}");
        }
        Ok(Ok(DataFolderPrivacy::InsideProfile | DataFolderPrivacy::AlreadyPrivate)) => {}
        Ok(Err(reason)) => tracing::warn!("data folder permissions unchanged: {reason}"),
        Err(e) => tracing::warn!("data folder permission check did not run: {e}"),
    }
}

async fn run() -> Result<()> {
    kaarrot_platform::ensure_ring_provider();

    let printname = addr::socket_name();
    let name = printname
        .clone()
        .to_ns_name::<GenericNamespaced>()
        .context("invalid socket name")?;
    let options = ListenerOptions::new().name(name);
    #[cfg(windows)]
    let options = {
        use interprocess::os::windows::local_socket::ListenerOptionsExt;
        options.security_descriptor(
            kaarrotd::pipe_security::pipe_security_descriptor()
                .context("refusing to open the IPC pipe without its access list")?,
        )
    };
    let listener = options
        .create_tokio()
        .with_context(|| {
            format!(
                "could not bind {printname}: another kaarrotd is already running for this user \
                 (possibly against a different data directory). Stop it first."
            )
        })?;
    tracing::info!("kaarrotd listening on {printname}");

    let (event_tx, _keepalive) = broadcast::channel::<Event>(1024);
    let sink = Arc::new(BroadcastSink {
        tx: event_tx.clone(),
    });

    let ctx = Ctx::new(sink).context("failed to build engine context")?;
    #[cfg(windows)]
    make_data_folder_private(&ctx).await;
    let state = Arc::new(
        startup::bootstrap(&ctx)
            .await
            .context("engine bootstrap failed")?,
    );

    let (shutdown_tx, shutdown_rx) = signals::channel();

    let monitor_handle = monitor::start_monitor(
        ctx.clone(),
        state.orchestrator.clone(),
        shutdown_rx.clone(),
    );

    let tunnel_handle =
        handlers::tunnels::start_monitor(ctx.clone(), state.clone(), shutdown_rx.clone());

    handlers::workers::start_enabled(&ctx, &state);

    let watcher_cfg = kaarrot_watcher::get_config(&state.db)
        .await
        .unwrap_or_default();
    state
        .watcher
        .apply(
            state.db.clone(),
            handlers::settings::provisioner(&ctx, &state),
            &watcher_cfg,
        )
        .await;

    {
        let ctx = ctx.clone();
        let state = state.clone();
        tokio::spawn(async move {
            handlers::php::ensure_redis_client(&ctx, &state).await;
        });
    }

    let dns_handle = {
        let mut rx = shutdown_rx.clone();
        tokio::spawn(async move {
            let bind: std::net::SocketAddr = ([127, 0, 0, 1], kaarrot_platform::dns::PORT).into();
            tokio::select! {
                r = kaarrot_platform::dns::serve(bind, "test") => {
                    if let Err(e) = r {
                        tracing::warn!("DNS responder not started ({e})");
                    }
                }
                () = signals::shutdown_requested(&mut rx) => {
                    tracing::debug!("DNS responder stopping");
                }
            }
        })
    };

    let mut requested_by_client = false;
    tokio::select! {
        _ = async {
            loop {
                let conn = match listener.accept().await {
                    Ok(c) => c,
                    Err(e) => {
                        tracing::warn!("accept failed: {e}");
                        continue;
                    }
                };
                let ctx = ctx.clone();
                let state = state.clone();
                let event_rx = event_tx.subscribe();
                tokio::spawn(async move {
                    if let Err(e) = handle_conn(conn, ctx, state, event_rx).await {
                        tracing::debug!("connection closed: {e}");
                    }
                });
            }
        } => {}
        () = signals::wait_for_shutdown(&shutdown_tx) => {
            tracing::info!("shutdown signal received");
        }
        () = state.shutdown_requested.notified() => {
            tracing::info!("shutdown requested by a client");
            requested_by_client = true;
        }
    }

    drop(listener);
    shutdown_tx.send_replace(true);
    ctx.emit(Event::DaemonStopping(kaarrot_ipc::event::DaemonStopping {
        requested: requested_by_client,
    }));

    drop(shutdown_rx);

    if tokio::time::timeout(BACKGROUND_JOIN_BUDGET, state.tunnels.shutdown())
        .await
        .is_err()
    {
        tracing::warn!("tunnels did not stop within the budget");
    }

    if tokio::time::timeout(WORKERS_STOP_BUDGET, state.workers.shutdown())
        .await
        .is_err()
    {
        tracing::warn!("background workers did not stop within the budget");
    }

    tracing::info!("stopping services…");
    match tokio::time::timeout(TEARDOWN_BUDGET, state.orchestrator.stop_all(&ctx)).await {
        Ok((_stopped, failures)) => {
            for (name, message) in failures {
                tracing::warn!("service `{name}` did not stop cleanly on shutdown: {message}");
            }
        }
        Err(_) => tracing::error!(
            "services did not stop within {}s — exiting anyway; \
             some child processes may still be running",
            TEARDOWN_BUDGET.as_secs()
        ),
    }

    match tokio::time::timeout(REDIS_STOP_BUDGET, state.orchestrator.stop("redis")).await {
        Ok(Ok(_status)) => {}
        Ok(Err(e)) => tracing::debug!("redis stop on shutdown skipped: {e}"),
        Err(_) => tracing::warn!(
            "redis did not stop within {}s — exiting anyway",
            REDIS_STOP_BUDGET.as_secs()
        ),
    }

    for (label, handle) in [
        ("metrics monitor", monitor_handle),
        ("tunnel monitor", tunnel_handle),
        ("DNS responder", dns_handle),
    ] {
        if tokio::time::timeout(BACKGROUND_JOIN_BUDGET, handle)
            .await
            .is_err()
        {
            tracing::debug!("{label} did not finish within the join budget");
        }
    }

    Ok(())
}

async fn handle_conn(
    conn: Stream,
    ctx: Ctx,
    state: Arc<AppState>,
    mut event_rx: broadcast::Receiver<Event>,
) -> Result<()> {
    let (read_half, write_half) = tokio::io::split(conn);
    let (out_tx, mut out_rx) = mpsc::channel::<ServerMessage>(256);

    let writer = tokio::spawn(async move {
        let mut w = write_half;
        while let Some(msg) = out_rx.recv().await {
            let Some(line) = kaarrotd::wire::encode_frame(&msg) else {
                continue;
            };
            if w.write_all(line.as_bytes()).await.is_err() {
                break;
            }
            let _ = w.flush().await;
        }
    });

    let event_out = out_tx.clone();
    let forwarder = tokio::spawn(async move {
        loop {
            match event_rx.recv().await {
                Ok(event) => {
                    if event_out.send(ServerMessage::Event { event }).await.is_err() {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(n)) => {
                    tracing::warn!("client lagged, dropped {n} events");
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    let mut reader = BufReader::new(read_half);
    let in_flight = Arc::new(tokio::sync::Semaphore::new(MAX_IN_FLIGHT_PER_CONNECTION));
    loop {
        let line = match read_capped_line(&mut reader, kaarrot_ipc::MAX_FRAME_BYTES).await {
            Ok(Some(l)) => l,
            Ok(None) => break,
            Err(e) => {
                tracing::debug!("read error: {e}");
                break;
            }
        };
        if line.trim().is_empty() {
            continue;
        }
        let msg: ClientMessage = match serde_json::from_str(&line) {
            Ok(m) => m,
            Err(e) => {
                let id = kaarrotd::wire::request_id_hint(&line);
                let _ = out_tx
                    .send(ServerMessage::err(id, format!("malformed request: {e}")))
                    .await;
                continue;
            }
        };
        let id = msg.id;
        let Ok(permit) = Arc::clone(&in_flight).acquire_owned().await else {
            break;
        };
        let (ctx, state, out_tx) = (ctx.clone(), Arc::clone(&state), out_tx.clone());
        tokio::spawn(async move {
            let reply = match dispatch::dispatch(msg.request, &ctx, &state).await {
                Ok(value) => ServerMessage::ok(id, value),
                Err(message) => ServerMessage::err(id, message),
            };
            let _ = out_tx.send(reply).await;
            drop(permit);
        });
    }

    forwarder.abort();
    drop(out_tx);
    let _ = writer.await;
    Ok(())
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
