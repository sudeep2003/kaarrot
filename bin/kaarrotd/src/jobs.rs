use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use tokio::sync::{mpsc, watch, Mutex};
use tokio::task::JoinHandle;

use kaarrot_ipc::rpc::{JobId, JobProgress, JobState};
use kaarrot_ipc::Event;
use kaarrot_platform::ctx::{Ctx, EventSink};

const LOG_CAP: usize = 5_000;

const TERMINAL_CAP: usize = 64;

const DRAIN_BUDGET: Duration = Duration::from_secs(5);

struct Job {
    state: JobState,
    phase: String,
    log: Vec<String>,
    dropped: u64,
    error: Option<String>,
    cancel: watch::Sender<bool>,
}

impl Job {
    fn is_terminal(&self) -> bool {
        self.state.is_terminal()
    }
}

#[derive(Default)]
pub struct JobRegistry {
    inner: Mutex<HashMap<JobId, Job>>,
    next: AtomicU64,
}

impl JobRegistry {
    pub async fn create(&self) -> (JobId, watch::Receiver<bool>) {
        let id = format!("job-{}", self.next.fetch_add(1, Ordering::Relaxed));
        let (tx, rx) = watch::channel(false);
        let mut map = self.inner.lock().await;
        prune_terminal(&mut map);
        map.insert(
            id.clone(),
            Job {
                state: JobState::Running,
                phase: "Starting".to_owned(),
                log: Vec::new(),
                dropped: 0,
                error: None,
                cancel: tx,
            },
        );
        (id, rx)
    }

    pub async fn push_log(&self, id: &str, line: String) {
        let line = kaarrot_services::pure::ansi::strip(&line);
        if line.is_empty() {
            return;
        }
        let mut map = self.inner.lock().await;
        if let Some(job) = map.get_mut(id) {
            job.log.push(line);
            if job.log.len() > LOG_CAP {
                let over = job.log.len() - LOG_CAP;
                job.log.drain(0..over);
                job.dropped += over as u64;
            }
        }
    }

    pub async fn set_phase(&self, id: &str, phase: impl Into<String>) {
        let mut map = self.inner.lock().await;
        if let Some(job) = map.get_mut(id) {
            job.phase = phase.into();
        }
    }

    pub async fn finish(&self, id: &str, state: JobState, error: Option<String>) {
        let mut map = self.inner.lock().await;
        if let Some(job) = map.get_mut(id) {
            job.state = state;
            job.error = error;
        }
    }

    pub async fn poll(&self, id: &str, cursor: u64) -> Option<JobProgress> {
        let map = self.inner.lock().await;
        let job = map.get(id)?;
        let total = job.dropped + job.log.len() as u64;
        let start = (cursor.saturating_sub(job.dropped) as usize).min(job.log.len());
        Some(JobProgress {
            job_id: id.to_owned(),
            state: job.state,
            phase: job.phase.clone(),
            log: job.log.get(start..).unwrap_or(&[]).to_vec(),
            next_cursor: total,
            error: job.error.clone(),
        })
    }

    pub async fn cancel(&self, id: &str) -> bool {
        let map = self.inner.lock().await;
        let Some(job) = map.get(id) else {
            return false;
        };
        let _ = job.cancel.send(true);
        true
    }
}

fn prune_terminal(map: &mut HashMap<JobId, Job>) {
    let terminal = map.values().filter(|j| j.is_terminal()).count();
    if terminal <= TERMINAL_CAP {
        return;
    }
    let mut victims: Vec<JobId> = map
        .iter()
        .filter(|(_, j)| j.is_terminal())
        .map(|(id, _)| id.clone())
        .collect();
    victims.sort_by_key(|id| id_suffix(id));
    for id in victims.into_iter().take(terminal - TERMINAL_CAP) {
        map.remove(&id);
    }
}

fn id_suffix(id: &str) -> u64 {
    id.rsplit('-')
        .next()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0)
}

pub fn registry() -> &'static Arc<JobRegistry> {
    static REGISTRY: OnceLock<Arc<JobRegistry>> = OnceLock::new();
    REGISTRY.get_or_init(|| Arc::new(JobRegistry::default()))
}

