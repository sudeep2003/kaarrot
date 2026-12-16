#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::default_constructed_unit_structs
)]

use std::collections::BTreeMap;
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::str::FromStr;
use std::sync::Arc;
use std::time::Instant;

use async_trait::async_trait;
use tokio::sync::Mutex;

use kaarrot_platform::{ActivePortBinder, PlatformDirs, PlatformError, PortBinder};
use kaarrot_services::base::version;
use kaarrot_services::base::{
    ReadinessKind, ReadinessProbe, ServiceDefinition, ServiceError, ServiceManager,
    ServiceRegistry, ServiceRunState, ServiceVersion,
};
use kaarrot_services::supervise::supervisor::{KillSignal, StopProtocol, SupervisorPolicy};
use kaarrot_services::supervise::{ChildHandle, Clock, ExitReason, Listen, ProcessSpawner};

#[derive(Clone)]
enum ChildBehavior {
    Crashes(ExitReason),
    Lives,
    LivesButTryWaitDead,
    LivesUntilKilled,
}

struct FakeChild {
    pid: u32,
    behavior: Arc<Mutex<ChildBehavior>>,
    kills: Arc<Mutex<Vec<KillSignal>>>,
    killed_notify: Arc<tokio::sync::Notify>,
}

#[async_trait]
impl ChildHandle for FakeChild {
    fn id(&self) -> u32 {
        self.pid
    }

    fn try_wait(&mut self) -> Result<Option<ExitReason>, io::Error> {
        let guard = self.behavior.try_lock().ok();
        match guard.as_deref() {
            Some(ChildBehavior::Crashes(r)) => Ok(Some(*r)),
            Some(ChildBehavior::LivesButTryWaitDead) => Ok(Some(ExitReason::Code(1))),
            _ => Ok(None),
        }
    }

    async fn wait(&mut self) -> Result<ExitReason, io::Error> {
        loop {
            let behavior = self.behavior.lock().await.clone();
            match behavior {
                ChildBehavior::Crashes(r) => return Ok(r),
                ChildBehavior::Lives | ChildBehavior::LivesButTryWaitDead => {
                    std::future::pending::<()>().await;
                }
                ChildBehavior::LivesUntilKilled => {
                    self.killed_notify.notified().await;
                }
            }
        }
    }

    async fn kill(&mut self, signal: KillSignal, _protocol: StopProtocol) -> Result<(), io::Error> {
        self.kills.lock().await.push(signal);
        let mut b = self.behavior.lock().await;
        if matches!(*b, ChildBehavior::LivesUntilKilled) {
            *b = ChildBehavior::Crashes(ExitReason::Signal(15));
            self.killed_notify.notify_waiters();
        }
        Ok(())
    }
}

#[derive(Clone)]
struct SpawnPlan {
    pid: u32,
    behavior: ChildBehavior,
}

struct FakeSpawner {
    plans: Mutex<std::collections::VecDeque<SpawnPlan>>,
    spawn_count: Mutex<usize>,
    last_kills: Arc<Mutex<Vec<KillSignal>>>,
}

impl FakeSpawner {
    fn new(plans: Vec<SpawnPlan>) -> Self {
        Self {
            plans: Mutex::new(plans.into()),
            spawn_count: Mutex::new(0),
            last_kills: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn kills_handle(&self) -> Arc<Mutex<Vec<KillSignal>>> {
        Arc::clone(&self.last_kills)
    }
}

impl ProcessSpawner for FakeSpawner {
    type Child = FakeChild;

    fn spawn(&self, _cmd: std::process::Command) -> Result<FakeChild, io::Error> {
        let mut plans = self
            .plans
            .try_lock()
            .map_err(|_| io::Error::other("spawn: plans lock contended"))?;
        let mut counter = self
            .spawn_count
            .try_lock()
            .map_err(|_| io::Error::other("spawn: count lock contended"))?;
        let plan = plans
            .pop_front()
            .ok_or_else(|| io::Error::other("spawn: no more plans"))?;
        *counter += 1;
        Ok(FakeChild {
            pid: plan.pid,
            behavior: Arc::new(Mutex::new(plan.behavior)),
            kills: Arc::clone(&self.last_kills),
            killed_notify: Arc::new(tokio::sync::Notify::new()),
        })
    }
}

struct FakeClock;
impl Clock for FakeClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
}

struct FakeProbe {
    tail: Result<(), io::ErrorKind>,
    delay: std::time::Duration,
}

impl FakeProbe {
    fn always_ok() -> Self {
        Self {
            tail: Ok(()),
            delay: std::time::Duration::ZERO,
        }
    }

