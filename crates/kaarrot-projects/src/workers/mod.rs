pub mod pure;
pub(crate) mod store;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command as StdCommand, Stdio};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use sqlx::{Row, SqlitePool};
use tokio::sync::watch;
use tokio::task::JoinHandle;

use kaarrot_core::{LogLevel, LogLine, WorkerInfo, WorkerKind, WorkerState};
use kaarrot_ipc::Event;
use kaarrot_platform::ctx::Ctx;
use kaarrot_platform::process_tree::ProcessTree;
use kaarrot_services::logging;
use kaarrot_services::supervise::supervisor::{
    transition, Action, Elapsed, Event as FsmEvent, KillSignal, PoolState, StopProtocol,
    SupervisorPolicy,
};
use kaarrot_services::supervise::{
    ChildHandle, Clock, ExitReason, ProcessSpawner, SystemClock, TokioProcessSpawner,
};

use pure::ProjectProbe;
use store::Saved;

const STOP_SLACK: Duration = Duration::from_secs(2);

#[derive(Debug, Clone)]
pub struct LaunchSpec {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(OsString, OsString)>,
    pub log: PathBuf,
}

#[derive(Debug, Clone, Default)]
struct Runtime {
    state: WorkerState,
    pid: Option<u32>,
    spawned_at: Option<Instant>,
    restarts: u32,
    last_error: Option<String>,
    enabled: bool,
    extra_args: String,
    command: String,
}

struct Live {
    runtime: Arc<StdMutex<Runtime>>,
    stop: watch::Sender<bool>,
    task: JoinHandle<()>,
}

type Key = (String, WorkerKind);

pub struct Workers<S: ProcessSpawner = TokioProcessSpawner, C: Clock = SystemClock> {
    spawner: Arc<S>,
    clock: Arc<C>,
    policy: SupervisorPolicy,
    settle: Duration,
    php_has_pcntl: bool,
    live: StdMutex<BTreeMap<Key, Live>>,
    start_errors: StdMutex<BTreeMap<Key, String>>,
    ops: tokio::sync::Mutex<()>,
}

impl Workers {
    #[must_use]
    pub fn new() -> Self {
        Self::with(
            TokioProcessSpawner,
            SystemClock,
            SupervisorPolicy::worker(),
            pure::SETTLE,
        )
    }
}

impl Default for Workers {
    fn default() -> Self {
        Self::new()
    }
}

fn lock<T>(m: &StdMutex<T>) -> std::sync::MutexGuard<'_, T> {
    match m.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

struct ProjectRow {
    app_type: String,
    root_path: PathBuf,
}

async fn project_row(db: &SqlitePool, project_id: &str) -> Result<ProjectRow, String> {
    let row = sqlx::query("SELECT app_type, root_path FROM projects WHERE id = ?")
        .bind(project_id)
        .fetch_optional(db)
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("No project with id {project_id}"))?;
    Ok(ProjectRow {
        app_type: row.get("app_type"),
        root_path: PathBuf::from(row.get::<String, _>("root_path")),
    })
}

async fn laravel_project(db: &SqlitePool, project_id: &str) -> Result<ProjectRow, String> {
    if !pure::is_safe_id(project_id) {
        return Err(format!("`{project_id}` is not a project id"));
    }
    let row = project_row(db, project_id).await?;
    if !pure::is_laravel(&row.app_type) {
        return Err(
            "background workers are for Laravel projects — this project is not one".to_owned(),
        );
    }
    Ok(row)
}

async fn probe(root: &Path, pcntl: bool) -> ProjectProbe {
    let is_file = |p: PathBuf| async move {
        tokio::fs::metadata(&p).await.map(|m| m.is_file()).unwrap_or(false)
    };
    let mut entries = Vec::new();
    if let Ok(mut dir) = tokio::fs::read_dir(root.join("vendor").join("laravel")).await {
        while let Ok(Some(entry)) = dir.next_entry().await {
            if entry.file_type().await.is_ok_and(|t| t.is_dir()) {
                entries.push(entry.file_name().to_string_lossy().into_owned());
            }
        }
    }
    ProjectProbe {
        artisan: is_file(root.join("artisan")).await,
        vendor: is_file(root.join("vendor").join("autoload.php")).await,
        horizon: pure::horizon_in_listing(&entries),
        pcntl,
    }
}

