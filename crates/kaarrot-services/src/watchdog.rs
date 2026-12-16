use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use async_trait::async_trait;
use chrono::Utc;
use tokio::sync::Mutex;

use kaarrot_ipc::Event as IpcEvent;
use kaarrot_platform::ctx::Ctx;

use crate::logging::{LogLevel, LogLine};
use crate::readiness::policy_for;
use crate::supervise::supervisor::{
    transition, Action, ErrorTag, Event, PoolState, SupervisorPolicy,
};
use crate::supervise::ExitReason;
use crate::ServiceStatus;

pub const DEFAULT_POLL: Duration = Duration::from_secs(2);

#[async_trait]
pub trait Supervised: Send + Sync + 'static {
    fn service_name(&self) -> &'static str;
    async fn start(&self, ctx: &Ctx) -> Result<ServiceStatus>;
    async fn stop(&self) -> Result<ServiceStatus>;
    async fn status(&self) -> Result<ServiceStatus>;
}

pub struct Watchdog {
    generations: Arc<Mutex<HashMap<&'static str, u64>>>,
    poll: Duration,
}

impl Default for Watchdog {
    fn default() -> Self {
        Self::new()
    }
}

impl Watchdog {
    #[must_use]
    pub fn new() -> Self {
        Self::with_poll(DEFAULT_POLL)
    }

    #[must_use]
    pub fn with_poll(poll: Duration) -> Self {
        Self {
            generations: Arc::new(Mutex::new(HashMap::new())),
            poll,
        }
    }

    pub async fn arm(&self, ctx: &Ctx, svc: Arc<dyn Supervised>) {
        let policy = policy_for(svc.service_name());
        self.arm_with(ctx, svc, policy).await;
    }

    async fn arm_with(&self, ctx: &Ctx, svc: Arc<dyn Supervised>, policy: SupervisorPolicy) {
        let name = svc.service_name();
        let generation = {
            let mut map = self.generations.lock().await;
            let slot = map.entry(name).or_insert(0);
            *slot += 1;
            *slot
        };
        let task = SupervisionTask {
            ctx: ctx.clone(),
            svc,
            generations: Arc::clone(&self.generations),
            generation,
            policy,
            poll: self.poll,
        };
        tokio::spawn(task.run());
    }

    pub async fn disarm(&self, name: &str) {
        let mut map = self.generations.lock().await;
        if let Some(slot) = map.get_mut(name) {
            *slot += 1;
        }
    }

    pub async fn is_armed(&self, name: &str) -> bool {
        self.generations.lock().await.contains_key(name)
    }
}

struct SupervisionTask {
    ctx: Ctx,
    svc: Arc<dyn Supervised>,
    generations: Arc<Mutex<HashMap<&'static str, u64>>>,
    generation: u64,
    policy: SupervisorPolicy,
    poll: Duration,
}

impl SupervisionTask {
    async fn current(&self) -> bool {
        self.generations
            .lock()
            .await
            .get(self.svc.service_name())
            .is_some_and(|g| *g == self.generation)
    }

    async fn rest(&self, d: Duration) -> bool {
        const HOP: Duration = Duration::from_millis(200);
        let mut left = d;
        loop {
            if !self.current().await {
                return false;
            }
            if left.is_zero() {
                return true;
            }
            let step = left.min(HOP);
            tokio::time::sleep(step).await;
            left = left.saturating_sub(step);
        }
    }

    fn log(&self, level: LogLevel, message: String) {
        self.ctx.emit(IpcEvent::ServiceLog(LogLine {
            service: self.svc.service_name().into(),
            level,
            message,
            timestamp: Utc::now().to_rfc3339(),
        }));
    }

    async fn run(self) {
        let name = self.svc.service_name();
        let mut state = PoolState::Running { pid: 0 };

        loop {
            if !self.rest(self.poll).await {
                return;
            }
            match self.svc.status().await {
                Ok(s) if s.running => {
                    state = PoolState::Running {
                        pid: s.pid.unwrap_or(0),
                    };
                    continue;
                }
                Ok(_) => {}
                Err(e) => {
                    tracing::warn!("watchdog could not read {name} status: {e}");
                    continue;
                }
            }

            tracing::warn!("{name} exited without being asked to — restarting");
            self.log(
                LogLevel::Error,
                format!("{name} stopped unexpectedly — attempting restart"),
            );
            if !self.recover(&mut state).await {
                return;
            }
        }
    }