    fn delayed_ok() -> Self {
        Self {
            tail: Ok(()),
            delay: std::time::Duration::from_millis(50),
        }
    }

    fn always_refused() -> Self {
        Self {
            tail: Err(io::ErrorKind::ConnectionRefused),
            delay: std::time::Duration::ZERO,
        }
    }
}

#[async_trait]
impl ReadinessProbe for FakeProbe {
    async fn probe(&self, _kind: ReadinessKind, _listen: &Listen) -> Result<(), io::Error> {
        if !self.delay.is_zero() {
            tokio::time::sleep(self.delay).await;
        }
        match self.tail {
            Ok(()) => Ok(()),
            Err(kind) => Err(io::Error::from(kind)),
        }
    }
}

fn dirs_in(tmp: &std::path::Path) -> PlatformDirs {
    PlatformDirs {
        config: tmp.join("config"),
        data: tmp.join("data"),
        state: tmp.join("state"),
        cache: tmp.join("cache"),
        runtime: tmp.join("run"),
    }
}

fn redis_def() -> Arc<dyn ServiceDefinition> {
    ServiceRegistry::builtin().get("redis").unwrap()
}

fn install_redis_binary(dirs: &PlatformDirs, v: &ServiceVersion) {
    let def = redis_def();
    let path = version::server_path(dirs, def.id(), def.server_binary().unwrap(), v);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, b"#!/bin/sh\n").unwrap();
}

fn free_port() -> u16 {
    let l = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    l.local_addr().unwrap().port()
}

fn redis_version() -> ServiceVersion {
    ServiceVersion::from_str("8").unwrap()
}

fn preflight_is_available() -> bool {
    !matches!(
        ActivePortBinder::default().bind(0),
        Err(PlatformError::Unsupported { .. })
    )
}

type Mgr = ServiceManager<FakeSpawner, FakeClock, FakeProbe>;

fn make_manager(dirs: PlatformDirs, spawner: FakeSpawner, probe: FakeProbe) -> Mgr {
    ServiceManager::new(spawner, FakeClock, probe, dirs, ActivePortBinder::default())
}

async fn ensure_redis(mgr: &mut Mgr, v: ServiceVersion, port: u16) -> Result<Listen, ServiceError> {
    mgr.ensure(
        redis_def(),
        "redis",
        Some(v),
        port,
        None,
        None,
        BTreeMap::new(),
    )
    .await
}

const FREE_PORT_ATTEMPTS: u32 = 5;

async fn ensure_redis_retrying(
    mgr: &mut Mgr,
    v: ServiceVersion,
) -> (u16, Result<Listen, ServiceError>) {
    let mut port = free_port();
    for attempt in 1..=FREE_PORT_ATTEMPTS {
        let result = ensure_redis(mgr, v.clone(), port).await;
        match &result {
            Err(ServiceError::PortInUse { port: p, .. })
                if *p == port && attempt < FREE_PORT_ATTEMPTS =>
            {
                port = free_port();
            }
            _ => return (port, result),
        }
    }
    unreachable!("the loop above always returns by its final iteration")
}