fn saved_for(saved: &BTreeMap<WorkerKind, Saved>, kind: WorkerKind) -> Saved {
    saved.get(&kind).cloned().unwrap_or_default()
}

fn info_from(
    project_id: &str,
    kind: WorkerKind,
    saved: &Saved,
    runtime: Option<&Runtime>,
    now: Instant,
    blocked: Option<String>,
    start_error: Option<String>,
) -> WorkerInfo {
    let extra = pure::parse_extra_args(&saved.extra_args).unwrap_or_default();
    let command = pure::display_command(kind, &extra);
    match runtime {
        Some(rt) => WorkerInfo {
            project_id: project_id.to_owned(),
            kind,
            enabled: saved.enabled,
            extra_args: saved.extra_args.clone(),
            state: rt.state,
            pid: rt.pid,
            uptime_secs: uptime(rt, now),
            restarts: rt.restarts,
            last_error: rt.last_error.clone(),
            command: rt.command.clone(),
            blocked,
        },
        None => WorkerInfo {
            project_id: project_id.to_owned(),
            kind,
            enabled: saved.enabled,
            extra_args: saved.extra_args.clone(),
            state: if start_error.is_some() {
                WorkerState::Failed
            } else {
                WorkerState::Stopped
            },
            pid: None,
            uptime_secs: None,
            restarts: 0,
            last_error: start_error,
            command,
            blocked,
        },
    }
}

fn uptime(rt: &Runtime, now: Instant) -> Option<u64> {
    if rt.state != WorkerState::Running {
        return None;
    }
    rt.spawned_at
        .map(|since| now.saturating_duration_since(since).as_secs())
}

fn info_from_runtime(project_id: &str, kind: WorkerKind, rt: &Runtime, now: Instant) -> WorkerInfo {
    WorkerInfo {
        project_id: project_id.to_owned(),
        kind,
        enabled: rt.enabled,
        extra_args: rt.extra_args.clone(),
        state: rt.state,
        pid: rt.pid,
        uptime_secs: uptime(rt, now),
        restarts: rt.restarts,
        last_error: rt.last_error.clone(),
        command: rt.command.clone(),
        blocked: None,
    }
}

impl<S: ProcessSpawner, C: Clock> Workers<S, C> {
    pub fn with(spawner: S, clock: C, policy: SupervisorPolicy, settle: Duration) -> Self {
        Self {
            spawner: Arc::new(spawner),
            clock: Arc::new(clock),
            policy,
            settle,
            php_has_pcntl: pure::PHP_HAS_PCNTL,
            live: StdMutex::new(BTreeMap::new()),
            start_errors: StdMutex::new(BTreeMap::new()),
            ops: tokio::sync::Mutex::new(()),
        }
    }

    pub async fn list(&self, db: &SqlitePool, project_id: &str) -> Result<Vec<WorkerInfo>, String> {
        let project = laravel_project(db, project_id).await?;
        let saved = store::load(db, project_id).await?;
        let probe = probe(&project.root_path, self.php_has_pcntl).await;
        Ok(self.assemble(project_id, &saved, probe))
    }

    fn assemble(
        &self,
        project_id: &str,
        saved: &BTreeMap<WorkerKind, Saved>,
        probe: ProjectProbe,
    ) -> Vec<WorkerInfo> {
        let horizon_enabled = saved_for(saved, WorkerKind::Horizon).enabled;
        let now = self.clock.now();
        let live = lock(&self.live);
        let errors = lock(&self.start_errors);
        WorkerKind::ALL
            .iter()
            .map(|&kind| {
                let key = (project_id.to_owned(), kind);
                let runtime = live.get(&key).map(|l| lock(&l.runtime).clone());
                info_from(
                    project_id,
                    kind,
                    &saved_for(saved, kind),
                    runtime.as_ref(),
                    now,
                    pure::blocked_reason(kind, probe, horizon_enabled),
                    errors.get(&key).cloned(),
                )
            })
            .collect()
    }

