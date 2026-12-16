#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
#![allow(clippy::default_constructed_unit_structs)]
#![cfg_attr(not(unix), allow(dead_code, unused_imports))]

use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use async_trait::async_trait;
use tokio::sync::Mutex;

use kaarrot_core::domain::PhpVersion;
use kaarrot_php::base::pure::supervisor::{KillSignal, StopProtocol, SupervisorPolicy};
use kaarrot_php::base::{
    ChildHandle, Clock, ExitReason, HealthProbe, Listen, PhpError, PhpManager, PoolRunState,
    ProcessSpawner,
};
use kaarrot_platform::{ActivePortBinder, PlatformDirs};

#[derive(Clone)]
enum ChildBehavior {
    Crashes(ExitReason),
    Lives,
    LivesUntilKilled,
    LivesButTryWaitReportsExited(ExitReason),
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
            Some(ChildBehavior::Crashes(r) | ChildBehavior::LivesButTryWaitReportsExited(r)) => {
                Ok(Some(*r))
            }
            _ => Ok(None),
        }
    }

    async fn wait(&mut self) -> Result<ExitReason, io::Error> {
        loop {
            let behavior = self.behavior.lock().await.clone();
            match behavior {
                ChildBehavior::Crashes(r) => return Ok(r),
                ChildBehavior::Lives | ChildBehavior::LivesButTryWaitReportsExited(_) => {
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

    async fn spawn_count(&self) -> usize {
        *self.spawn_count.lock().await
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
    sequence: Mutex<std::collections::VecDeque<Result<(), io::ErrorKind>>>,
    tail: Result<(), io::ErrorKind>,
}

impl FakeProbe {
    fn always_ok() -> Self {
        Self {
            sequence: Mutex::new(std::collections::VecDeque::new()),
            tail: Ok(()),
        }
    }

    fn always_refused() -> Self {
        Self {
            sequence: Mutex::new(std::collections::VecDeque::new()),
            tail: Err(io::ErrorKind::ConnectionRefused),
        }
    }
}

#[async_trait]
impl HealthProbe for FakeProbe {
    async fn probe(&self, _listen: &Listen) -> Result<(), io::Error> {
        let mut seq = self.sequence.lock().await;
        let outcome = seq.pop_front().unwrap_or(self.tail);
        match outcome {
            Ok(()) => Ok(()),
            Err(kind) => Err(io::Error::from(kind)),
        }
    }
}

fn make_dirs() -> PlatformDirs {
    let root = std::env::temp_dir().join("kaarrot-php-supervisor-tests");
    PlatformDirs {
        config: root.join("cfg"),
        data: root.join("data"),
        state: root.join("state"),
        cache: root.join("cache"),
        runtime: root.join("run"),
    }
}

fn binaries_with(v: PhpVersion) -> BTreeMap<PhpVersion, PathBuf> {
    let mut m = BTreeMap::new();
    m.insert(v, PathBuf::from("/usr/bin/true"));
    m
}

fn make_manager(
    spawner: FakeSpawner,
    probe: FakeProbe,
    v: PhpVersion,
) -> PhpManager<FakeSpawner, FakeClock, FakeProbe> {
    let dirs = make_dirs();
    std::fs::create_dir_all(&dirs.config).unwrap();
    std::fs::create_dir_all(&dirs.state).unwrap();
    std::fs::create_dir_all(&dirs.runtime).unwrap();
    PhpManager::new(
        spawner,
        FakeClock,
        probe,
        dirs,
        ActivePortBinder::default(),
        1234,
        binaries_with(v),
    )
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn ensure_happy_path_returns_listen() {
    let v = PhpVersion::new(8, 3);
    let spawner = FakeSpawner::new(vec![SpawnPlan {
        pid: 101,
        behavior: ChildBehavior::Lives,
    }]);
    let mut mgr = make_manager(spawner, FakeProbe::always_ok(), v);

    let listen = mgr.ensure(v).await.unwrap();
    match listen {
        Listen::UnixSocket(p) => assert!(p.to_string_lossy().contains("fpm-8.3-1234.sock")),
        Listen::TcpLoopback(_) => {}
    }

    let _ = mgr.ensure(v).await.unwrap();
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn set_ca_bundle_is_rendered_into_pool_config() {
    let v = PhpVersion::new(8, 3);
    let spawner = FakeSpawner::new(vec![SpawnPlan {
        pid: 101,
        behavior: ChildBehavior::Lives,
    }]);
    let tmp = tempfile::tempdir().unwrap();
    let dirs = PlatformDirs {
        config: tmp.path().join("cfg"),
        data: tmp.path().join("data"),
        state: tmp.path().join("state"),
        cache: tmp.path().join("cache"),
        runtime: tmp.path().join("run"),
    };
    std::fs::create_dir_all(&dirs.config).unwrap();
    std::fs::create_dir_all(&dirs.state).unwrap();
    std::fs::create_dir_all(&dirs.runtime).unwrap();
    let bundle = dirs.data.join("cacert.pem");
    let mut mgr = PhpManager::new(
        spawner,
        FakeClock,
        FakeProbe::always_ok(),
        dirs.clone(),
        ActivePortBinder::default(),
        5150,
        binaries_with(v),
    );
    mgr.set_ca_bundle(Some(bundle.clone()));

    mgr.ensure(v).await.unwrap();

    let cfg_path = dirs.config.join("php-fpm-8.3-5150.conf");
    let on_disk = std::fs::read_to_string(&cfg_path).unwrap();
    assert!(
        on_disk.contains(&format!(
            "php_admin_value[openssl.cafile] = {}\n",
            bundle.display()
        )),
        "got: {on_disk}"
    );
    assert!(
        on_disk.contains(&format!(
            "php_admin_value[curl.cainfo] = {}\n",
            bundle.display()
        )),
        "got: {on_disk}"
    );
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn set_pool_overrides_is_rendered_into_pool_config() {
    let v = PhpVersion::new(8, 3);
    let spawner = FakeSpawner::new(vec![SpawnPlan {
        pid: 101,
        behavior: ChildBehavior::Lives,
    }]);
    let tmp = tempfile::tempdir().unwrap();
    let dirs = PlatformDirs {
        config: tmp.path().join("cfg"),
        data: tmp.path().join("data"),
        state: tmp.path().join("state"),
        cache: tmp.path().join("cache"),
        runtime: tmp.path().join("run"),
    };
    std::fs::create_dir_all(&dirs.config).unwrap();
    std::fs::create_dir_all(&dirs.state).unwrap();
    std::fs::create_dir_all(&dirs.runtime).unwrap();
    let mut mgr = PhpManager::new(
        spawner,
        FakeClock,
        FakeProbe::always_ok(),
        dirs.clone(),
        ActivePortBinder::default(),
        5151,
        binaries_with(v),
    );
    mgr.set_pool_overrides(BTreeMap::from([(
        v,
        BTreeMap::from([("max_children".to_owned(), "32".to_owned())]),
    )]));

    mgr.ensure(v).await.unwrap();

    let on_disk = std::fs::read_to_string(dirs.config.join("php-fpm-8.3-5151.conf")).unwrap();
    assert!(on_disk.contains("pm.max_children = 32\n"), "got: {on_disk}");
    assert!(!on_disk.contains("pm.max_children = 16"), "got: {on_disk}");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn invalid_pool_override_falls_back_to_the_default() {
    let v = PhpVersion::new(8, 3);
    let spawner = FakeSpawner::new(vec![SpawnPlan {
        pid: 101,
        behavior: ChildBehavior::Lives,
    }]);
    let tmp = tempfile::tempdir().unwrap();
    let dirs = PlatformDirs {
        config: tmp.path().join("cfg"),
        data: tmp.path().join("data"),
        state: tmp.path().join("state"),
        cache: tmp.path().join("cache"),
        runtime: tmp.path().join("run"),
    };
    std::fs::create_dir_all(&dirs.config).unwrap();
    std::fs::create_dir_all(&dirs.state).unwrap();
    std::fs::create_dir_all(&dirs.runtime).unwrap();
    let mut mgr = PhpManager::new(
        spawner,
        FakeClock,
        FakeProbe::always_ok(),
        dirs.clone(),
        ActivePortBinder::default(),
        5152,
        binaries_with(v),
    );
    mgr.set_pool_overrides(BTreeMap::from([(
        v,
        BTreeMap::from([("max_children".to_owned(), "0".to_owned())]),
    )]));

    mgr.ensure(v).await.unwrap();

    let on_disk = std::fs::read_to_string(dirs.config.join("php-fpm-8.3-5152.conf")).unwrap();
    assert!(on_disk.contains("pm.max_children = 16\n"), "got: {on_disk}");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn set_binaries_makes_a_runtime_install_visible() {
    let v = PhpVersion::new(8, 3);
    let spawner = FakeSpawner::new(vec![SpawnPlan {
        pid: 101,
        behavior: ChildBehavior::Lives,
    }]);
    let dirs = make_dirs();
    std::fs::create_dir_all(&dirs.config).unwrap();
    std::fs::create_dir_all(&dirs.state).unwrap();
    std::fs::create_dir_all(&dirs.runtime).unwrap();
    let mut mgr = PhpManager::new(
        spawner,
        FakeClock,
        FakeProbe::always_ok(),
        dirs,
        ActivePortBinder::default(),
        4242,
        BTreeMap::new(),
    );

    assert!(matches!(
        mgr.ensure(v).await,
        Err(PhpError::VersionNotInstalled { .. })
    ));

    let mut binaries = BTreeMap::new();
    binaries.insert(v, PathBuf::from("/usr/bin/true"));
    mgr.set_binaries(binaries);

    assert!(mgr.ensure(v).await.is_ok());
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn ensure_creates_missing_state_dir_for_logs() {
    let v = PhpVersion::new(8, 3);
    let tmp = tempfile::tempdir().unwrap();
    let dirs = kaarrot_platform::PlatformDirs {
        config: tmp.path().join("config"),
        data: tmp.path().join("data"),
        state: tmp.path().join("state"),
        cache: tmp.path().join("cache"),
        runtime: tmp.path().join("run"),
    };
    std::fs::create_dir_all(&dirs.runtime).unwrap();
    let spawner = FakeSpawner::new(vec![SpawnPlan {
        pid: 101,
        behavior: ChildBehavior::Lives,
    }]);
    let mut binaries = BTreeMap::new();
    binaries.insert(v, PathBuf::from("/usr/bin/true"));
    let mut mgr = PhpManager::new(
        spawner,
        FakeClock,
        FakeProbe::always_ok(),
        dirs.clone(),
        ActivePortBinder::default(),
        4242,
        binaries,
    );

    assert!(mgr.ensure(v).await.is_ok());
    assert!(
        dirs.state.is_dir(),
        "ensure() should have created the state dir"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn snapshots_empty_when_nothing_started() {
    let v = PhpVersion::new(8, 3);
    let spawner = FakeSpawner::new(vec![]);
    let mut mgr = make_manager(spawner, FakeProbe::always_ok(), v);
    assert!(mgr.snapshots().is_empty());
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn snapshots_report_running_pool_with_pid() {
    let v = PhpVersion::new(8, 3);
    let spawner = FakeSpawner::new(vec![SpawnPlan {
        pid: 101,
        behavior: ChildBehavior::Lives,
    }]);
    let mut mgr = make_manager(spawner, FakeProbe::always_ok(), v);
    mgr.ensure(v).await.unwrap();

    let snaps = mgr.snapshots();
    assert_eq!(snaps.len(), 1);
    assert_eq!(snaps[0].version, v);
    assert_eq!(snaps[0].state, PoolRunState::Running);
    assert_eq!(snaps[0].pid, Some(101));
    assert!(snaps[0].listen.is_some());
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn ensure_recovers_after_one_crash() {
    let v = PhpVersion::new(8, 3);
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
    let mut mgr = make_manager(spawner, FakeProbe::always_ok(), v);

    let _listen = mgr.ensure(v).await.unwrap();
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn ensure_surfaces_permanent_failure() {
    let v = PhpVersion::new(8, 3);
    let max = SupervisorPolicy::fpm().max_restart_attempts;
    let plans: Vec<SpawnPlan> = (0..=max + 2)
        .map(|i| SpawnPlan {
            pid: 100 + i,
            behavior: ChildBehavior::Crashes(ExitReason::Code(1)),
        })
        .collect();
    let spawner = FakeSpawner::new(plans);
    let mut mgr = make_manager(spawner, FakeProbe::always_refused(), v);

    let err = mgr.ensure(v).await.unwrap_err();
    assert!(
        matches!(err, PhpError::PermanentFailure { .. }),
        "got: {err:?}"
    );
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn stop_kills_running_pool() {
    let v = PhpVersion::new(8, 3);
    let spawner = FakeSpawner::new(vec![SpawnPlan {
        pid: 101,
        behavior: ChildBehavior::LivesUntilKilled,
    }]);
    let kills = spawner.kills_handle();
    let mut mgr = make_manager(spawner, FakeProbe::always_ok(), v);

    mgr.ensure(v).await.unwrap();
    mgr.stop(v).await.unwrap();

    let kills_now = kills.lock().await;
    assert!(
        kills_now.contains(&KillSignal::Term),
        "expected at least one SIGTERM, got {kills_now:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn stop_on_unmanaged_version_is_noop() {
    let v = PhpVersion::new(8, 3);
    let spawner = FakeSpawner::new(vec![]);
    let mut mgr = make_manager(spawner, FakeProbe::always_ok(), v);
    mgr.stop(v).await.unwrap();
    mgr.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn ensure_unknown_version_errors() {
    let v = PhpVersion::new(8, 3);
    let other = PhpVersion::new(7, 4);
    let spawner = FakeSpawner::new(vec![]);
    let mut mgr = make_manager(spawner, FakeProbe::always_ok(), v);
    let err = mgr.ensure(other).await.unwrap_err();
    assert!(
        matches!(err, PhpError::VersionNotInstalled { version } if version == other),
        "got: {err:?}"
    );
}

#[allow(dead_code)]
async fn _spawn_count_helper(s: &FakeSpawner) -> usize {
    s.spawn_count().await
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn restart_stops_then_starts_with_fresh_pid() {
    let v = PhpVersion::new(8, 3);
    let spawner = FakeSpawner::new(vec![
        SpawnPlan {
            pid: 201,
            behavior: ChildBehavior::LivesUntilKilled,
        },
        SpawnPlan {
            pid: 202,
            behavior: ChildBehavior::Lives,
        },
    ]);
    let mut mgr = make_manager(spawner, FakeProbe::always_ok(), v);

    mgr.ensure(v).await.unwrap();
    assert_eq!(mgr.snapshots()[0].pid, Some(201));

    mgr.restart(v).await.unwrap();
    let snaps = mgr.snapshots();
    assert_eq!(snaps.len(), 1);
    assert_eq!(snaps[0].state, PoolRunState::Running);
    assert_eq!(snaps[0].pid, Some(202));
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn shutdown_stops_every_running_pool() {
    let v83 = PhpVersion::new(8, 3);
    let v82 = PhpVersion::new(8, 2);
    let spawner = FakeSpawner::new(vec![
        SpawnPlan {
            pid: 301,
            behavior: ChildBehavior::LivesUntilKilled,
        },
        SpawnPlan {
            pid: 302,
            behavior: ChildBehavior::LivesUntilKilled,
        },
    ]);
    let kills = spawner.kills_handle();

    let dirs = make_dirs();
    std::fs::create_dir_all(&dirs.config).unwrap();
    std::fs::create_dir_all(&dirs.state).unwrap();
    std::fs::create_dir_all(&dirs.runtime).unwrap();
    let mut binaries = BTreeMap::new();
    binaries.insert(v83, PathBuf::from("/usr/bin/true"));
    binaries.insert(v82, PathBuf::from("/usr/bin/true"));
    let mut mgr = PhpManager::new(
        spawner,
        FakeClock,
        FakeProbe::always_ok(),
        dirs,
        ActivePortBinder::default(),
        1234,
        binaries,
    );

    mgr.ensure(v83).await.unwrap();
    mgr.ensure(v82).await.unwrap();
    assert_eq!(mgr.snapshots().len(), 2);

    mgr.shutdown().await.unwrap();

    assert!(mgr.snapshots().is_empty());
    let kills_now = kills.lock().await;
    assert!(
        kills_now.iter().filter(|k| **k == KillSignal::Term).count() >= 2,
        "expected a SIGTERM per pool, got {kills_now:?}"
    );
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn snapshots_report_failed_when_master_exited() {
    let v = PhpVersion::new(8, 3);
    let spawner = FakeSpawner::new(vec![SpawnPlan {
        pid: 401,
        behavior: ChildBehavior::LivesButTryWaitReportsExited(ExitReason::Code(1)),
    }]);
    let mut mgr = make_manager(spawner, FakeProbe::always_ok(), v);

    mgr.ensure(v).await.unwrap();
    let snaps = mgr.snapshots();
    assert_eq!(snaps.len(), 1);
    assert_eq!(snaps[0].state, PoolRunState::Failed);
    assert_eq!(snaps[0].pid, None);
    assert!(snaps[0].listen.is_some());
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn ensure_is_idempotent_without_respawning() {
    let v = PhpVersion::new(8, 3);
    let spawner = FakeSpawner::new(vec![SpawnPlan {
        pid: 501,
        behavior: ChildBehavior::Lives,
    }]);
    let mut mgr = make_manager(spawner, FakeProbe::always_ok(), v);

    let first = mgr.ensure(v).await.unwrap();
    let second = mgr.ensure(v).await.unwrap();
    assert_eq!(first, second);
    let snaps = mgr.snapshots();
    assert_eq!(snaps.len(), 1);
    assert_eq!(snaps[0].pid, Some(501));
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn stop_then_snapshot_is_empty() {
    let v = PhpVersion::new(8, 3);
    let spawner = FakeSpawner::new(vec![SpawnPlan {
        pid: 601,
        behavior: ChildBehavior::LivesUntilKilled,
    }]);
    let mut mgr = make_manager(spawner, FakeProbe::always_ok(), v);

    mgr.ensure(v).await.unwrap();
    mgr.stop(v).await.unwrap();
    assert!(mgr.snapshots().is_empty());
    mgr.stop(v).await.unwrap();
}
