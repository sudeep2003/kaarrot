mod pool;
mod worker;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use clap::Parser;
use tokio::io::{copy_bidirectional, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use pool::{Pool, PoolConfig};
use worker::WorkerSpec;

/// How often the pool is swept for idle, over-used and dead workers.
const MAINTENANCE_INTERVAL: Duration = Duration::from_secs(5);
/// How long a worker gets to start listening before its launch is failed.
const WORKER_READY_TIMEOUT: Duration = Duration::from_secs(10);
/// How long in-flight requests get to finish once shutdown begins.
const DRAIN_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Parser, Debug)]
#[command(
    name = "kaarrot-pool",
    version,
    about = "Dynamic PHP worker pool"
)]
struct Args {
    /// Address the web server connects to. One instance per PHP version.
    #[arg(long, default_value = "127.0.0.1:9000")]
    listen: SocketAddr,

    /// The `php-cgi` executable workers are launched from.
    #[arg(long)]
    php_cgi: PathBuf,

    /// php.ini handed to every worker (as `-c` and `PHPRC`).
    #[arg(long)]
    ini: Option<PathBuf>,

    /// Directory scanned for additional .ini files (`PHP_INI_SCAN_DIR`).
    #[arg(long)]
    ini_scan_dir: Option<PathBuf>,

    /// Workers started together by the first request after a rest.
    #[arg(long, default_value_t = 2)]
    min: usize,

    /// Ceiling on worker count.
    #[arg(long, default_value_t = 8)]
    max: usize,

    /// Seconds a spare worker may sit idle before it is retired.
    #[arg(long, default_value_t = 60)]
    idle_timeout: u64,

    /// Seconds without any request before the last worker is retired and the
    /// pool holds none (0 = a used pool always keeps one).
    #[arg(long, default_value_t = 300)]
    rest_after: u64,

    /// Retire a worker after this many requests (0 = never). A PHP process does
    /// not give back memory it has grown into, so recycling is what keeps a
    /// long-running pool from ratcheting upward.
    #[arg(long, default_value_t = 500)]
    max_requests: u64,

    /// Optional loopback address that serves one JSON status line per
    /// connection, for the daemon to poll.
    #[arg(long)]
    status_listen: Option<SocketAddr>,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let args = Args::parse();
    if args.max == 0 {
        bail!("--max must be at least 1");
    }
    if args.min > args.max {
        bail!("--min ({}) cannot exceed --max ({})", args.min, args.max);
    }
    if !args.php_cgi.is_file() {
        bail!("--php-cgi does not point at a file: {}", args.php_cgi.display());
    }

    let pool = Arc::new(Pool::new(
        WorkerSpec {
            php_cgi: args.php_cgi.clone(),
            ini: args.ini.clone(),
            ini_scan_dir: args.ini_scan_dir.clone(),
        },
        PoolConfig {
            min: args.min,
            max: args.max,
            idle_timeout: Duration::from_secs(args.idle_timeout),
            max_requests: args.max_requests,
            ready_timeout: WORKER_READY_TIMEOUT,
            rest_after: Duration::from_secs(args.rest_after),
        },
    ));

    let listener = TcpListener::bind(args.listen)
        .await
        .with_context(|| format!("could not bind {}", args.listen))?;

    tracing::info!(
        listen = %args.listen,
        min = args.min,
        max = args.max,
        "pool ready"
    );

    let checked = Arc::clone(&pool);
    tokio::spawn(async move {
        if let Err(e) = checked.self_check().await {
            tracing::error!("this PHP cannot start, so its sites will not load: {e:#}");
        }
    });

    tokio::spawn(maintenance(Arc::clone(&pool)));
    if let Some(addr) = args.status_listen {
        tokio::spawn(status_server(Arc::clone(&pool), addr));
    }

    loop {
        tokio::select! {
            incoming = listener.accept() => match incoming {
                Ok((client, _)) => {
                    tokio::spawn(serve(Arc::clone(&pool), client));
                }
                Err(e) => tracing::warn!("could not accept a connection: {e}"),
            },
            _ = tokio::signal::ctrl_c() => {
                tracing::info!("shutting down");
                break;
            }
        }
    }

    drain(&pool).await;
    pool.shutdown().await;
    Ok(())
}

/// Move one request between the web server and a worker.
async fn serve(pool: Arc<Pool>, mut client: TcpStream) {
    let _ = client.set_nodelay(true);

    for _ in 0..2 {
        let lease = match pool.acquire().await {
            Ok(lease) => lease,
            Err(e) => {
                tracing::error!("no worker available for a request: {e}");
                return;
            }
        };

        let port = lease.port();
        let mut upstream = match TcpStream::connect(("127.0.0.1", port)).await {
            Ok(stream) => stream,
            Err(e) => {
                drop(lease);
                tracing::warn!("worker on port {port} refused a connection: {e}");
                pool.evict(port).await;
                continue;
            }
        };
        let _ = upstream.set_nodelay(true);

        if let Err(e) = copy_bidirectional(&mut client, &mut upstream).await {
            tracing::debug!("connection ended early: {e}");
        }
        return;
    }

    tracing::error!("giving up on a request after two unreachable workers");
}

async fn maintenance(pool: Arc<Pool>) {
    let mut ticker = tokio::time::interval(MAINTENANCE_INTERVAL);
    ticker.tick().await;
    loop {
        ticker.tick().await;
        pool.maintain().await;
    }
}

/// One JSON object per connection, then close. Deliberately not an HTTP server
/// and never routed through PHP.
async fn status_server(pool: Arc<Pool>, addr: SocketAddr) {
    let listener = match TcpListener::bind(addr).await {
        Ok(listener) => listener,
        Err(e) => {
            tracing::warn!("status endpoint disabled — could not bind {addr}: {e}");
            return;
        }
    };
    tracing::info!(%addr, "status endpoint listening");
    loop {
        let Ok((mut stream, _)) = listener.accept().await else {
            continue;
        };
        let body = pool.status().await.to_string();
        let _ = stream.write_all(body.as_bytes()).await;
        let _ = stream.write_all(b"\n").await;
        let _ = stream.shutdown().await;
    }
}

/// Wait for in-flight requests to finish, up to a bound.
async fn drain(pool: &Pool) {
    let deadline = Instant::now() + DRAIN_TIMEOUT;
    loop {
        let in_flight = pool.in_flight().await;
        if in_flight == 0 {
            return;
        }
        if Instant::now() >= deadline {
            tracing::warn!("shutting down with {in_flight} request(s) still in flight");
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}