    async fn one(&self, db: &SqlitePool, project_id: &str, kind: WorkerKind) -> Result<WorkerInfo, String> {
        self.list(db, project_id)
            .await?
            .into_iter()
            .find(|w| w.kind == kind)
            .ok_or_else(|| format!("no {} worker", kind.as_str()))
    }

    pub async fn tail(
        &self,
        ctx: &Ctx,
        project_id: &str,
        kind: WorkerKind,
        lines: u32,
    ) -> Result<Vec<LogLine>, String> {
        if !pure::is_safe_id(project_id) {
            return Err(format!("`{project_id}` is not a project id"));
        }
        let path = logging::worker_log_path(ctx, project_id, kind.as_str()).map_err(|e| e.to_string())?;
        let count = usize::try_from(lines.clamp(1, 2000)).unwrap_or(2000);
        Ok(logging::tail_persisted(&path, kind.as_str(), count).await)
    }

    #[must_use]
    pub fn live_kinds(&self, project_id: &str) -> Vec<WorkerKind> {
        lock(&self.live)
            .keys()
            .filter(|(p, _)| p == project_id)
            .map(|(_, k)| *k)
            .collect()
    }

    pub async fn set_enabled(
        &self,
        ctx: &Ctx,
        db: &SqlitePool,
        project_id: &str,
        kind: WorkerKind,
        enabled: bool,
    ) -> Result<Vec<WorkerInfo>, String> {
        let op = self.ops.lock().await;
        let project = laravel_project(db, project_id).await?;
        if enabled {
            let saved = store::load(db, project_id).await?;
            let horizon_on = saved_for(&saved, WorkerKind::Horizon).enabled;
            let probe = probe(&project.root_path, self.php_has_pcntl).await;
            if let Some(reason) = pure::blocked_reason(kind, probe, horizon_on) {
                return Err(reason);
            }
            if !self.is_live(project_id, kind) {
                self.start_locked(ctx, db, project_id, kind, true).await?;
            }
            store::save_enabled(db, project_id, kind, true).await?;
            self.set_live_enabled(project_id, kind, true);
            if kind == WorkerKind::Horizon {
                self.stop_locked(project_id, WorkerKind::Queue).await;
                store::save_enabled(db, project_id, WorkerKind::Queue, false).await?;
            }
        } else {
            store::save_enabled(db, project_id, kind, false).await?;
            self.stop_locked(project_id, kind).await;
            lock(&self.start_errors).remove(&(project_id.to_owned(), kind));
        }
        drop(op);
        let list = self.list(db, project_id).await?;
        for w in &list {
            ctx.emit(Event::WorkerChanged(w.clone()));
        }
        Ok(list)
    }

    pub async fn set_extra_args(
        &self,
        ctx: &Ctx,
        db: &SqlitePool,
        project_id: &str,
        kind: WorkerKind,
        extra_args: &str,
    ) -> Result<WorkerInfo, String> {
        let op = self.ops.lock().await;
        laravel_project(db, project_id).await?;
        let normalized = extra_args.trim();
        pure::parse_extra_args(normalized)?;
        store::save_extra_args(db, project_id, kind, normalized).await?;
        if self.is_live(project_id, kind) {
            let enabled = self.live_enabled(project_id, kind);
            self.stop_locked(project_id, kind).await;
            self.start_locked(ctx, db, project_id, kind, enabled).await?;
        }
        drop(op);
        let info = self.one(db, project_id, kind).await?;
        ctx.emit(Event::WorkerChanged(info.clone()));
        Ok(info)
    }