    async fn recover(&self, state: &mut PoolState) -> bool {
        let name = self.svc.service_name();
        let mut pending = Event::Crashed {
            reason: ExitReason::Unknown,
        };

        loop {
            let (next, action) = transition(*state, pending, &self.policy);
            *state = next;

            match action {
                Action::Backoff { wait } => {
                    if !self.rest(wait).await {
                        return false;
                    }
                    pending = Event::BackoffElapsed;
                }
                Action::Spawn => match self.svc.start(&self.ctx).await {
                    Ok(status) => {
                        if !self.current().await {
                            let _ = self.svc.stop().await;
                            return false;
                        }
                        let (s, _) = transition(
                            *state,
                            Event::SpawnSucceeded {
                                pid: status.pid.unwrap_or(0),
                            },
                            &self.policy,
                        );
                        let (s, _) = transition(s, Event::HealthCheckOk, &self.policy);
                        *state = s;
                        tracing::info!("{name} restarted after an unexpected exit");
                        self.log(LogLevel::Notice, format!("{name} restarted"));
                        self.ctx.emit(IpcEvent::ServiceStarted(status));
                        return true;
                    }
                    Err(e) => {
                        tracing::warn!("watchdog restart of {name} failed: {e}");
                        self.log(LogLevel::Error, format!("restart failed: {e}"));
                        pending = Event::Crashed {
                            reason: ExitReason::Unknown,
                        };
                    }
                },
                Action::EmitError(tag) => {
                    let detail = match tag {
                        ErrorTag::PermanentFailure => {
                            "it failed to stay up across every retry".to_string()
                        }
                        ErrorTag::HealthCheckTimedOut => {
                            "it never became ready".to_string()
                        }
                    };
                    tracing::error!("giving up on {name}: {detail}");
                    self.log(
                        LogLevel::Error,
                        format!("{name} will not be restarted again — {detail}. Start it by hand once the cause is fixed."),
                    );
                    return false;
                }
                other => {
                    tracing::error!("watchdog for {name} got an unexpected action: {other:?}");
                    return false;
                }
            }
        }
    }
}

macro_rules! supervised {
    ($ty:ty, $name:literal) => {
        #[async_trait]
        impl Supervised for $ty {
            fn service_name(&self) -> &'static str {
                $name
            }
            async fn start(&self, ctx: &Ctx) -> Result<ServiceStatus> {
                <$ty>::start(self, ctx).await
            }
            async fn stop(&self) -> Result<ServiceStatus> {
                <$ty>::stop(self).await
            }
            async fn status(&self) -> Result<ServiceStatus> {
                <$ty>::status(self).await
            }
        }
    };
}

