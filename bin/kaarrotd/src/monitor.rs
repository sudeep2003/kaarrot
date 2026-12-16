use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::interval;

use kaarrot_platform::ctx::Ctx;
use kaarrot_platform::sysmetrics::SystemSampler;
use kaarrot_services::Orchestrator;
use kaarrot_ipc::Event;

const POLL_SECS: u64 = 5;

pub fn start_monitor(
    ctx: Ctx,
    orchestrator: Arc<Orchestrator>,
    mut shutdown: watch::Receiver<bool>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut sampler = SystemSampler::new();
        let mut tick = interval(Duration::from_secs(POLL_SECS));
        loop {
            tokio::select! {
                _ = tick.tick() => {}
                () = crate::signals::shutdown_requested(&mut shutdown) => {
                    tracing::debug!("metrics monitor stopping");
                    return;
                }
            }
            match orchestrator.status_all().await {
                Ok(statuses) => ctx.emit(Event::ServiceMetrics(statuses)),
                Err(e) => tracing::warn!("monitor: status_all failed: {e}"),
            }
            ctx.emit(Event::SystemMetrics(sampler.sample()));
        }
    })
}