    pub async fn start(
        &self,
        ctx: &Ctx,
        db: &SqlitePool,
        project_id: &str,
        kind: WorkerKind,
    ) -> Result<WorkerInfo, String> {
        let op = self.ops.lock().await;
        let project = laravel_project(db, project_id).await?;
        let saved = store::load(db, project_id).await?;
        let probe = probe(&project.root_path, self.php_has_pcntl).await;
        let horizon_on = saved_for(&saved, WorkerKind::Horizon).enabled;
        if let Some(reason) = pure::blocked_reason(kind, probe, horizon_on) {
            return Err(reason);
        }
        if !self.is_live(project_id, kind) {
            let enabled = saved_for(&saved, kind).enabled;
            self.start_locked(ctx, db, project_id, kind, enabled).await?;
        }
        drop(op);
        self.one(db, project_id, kind).await
    }

    pub async fn stop(
        &self,
        ctx: &Ctx,
        db: &SqlitePool,
        project_id: &str,
        kind: WorkerKind,
    ) -> Result<WorkerInfo, String> {
        let op = self.ops.lock().await;
        laravel_project(db, project_id).await?;
        self.stop_locked(project_id, kind).await;
        lock(&self.start_errors).remove(&(project_id.to_owned(), kind));
        drop(op);
        let info = self.one(db, project_id, kind).await?;
        ctx.emit(Event::WorkerChanged(info.clone()));
        Ok(info)
    }

    pub async fn restart(
        &self,
        ctx: &Ctx,
        db: &SqlitePool,
        project_id: &str,
        kind: WorkerKind,
    ) -> Result<WorkerInfo, String> {
        {
            let _op = self.ops.lock().await;
            laravel_project(db, project_id).await?;
            self.stop_locked(project_id, kind).await;
        }
        self.start(ctx, db, project_id, kind).await
    }

    pub async fn start_enabled(&self, ctx: &Ctx, db: &SqlitePool) {
        let wanted = match store::enabled_everywhere(db).await {
            Ok(w) => w,
            Err(e) => {
                tracing::warn!("could not read the enabled workers: {e}");
                return;
            }
        };
        for (project_id, kind) in wanted {
            match self.start(ctx, db, &project_id, kind).await {
                Ok(_) => tracing::info!("started the {} worker of project {project_id}", kind.as_str()),
                Err(e) => self.record_start_failure(ctx, db, &project_id, kind, &e).await,
            }
        }
    }

    pub async fn stop_project(&self, project_id: &str) -> Vec<WorkerKind> {
        let _op = self.ops.lock().await;
        let kinds = self.live_kinds(project_id);
        for kind in &kinds {
            self.stop_locked(project_id, *kind).await;
        }
        lock(&self.start_errors).retain(|(p, _), _| p != project_id);
        kinds
    }

    pub async fn resume(&self, ctx: &Ctx, db: &SqlitePool, project_id: &str, kinds: &[WorkerKind]) {
        for kind in kinds {
            if let Err(e) = self.start(ctx, db, project_id, *kind).await {
                self.record_start_failure(ctx, db, project_id, *kind, &e).await;
            }
        }
    }

    pub async fn restart_project(&self, ctx: &Ctx, db: &SqlitePool, project_id: &str) {
        let mut kinds = self.live_kinds(project_id);
        if let Ok(saved) = store::load(db, project_id).await {
            for (kind, s) in saved {
                if s.enabled && !kinds.contains(&kind) {
                    kinds.push(kind);
                }
            }
        }
        for kind in kinds {
            if let Err(e) = self.restart(ctx, db, project_id, kind).await {
                self.record_start_failure(ctx, db, project_id, kind, &e).await;
            }
        }
    }

    pub async fn shutdown(&self) {
        let _op = self.ops.lock().await;
        let keys: Vec<Key> = lock(&self.live).keys().cloned().collect();
        for (project_id, kind) in keys {
            self.stop_locked(&project_id, kind).await;
        }
    }

