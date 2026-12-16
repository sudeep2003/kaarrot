use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use anyhow::{anyhow, Result};
use async_trait::async_trait;
use chrono::Utc;
use tokio::sync::Mutex;

use super::ServiceStatus;
use kaarrot_core::{LogLevel, LogLine};
use kaarrot_ipc::Event;
use kaarrot_platform::ctx::Ctx;

const DISPLAY_NAME: &str = "Mail";

const SERVICE_NAME: &str = "mailpit";

pub const DEFAULT_PORT: u16 = 1025;

#[async_trait]
pub trait MailSink: Send + Sync + 'static {
    async fn start(&self) -> Result<()>;

    async fn stop(&self) -> Result<()>;

    async fn is_listening(&self) -> bool;
}

pub struct MailpitManager {
    sink: Mutex<Option<Arc<dyn MailSink>>>,
    started_at: Mutex<Option<Instant>>,
}

impl Default for MailpitManager {
    fn default() -> Self {
        Self::new()
    }
}

impl MailpitManager {
    #[must_use]
    pub fn new() -> Self {
        Self {
            sink: Mutex::new(None),
            started_at: Mutex::new(None),
        }
    }

    pub async fn attach(&self, sink: Arc<dyn MailSink>) {
        *self.sink.lock().await = Some(sink);
    }

    pub async fn set_install_root(&self, path: PathBuf) {
        tracing::debug!(
            path = %path.display(),
            "ignoring an install root for mail capture — it is built into the daemon"
        );
    }

    pub async fn is_installed(&self) -> bool {
        self.sink.lock().await.is_some()
    }

    async fn sink(&self) -> Option<Arc<dyn MailSink>> {
        self.sink.lock().await.clone()
    }

    pub async fn start(&self, ctx: &Ctx) -> Result<ServiceStatus> {
        let sink = self
            .sink()
            .await
            .ok_or_else(|| anyhow!("Mail capture is unavailable — the daemon has no mail sink"))?;

        if sink.is_listening().await {
            return self.status().await;
        }

        sink.start().await.map_err(|e| {
            anyhow!(
                "Could not start mail capture on 127.0.0.1:{DEFAULT_PORT}: {e}. \
                 Another process may hold that port — free it and start again."
            )
        })?;

        *self.started_at.lock().await = Some(Instant::now());
        log(ctx, format!("mail capture listening on 127.0.0.1:{DEFAULT_PORT}"));
        self.status().await
    }

    pub async fn stop(&self) -> Result<ServiceStatus> {
        if let Some(sink) = self.sink().await {
            sink.stop().await?;
        }
        *self.started_at.lock().await = None;
        Ok(ServiceStatus::stopped(SERVICE_NAME, DISPLAY_NAME, DEFAULT_PORT))
    }

    pub async fn status(&self) -> Result<ServiceStatus> {
        let listening = match self.sink().await {
            Some(sink) => sink.is_listening().await,
            None => false,
        };
        if !listening {
            return Ok(ServiceStatus::stopped(SERVICE_NAME, DISPLAY_NAME, DEFAULT_PORT));
        }

        Ok(ServiceStatus {
            name: SERVICE_NAME.into(),
            display_name: DISPLAY_NAME.into(),
            running: true,
            port: Some(DEFAULT_PORT),
            pid: None,
            memory_mb: None,
            uptime_secs: self.started_at.lock().await.map(|t| t.elapsed().as_secs()),
            version: None,
            conflict: false,
        })
    }
}

fn log(ctx: &Ctx, message: String) {
    ctx.emit(Event::ServiceLog(LogLine {
        service: SERVICE_NAME.into(),
        level: LogLevel::Info,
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
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    #[test]
    fn php_mail_is_pointed_at_this_port() {
        assert_eq!(kaarrot_vhost::php::MAIL_CAPTURE_PORT, DEFAULT_PORT);
    }

    #[derive(Default)]
    struct FakeSink {
        listening: AtomicBool,
        starts: AtomicU32,
        stops: AtomicU32,
        fail_start: bool,
    }

    #[async_trait]
    impl MailSink for FakeSink {
        async fn start(&self) -> Result<()> {
            self.starts.fetch_add(1, Ordering::SeqCst);
            if self.fail_start {
                return Err(anyhow!("port busy"));
            }
            self.listening.store(true, Ordering::SeqCst);
            Ok(())
        }
        async fn stop(&self) -> Result<()> {
            self.stops.fetch_add(1, Ordering::SeqCst);
            self.listening.store(false, Ordering::SeqCst);
            Ok(())
        }
        async fn is_listening(&self) -> bool {
            self.listening.load(Ordering::SeqCst)
        }
    }

    fn ctx() -> Ctx {
        Ctx::with_dirs(
            std::env::temp_dir(),
            None,
            Arc::new(kaarrot_platform::ctx::NullSink),
        )
    }

    #[tokio::test]
    async fn an_unattached_manager_is_not_installed_and_cannot_start() {
        let m = MailpitManager::new();
        assert!(!m.is_installed().await);
        assert!(!m.status().await.unwrap().running);
        assert!(m.start(&ctx()).await.is_err());
    }

    #[tokio::test]
    async fn attaching_makes_it_installed_but_not_yet_running() {
        let m = MailpitManager::new();
        m.attach(Arc::new(FakeSink::default())).await;
        assert!(m.is_installed().await, "a wired sink is what 'installed' means now");

        let status = m.status().await.unwrap();
        assert!(!status.running);
        assert_eq!(status.name, "mailpit", "the wire id must not drift");
        assert_eq!(status.port, Some(1025));
    }

    #[tokio::test]
    async fn start_then_stop_drives_the_sink_and_reports_it() {
        let sink = Arc::new(FakeSink::default());
        let m = MailpitManager::new();
        m.attach(sink.clone()).await;

        let started = m.start(&ctx()).await.unwrap();
        assert!(started.running);
        assert_eq!(started.port, Some(1025));
        assert!(started.pid.is_none());
        assert!(started.uptime_secs.is_some());

        let stopped = m.stop().await.unwrap();
        assert!(!stopped.running);
        assert_eq!(sink.starts.load(Ordering::SeqCst), 1);
        assert_eq!(sink.stops.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn starting_an_already_listening_sink_does_not_rebind() {
        let sink = Arc::new(FakeSink::default());
        let m = MailpitManager::new();
        m.attach(sink.clone()).await;

        m.start(&ctx()).await.unwrap();
        let again = m.start(&ctx()).await.unwrap();

        assert!(again.running);
        assert_eq!(sink.starts.load(Ordering::SeqCst), 1, "must not bind twice");
    }

    #[tokio::test]
    async fn stopping_a_stopped_sink_is_not_an_error() {
        let m = MailpitManager::new();
        m.attach(Arc::new(FakeSink::default())).await;
        assert!(!m.stop().await.unwrap().running);
        assert!(!MailpitManager::new().stop().await.unwrap().running);
    }

    #[tokio::test]
    async fn a_failed_bind_surfaces_as_a_start_error_naming_the_port() {
        let m = MailpitManager::new();
        m.attach(Arc::new(FakeSink {
            fail_start: true,
            ..FakeSink::default()
        }))
        .await;

        let err = m.start(&ctx()).await.unwrap_err().to_string();
        assert!(err.contains("1025"), "the message must name the port: {err}");
        assert!(!m.status().await.unwrap().running);
    }

    #[tokio::test]
    async fn an_install_root_is_accepted_and_ignored() {
        let m = MailpitManager::new();
        m.set_install_root(PathBuf::from("C:\\nowhere")).await;
        assert!(!m.is_installed().await);
    }
}