pub async fn poll_job(job_id: JobId, cursor: u64) -> Result<JobProgress, String> {
    registry()
        .poll(&job_id, cursor)
        .await
        .ok_or_else(|| format!("unknown job {job_id}"))
}

pub async fn cancel_job(job_id: JobId) -> Result<(), String> {
    if registry().cancel(&job_id).await {
        Ok(())
    } else {
        Err(format!("unknown job {job_id}"))
    }
}

pub async fn cancelled(rx: &mut watch::Receiver<bool>) {
    if *rx.borrow() {
        return;
    }
    while rx.changed().await.is_ok() {
        if *rx.borrow() {
            return;
        }
    }
    std::future::pending::<()>().await
}

enum Update {
    Log(String),
    Phase(String),
}

struct JobSink {
    forward_to: Ctx,
    tx: mpsc::UnboundedSender<Update>,
}

impl EventSink for JobSink {
    fn emit(&self, event: Event) {
        match &event {
            Event::BinaryDownload(p) => {
                let phase = if p.total_bytes > 0 {
                    format!("Downloading {} ({}%)", p.name, p.progress_pct)
                } else {
                    format!("Downloading {}", p.name)
                };
                let line = if p.total_bytes > 0 {
                    format!(
                        "{}: {}% ({} / {} bytes)",
                        p.name, p.progress_pct, p.downloaded_bytes, p.total_bytes
                    )
                } else {
                    format!("{}: {} bytes", p.name, p.downloaded_bytes)
                };
                let _ = self.tx.send(Update::Phase(phase));
                let _ = self.tx.send(Update::Log(line));
            }
            Event::BinaryInstalled(b) => {
                let _ = self
                    .tx
                    .send(Update::Log(format!("Installed {} {}", b.name, b.version)));
            }
            Event::AppInstall(p) => {
                let _ = self.tx.send(Update::Phase(p.message.clone()));
                let _ = self
                    .tx
                    .send(Update::Log(format!("[{}%] {}", p.progress_pct, p.message)));
            }
            Event::PhpSwitched(p) => {
                let _ = self
                    .tx
                    .send(Update::Log(format!("PHP switched to {}", p.version)));
            }
            _ => {}
        }
        self.forward_to.emit(event);
    }
}

pub struct JobScope {
    id: JobId,
    registry: Arc<JobRegistry>,
    tx: mpsc::UnboundedSender<Update>,
    pump: JoinHandle<()>,
}