    fn is_live(&self, project_id: &str, kind: WorkerKind) -> bool {
        let key = (project_id.to_owned(), kind);
        let mut live = lock(&self.live);
        let finished = live.get(&key).is_some_and(|l| l.task.is_finished());
        if finished {
            if let Some(dead) = live.remove(&key) {
                let rt = lock(&dead.runtime).clone();
                if let Some(e) = rt.last_error {
                    lock(&self.start_errors).insert(key, e);
                }
            }
            return false;
        }
        live.contains_key(&key)
    }

    fn live_enabled(&self, project_id: &str, kind: WorkerKind) -> bool {
        lock(&self.live)
            .get(&(project_id.to_owned(), kind))
            .is_some_and(|l| lock(&l.runtime).enabled)
    }

    fn set_live_enabled(&self, project_id: &str, kind: WorkerKind, enabled: bool) {
        if let Some(l) = lock(&self.live).get(&(project_id.to_owned(), kind)) {
            lock(&l.runtime).enabled = enabled;
        }
    }

    async fn record_start_failure(
        &self,
        ctx: &Ctx,
        db: &SqlitePool,
        project_id: &str,
        kind: WorkerKind,
        error: &str,
    ) {
        tracing::warn!("the {} worker of project {project_id} did not start: {error}", kind.as_str());
        if !pure::is_safe_id(project_id) {
            return;
        }
        if let Ok(path) = logging::worker_log_path(ctx, project_id, kind.as_str()) {
            logging::append_note(&path, kind.as_str(), LogLevel::Error, &format!("could not start: {error}")).await;
        }
        lock(&self.start_errors).insert((project_id.to_owned(), kind), error.to_owned());
        if let Ok(info) = self.one(db, project_id, kind).await {
            ctx.emit(Event::WorkerChanged(info));
        }
    }

    async fn start_locked(
        &self,
        ctx: &Ctx,
        db: &SqlitePool,
        project_id: &str,
        kind: WorkerKind,
        enabled: bool,
    ) -> Result<(), String> {
        let saved = store::load(db, project_id).await?;
        let extra_text = saved_for(&saved, kind).extra_args;
        let extra = pure::parse_extra_args(&extra_text)?;
        let spec = match resolve_launch(ctx, db, project_id, kind, &extra).await {
            Ok(spec) => spec,
            Err(e) => {
                lock(&self.start_errors).insert((project_id.to_owned(), kind), e.clone());
                return Err(e);
            }
        };
        let config = BeginConfig {
            enabled,
            command: pure::display_command(kind, &extra),
            extra_args: extra_text,
        };
        self.begin(ctx, project_id, kind, spec, config);
        Ok(())
    }

    pub fn begin(
        &self,
        ctx: &Ctx,
        project_id: &str,
        kind: WorkerKind,
        spec: LaunchSpec,
        config: BeginConfig,
    ) -> bool {
        if self.is_live(project_id, kind) {
            return false;
        }
        let key = (project_id.to_owned(), kind);
        lock(&self.start_errors).remove(&key);
        let runtime = Arc::new(StdMutex::new(Runtime {
            state: WorkerState::Starting,
            enabled: config.enabled,
            extra_args: config.extra_args,
            command: config.command,
            ..Runtime::default()
        }));
        let (stop, stop_rx) = watch::channel(false);
        let driver = Driver {
            ctx: ctx.clone(),
            project_id: project_id.to_owned(),
            kind,
            spec,
            spawner: Arc::clone(&self.spawner),
            clock: Arc::clone(&self.clock),
            policy: self.policy,
            settle: self.settle,
            runtime: Arc::clone(&runtime),
            stop: stop_rx,
        };
        let task = tokio::spawn(driver.run());
        lock(&self.live).insert(key, Live { runtime, stop, task });
        true
    }