async fn restart_redis_retrying(
    mgr: &mut Mgr,
    v: ServiceVersion,
    first_port: u16,
) -> (u16, Result<Listen, ServiceError>) {
    let mut port = first_port;
    for attempt in 1..=FREE_PORT_ATTEMPTS {
        let result = mgr
            .restart(
                redis_def(),
                "redis",
                Some(v.clone()),
                port,
                None,
                None,
                BTreeMap::new(),
            )
            .await;
        match &result {
            Err(ServiceError::PortInUse { port: p, .. })
                if *p == port && attempt < FREE_PORT_ATTEMPTS =>
            {
                port = free_port();
            }
            _ => return (port, result),
        }
    }
    unreachable!("the loop above always returns by its final iteration")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn ensure_happy_path_returns_loopback_listen() {
    let tmp = tempfile::tempdir().unwrap();
    let dirs = dirs_in(tmp.path());
    let v = redis_version();
    install_redis_binary(&dirs, &v);

    let spawner = FakeSpawner::new(vec![SpawnPlan {
        pid: 101,
        behavior: ChildBehavior::Lives,
    }]);
    let mut mgr = make_manager(dirs, spawner, FakeProbe::always_ok());

    let (port, result) = ensure_redis_retrying(&mut mgr, v.clone()).await;
    let listen = result.unwrap();
    match listen {
        Listen::TcpLoopback(addr) => {
            assert_eq!(addr, SocketAddr::new(Ipv4Addr::LOCALHOST.into(), port));
        }
        Listen::UnixSocket(_) => panic!("services always listen on TCP loopback"),
    }

    let again = ensure_redis(&mut mgr, v, port).await.unwrap();
    assert!(matches!(again, Listen::TcpLoopback(_)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn ensure_unknown_version_errors() {
    let tmp = tempfile::tempdir().unwrap();
    let dirs = dirs_in(tmp.path());
    let v = redis_version();
    let spawner = FakeSpawner::new(vec![]);
    let mut mgr = make_manager(dirs, spawner, FakeProbe::always_ok());

    let err = ensure_redis(&mut mgr, v.clone(), free_port())
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            ServiceError::VersionNotInstalled { ref service, ref version }
                if service == "redis" && *version == v
        ),
        "got: {err:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn ensure_recovers_after_one_crash() {
    let tmp = tempfile::tempdir().unwrap();
    let dirs = dirs_in(tmp.path());
    let v = redis_version();
    install_redis_binary(&dirs, &v);

    let spawner = FakeSpawner::new(vec![
        SpawnPlan {
            pid: 101,
            behavior: ChildBehavior::Crashes(ExitReason::Code(1)),
        },
        SpawnPlan {
            pid: 102,
            behavior: ChildBehavior::Lives,
        },
    ]);
    let mut mgr = make_manager(dirs, spawner, FakeProbe::delayed_ok());

    let (_, result) = ensure_redis_retrying(&mut mgr, v).await;
    let listen = result.unwrap();
    assert!(matches!(listen, Listen::TcpLoopback(_)));

    let snaps = mgr.snapshots();
    assert_eq!(snaps.len(), 1);
    assert_eq!(snaps[0].state, ServiceRunState::Running);
    assert_eq!(snaps[0].pid, Some(102));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn ensure_surfaces_permanent_failure() {
    let tmp = tempfile::tempdir().unwrap();
    let dirs = dirs_in(tmp.path());
    let v = redis_version();
    install_redis_binary(&dirs, &v);

    let max = SupervisorPolicy::database().max_restart_attempts;
    let plans: Vec<SpawnPlan> = (0..=max + 2)
        .map(|i| SpawnPlan {
            pid: 100 + i,
            behavior: ChildBehavior::Crashes(ExitReason::Code(1)),
        })
        .collect();
    let spawner = FakeSpawner::new(plans);
    let mut mgr = make_manager(dirs, spawner, FakeProbe::always_refused());

    let (_, result) = ensure_redis_retrying(&mut mgr, v).await;
    let err = result.unwrap_err();
    assert!(
        matches!(
            err,
            ServiceError::PermanentFailure { ref service, .. } if service == "redis"
        ),
        "got: {err:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn stop_kills_running_instance() {
    let tmp = tempfile::tempdir().unwrap();
    let dirs = dirs_in(tmp.path());
    let v = redis_version();
    install_redis_binary(&dirs, &v);

    let spawner = FakeSpawner::new(vec![SpawnPlan {
        pid: 101,
        behavior: ChildBehavior::LivesUntilKilled,
    }]);
    let kills = spawner.kills_handle();
    let mut mgr = make_manager(dirs, spawner, FakeProbe::always_ok());

    let (_, result) = ensure_redis_retrying(&mut mgr, v).await;
    result.unwrap();
    mgr.stop("redis").await.unwrap();

    let kills_now = kills.lock().await;
    assert!(
        kills_now.contains(&KillSignal::Term),
        "expected a SIGTERM, got {kills_now:?}"
    );
    drop(kills_now);
    assert!(mgr.snapshots().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn stop_on_unmanaged_service_is_noop() {
    let tmp = tempfile::tempdir().unwrap();
    let dirs = dirs_in(tmp.path());
    let spawner = FakeSpawner::new(vec![]);
    let mut mgr = make_manager(dirs, spawner, FakeProbe::always_ok());
    mgr.stop("redis").await.unwrap();
    mgr.shutdown().await.unwrap();
    assert!(mgr.snapshots().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn shutdown_stops_every_instance() {
    let tmp = tempfile::tempdir().unwrap();
    let dirs = dirs_in(tmp.path());
    let v = redis_version();
    install_redis_binary(&dirs, &v);

    let spawner = FakeSpawner::new(vec![SpawnPlan {
        pid: 101,
        behavior: ChildBehavior::LivesUntilKilled,
    }]);
    let kills = spawner.kills_handle();
    let mut mgr = make_manager(dirs, spawner, FakeProbe::always_ok());
    let (_, result) = ensure_redis_retrying(&mut mgr, v).await;
    result.unwrap();

    mgr.shutdown().await.unwrap();
    assert!(mgr.snapshots().is_empty());
    assert!(kills.lock().await.contains(&KillSignal::Term));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn restart_stops_then_starts_a_fresh_child() {
    let tmp = tempfile::tempdir().unwrap();
    let dirs = dirs_in(tmp.path());
    let v = redis_version();
    install_redis_binary(&dirs, &v);

    let spawner = FakeSpawner::new(vec![
        SpawnPlan {
            pid: 101,
            behavior: ChildBehavior::LivesUntilKilled,
        },
        SpawnPlan {
            pid: 202,
            behavior: ChildBehavior::Lives,
        },
    ]);
    let mut mgr = make_manager(dirs, spawner, FakeProbe::always_ok());

    let (port, result) = ensure_redis_retrying(&mut mgr, v.clone()).await;
    result.unwrap();
    let (_, result) = restart_redis_retrying(&mut mgr, v, port).await;
    let listen = result.unwrap();
    assert!(matches!(listen, Listen::TcpLoopback(_)));

    let snaps = mgr.snapshots();
    assert_eq!(snaps.len(), 1);
    assert_eq!(snaps[0].pid, Some(202));
    assert_eq!(snaps[0].state, ServiceRunState::Running);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn snapshots_empty_when_nothing_started() {
    let tmp = tempfile::tempdir().unwrap();
    let dirs = dirs_in(tmp.path());
    let spawner = FakeSpawner::new(vec![]);
    let mut mgr = make_manager(dirs, spawner, FakeProbe::always_ok());
    assert!(mgr.snapshots().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn snapshots_report_running_with_pid_and_listen() {
    let tmp = tempfile::tempdir().unwrap();
    let dirs = dirs_in(tmp.path());
    let v = redis_version();
    install_redis_binary(&dirs, &v);

    let spawner = FakeSpawner::new(vec![SpawnPlan {
        pid: 101,
        behavior: ChildBehavior::Lives,
    }]);
    let mut mgr = make_manager(dirs, spawner, FakeProbe::always_ok());
    let (_, result) = ensure_redis_retrying(&mut mgr, v.clone()).await;
    result.unwrap();

    let snaps = mgr.snapshots();
    assert_eq!(snaps.len(), 1);
    assert_eq!(snaps[0].service, "redis");
    assert_eq!(snaps[0].version, Some(v));
    assert_eq!(snaps[0].state, ServiceRunState::Running);
    assert_eq!(snaps[0].pid, Some(101));
    assert!(snaps[0].listen.is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn snapshots_report_failed_when_child_has_died() {
    let tmp = tempfile::tempdir().unwrap();
    let dirs = dirs_in(tmp.path());
    let v = redis_version();
    install_redis_binary(&dirs, &v);

    let spawner = FakeSpawner::new(vec![SpawnPlan {
        pid: 101,
        behavior: ChildBehavior::LivesButTryWaitDead,
    }]);
    let mut mgr = make_manager(dirs, spawner, FakeProbe::always_ok());
    let (_, result) = ensure_redis_retrying(&mut mgr, v).await;
    result.unwrap();

    let snaps = mgr.snapshots();
    assert_eq!(snaps.len(), 1);
    assert_eq!(snaps[0].state, ServiceRunState::Failed);
    assert_eq!(snaps[0].pid, None);
    assert!(snaps[0].listen.is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn ensure_reports_port_conflict_as_port_in_use() {
    let tmp = tempfile::tempdir().unwrap();
    let dirs = dirs_in(tmp.path());
    let v = redis_version();
    install_redis_binary(&dirs, &v);

    if !preflight_is_available() {
        eprintln!(
            "skipped: this target has no PortBinder, so the pre-flight cannot \
             observe a conflict — see preflight_is_available()"
        );
        return;
    }

    let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();

    let spawner = FakeSpawner::new(vec![SpawnPlan {
        pid: 101,
        behavior: ChildBehavior::Lives,
    }]);
    let mut mgr = make_manager(dirs, spawner, FakeProbe::always_ok());

    let err = ensure_redis(&mut mgr, v, port).await.unwrap_err();
    assert!(
        matches!(
            err,
            ServiceError::PortInUse { ref service, port: p } if service == "redis" && p == port
        ),
        "got: {err:?}"
    );
    drop(listener);
}
