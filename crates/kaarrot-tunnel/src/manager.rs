use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command as StdCommand, Stdio};
use std::time::{Duration, Instant};

use kaarrot_services::supervise::supervisor::{
    transition, Action, Elapsed, ErrorTag, Event, KillSignal, PoolState, StopProtocol,
    SupervisorPolicy,
};
use kaarrot_services::supervise::{ChildHandle, Clock, ExitReason, ProcessSpawner};

use crate::error::TunnelError;
use crate::parse::{is_named_ready, parse_ngrok_url, parse_quick_url};
use crate::TunnelKind;

const READINESS_GAP: Duration = Duration::from_millis(150);

#[derive(Debug, Clone)]
pub struct LaunchSpec {
    pub binary: PathBuf,
    pub args: Vec<OsString>,
    pub env: Vec<(OsString, OsString)>,
    pub logfile: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Continue,
    Sleep(Duration),
    Ready,
    Gone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TunnelState {
    Running,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TunnelSnapshot {
    pub site: String,
    pub kind: TunnelKind,
    pub state: TunnelState,
    pub pid: Option<u32>,
    pub url: Option<String>,
    pub hostname: Option<String>,
}

struct Instance<Ch: ChildHandle> {
    state: PoolState,
    state_since: Instant,
    pending: Event,
    kind: TunnelKind,
    binary: PathBuf,
    args: Vec<OsString>,
    env: Vec<(OsString, OsString)>,
    logfile: PathBuf,
    url: Option<String>,
    hostname: Option<String>,
    timed_out: bool,
    child: Option<Ch>,
}

pub struct TunnelManager<S, C>
where
    S: ProcessSpawner,
    C: Clock,
{
    spawner: S,
    clock: C,
    policy: SupervisorPolicy,
    instances: BTreeMap<String, Instance<S::Child>>,
}

impl<S, C> TunnelManager<S, C>
where
    S: ProcessSpawner,
    C: Clock,
{
    pub fn new(spawner: S, clock: C) -> Self {
        Self {
            spawner,
            clock,
            policy: SupervisorPolicy::tunnel(),
            instances: BTreeMap::new(),
        }
    }

    pub async fn begin(
        &mut self,
        site: &str,
        spec: LaunchSpec,
        kind: TunnelKind,
        hostname: Option<String>,
    ) -> Result<bool, TunnelError> {
        if let Some(inst) = self.instances.get_mut(site) {
            let alive = inst
                .child
                .as_mut()
                .is_some_and(|ch| !matches!(ch.try_wait(), Ok(Some(_))));
            let in_progress = matches!(
                inst.state,
                PoolState::Starting { .. } | PoolState::Stopping { .. }
            );
            if alive || in_progress {
                return Ok(false);
            }
        }
        if let Some(parent) = spec.logfile.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let now = self.clock.now();
        self.instances.insert(
            site.to_owned(),
            Instance {
                state: PoolState::Stopped,
                state_since: now,
                pending: Event::EnsureRequested,
                kind,
                binary: spec.binary,
                args: spec.args,
                env: spec.env,
                logfile: spec.logfile,
                url: None,
                hostname,
                timed_out: false,
                child: None,
            },
        );
        if let Err(e) = self.advance(site).await {
            self.instances.remove(site);
            return Err(e);
        }
        Ok(true)
    }

    pub async fn advance(&mut self, site: &str) -> Result<Step, TunnelError> {
        let policy = self.policy;
        let now = self.clock.now();
        let Some((state, pending, state_since)) = self
            .instances
            .get(site)
            .map(|i| (i.state, i.pending, i.state_since))
        else {
            return Ok(Step::Gone);
        };

        let (next, action) = transition(state, pending, &policy);
        if next != state {
            if let Some(i) = self.instances.get_mut(site) {
                i.state = next;
                i.state_since = now;
            }
        }

        match action {
            Action::None => match next {
                PoolState::Running { .. } => Ok(Step::Ready),
                PoolState::Stopped => Ok(Step::Gone),
                other => Err(TunnelError::Spawn(std::io::Error::other(format!(
                    "advance: Action::None in non-terminal state {other:?}"
                )))),
            },
            Action::Spawn => self.do_spawn(site),
            Action::HealthCheck => Ok(self.do_health_check(site, state_since, now)),
            Action::Backoff { wait } => {
                self.set_pending(site, Event::BackoffElapsed);
                Ok(Step::Sleep(wait))
            }
            Action::Kill { signal } => self.do_kill(site, signal).await,
            Action::EmitError(ErrorTag::HealthCheckTimedOut) => {
                Err(TunnelError::ReadinessTimedOut {
                    site: site.to_owned(),
                })
            }
            Action::EmitError(ErrorTag::PermanentFailure)
                if self.instances.get(site).is_some_and(|i| i.timed_out) =>
            {
                Err(TunnelError::ReadinessTimedOut {
                    site: site.to_owned(),
                })
            }
            Action::EmitError(ErrorTag::PermanentFailure) => Err(TunnelError::PermanentFailure {
                site: site.to_owned(),
                last_exit: failed_reason(next),
            }),
        }
    }

    fn do_spawn(&mut self, site: &str) -> Result<Step, TunnelError> {
        let Some((binary, args, env, logfile)) = self.instances.get(site).map(|i| {
            (
                i.binary.clone(),
                i.args.clone(),
                i.env.clone(),
                i.logfile.clone(),
            )
        }) else {
            return Ok(Step::Gone);
        };
        let cmd = build_cmd(&binary, &args, &env, &logfile)?;
        let child = self.spawner.spawn(cmd).map_err(TunnelError::Spawn)?;
        let pid = child.id();
        if let Some(i) = self.instances.get_mut(site) {
            i.timed_out = false;
            i.child = Some(child);
            i.pending = Event::SpawnSucceeded { pid };
        }
        Ok(Step::Continue)
    }

    fn do_health_check(&mut self, site: &str, state_since: Instant, now: Instant) -> Step {
        let crashed = self
            .instances
            .get_mut(site)
            .and_then(|i| i.child.as_mut())
            .and_then(|ch| ch.try_wait().ok().flatten());
        if let Some(reason) = crashed {
            if let Some(i) = self.instances.get_mut(site) {
                i.child = None;
                i.pending = Event::Crashed { reason };
            }
            return Step::Continue;
        }

        let Some((kind, logfile)) = self
            .instances
            .get(site)
            .map(|i| (i.kind, i.logfile.clone()))
        else {
            return Step::Gone;
        };
        let text = read_file_lossy(&logfile);
        let ready = match kind {
            TunnelKind::Quick => match parse_quick_url(&text) {
                Some(url) => {
                    if let Some(i) = self.instances.get_mut(site) {
                        i.url = Some(url);
                    }
                    true
                }
                None => false,
            },
            TunnelKind::Named => is_named_ready(&text),
            TunnelKind::Ngrok => match parse_ngrok_url(&text) {
                Some(url) => {
                    if let Some(i) = self.instances.get_mut(site) {
                        i.url = Some(url);
                    }
                    true
                }
                None => false,
            },
        };
        if ready {
            self.set_pending(site, Event::HealthCheckOk);
            Step::Continue
        } else {
            let elapsed = Elapsed(now.saturating_duration_since(state_since));
            self.set_pending(
                site,
                Event::HealthCheckTick {
                    elapsed_since_starting: elapsed,
                },
            );
            Step::Sleep(READINESS_GAP)
        }
    }

    async fn do_kill(&mut self, site: &str, signal: KillSignal) -> Result<Step, TunnelError> {
        let mut child = self.instances.get_mut(site).and_then(|i| i.child.take());
        if let Some(ch) = child.as_mut() {
            ch.kill(signal, StopProtocol::GroupTerm)
                .await
                .map_err(TunnelError::Io)?;
            graceful_reap(ch, self.policy.stop_grace).await;
        }
        if let Some(i) = self.instances.get_mut(site) {
            i.child = None;
            i.timed_out = true;
            i.pending = Event::Crashed {
                reason: ExitReason::Unknown,
            };
        }
        Ok(Step::Continue)
    }

    fn set_pending(&mut self, site: &str, event: Event) {
        if let Some(i) = self.instances.get_mut(site) {
            i.pending = event;
        }
    }

    pub async fn stop(&mut self, site: &str) -> Result<(), TunnelError> {
        let Some(mut inst) = self.instances.remove(site) else {
            return Ok(());
        };
        if let Some(mut child) = inst.child.take() {
            child
                .kill(KillSignal::Term, StopProtocol::GroupTerm)
                .await
                .map_err(TunnelError::Io)?;
            graceful_reap(&mut child, self.policy.stop_grace).await;
        }
        Ok(())
    }

    pub async fn shutdown(&mut self) -> Result<(), TunnelError> {
        let sites: Vec<String> = self.instances.keys().cloned().collect();
        let mut first_err: Option<TunnelError> = None;
        for site in sites {
            if let Err(e) = self.stop(&site).await {
                if first_err.is_none() {
                    first_err = Some(e);
                }
            }
        }
        first_err.map_or(Ok(()), Err)
    }

    pub fn snapshots(&mut self) -> Vec<TunnelSnapshot> {
        let mut out = Vec::with_capacity(self.instances.len());
        for (site, inst) in &mut self.instances {
            let alive = inst
                .child
                .as_mut()
                .is_some_and(|ch| matches!(ch.try_wait(), Ok(None)));
            let running = alive
                && matches!(
                    inst.state,
                    PoolState::Running { .. } | PoolState::Starting { .. }
                );
            let pid = if alive {
                inst.child.as_ref().map(ChildHandle::id)
            } else {
                None
            };
            out.push(TunnelSnapshot {
                site: site.clone(),
                kind: inst.kind,
                state: if running {
                    TunnelState::Running
                } else {
                    TunnelState::Failed
                },
                pid,
                url: inst.url.clone(),
                hostname: inst.hostname.clone(),
            });
        }
        out
    }
}

async fn graceful_reap<Ch: ChildHandle>(child: &mut Ch, grace: Duration) {
    tokio::select! {
        _ = child.wait() => {}
        () = tokio::time::sleep(grace) => {
            let _ = child.kill(KillSignal::Kill, StopProtocol::GroupTerm).await;
            let _ = child.wait().await;
        }
    }
}

fn build_cmd(
    binary: &Path,
    args: &[OsString],
    env: &[(OsString, OsString)],
    logfile: &Path,
) -> Result<StdCommand, TunnelError> {
    let mut opts = std::fs::OpenOptions::new();
    opts.create(true).write(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let f = opts.open(logfile).map_err(TunnelError::Io)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        f.set_permissions(std::fs::Permissions::from_mode(0o600))
            .map_err(TunnelError::Io)?;
    }
    let f2 = f.try_clone().map_err(TunnelError::Io)?;
    let mut cmd = StdCommand::new(binary);
    cmd.args(args);
    cmd.env_clear();
    for (k, v) in env {
        cmd.env(k, v);
    }
    cmd.stdout(Stdio::from(f2));
    cmd.stderr(Stdio::from(f));
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    Ok(cmd)
}

fn read_file_lossy(path: &Path) -> String {
    match std::fs::read(path) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(_) => String::new(),
    }
}

fn failed_reason(state: PoolState) -> ExitReason {
    match state {
        PoolState::Failed { last_exit, .. } => last_exit,
        _ => ExitReason::Unknown,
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
    use async_trait::async_trait;
    use std::io;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use kaarrot_services::supervise::supervisor::{KillSignal, StopProtocol};

    struct FakeClock;
    impl Clock for FakeClock {
        fn now(&self) -> Instant {
            Instant::now()
        }
    }

    struct FakeChild {
        pid: u32,
        killed: Arc<AtomicBool>,
    }

    #[async_trait]
    impl ChildHandle for FakeChild {
        fn id(&self) -> u32 {
            self.pid
        }
        fn try_wait(&mut self) -> Result<Option<ExitReason>, io::Error> {
            if self.killed.load(Ordering::SeqCst) {
                Ok(Some(ExitReason::Code(0)))
            } else {
                Ok(None)
            }
        }
        async fn wait(&mut self) -> Result<ExitReason, io::Error> {
            Ok(ExitReason::Code(0))
        }
        async fn kill(
            &mut self,
            _signal: KillSignal,
            _protocol: StopProtocol,
        ) -> Result<(), io::Error> {
            self.killed.store(true, Ordering::SeqCst);
            Ok(())
        }
    }

    struct DeadChild;

    #[async_trait]
    impl ChildHandle for DeadChild {
        fn id(&self) -> u32 {
            7
        }
        fn try_wait(&mut self) -> Result<Option<ExitReason>, io::Error> {
            Ok(Some(ExitReason::Code(1)))
        }
        async fn wait(&mut self) -> Result<ExitReason, io::Error> {
            Ok(ExitReason::Code(1))
        }
        async fn kill(
            &mut self,
            _signal: KillSignal,
            _protocol: StopProtocol,
        ) -> Result<(), io::Error> {
            Ok(())
        }
    }

    struct CrashSpawner;

    impl ProcessSpawner for CrashSpawner {
        type Child = DeadChild;
        fn spawn(&self, _cmd: StdCommand) -> Result<DeadChild, io::Error> {
            Ok(DeadChild)
        }
    }

    struct FakeSpawner {
        logfile: PathBuf,
        contents: String,
        killed: Arc<AtomicBool>,
    }

    impl ProcessSpawner for FakeSpawner {
        type Child = FakeChild;
        fn spawn(&self, _cmd: StdCommand) -> Result<FakeChild, io::Error> {
            std::fs::write(&self.logfile, self.contents.as_bytes())?;
            Ok(FakeChild {
                pid: 4242,
                killed: Arc::clone(&self.killed),
            })
        }
    }

    async fn drive_to_ready<S: ProcessSpawner, C: Clock>(
        mgr: &mut TunnelManager<S, C>,
        site: &str,
    ) -> Step {
        loop {
            match mgr.advance(site).await.unwrap() {
                Step::Continue | Step::Sleep(_) => {}
                done => return done,
            }
        }
    }

    #[tokio::test]
    async fn begin_then_advance_captures_url_and_reports_running() {
        let tmp = tempfile::tempdir().unwrap();
        let logfile = tmp.path().join("app.log");
        let killed = Arc::new(AtomicBool::new(false));
        let spawner = FakeSpawner {
            logfile: logfile.clone(),
            contents: "INF |  https://calm-river-1234.trycloudflare.com  |\n".to_string(),
            killed: Arc::clone(&killed),
        };
        let mut mgr = TunnelManager::new(spawner, FakeClock);

        let started = mgr
            .begin(
                "app",
                LaunchSpec {
                    binary: Path::new("/usr/bin/cloudflared").to_path_buf(),
                    args: vec![],
                    env: vec![],
                    logfile,
                },
                TunnelKind::Quick,
                None,
            )
            .await
            .unwrap();
        assert!(started);

        assert_eq!(drive_to_ready(&mut mgr, "app").await, Step::Ready);

        let snaps = mgr.snapshots();
        assert_eq!(snaps.len(), 1);
        assert_eq!(snaps[0].site, "app");
        assert_eq!(snaps[0].kind, TunnelKind::Quick);
        assert_eq!(snaps[0].state, TunnelState::Running);
        assert_eq!(
            snaps[0].url.as_deref(),
            Some("https://calm-river-1234.trycloudflare.com")
        );

        let again = mgr
            .begin(
                "app",
                LaunchSpec {
                    binary: Path::new("/usr/bin/cloudflared").to_path_buf(),
                    args: vec![],
                    env: vec![],
                    logfile: tmp.path().join("app.log"),
                },
                TunnelKind::Quick,
                None,
            )
            .await
            .unwrap();
        assert!(!again);
    }

    #[tokio::test]
    async fn stop_removes_the_instance() {
        let tmp = tempfile::tempdir().unwrap();
        let logfile = tmp.path().join("blog.log");
        let killed = Arc::new(AtomicBool::new(false));
        let spawner = FakeSpawner {
            logfile: logfile.clone(),
            contents: "https://a-b-c.trycloudflare.com\n".to_string(),
            killed,
        };
        let mut mgr = TunnelManager::new(spawner, FakeClock);
        mgr.begin(
            "blog",
            LaunchSpec {
                binary: Path::new("/cf").to_path_buf(),
                args: vec![],
                env: vec![],
                logfile,
            },
            TunnelKind::Quick,
            None,
        )
        .await
        .unwrap();
        assert_eq!(drive_to_ready(&mut mgr, "blog").await, Step::Ready);
        assert_eq!(mgr.snapshots().len(), 1);
        mgr.stop("blog").await.unwrap();
        assert!(mgr.snapshots().is_empty());
        mgr.stop("nope").await.unwrap();
        assert_eq!(mgr.advance("blog").await.unwrap(), Step::Gone);
    }

    #[tokio::test]
    async fn crashing_tunnel_exhausts_restart_budget_then_fails_permanently() {
        let tmp = tempfile::tempdir().unwrap();
        let logfile = tmp.path().join("dead.log");
        let mut mgr = TunnelManager::new(CrashSpawner, FakeClock);
        mgr.begin(
            "dead",
            LaunchSpec {
                binary: Path::new("/cf").to_path_buf(),
                args: vec![],
                env: vec![],
                logfile,
            },
            TunnelKind::Quick,
            None,
        )
        .await
        .unwrap();

        let err = loop {
            match mgr.advance("dead").await {
                Ok(Step::Continue) => {}
                Ok(Step::Sleep(d)) => tokio::time::sleep(d).await,
                Ok(other) => panic!("unexpected terminal step {other:?}"),
                Err(e) => break e,
            }
        };
        assert!(
            matches!(err, TunnelError::PermanentFailure { .. }),
            "got {err:?}"
        );
        assert_eq!(mgr.snapshots()[0].state, TunnelState::Failed);
    }

    #[tokio::test]
    async fn named_tunnel_marks_running_on_registration_line() {
        let tmp = tempfile::tempdir().unwrap();
        let logfile = tmp.path().join("named.log");
        let killed = Arc::new(AtomicBool::new(false));
        let spawner = FakeSpawner {
            logfile: logfile.clone(),
            contents: "INF Registered tunnel connection connIndex=0\n".to_string(),
            killed,
        };
        let mut mgr = TunnelManager::new(spawner, FakeClock);
        mgr.begin(
            "shop",
            LaunchSpec {
                binary: Path::new("/cf").to_path_buf(),
                args: vec![],
                env: vec![],
                logfile,
            },
            TunnelKind::Named,
            Some("shop.example.com".to_string()),
        )
        .await
        .unwrap();
        assert_eq!(drive_to_ready(&mut mgr, "shop").await, Step::Ready);
        let snaps = mgr.snapshots();
        assert_eq!(snaps[0].kind, TunnelKind::Named);
        assert_eq!(snaps[0].state, TunnelState::Running);
        assert_eq!(snaps[0].hostname.as_deref(), Some("shop.example.com"));
    }
}
