use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use tokio::sync::{Mutex, Notify};

use crate::worker::{Worker, WorkerSpec};

#[derive(Clone, Debug)]
pub struct PoolConfig {
    pub min: usize,
    pub max: usize,
    pub idle_timeout: Duration,
    pub max_requests: u64,
    pub ready_timeout: Duration,
    pub rest_after: Duration,
}

fn floor(min: usize, quiet: Option<Duration>, rest_after: Duration) -> usize {
    match quiet {
        None => 0,
        Some(quiet) if !rest_after.is_zero() && quiet >= rest_after => 0,
        Some(_) => min.min(1),
    }
}

#[derive(Debug, Clone, Copy)]
struct WorkerView {
    served: u64,
    idle: Option<Duration>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Retire {
    Keep,
    Recycle,
    Idle,
}

fn retirement_plan(
    live: &[WorkerView],
    min: usize,
    max_requests: u64,
    idle_timeout: Duration,
) -> Vec<Retire> {
    let mut spare = live.len().saturating_sub(min);
    live.iter()
        .map(|w| {
            if max_requests > 0 && w.served >= max_requests {
                return Retire::Recycle;
            }
            if spare > 0 && w.idle.is_some_and(|idle| idle >= idle_timeout) {
                spare -= 1;
                return Retire::Idle;
            }
            Retire::Keep
        })
        .collect()
}

pub struct Lease {
    worker: Arc<Worker>,
    freed: Arc<Notify>,
}

impl Lease {
    pub fn port(&self) -> u16 {
        self.worker.port
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.worker.release();
        self.freed.notify_one();
    }
}

pub struct Pool {
    spec: WorkerSpec,
    cfg: PoolConfig,
    workers: Mutex<Vec<Arc<Worker>>>,
    spawning: AtomicUsize,
    freed: Arc<Notify>,
    base: Instant,
    last_request_ms: AtomicU64,
}

const QUEUE_WAIT: Duration = Duration::from_secs(60);

impl Pool {
    pub fn new(spec: WorkerSpec, cfg: PoolConfig) -> Self {
        Self {
            spec,
            cfg,
            workers: Mutex::new(Vec::new()),
            spawning: AtomicUsize::new(0),
            freed: Arc::new(Notify::new()),
            base: Instant::now(),
            last_request_ms: AtomicU64::new(0),
        }
    }

