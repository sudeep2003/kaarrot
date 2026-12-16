use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use kaarrot_ipc::{Event, Request};
use serde::Serialize;
use serde_json::Value;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{broadcast, watch, Notify, RwLock};

use crate::{connect_or_spawn, expected_daemon_build, DaemonClient, CLIENT_VERSION};
use kaarrot_ipc::build_stamp;

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

const FIRST_BACKOFF: Duration = Duration::from_millis(250);

const MAX_BACKOFF: Duration = Duration::from_secs(5);

const PROBE_INTERVAL: Duration = Duration::from_secs(2);

pub const RECONNECTING: &str =
    "Kaarrot is reconnecting to its background service — try again in a moment";

pub const STOPPED: &str =
    "Kaarrot's background service is stopped — start it again to continue";

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Link {
    Connected {
        daemon_version: String,
        same_version: bool,
        same_build: bool,
    },
    Reconnecting {
        attempt: u32,
        last_error: Option<String>,
    },
    Stopped,
}

#[derive(Clone)]
pub struct Connection {
    inner: Arc<Inner>,
}

pub type Connector =
    Box<dyn Fn() -> Pin<Box<dyn Future<Output = Result<DaemonClient>> + Send>> + Send + Sync>;

pub type BuildProbe = Box<dyn Fn() -> Option<String> + Send + Sync>;

struct Inner {
    connect: Connector,
    probe: Connector,
    expected_build: BuildProbe,
    client: RwLock<DaemonClient>,
    link: watch::Sender<Link>,
    events: broadcast::Sender<Event>,
    wake: Notify,
    restarting: AtomicBool,
}

impl Connection {
    pub async fn start() -> Result<Self> {
        Self::start_with(Box::new(|| Box::pin(connect_or_spawn()))).await
    }

    pub async fn start_with(connect: Connector) -> Result<Self> {
        Self::start_with_build(connect, Box::new(expected_daemon_build)).await
    }

    pub async fn start_with_build(connect: Connector, expected_build: BuildProbe) -> Result<Self> {
        let client = connect().await?;
        let link = handshake(&client, expected_build()).await;
        let (events, _) = broadcast::channel(1024);
        let inner = Arc::new(Inner {
            connect,
            probe: Box::new(|| Box::pin(crate::connect())),
            expected_build,
            client: RwLock::new(client),
            link: watch::channel(link).0,
            events,
            wake: Notify::new(),
            restarting: AtomicBool::new(false),
        });
        tokio::spawn(supervise(Arc::clone(&inner)));
        Ok(Self { inner })
    }

    pub async fn call(&self, request: Request) -> Result<Value, String> {
        let client = self.inner.client.read().await.clone();
        if client.is_closed() {
            return Err(self.unavailable().to_owned());
        }
        client.call(request).await
    }

    fn unavailable(&self) -> &'static str {
        match *self.inner.link.borrow() {
            Link::Stopped => STOPPED,
            _ => RECONNECTING,
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.inner.events.subscribe()
    }

    pub fn link(&self) -> watch::Receiver<Link> {
        self.inner.link.subscribe()
    }

    pub fn current_link(&self) -> Link {
        self.inner.link.borrow().clone()
    }

    pub fn reconnect(&self) {
        if *self.inner.link.borrow() == Link::Stopped {
            self.inner.wake.notify_one();
        }
    }

    pub async fn restart_daemon(&self) -> Result<(), String> {
        self.inner.restarting.store(true, Ordering::SeqCst);
        let result = self.shutdown().await;
        if result.is_err() {
            self.inner.restarting.store(false, Ordering::SeqCst);
        }
        result
    }

    pub async fn stop_daemon(&self) -> Result<(), String> {
        self.shutdown().await
    }

    async fn shutdown(&self) -> Result<(), String> {
        self.call(Request::Shutdown)
            .await
            .map(|_| ())
            .map_err(|e| explain_shutdown_error(&e))
    }
}

pub fn explain_shutdown_error(error: &str) -> String {
    if error.contains("unknown variant") {
        "The running background service is from an older Kaarrot and cannot be stopped \
         from here. Sign out of Windows and back in (or end kaarrotd.exe in Task Manager), \
         then start Kaarrot again."
            .to_owned()
    } else {
        error.to_owned()
    }
}