impl JobScope {
    pub async fn start(registry: Arc<JobRegistry>) -> (Self, watch::Receiver<bool>) {
        let (id, cancel) = registry.create().await;
        let (tx, mut rx) = mpsc::unbounded_channel::<Update>();
        let pump = tokio::spawn({
            let registry = registry.clone();
            let id = id.clone();
            async move {
                while let Some(update) = rx.recv().await {
                    match update {
                        Update::Log(line) => registry.push_log(&id, line).await,
                        Update::Phase(phase) => registry.set_phase(&id, phase).await,
                    }
                }
            }
        });
        (
            Self {
                id,
                registry,
                tx,
                pump,
            },
            cancel,
        )
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn ctx(&self, base: &Ctx) -> Ctx {
        Ctx::with_dirs(
            base.app_data_dir().unwrap_or_default(),
            base.home_dir().ok(),
            Arc::new(JobSink {
                forward_to: base.clone(),
                tx: self.tx.clone(),
            }),
        )
    }

    pub fn log(&self, line: impl Into<String>) {
        let _ = self.tx.send(Update::Log(line.into()));
    }

    pub fn phase(&self, phase: impl Into<String>) {
        let _ = self.tx.send(Update::Phase(phase.into()));
    }

    pub async fn finish(self, state: JobState, error: Option<String>) {
        let JobScope {
            id,
            registry,
            tx,
            pump,
        } = self;
        drop(tx);
        if tokio::time::timeout(DRAIN_BUDGET, pump).await.is_err() {
            tracing::warn!("job {id}: log pump did not drain within the budget");
        }
        registry.finish(&id, state, error).await;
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

    fn progress(p: &JobProgress) -> (JobState, &[String], u64, Option<&str>) {
        (p.state, p.log.as_slice(), p.next_cursor, p.error.as_deref())
    }

    #[tokio::test]
    async fn push_log_strips_ansi_escapes() {
        let reg = JobRegistry::default();
        let (id, _cancel) = reg.create().await;

        reg.push_log(&id, "\x1b[36mCreating application...\x1b[39m".into())
            .await;

        let r = reg.poll(&id, 0).await.unwrap();
        let (_, log, _, _) = progress(&r);
        assert_eq!(log, ["Creating application..."]);
    }

    #[tokio::test]
    async fn push_log_drops_lines_that_are_ansi_only() {
        let reg = JobRegistry::default();
        let (id, _cancel) = reg.create().await;

        reg.push_log(&id, "\x1b[?25l".into()).await;
        reg.push_log(&id, "visible".into()).await;

        let r = reg.poll(&id, 0).await.unwrap();
        let (_, log, next, _) = progress(&r);
        assert_eq!(log, ["visible"]);
        assert_eq!(next, 1);
    }

    #[tokio::test]
    async fn cursor_slicing_returns_only_newer_lines() {
        let reg = JobRegistry::default();
        let (id, _cancel) = reg.create().await;

        reg.push_log(&id, "a".into()).await;
        reg.push_log(&id, "b".into()).await;

        let r = reg.poll(&id, 0).await.unwrap();
        let (state, log, next, err) = progress(&r);
        assert_eq!(state, JobState::Running);
        assert_eq!(log, ["a", "b"]);
        assert_eq!(next, 2);
        assert_eq!(err, None);

        let r = reg.poll(&id, 2).await.unwrap();
        let (_, log, next, _) = progress(&r);
        assert!(log.is_empty());
        assert_eq!(next, 2);

        reg.push_log(&id, "c".into()).await;
        let r = reg.poll(&id, 2).await.unwrap();
        let (_, log, next, _) = progress(&r);
        assert_eq!(log, ["c"]);
        assert_eq!(next, 3);
    }

    #[tokio::test]
    async fn eviction_advances_dropped_and_cursor_stays_consistent() {
        let reg = JobRegistry::default();
        let (id, _cancel) = reg.create().await;
        for i in 0..(LOG_CAP + 10) {
            reg.push_log(&id, format!("line{i}")).await;
        }
        let r = reg.poll(&id, 0).await.unwrap();
        let (_, log, next, _) = progress(&r);
        assert_eq!(next, (LOG_CAP + 10) as u64);
        assert_eq!(log.len(), LOG_CAP);
        assert_eq!(log[0], "line10");
    }

    #[tokio::test]
    async fn finish_sets_terminal_state_and_error() {
        let reg = JobRegistry::default();
        let (id, _cancel) = reg.create().await;
        reg.finish(&id, JobState::Failed, Some("boom".into())).await;
        let r = reg.poll(&id, 0).await.unwrap();
        let (state, _, _, err) = progress(&r);
        assert_eq!(state, JobState::Failed);
        assert_eq!(err, Some("boom"));
    }

    #[tokio::test]
    async fn cancel_signals_receiver_then_reports_unknown_ids() {
        let reg = JobRegistry::default();
        let (id, mut cancel) = reg.create().await;
        assert!(reg.cancel(&id).await);
        assert!(cancel.has_changed().unwrap());
        assert!(*cancel.borrow_and_update());

        assert!(!reg.cancel("job-999").await);
        assert!(reg.poll("job-999", 0).await.is_none());
    }

    #[tokio::test]
    async fn a_cursor_behind_retention_is_clamped_not_wrapped() {
        let reg = JobRegistry::default();
        let (id, _cancel) = reg.create().await;
        for i in 0..(LOG_CAP + 100) {
            reg.push_log(&id, format!("line{i}")).await;
        }
        let r = reg.poll(&id, 5).await.unwrap();
        assert_eq!(r.log.len(), LOG_CAP);
        assert_eq!(r.log[0], "line100");
        assert_eq!(r.next_cursor, (LOG_CAP + 100) as u64);
    }

    #[tokio::test]
    async fn terminal_jobs_are_pruned_but_running_ones_survive() {
        let reg = JobRegistry::default();
        let (running, _cancel) = reg.create().await;
        let mut finished = Vec::new();
        for _ in 0..(TERMINAL_CAP + 5) {
            let (id, _c) = reg.create().await;
            reg.finish(&id, JobState::Succeeded, None).await;
            finished.push(id);
        }
        let (_trigger, _c) = reg.create().await;

        assert!(reg.poll(&running, 0).await.is_some(), "running job pruned");
        let survivors = futures_count(&reg, &finished).await;
        assert_eq!(survivors, TERMINAL_CAP);
        assert!(reg.poll(&finished[0], 0).await.is_none());
        assert!(reg.poll(&finished[finished.len() - 1], 0).await.is_some());
    }

    async fn futures_count(reg: &JobRegistry, ids: &[String]) -> usize {
        let mut n = 0;
        for id in ids {
            if reg.poll(id, 0).await.is_some() {
                n += 1;
            }
        }
        n
    }

    #[test]
    fn id_suffix_orders_by_number_not_string() {
        assert_eq!(id_suffix("job-2"), 2);
        assert_eq!(id_suffix("job-10"), 10);
        assert_eq!(id_suffix("nonsense"), 0);
    }

    #[tokio::test]
    async fn cancelled_resolves_only_after_cancel_is_requested() {
        let reg = Arc::new(JobRegistry::default());
        let (id, mut rx) = reg.create().await;

        let worker = tokio::spawn({
            let reg = reg.clone();
            let id = id.clone();
            async move {
                tokio::select! {
                    () = cancelled(&mut rx) => {
                        reg.finish(&id, JobState::Cancelled, None).await;
                        "cancelled"
                    }
                    () = tokio::time::sleep(Duration::from_secs(30)) => "finished",
                }
            }
        });

        assert_eq!(reg.poll(&id, 0).await.unwrap().state, JobState::Running);
        assert!(reg.cancel(&id).await);
        assert_eq!(worker.await.unwrap(), "cancelled");
        assert_eq!(reg.poll(&id, 0).await.unwrap().state, JobState::Cancelled);
    }

    #[tokio::test]
    async fn cancelled_returns_immediately_if_already_set() {
        let reg = JobRegistry::default();
        let (id, mut rx) = reg.create().await;
        assert!(reg.cancel(&id).await);
        tokio::time::timeout(Duration::from_secs(5), cancelled(&mut rx))
            .await
            .expect("cancelled() should return at once when the flag is already set");
    }

    #[tokio::test]
    async fn scope_mirrors_events_and_forwards_them() {
        use kaarrot_core::InstallProgress;
        use std::sync::Mutex as StdMutex;

        #[derive(Default)]
        struct Recorder(StdMutex<Vec<String>>);
        impl EventSink for Recorder {
            fn emit(&self, event: Event) {
                if let Ok(mut v) = self.0.lock() {
                    v.push(event.tauri_name().to_owned());
                }
            }
        }

        let recorder = Arc::new(Recorder::default());
        let base = Ctx::with_dirs(std::env::temp_dir(), None, recorder.clone());

        let reg = Arc::new(JobRegistry::default());
        let (scope, _cancel) = JobScope::start(reg.clone()).await;
        let id = scope.id().to_owned();
        {
            let job_ctx = scope.ctx(&base);
            scope.phase("Downloading");
            job_ctx.emit(Event::BinaryDownload(InstallProgress {
                name: "mkcert".into(),
                progress_pct: 42,
                downloaded_bytes: 420,
                total_bytes: 1000,
            }));
        }
        scope.finish(JobState::Succeeded, None).await;

        let p = reg.poll(&id, 0).await.unwrap();
        assert_eq!(p.state, JobState::Succeeded);
        assert_eq!(p.phase, "Downloading mkcert (42%)");
        assert_eq!(p.log, ["mkcert: 42% (420 / 1000 bytes)"]);
        assert_eq!(recorder.0.lock().unwrap().as_slice(), ["binary:download"]);
    }
}
