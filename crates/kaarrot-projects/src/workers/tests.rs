#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::VecDeque;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use sqlx::SqlitePool;

use kaarrot_core::{WorkerKind, WorkerState};
use kaarrot_ipc::Event;
use kaarrot_platform::ctx::{Ctx, EventSink};
use kaarrot_services::supervise::supervisor::{KillSignal, StopProtocol, SupervisorPolicy};
use kaarrot_services::supervise::{ChildHandle, Clock, ExitReason, ProcessSpawner};

use super::*;

#[derive(Clone, Copy, Debug)]
enum Life {
    Stays,
    Exits(Duration, i32),
}

struct FakeChild {
    pid: u32,
    life: Life,
    killed: Arc<AtomicBool>,
    born: Instant,
}

#[async_trait]
impl ChildHandle for FakeChild {
    fn id(&self) -> u32 {
        self.pid
    }
    fn try_wait(&mut self) -> Result<Option<ExitReason>, io::Error> {
        if self.killed.load(Ordering::SeqCst) {
            return Ok(Some(ExitReason::Code(1)));
        }
        Ok(match self.life {
            Life::Exits(after, code) if self.born.elapsed() >= after => Some(ExitReason::Code(code)),
            _ => None,
        })
    }
    async fn wait(&mut self) -> Result<ExitReason, io::Error> {
        loop {
            if let Some(reason) = self.try_wait()? {
                return Ok(reason);
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
    async fn kill(&mut self, _: KillSignal, _: StopProtocol) -> Result<(), io::Error> {
        self.killed.store(true, Ordering::SeqCst);
        Ok(())
    }
}

#[derive(Clone, Debug)]
struct Seen {
    program: String,
    args: Vec<String>,
    cwd: Option<String>,
    env: Vec<(String, String)>,
}

#[derive(Default)]
struct Script {
    lives: Mutex<VecDeque<Life>>,
    seen: Mutex<Vec<Seen>>,
    refuse: Mutex<Option<io::ErrorKind>>,
}

#[derive(Clone)]
struct FakeSpawner(Arc<Script>);

impl ProcessSpawner for FakeSpawner {
    type Child = FakeChild;
    fn spawn(&self, cmd: std::process::Command) -> Result<FakeChild, io::Error> {
        if let Some(kind) = *self.0.refuse.lock().unwrap() {
            return Err(io::Error::from(kind));
        }
        let mut seen = self.0.seen.lock().unwrap();
        seen.push(Seen {
            program: cmd.get_program().to_string_lossy().into_owned(),
            args: cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect(),
            cwd: cmd.get_current_dir().map(|d| d.display().to_string()),
            env: cmd
                .get_envs()
                .map(|(k, v)| {
                    (
                        k.to_string_lossy().into_owned(),
                        v.map(|v| v.to_string_lossy().into_owned()).unwrap_or_default(),
                    )
                })
                .collect(),
        });
        let life = self.0.lives.lock().unwrap().pop_front().unwrap_or(Life::Stays);
        Ok(FakeChild {
            pid: 1000 + u32::try_from(seen.len()).unwrap(),
            life,
            killed: Arc::new(AtomicBool::new(false)),
            born: Instant::now(),
        })
    }
}

struct Now;
impl Clock for Now {
    fn now(&self) -> Instant {
        Instant::now()
    }
}

#[derive(Default)]
struct Recorder(Mutex<Vec<kaarrot_core::WorkerInfo>>);
impl EventSink for Recorder {
    fn emit(&self, event: Event) {
        if let Event::WorkerChanged(w) = event {
            self.0.lock().unwrap().push(w);
        }
    }
}

fn quick_policy() -> SupervisorPolicy {
    SupervisorPolicy {
        health_check_window: Duration::from_secs(5),
        backoff_initial: Duration::from_millis(10),
        backoff_max: Duration::from_millis(40),
        max_restart_attempts: 3,
        stop_grace: Duration::from_millis(200),
    }
}

const SETTLE: Duration = Duration::from_millis(60);

struct Rig {
    workers: Workers<FakeSpawner, Now>,
    script: Arc<Script>,
    ctx: Ctx,
    events: Arc<Recorder>,
    db: SqlitePool,
    root: std::path::PathBuf,
    _tmp: tempfile::TempDir,
}

async fn rig() -> Rig {
    let tmp = tempfile::tempdir().unwrap();
    let events = Arc::new(Recorder::default());
    let ctx = Ctx::with_dirs(
        tmp.path().join("data"),
        Some(tmp.path().join("home")),
        Arc::clone(&events) as Arc<dyn EventSink>,
    );
    let db = SqlitePool::connect("sqlite::memory:").await.unwrap();
    kaarrot_db::sqlite::MIGRATOR.run(&db).await.unwrap();
    let script = Arc::new(Script::default());
    Rig {
        workers: Workers::with(FakeSpawner(Arc::clone(&script)), Now, quick_policy(), SETTLE),
        script,
        ctx,
        events,
        db,
        root: tmp.path().to_path_buf(),
        _tmp: tmp,
    }
}

impl Rig {
    async fn project(&self, id: &str, app_type: &str) -> std::path::PathBuf {
        let folder = self.root.join("sites").join(id);
        std::fs::create_dir_all(&folder).unwrap();
        sqlx::query(
            "INSERT INTO projects (id, name, domain, php_version, root_path, app_type, created_at, updated_at)
             VALUES (?, ?, ?, '8.3', ?, ?, '2026-10-20', '2026-10-20')",
        )
        .bind(id)
        .bind(id)
        .bind(format!("{id}.test"))
        .bind(folder.display().to_string())
        .bind(app_type)
        .execute(&self.db)
        .await
        .unwrap();
        folder
    }

    async fn laravel(&self, id: &str, horizon: bool) -> std::path::PathBuf {
        let folder = self.project(id, "laravel").await;
        std::fs::write(folder.join("artisan"), "<?php").unwrap();
        std::fs::create_dir_all(folder.join("vendor").join("laravel").join("framework")).unwrap();
        std::fs::write(folder.join("vendor").join("autoload.php"), "<?php").unwrap();
        if horizon {
            std::fs::create_dir_all(folder.join("vendor").join("laravel").join("horizon")).unwrap();
        }
        self.install_php().await;
        folder
    }

    async fn install_php(&self) {
        let php = self.root.join("php-8.3").join("8.3.30");
        std::fs::create_dir_all(php.join("ext")).unwrap();
        std::fs::write(php.join(kaarrot_tooling::php_env::php_exe_name()), "").unwrap();
        std::fs::write(php.join("php.ini"), "").unwrap();
        sqlx::query("INSERT OR IGNORE INTO binaries VALUES ('php-8.3', '8.3.30', ?, '2026-10-20')")
            .bind(self.root.join("php-8.3").display().to_string())
            .execute(&self.db)
            .await
            .unwrap();
    }

    fn runtime(&self, id: &str, kind: WorkerKind) -> Option<Runtime> {
        lock(&self.workers.live)
            .get(&(id.to_owned(), kind))
            .map(|l| lock(&l.runtime).clone())
    }

    fn spawns(&self) -> Vec<Seen> {
        self.script.seen.lock().unwrap().clone()
    }

    async fn reaches(&self, id: &str, kind: WorkerKind, state: WorkerState) -> Runtime {
        for _ in 0..400 {
            if let Some(rt) = self.runtime(id, kind) {
                if rt.state == state {
                    return rt;
                }
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("{kind:?} never reached {state:?}; last: {:?}", self.runtime(id, kind));
    }

    fn spec(&self, id: &str, kind: WorkerKind) -> LaunchSpec {
        LaunchSpec {
            program: self.root.join("php.exe"),
            args: pure::artisan_args(kind, &[]),
            cwd: self.root.clone(),
            env: vec![],
            log: kaarrot_services::logging::worker_log_path(&self.ctx, id, kind.as_str()).unwrap(),
        }
    }

    async fn log(&self, id: &str, kind: WorkerKind) -> Vec<String> {
        self.workers
            .tail(&self.ctx, id, kind, 100)
            .await
            .unwrap()
            .into_iter()
            .map(|l| l.message)
            .collect()
    }
}

fn config() -> BeginConfig {
    BeginConfig {
        enabled: true,
        extra_args: String::new(),
        command: "php artisan queue:work".into(),
    }
}

#[tokio::test]
async fn a_worker_comes_up_reports_its_uptime_and_stops_on_request() {
    let r = rig().await;
    assert!(r.workers.begin(&r.ctx, "p1", WorkerKind::Queue, r.spec("p1", WorkerKind::Queue), config()));
    assert!(!r.workers.begin(&r.ctx, "p1", WorkerKind::Queue, r.spec("p1", WorkerKind::Queue), config()));

    let up = r.reaches("p1", WorkerKind::Queue, WorkerState::Running).await;
    assert_eq!(up.pid, Some(1001));
    assert_eq!(uptime(&up, Instant::now() + Duration::from_secs(90)), Some(90));
    assert_eq!(r.spawns().len(), 1);

    r.workers.stop_locked("p1", WorkerKind::Queue).await;
    assert!(r.runtime("p1", WorkerKind::Queue).is_none());
    let states: Vec<WorkerState> = r.events.0.lock().unwrap().iter().map(|w| w.state).collect();
    assert_eq!(states.first(), Some(&WorkerState::Starting));
    assert!(states.contains(&WorkerState::Running));
    assert_eq!(states.last(), Some(&WorkerState::Stopped));

    let log = r.log("p1", WorkerKind::Queue).await;
    assert!(log.first().unwrap().starts_with("started `php artisan queue:work` (pid 1001)"), "{log:?}");
    assert_eq!(log.last().map(String::as_str), Some("stopped"));
}

#[tokio::test]
async fn a_worker_that_exits_after_coming_up_is_started_again() {
    let r = rig().await;
    {
        let mut lives = r.script.lives.lock().unwrap();
        for _ in 0..5 {
            lives.push_back(Life::Exits(SETTLE * 2, 0));
        }
    }
    r.workers.begin(&r.ctx, "p1", WorkerKind::Queue, r.spec("p1", WorkerKind::Queue), config());

    for _ in 0..400 {
        if r.spawns().len() >= 5 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(r.spawns().len() >= 5, "only {} spawns", r.spawns().len());
    let rt = r.reaches("p1", WorkerKind::Queue, WorkerState::Running).await;
    assert!(rt.restarts >= 4, "{rt:?}");
    let log = r.log("p1", WorkerKind::Queue).await;
    assert!(log.iter().any(|l| l.starts_with("exited (exit 0) — restarting in")), "{log:?}");
    r.workers.shutdown().await;
}

#[tokio::test]
async fn a_worker_that_keeps_dying_at_start_is_given_up_on() {
    let r = rig().await;
    {
        let mut lives = r.script.lives.lock().unwrap();
        for _ in 0..10 {
            lives.push_back(Life::Exits(Duration::from_millis(1), 255));
        }
    }
    r.workers.begin(&r.ctx, "p1", WorkerKind::Schedule, r.spec("p1", WorkerKind::Schedule), config());

    let failed = r.reaches("p1", WorkerKind::Schedule, WorkerState::Failed).await;
    assert_eq!(r.spawns().len(), 3, "the policy allows three tries");
    assert!(failed.last_error.unwrap().contains("exit 255"));
    for _ in 0..200 {
        if !r.workers.is_live("p1", WorkerKind::Schedule) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(!r.workers.is_live("p1", WorkerKind::Schedule));
    assert!(lock(&r.workers.start_errors).contains_key(&("p1".to_owned(), WorkerKind::Schedule)));
    let log = r.log("p1", WorkerKind::Schedule).await;
    assert!(log.last().unwrap().contains("gave up"), "{log:?}");
}

#[tokio::test]
async fn a_missing_interpreter_fails_at_once_instead_of_retrying() {
    let r = rig().await;
    *r.script.refuse.lock().unwrap() = Some(io::ErrorKind::NotFound);
    r.workers.begin(&r.ctx, "p1", WorkerKind::Queue, r.spec("p1", WorkerKind::Queue), config());
    let failed = r.reaches("p1", WorkerKind::Queue, WorkerState::Failed).await;
    assert!(failed.last_error.unwrap().contains("reinstall the project's PHP"));
    assert_eq!(failed.restarts, 0);
}

#[tokio::test]
async fn a_stop_while_waiting_to_restart_ends_the_wait() {
    let r = rig().await;
    let mut policy = quick_policy();
    policy.backoff_initial = Duration::from_secs(60);
    policy.backoff_max = Duration::from_secs(60);
    let workers = Workers::with(FakeSpawner(Arc::clone(&r.script)), Now, policy, SETTLE);
    r.script.lives.lock().unwrap().push_back(Life::Exits(Duration::from_millis(1), 1));
    workers.begin(&r.ctx, "p1", WorkerKind::Queue, r.spec("p1", WorkerKind::Queue), config());
    for _ in 0..400 {
        let backing_off = lock(&workers.live)
            .get(&("p1".to_owned(), WorkerKind::Queue))
            .is_some_and(|l| lock(&l.runtime).state == WorkerState::BackingOff);
        if backing_off {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let started = Instant::now();
    workers.stop_locked("p1", WorkerKind::Queue).await;
    assert!(started.elapsed() < Duration::from_secs(5), "the stop waited out the backoff");
}

#[tokio::test]
async fn only_laravel_projects_have_workers() {
    let r = rig().await;
    r.project("wp", "wordpress").await;
    let err = r.workers.list(&r.db, "wp").await.unwrap_err();
    assert!(err.contains("Laravel"), "{err}");
    assert!(r.workers.list(&r.db, "nope").await.is_err());
    assert!(r.workers.list(&r.db, "../x").await.unwrap_err().contains("not a project id"));
}

#[tokio::test]
async fn a_project_without_dependencies_is_refused_before_anything_spawns() {
    let r = rig().await;
    let folder = r.project("p1", "laravel").await;
    std::fs::write(folder.join("artisan"), "<?php").unwrap();

    let list = r.workers.list(&r.db, "p1").await.unwrap();
    assert_eq!(list.iter().map(|w| w.kind).collect::<Vec<_>>(), WorkerKind::ALL.to_vec());
    assert!(list.iter().all(|w| w.state == WorkerState::Stopped && !w.enabled));
    assert!(list[0].blocked.as_deref().unwrap().contains("composer install"));
    assert_eq!(list[0].command, "php artisan queue:work --tries=3 --timeout=90 --sleep=3");

    let err = r
        .workers
        .set_enabled(&r.ctx, &r.db, "p1", WorkerKind::Queue, true)
        .await
        .unwrap_err();
    assert!(err.contains("composer install"), "{err}");
    assert!(r.spawns().is_empty());
    assert!(!r.workers.list(&r.db, "p1").await.unwrap()[0].enabled, "nothing was saved");
}

#[tokio::test]
async fn enabling_runs_artisan_under_the_projects_php_in_its_folder() {
    let r = rig().await;
    let folder = r.laravel("p1", false).await;
    r.workers
        .set_extra_args(&r.ctx, &r.db, "p1", WorkerKind::Queue, "  --queue=emails --tries=5 ")
        .await
        .unwrap();

    let list = r
        .workers
        .set_enabled(&r.ctx, &r.db, "p1", WorkerKind::Queue, true)
        .await
        .unwrap();
    assert!(list[0].enabled);
    assert_eq!(list[0].extra_args, "--queue=emails --tries=5");

    let seen = r.spawns();
    assert_eq!(seen.len(), 1);
    let cmd = &seen[0];
    assert!(cmd.program.ends_with(&kaarrot_tooling::php_env::php_exe_name()), "{cmd:?}");
    assert!(cmd.program.contains("8.3.30"), "{cmd:?}");
    assert_eq!(
        cmd.args,
        ["artisan", "queue:work", "--timeout=90", "--sleep=3", "--queue=emails", "--tries=5"]
    );
    assert_eq!(cmd.cwd.as_deref(), Some(folder.display().to_string().as_str()));
    assert!(cmd.env.iter().any(|(k, v)| k == "PHPRC" && v.ends_with("php.ini")), "{cmd:?}");
    assert!(cmd.env.iter().any(|(k, _)| k == "PATH"), "{cmd:?}");

    r.reaches("p1", WorkerKind::Queue, WorkerState::Running).await;
    let listed = &r.workers.list(&r.db, "p1").await.unwrap()[0];
    assert_eq!(listed.state, WorkerState::Running);
    assert_eq!(listed.command, "php artisan queue:work --timeout=90 --sleep=3 --queue=emails --tries=5");

    let list = r
        .workers
        .set_enabled(&r.ctx, &r.db, "p1", WorkerKind::Queue, false)
        .await
        .unwrap();
    assert!(!list[0].enabled);
    assert_eq!(list[0].state, WorkerState::Stopped);
    assert!(r.runtime("p1", WorkerKind::Queue).is_none());
}

#[tokio::test]
async fn bad_extra_args_are_refused_and_not_saved() {
    let r = rig().await;
    r.laravel("p1", false).await;
    let err = r
        .workers
        .set_extra_args(&r.ctx, &r.db, "p1", WorkerKind::Queue, "--queue=a | tee x")
        .await
        .unwrap_err();
    assert!(err.contains("shell operator"), "{err}");
    assert_eq!(r.workers.list(&r.db, "p1").await.unwrap()[0].extra_args, "");
}

#[tokio::test]
async fn horizon_without_pcntl_is_refused_and_the_queue_keeps_running() {
    let mut r = rig().await;
    r.workers.php_has_pcntl = false;
    r.laravel("p1", true).await;
    r.workers
        .set_enabled(&r.ctx, &r.db, "p1", WorkerKind::Queue, true)
        .await
        .unwrap();
    let list = r.workers.list(&r.db, "p1").await.unwrap();
    assert!(list[2].blocked.as_deref().unwrap().contains("pcntl"));
    let err = r
        .workers
        .set_enabled(&r.ctx, &r.db, "p1", WorkerKind::Horizon, true)
        .await
        .unwrap_err();
    assert!(err.contains("pcntl"), "{err}");
    let list = r.workers.list(&r.db, "p1").await.unwrap();
    assert!(list[0].enabled, "the queue worker stays on");
    assert!(!list[2].enabled);
    r.workers.shutdown().await;
}

#[tokio::test]
async fn horizon_replaces_the_queue_worker() {
    let mut r = rig().await;
    r.workers.php_has_pcntl = true;
    r.laravel("plain", false).await;
    let list = r.workers.list(&r.db, "plain").await.unwrap();
    assert!(list[2].blocked.as_deref().unwrap().contains("laravel/horizon"));

    r.laravel("p1", true).await;
    r.workers
        .set_enabled(&r.ctx, &r.db, "p1", WorkerKind::Queue, true)
        .await
        .unwrap();
    r.reaches("p1", WorkerKind::Queue, WorkerState::Running).await;

    let list = r
        .workers
        .set_enabled(&r.ctx, &r.db, "p1", WorkerKind::Horizon, true)
        .await
        .unwrap();
    let queue = &list[0];
    assert!(!queue.enabled);
    assert_eq!(queue.state, WorkerState::Stopped);
    assert!(queue.blocked.as_deref().unwrap().contains("Horizon runs"));
    assert!(list[2].enabled);
    let err = r
        .workers
        .start(&r.ctx, &r.db, "p1", WorkerKind::Queue)
        .await
        .unwrap_err();
    assert!(err.contains("Horizon"), "{err}");
    r.workers.shutdown().await;
}

#[tokio::test]
async fn the_daemon_start_resumes_enabled_workers_and_reports_the_ones_it_cannot() {
    let r = rig().await;
    r.laravel("good", false).await;
    let broken = r.laravel("broken", false).await;
    for id in ["good", "broken"] {
        sqlx::query("INSERT INTO project_workers (project_id, kind, enabled) VALUES (?, 'schedule', 1)")
            .bind(id)
            .execute(&r.db)
            .await
            .unwrap();
    }
    std::fs::remove_dir_all(broken.join("vendor")).unwrap();

    r.workers.start_enabled(&r.ctx, &r.db).await;
    r.reaches("good", WorkerKind::Schedule, WorkerState::Running).await;
    assert_eq!(r.spawns().len(), 1, "the broken project spawned nothing");

    let broken_schedule = &r.workers.list(&r.db, "broken").await.unwrap()[1];
    assert_eq!(broken_schedule.state, WorkerState::Failed);
    assert!(broken_schedule.last_error.as_deref().unwrap().contains("composer install"));
    assert!(r.log("broken", WorkerKind::Schedule).await[0].starts_with("could not start:"));

    let stopped = r.workers.stop_project("good").await;
    assert_eq!(stopped, vec![WorkerKind::Schedule]);
    assert!(r.runtime("good", WorkerKind::Schedule).is_none());
    r.workers.resume(&r.ctx, &r.db, "good", &stopped).await;
    r.reaches("good", WorkerKind::Schedule, WorkerState::Running).await;

    r.workers.restart_project(&r.ctx, &r.db, "good").await;
    r.reaches("good", WorkerKind::Schedule, WorkerState::Running).await;
    assert_eq!(r.spawns().len(), 3);
    r.workers.shutdown().await;
    assert!(lock(&r.workers.live).is_empty());
}

#[tokio::test]
async fn a_log_tail_refuses_an_unsafe_id() {
    let r = rig().await;
    assert!(r.workers.tail(&r.ctx, "../../x", WorkerKind::Queue, 10).await.is_err());
    assert!(r.workers.tail(&r.ctx, "p1", WorkerKind::Queue, 10).await.unwrap().is_empty());
}