async fn supervise(inner: Arc<Inner>) {
    loop {
        let client = inner.client.read().await.clone();
        let stopping = relay_until_closed(&inner, &client).await;
        let restarting = inner.restarting.swap(false, Ordering::SeqCst);
        let client = if stopping && !restarting {
            tracing::info!("the daemon was stopped on purpose; waiting to be asked to start it");
            inner.link.send_replace(Link::Stopped);
            match wait_while_stopped(&inner).await {
                Some(client) => client,
                None => reconnect(&inner).await,
            }
        } else {
            tracing::warn!("lost the daemon connection; reconnecting");
            reconnect(&inner).await
        };
        let link = handshake(&client, (inner.expected_build)()).await;
        *inner.client.write().await = client;
        inner.link.send_replace(link);
    }
}

async fn relay_until_closed(inner: &Inner, client: &DaemonClient) -> bool {
    let mut events = client.subscribe();
    let mut stopping = false;
    loop {
        tokio::select! {
            biased;
            event = events.recv() => match event {
                Ok(event) => {
                    stopping |= matches!(event, Event::DaemonStopping(_));
                    let _ = inner.events.send(event);
                }
                Err(RecvError::Lagged(n)) => tracing::warn!("dropped {n} daemon events"),
                Err(RecvError::Closed) => return stopping,
            },
            () = client.closed() => return stopping,
        }
    }
}

async fn wait_while_stopped(inner: &Inner) -> Option<DaemonClient> {
    loop {
        tokio::select! {
            () = inner.wake.notified() => return None,
            () = tokio::time::sleep(PROBE_INTERVAL) => {
                if let Ok(client) = (inner.probe)().await {
                    tracing::info!("a daemon is running again; joining it");
                    return Some(client);
                }
            }
        }
    }
}

async fn reconnect(inner: &Inner) -> DaemonClient {
    let mut attempt: u32 = 0;
    let mut last_error = None;
    loop {
        attempt = attempt.saturating_add(1);
        inner.link.send_replace(Link::Reconnecting {
            attempt,
            last_error: last_error.clone(),
        });
        match (inner.connect)().await {
            Ok(client) => return client,
            Err(e) => {
                tracing::warn!("reconnect attempt {attempt} failed: {e:#}");
                last_error = Some(format!("{e:#}"));
                tokio::time::sleep(backoff(attempt)).await;
            }
        }
    }
}

fn backoff(attempt: u32) -> Duration {
    let doublings = attempt.saturating_sub(1).min(16);
    FIRST_BACKOFF
        .saturating_mul(1_u32 << doublings)
        .min(MAX_BACKOFF)
}

async fn handshake(client: &DaemonClient, expected_build: Option<String>) -> Link {
    if let Ok(Ok(reply)) = tokio::time::timeout(HANDSHAKE_TIMEOUT, client.hello()).await {
        let same_build = build_stamp::same(expected_build.as_deref(), reply.daemon_build.as_deref());
        if !same_build {
            tracing::warn!(
                "the daemon is a different build ({}) from the kaarrotd beside this client ({})",
                reply.daemon_build.as_deref().unwrap_or("?"),
                expected_build.as_deref().unwrap_or("?"),
            );
        }
        return Link::Connected {
            daemon_version: reply.daemon_version,
            same_version: reply.same_version,
            same_build,
        };
    }
    let version = tokio::time::timeout(
        HANDSHAKE_TIMEOUT,
        client.call_typed::<String>(Request::Version),
    )
    .await;
    match version {
        Ok(Ok(daemon_version)) => {
            let same_version = daemon_version == CLIENT_VERSION;
            Link::Connected {
                daemon_version,
                same_version,
                same_build: true,
            }
        }
        _ => Link::Connected {
            daemon_version: "unknown".to_owned(),
            same_version: false,
            same_build: true,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_doubles_from_a_quarter_second_to_five() {
        let waits: Vec<u128> = (1..=8).map(|a| backoff(a).as_millis()).collect();
        assert_eq!(waits, vec![250, 500, 1000, 2000, 4000, 5000, 5000, 5000]);
        assert_eq!(backoff(u32::MAX), MAX_BACKOFF);
    }

    #[test]
    fn an_old_daemon_refusing_shutdown_is_explained() {
        let message = explain_shutdown_error(
            "malformed request: unknown variant `shutdown`, expected one of `ping`",
        );
        assert!(message.contains("older Kaarrot"), "{message}");
        assert_eq!(explain_shutdown_error("daemon connection closed"), "daemon connection closed");
    }

    #[test]
    fn the_window_reads_the_build_flag_beside_the_version() {
        let link = Link::Connected {
            daemon_version: "0.1.0".to_owned(),
            same_version: true,
            same_build: false,
        };
        assert_eq!(
            serde_json::to_value(&link).ok(),
            Some(serde_json::json!({
                "state": "connected",
                "daemon_version": "0.1.0",
                "same_version": true,
                "same_build": false,
            }))
        );
    }
}