supervised!(crate::ApacheManager, "apache");
supervised!(crate::NginxManager, "nginx");
supervised!(crate::MysqlManager, "mysql");
supervised!(crate::MariadbManager, "mariadb");
supervised!(crate::PostgresManager, "postgres");
supervised!(crate::RedisManager, "redis");
supervised!(crate::MailpitManager, "mailpit");

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;
    use kaarrot_platform::ctx::EventSink;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct FakeService {
        alive: std::sync::atomic::AtomicBool,
        starts: AtomicUsize,
        stops: AtomicUsize,
        start_fails: bool,
    }

    impl FakeService {
        fn new(start_fails: bool) -> Arc<Self> {
            Arc::new(Self {
                alive: std::sync::atomic::AtomicBool::new(true),
                starts: AtomicUsize::new(0),
                stops: AtomicUsize::new(0),
                start_fails,
            })
        }

        fn kill(&self) {
            self.alive.store(false, Ordering::SeqCst);
        }

        fn starts(&self) -> usize {
            self.starts.load(Ordering::SeqCst)
        }

        fn stops(&self) -> usize {
            self.stops.load(Ordering::SeqCst)
        }

        fn status_now(&self) -> ServiceStatus {
            let running = self.alive.load(Ordering::SeqCst);
            ServiceStatus {
                name: "redis".into(),
                display_name: "Redis".into(),
                running,
                port: Some(6379),
                pid: running.then_some(4242),
                memory_mb: None,
                uptime_secs: None,
                version: None,
                conflict: false,
            }
        }
    }

    #[async_trait]
    impl Supervised for FakeService {
        fn service_name(&self) -> &'static str {
            "redis"
        }
        async fn start(&self, _ctx: &Ctx) -> Result<ServiceStatus> {
            self.starts.fetch_add(1, Ordering::SeqCst);
            if self.start_fails {
                return Err(anyhow::anyhow!("no binary"));
            }
            self.alive.store(true, Ordering::SeqCst);
            Ok(self.status_now())
        }
        async fn stop(&self) -> Result<ServiceStatus> {
            self.stops.fetch_add(1, Ordering::SeqCst);
            self.alive.store(false, Ordering::SeqCst);
            Ok(self.status_now())
        }
        async fn status(&self) -> Result<ServiceStatus> {
            Ok(self.status_now())
        }
    }

    struct SlowStart {
        gate: Arc<tokio::sync::Notify>,
        stops: AtomicUsize,
    }

    #[async_trait]
    impl Supervised for SlowStart {
        fn service_name(&self) -> &'static str {
            "redis"
        }
        async fn start(&self, _ctx: &Ctx) -> Result<ServiceStatus> {
            self.gate.notified().await;
            Ok(ServiceStatus::stopped("redis", "Redis", 6379))
        }
        async fn stop(&self) -> Result<ServiceStatus> {
            self.stops.fetch_add(1, Ordering::SeqCst);
            Ok(ServiceStatus::stopped("redis", "Redis", 6379))
        }
        async fn status(&self) -> Result<ServiceStatus> {
            Ok(ServiceStatus::stopped("redis", "Redis", 6379))
        }
    }

    #[derive(Default)]
    struct CountingSink(AtomicUsize);

    impl EventSink for CountingSink {
        fn emit(&self, _event: IpcEvent) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn ctx() -> Ctx {
        Ctx::with_dirs(
            std::env::temp_dir().join("kaarrot-watchdog-test"),
            None,
            Arc::new(CountingSink::default()),
        )
    }

    fn brisk() -> SupervisorPolicy {
        SupervisorPolicy {
            health_check_window: Duration::from_millis(200),
            backoff_initial: Duration::from_millis(10),
            backoff_max: Duration::from_millis(40),
            max_restart_attempts: 3,
            stop_grace: Duration::from_millis(50),
        }
    }

    fn quick_watchdog() -> Watchdog {
        Watchdog::with_poll(Duration::from_millis(20))
    }

    async fn eventually(label: &str, mut f: impl FnMut() -> bool) {
        for _ in 0..400 {
            if f() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("timed out waiting for: {label}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_crash_is_restarted() {
        let svc = FakeService::new(false);
        let wd = quick_watchdog();
        wd.arm_with(&ctx(), Arc::clone(&svc) as Arc<dyn Supervised>, brisk())
            .await;

        svc.kill();
        eventually("the service to be restarted", || svc.starts() >= 1).await;
        assert!(svc.status_now().running, "it must be back up");

        wd.disarm("redis").await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_service_that_will_not_start_is_given_up_on() {
        let svc = FakeService::new(true);
        let wd = quick_watchdog();
        wd.arm_with(&ctx(), Arc::clone(&svc) as Arc<dyn Supervised>, brisk())
            .await;

        svc.kill();
        eventually("the restart budget to be spent", || svc.starts() >= 2).await;

        tokio::time::sleep(Duration::from_millis(300)).await;
        let settled = svc.starts();
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(
            svc.starts(),
            settled,
            "the watchdog kept retrying past the policy budget"
        );
        assert!(
            settled <= brisk().max_restart_attempts as usize,
            "more attempts ({settled}) than the policy allows"
        );

        wd.disarm("redis").await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_disarmed_service_is_left_alone() {
        let svc = FakeService::new(false);
        let wd = quick_watchdog();
        wd.arm_with(&ctx(), Arc::clone(&svc) as Arc<dyn Supervised>, brisk())
            .await;
        wd.disarm("redis").await;
        svc.kill();

        tokio::time::sleep(Duration::from_millis(400)).await;
        assert_eq!(svc.starts(), 0, "a disarmed service must not be restarted");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_stop_during_a_restart_wins() {
        let gate = Arc::new(tokio::sync::Notify::new());
        let svc = Arc::new(SlowStart {
            gate: Arc::clone(&gate),
            stops: AtomicUsize::new(0),
        });
        let wd = quick_watchdog();
        wd.arm_with(&ctx(), Arc::clone(&svc) as Arc<dyn Supervised>, brisk())
            .await;

        tokio::time::sleep(Duration::from_millis(120)).await;
        wd.disarm("redis").await;
        gate.notify_waiters();

        eventually("the superseded restart to be undone", || {
            svc.stops.load(Ordering::SeqCst) >= 1
        })
        .await;
    }

    #[tokio::test]
    async fn disarm_of_an_unknown_service_is_harmless() {
        let wd = Watchdog::new();
        wd.disarm("nothing-here").await;
        assert!(!wd.is_armed("nothing-here").await);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn arming_twice_supersedes_rather_than_doubles() {
        let svc = FakeService::new(false);
        let wd = quick_watchdog();
        let handle = Arc::clone(&svc) as Arc<dyn Supervised>;
        wd.arm_with(&ctx(), Arc::clone(&handle), brisk()).await;
        wd.arm_with(&ctx(), handle, brisk()).await;
        assert!(wd.is_armed("redis").await);

        svc.kill();
        eventually("one restart", || svc.starts() >= 1).await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(svc.starts(), 1, "a superseded task kept running");
        assert_eq!(svc.stops(), 0);

        wd.disarm("redis").await;
    }
}