    fn age_ms(&self) -> u64 {
        u64::try_from(self.base.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    fn current_floor(&self) -> usize {
        let last = self.last_request_ms.load(Ordering::Acquire);
        let quiet = (last > 0).then(|| Duration::from_millis(self.age_ms().saturating_sub(last)));
        floor(self.cfg.min, quiet, self.cfg.rest_after)
    }

    pub async fn acquire(self: &Arc<Self>) -> Result<Lease> {
        self.last_request_ms.store(self.age_ms().max(1), Ordering::Release);
        let lease = |worker| Lease { worker, freed: Arc::clone(&self.freed) };
        let deadline = tokio::time::Instant::now() + QUEUE_WAIT;
        loop {
            if let Some(worker) = self.reserve_idle().await {
                return Ok(lease(worker));
            }

            let waking = self.is_empty().await;
            if self.claim_growth_slot().await {
                if waking {
                    let pool = Arc::clone(self);
                    tokio::spawn(async move { pool.top_up(pool.cfg.min).await });
                }
                let spawned = self.spawn_worker().await;
                self.spawning.fetch_sub(1, Ordering::AcqRel);
                match spawned {
                    Ok(worker) => {
                        worker.reserve();
                        return Ok(lease(worker));
                    }
                    Err(e) => tracing::warn!("could not add a worker under load: {e}"),
                }
            }

            if tokio::time::Instant::now() >= deadline {
                break;
            }
            let _ = tokio::time::timeout(Duration::from_millis(100), self.freed.notified()).await;
        }

        if let Some(worker) = self.reserve_least_busy().await {
            return Ok(lease(worker));
        }
        Err(anyhow!("no worker could be started or reused"))
    }

    async fn reserve_idle(&self) -> Option<Arc<Worker>> {
        let workers = self.workers.lock().await;
        let chosen = workers
            .iter()
            .find(|w| !w.is_retiring() && w.in_flight() == 0)?;
        chosen.reserve();
        Some(Arc::clone(chosen))
    }

    async fn reserve_least_busy(&self) -> Option<Arc<Worker>> {
        let workers = self.workers.lock().await;
        let chosen = workers
            .iter()
            .filter(|w| !w.is_retiring())
            .min_by_key(|w| w.in_flight())?;
        chosen.reserve();
        Some(Arc::clone(chosen))
    }

    async fn claim_growth_slot(&self) -> bool {
        let workers = self.workers.lock().await;
        if workers.len() + self.spawning.load(Ordering::Acquire) >= self.cfg.max {
            return false;
        }
        self.spawning.fetch_add(1, Ordering::AcqRel);
        true
    }

    async fn spawn_worker(&self) -> Result<Arc<Worker>> {
        let worker = Arc::new(Worker::spawn(&self.spec, self.cfg.ready_timeout).await?);
        let mut workers = self.workers.lock().await;
        workers.push(Arc::clone(&worker));
        tracing::debug!(port = worker.port, size = workers.len(), "worker added");
        Ok(worker)
    }

    async fn is_empty(&self) -> bool {
        self.spawning.load(Ordering::Acquire) == 0
            && self.workers.lock().await.iter().all(|w| w.is_retiring())
    }

    pub async fn self_check(&self) -> Result<()> {
        if !self.claim_growth_slot().await {
            return Ok(());
        }
        let spawned = self.spawn_worker().await;
        self.spawning.fetch_sub(1, Ordering::AcqRel);
        let worker = spawned?;

        {
            let mut workers = self.workers.lock().await;
            if self.last_request_ms.load(Ordering::Acquire) > 0 || worker.in_flight() > 0 {
                drop(workers);
                self.top_up(self.cfg.min).await;
                return Ok(());
            }
            worker.retire();
            workers.retain(|w| !Arc::ptr_eq(w, &worker));
        }
        worker.shutdown().await;
        Ok(())
    }

    async fn ensure_min(&self) {
        self.top_up(self.current_floor()).await;
    }

    async fn top_up(&self, target: usize) {
        loop {
            let live = {
                let workers = self.workers.lock().await;
                workers.iter().filter(|w| !w.is_retiring()).count()
            } + self.spawning.load(Ordering::Acquire);
            if live >= target {
                return;
            }
            if !self.claim_growth_slot().await {
                return;
            }
            let spawned = self.spawn_worker().await;
            self.spawning.fetch_sub(1, Ordering::AcqRel);
            if let Err(e) = spawned {
                tracing::warn!("could not start a spare worker: {e}");
                return;
            }
        }
    }

    pub async fn maintain(&self) {
        let snapshot: Vec<Arc<Worker>> = { self.workers.lock().await.clone() };

        let mut doomed: Vec<Arc<Worker>> = Vec::new();
        for worker in &snapshot {
            if worker.has_exited().await {
                tracing::warn!(port = worker.port, "worker exited on its own");
                doomed.push(Arc::clone(worker));
            } else if worker.is_retiring() && worker.in_flight() == 0 {
                doomed.push(Arc::clone(worker));
            }
        }

        let live: Vec<&Arc<Worker>> = snapshot
            .iter()
            .filter(|w| !w.is_retiring() && !doomed.iter().any(|d| Arc::ptr_eq(d, w)))
            .collect();
        let views: Vec<WorkerView> = live
            .iter()
            .map(|w| WorkerView {
                served: w.served(),
                idle: w.idle_for(),
            })
            .collect();
        let plan = retirement_plan(
            &views,
            self.current_floor(),
            self.cfg.max_requests,
            self.cfg.idle_timeout,
        );

        for (worker, decision) in live.into_iter().zip(plan) {
            match decision {
                Retire::Keep => continue,
                Retire::Recycle => {
                    tracing::debug!(port = worker.port, served = worker.served(), "recycling worker")
                }
                Retire::Idle => tracing::debug!(port = worker.port, "retiring idle worker"),
            }
            worker.retire();

            if worker.in_flight() == 0 {
                doomed.push(Arc::clone(worker));
            }
        }

        if !doomed.is_empty() {
            let mut workers = self.workers.lock().await;
            workers.retain(|w| !doomed.iter().any(|d| Arc::ptr_eq(d, w)));
        }
        for worker in doomed {
            worker.shutdown().await;
        }

        self.ensure_min().await;
    }

    pub async fn evict(&self, port: u16) {
        let mut workers = self.workers.lock().await;
        let Some(idx) = workers.iter().position(|w| w.port == port) else {
            return;
        };
        let worker = workers.remove(idx);
        drop(workers);
        tracing::warn!(port, "worker unreachable — removed from the pool");
        worker.shutdown().await;
    }

    pub async fn status(&self) -> serde_json::Value {
        let workers = self.workers.lock().await;
        let in_flight: usize = workers.iter().map(|w| w.in_flight()).sum();
        let live = workers.iter().filter(|w| !w.is_retiring()).count();
        serde_json::json!({
            "workers": workers.iter().map(|w| w.status()).collect::<Vec<_>>(),
            "live": live,
            "draining": workers.len() - live,
            "in_flight": in_flight,
            "min": self.cfg.min,
            "max": self.cfg.max,
        })
    }

    pub async fn shutdown(&self) {
        let workers: Vec<Arc<Worker>> = { self.workers.lock().await.drain(..).collect() };
        for worker in workers {
            worker.shutdown().await;
        }
    }

    pub async fn in_flight(&self) -> usize {
        self.workers.lock().await.iter().map(|w| w.in_flight()).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TIMEOUT: Duration = Duration::from_secs(60);

    fn idle(secs: u64) -> WorkerView {
        WorkerView {
            served: 0,
            idle: Some(Duration::from_secs(secs)),
        }
    }

    fn busy() -> WorkerView {
        WorkerView {
            served: 0,
            idle: None,
        }
    }

    #[test]
    fn the_floor_is_zero_until_used_one_in_use_and_zero_after_a_rest() {
        let rest = Duration::from_secs(300);
        let quiet = |secs| Some(Duration::from_secs(secs));
        assert_eq!(floor(2, None, rest), 0);
        assert_eq!(floor(2, quiet(0), rest), 1);
        assert_eq!(floor(2, quiet(299), rest), 1);
        assert_eq!(floor(2, quiet(300), rest), 0);
        assert_eq!(floor(2, quiet(86_400), Duration::ZERO), 1);
        let plan = retirement_plan(&[idle(61), idle(61)], floor(2, quiet(61), rest), 0, TIMEOUT);
        assert_eq!(plan.iter().filter(|d| **d == Retire::Idle).count(), 1);
        let plan = retirement_plan(&[idle(300)], floor(2, quiet(300), rest), 0, TIMEOUT);
        assert_eq!(plan, vec![Retire::Idle]);
    }

    async fn live(pool: &Pool) -> u64 {
        pool.status().await["live"].as_u64().unwrap_or(u64::MAX)
    }

    #[tokio::test]
    #[allow(clippy::unwrap_used)]
    async fn a_real_pool_wakes_thins_rests_and_queues() {
        let Some(php_cgi) = std::env::var_os("KAARROT_TEST_PHP_CGI") else { return };
        let spec = WorkerSpec { php_cgi: php_cgi.into(), ini: None, ini_scan_dir: None };
        let pool = Arc::new(Pool::new(
            spec,
            PoolConfig {
                min: 2,
                max: 2,
                idle_timeout: Duration::from_secs(2),
                max_requests: 0,
                ready_timeout: Duration::from_secs(20),
                rest_after: Duration::from_secs(6),
            },
        ));

        pool.self_check().await.unwrap();
        assert_eq!(live(&pool).await, 0, "the start-up check leaves nothing running");
        pool.maintain().await;
        assert_eq!(live(&pool).await, 0, "nothing runs before the first request");

        let first = pool.acquire().await.unwrap();
        for _ in 0..100 {
            if live(&pool).await == 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(live(&pool).await, 2, "the first request brings a spare with it");

        let second = pool.acquire().await.unwrap();
        let third = tokio::spawn({
            let pool = Arc::clone(&pool);
            async move { pool.acquire().await.map(|l| l.port()) }
        });
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(!third.is_finished(), "a request at the ceiling waits");
        let freed = first.port();
        drop(first);
        let got = tokio::time::timeout(Duration::from_secs(5), third).await.unwrap().unwrap().unwrap();
        assert_eq!(got, freed, "it gets the worker that came free");
        drop(second);

        tokio::time::sleep(Duration::from_secs(3)).await;
        pool.maintain().await;
        assert_eq!(live(&pool).await, 1, "quiet: the spare goes, one stays");

        tokio::time::sleep(Duration::from_secs(4)).await;
        pool.maintain().await;
        assert_eq!(live(&pool).await, 0, "after the rest period the last one goes");

        pool.self_check().await.unwrap();
        assert_eq!(live(&pool).await, 2, "with a request seen, the checked worker stays");

        pool.shutdown().await;
    }

    #[test]
    fn idle_workers_above_the_minimum_are_retired() {
        let live = [idle(120), idle(120), idle(120), idle(120)];
        let plan = retirement_plan(&live, 2, 0, TIMEOUT);
        assert_eq!(
            plan.iter().filter(|d| **d == Retire::Idle).count(),
            2,
            "must shrink to the minimum, no further"
        );
    }

    #[test]
    fn the_minimum_is_never_breached_by_idling() {
        let live = [idle(120), idle(120)];
        let plan = retirement_plan(&live, 2, 0, TIMEOUT);
        assert!(plan.iter().all(|d| *d == Retire::Keep));
    }

    #[test]
    fn busy_workers_are_never_retired() {
        let live = [busy(), busy(), busy(), busy()];
        let plan = retirement_plan(&live, 1, 0, TIMEOUT);
        assert!(plan.iter().all(|d| *d == Retire::Keep));
    }

    #[test]
    fn a_worker_that_has_not_been_idle_long_enough_stays() {
        let live = [idle(5), idle(5), idle(5)];
        let plan = retirement_plan(&live, 1, 0, TIMEOUT);
        assert!(plan.iter().all(|d| *d == Retire::Keep));
    }

    #[test]
    fn recycling_ignores_the_minimum_and_busyness() {
        let live = [
            WorkerView { served: 500, idle: None },
            WorkerView { served: 0, idle: None },
        ];
        let plan = retirement_plan(&live, 2, 500, TIMEOUT);
        assert_eq!(plan[0], Retire::Recycle);
        assert_eq!(plan[1], Retire::Keep);
    }

    #[test]
    fn recycling_is_off_when_the_quota_is_zero() {
        let live = [WorkerView { served: u64::MAX, idle: None }];
        let plan = retirement_plan(&live, 1, 0, TIMEOUT);
        assert_eq!(plan[0], Retire::Keep);
    }
}