    async fn stop_locked(&self, project_id: &str, kind: WorkerKind) {
        let removed = lock(&self.live).remove(&(project_id.to_owned(), kind));
        let Some(live) = removed else {
            return;
        };
        let _ = live.stop.send(true);
        let budget = self.policy.stop_grace + STOP_SLACK;
        let mut task = live.task;
        if tokio::time::timeout(budget, &mut task).await.is_err() {
            tracing::warn!(
                "the {} worker of project {project_id} did not stop within {}s",
                kind.as_str(),
                budget.as_secs()
            );
            task.abort();
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct BeginConfig {
    pub enabled: bool,
    pub extra_args: String,
    pub command: String,
}

async fn resolve_launch(
    ctx: &Ctx,
    db: &SqlitePool,
    project_id: &str,
    kind: WorkerKind,
    extra: &[String],
) -> Result<LaunchSpec, String> {
    let args = pure::artisan_args(kind, extra);
    let plan = kaarrot_tooling::run::plan(ctx, db, project_id, "php", &args)
        .await
        .map_err(|e| e.to_string())?;
    let mut env: Vec<(OsString, OsString)> = plan
        .env
        .iter()
        .map(|(k, v)| (OsString::from(k), OsString::from(v)))
        .collect();
    let prefix: Vec<PathBuf> = plan.path_prefix.iter().map(PathBuf::from).collect();
    if let Some(path) = kaarrot_platform::launch::prefixed_path(&prefix, std::env::var_os("PATH")) {
        env.push((OsString::from("PATH"), path));
    }
    let log = logging::worker_log_path(ctx, project_id, kind.as_str()).map_err(|e| e.to_string())?;
    Ok(LaunchSpec {
        program: PathBuf::from(plan.program),
        args: plan.args,
        cwd: PathBuf::from(plan.cwd),
        env,
        log,
    })
}

fn build_command(spec: &LaunchSpec) -> std::io::Result<(StdCommand, std::io::PipeReader)> {
    let (reader, writer) = std::io::pipe()?;
    let writer_err = writer.try_clone()?;
    let mut cmd = StdCommand::new(&spec.program);
    cmd.args(&spec.args)
        .current_dir(&spec.cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::from(writer))
        .stderr(Stdio::from(writer_err));
    for (k, v) in &spec.env {
        cmd.env(k, v);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    Ok((cmd, reader))
}

fn drain_output(reader: std::io::PipeReader, kind: WorkerKind, log: PathBuf) {
    let spawned = std::thread::Builder::new()
        .name(format!("worker-log-{}", kind.as_str()))
        .spawn(move || logging::persist_lines_blocking(reader, kind.as_str(), &log));
    if let Err(e) = spawned {
        tracing::warn!("could not start the {} worker's log thread: {e}", kind.as_str());
    }
}

struct Driver<S: ProcessSpawner, C: Clock> {
    ctx: Ctx,
    project_id: String,
    kind: WorkerKind,
    spec: LaunchSpec,
    spawner: Arc<S>,
    clock: Arc<C>,
    policy: SupervisorPolicy,
    settle: Duration,
    runtime: Arc<StdMutex<Runtime>>,
    stop: watch::Receiver<bool>,
}

async fn stop_requested(stop: &mut watch::Receiver<bool>) {
    let _ = stop.wait_for(|s| *s).await;
}

enum Waited {
    Exited(ExitReason),
    Elapsed,
    Stop,
}

async fn wait_on<Ch: ChildHandle>(
    child: Option<&mut Ch>,
    limit: Option<Duration>,
    stop: &mut watch::Receiver<bool>,
) -> Waited {
    let Some(ch) = child else {
        return Waited::Exited(ExitReason::Unknown);
    };
    let sleep = async {
        match limit {
            Some(d) => tokio::time::sleep(d).await,
            None => std::future::pending::<()>().await,
        }
    };
    tokio::select! {
        exit = ch.wait() => Waited::Exited(exit.unwrap_or(ExitReason::Unknown)),
        () = sleep => Waited::Elapsed,
        () = stop_requested(stop) => Waited::Stop,
    }
}

async fn kill_and_reap<Ch: ChildHandle>(child: &mut Ch, signal: KillSignal, grace: Duration) -> bool {
    let _ = child.kill(signal, StopProtocol::GroupTerm).await;
    tokio::time::timeout(grace, child.wait()).await.is_ok()
}

impl<S: ProcessSpawner, C: Clock> Driver<S, C> {
    async fn run(mut self) {
        let mut state = PoolState::Stopped;
        let mut pending = FsmEvent::EnsureRequested;
        let mut child: Option<S::Child> = None;
        let mut tree: Option<ProcessTree> = None;
        let mut stopping_since = self.clock.now();
        let mut short_runs: u32 = 0;

        loop {
            let (next, action) = transition(state, pending, &self.policy);
            if matches!(next, PoolState::Stopping { .. }) && !matches!(state, PoolState::Stopping { .. }) {
                stopping_since = self.clock.now();
            }
            state = next;
            match action {
                Action::Spawn => match self.spawn() {
                    Ok(ch) => {
                        let pid = ch.id();
                        tree = ch.raw_handle().and_then(|h| match ProcessTree::adopt(h) {
                            Ok(t) => Some(t),
                            Err(e) => {
                                tracing::warn!("{e}; the worker's own processes may outlive a stop");
                                None
                            }
                        });
                        child = Some(ch);
                        let now = self.clock.now();
                        self.update(|rt| {
                            rt.state = WorkerState::Starting;
                            rt.pid = Some(pid);
                            rt.spawned_at = Some(now);
                        });
                        let command = self.read(|rt| rt.command.clone());
                        self.note(LogLevel::Info, &format!("started `{command}` (pid {pid})")).await;
                        pending = FsmEvent::SpawnSucceeded { pid };
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        let message = format!(
                            "could not start {}: {e} — reinstall the project's PHP version",
                            self.spec.program.display()
                        );
                        self.give_up(&message).await;
                        return;
                    }
                    Err(e) => {
                        let message = format!("could not start: {e}");
                        self.update(|rt| rt.last_error = Some(message.clone()));
                        self.note(LogLevel::Error, &message).await;
                        pending = FsmEvent::Crashed { reason: ExitReason::Unknown };
                    }
                },
                Action::HealthCheck => {
                    let spawned_at = self.read(|rt| rt.spawned_at).unwrap_or_else(|| self.clock.now());
                    let elapsed = self.clock.now().saturating_duration_since(spawned_at);
                    let remaining = self.settle.saturating_sub(elapsed);
                    pending = match wait_on(child.as_mut(), Some(remaining), &mut self.stop).await {
                        Waited::Exited(reason) => {
                            child = None;
                                drop(tree.take());
                            FsmEvent::Crashed { reason }
                        }
                        Waited::Stop => FsmEvent::StopRequested,
                        Waited::Elapsed => {
                            let elapsed = self.clock.now().saturating_duration_since(spawned_at);
                            if elapsed >= self.settle {
                                FsmEvent::HealthCheckOk
                            } else {
                                FsmEvent::HealthCheckTick { elapsed_since_starting: Elapsed(elapsed) }
                            }
                        }
                    };
                }
                Action::None => match state {
                    PoolState::Running { .. } => {
                        self.update(|rt| {
                            rt.state = WorkerState::Running;
                            rt.last_error = None;
                        });
                        pending = match wait_on(child.as_mut(), None, &mut self.stop).await {
                            Waited::Exited(reason) => {
                                child = None;
                                drop(tree.take());
                                let ran = self
                                    .read(|rt| rt.spawned_at)
                                    .map(|since| self.clock.now().saturating_duration_since(since));
                                if ran.is_some_and(|r| r < pure::STABLE_RUN) {
                                    short_runs = short_runs.saturating_add(1);
                                } else {
                                    short_runs = 0;
                                }
                                FsmEvent::Crashed { reason }
                            }
                            Waited::Stop | Waited::Elapsed => FsmEvent::StopRequested,
                        };
                    }
                    PoolState::Starting { .. } | PoolState::Failed { .. } => {
                        drop(tree.take());
                        if let Some(mut ch) = child.take() {
                            kill_and_reap(&mut ch, KillSignal::Kill, self.policy.stop_grace).await;
                        }
                        pending = FsmEvent::Crashed { reason: ExitReason::Unknown };
                    }
                    PoolState::Stopped | PoolState::Stopping { .. } => {
                        drop(tree.take());
                        if let Some(mut ch) = child.take() {
                            kill_and_reap(&mut ch, KillSignal::Kill, self.policy.stop_grace).await;
                        }
                        self.update(|rt| {
                            rt.state = WorkerState::Stopped;
                            rt.pid = None;
                            rt.spawned_at = None;
                        });
                        self.note(LogLevel::Info, "stopped").await;
                        return;
                    }
                },
                Action::Backoff { wait } => {
                    let wait = wait.max(pure::flap_delay(short_runs, &self.policy));
                    let reason = match state {
                        PoolState::Failed { last_exit, .. } => last_exit,
                        _ => ExitReason::Unknown,
                    };
                    self.update(|rt| {
                        rt.state = WorkerState::BackingOff;
                        rt.pid = None;
                        rt.spawned_at = None;
                        rt.restarts += 1;
                        if rt.last_error.is_none() || reason != ExitReason::Unknown {
                            rt.last_error = Some(format!("exited ({reason})"));
                        }
                    });
                    let message = format!("exited ({reason}) — restarting in {}", pure::seconds(wait));
                    self.note(LogLevel::Warn, &message).await;
                    pending = tokio::select! {
                        () = tokio::time::sleep(wait) => FsmEvent::BackoffElapsed,
                        () = stop_requested(&mut self.stop) => FsmEvent::StopRequested,
                    };
                }
                Action::Kill { signal } => {
                    let stopping = matches!(state, PoolState::Stopping { .. });
                    drop(tree.take());
                    let reaped = match child.as_mut() {
                        Some(ch) => kill_and_reap(ch, signal, self.policy.stop_grace).await,
                        None => true,
                    };
                    if reaped {
                        child = None;
                                drop(tree.take());
                    }
                    pending = match (stopping, reaped) {
                        (true, true) => FsmEvent::StopComplete,
                        (true, false) => FsmEvent::StopTick {
                            elapsed_since_stopping: Elapsed(
                                self.clock
                                    .now()
                                    .saturating_duration_since(stopping_since)
                                    .max(self.policy.stop_grace),
                            ),
                        },
                        (false, _) => FsmEvent::Crashed { reason: ExitReason::Unknown },
                    };
                }
                Action::EmitError(_) => {
                    let reason = match state {
                        PoolState::Failed { last_exit, .. } => last_exit,
                        _ => ExitReason::Unknown,
                    };
                    let attempts = self.policy.max_restart_attempts;
                    let message = format!(
                        "kept exiting while starting ({reason}, {attempts} tries) — gave up; \
                         the lines above say why. Start it again once that is fixed."
                    );
                    self.give_up(&message).await;
                    return;
                }
            }
        }
    }

    fn spawn(&self) -> std::io::Result<S::Child> {
        let (cmd, reader) = build_command(&self.spec)?;
        let child = self.spawner.spawn(cmd)?;
        drain_output(reader, self.kind, self.spec.log.clone());
        Ok(child)
    }

    async fn give_up(&self, message: &str) {
        self.update(|rt| {
            rt.state = WorkerState::Failed;
            rt.pid = None;
            rt.spawned_at = None;
            rt.last_error = Some(message.to_owned());
        });
        self.note(LogLevel::Error, message).await;
    }

    fn read<T>(&self, f: impl FnOnce(&Runtime) -> T) -> T {
        f(&lock(&self.runtime))
    }

    fn update(&self, f: impl FnOnce(&mut Runtime)) {
        let snapshot = {
            let mut rt = lock(&self.runtime);
            f(&mut rt);
            rt.clone()
        };
        self.ctx.emit(Event::WorkerChanged(info_from_runtime(
            &self.project_id,
            self.kind,
            &snapshot,
            self.clock.now(),
        )));
    }

    async fn note(&self, level: LogLevel, message: &str) {
        logging::append_note(&self.spec.log, self.kind.as_str(), level, message).await;
    }
}

#[cfg(test)]
mod tests;
