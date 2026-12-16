use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use notify_debouncer_mini::notify::{RecursiveMode, Watcher};
use notify_debouncer_mini::{new_debouncer, DebounceEventResult};
use tokio::sync::watch;

use crate::base::startup;
use crate::base::state::DaemonState;

const DEBOUNCE: Duration = Duration::from_millis(500);

pub async fn run(state: Arc<DaemonState>, mut shutdown_rx: watch::Receiver<bool>) {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<()>();
    let mut debouncer = match new_debouncer(DEBOUNCE, move |res: DebounceEventResult| {
        let _ = res;
        let _ = tx.send(());
    }) {
        Ok(d) => d,
        Err(e) => {
            tracing::warn!(error = %e, "filesystem watcher unavailable; sites refresh on mutation/restart only");
            return;
        }
    };

    let mut watched: HashSet<PathBuf> = HashSet::new();
    if let Some(desired) = recompute(&state).await {
        reconcile(debouncer.watcher(), &mut watched, &desired);
    }

    loop {
        let wake = tokio::select! {
            _ = rx.recv() => true,
            () = state.watch_dirty.notified() => true,
            _ = shutdown_rx.changed() => false,
        };
        if !wake {
            break;
        }
        if let Some(desired) = recompute(&state).await {
            reconcile(debouncer.watcher(), &mut watched, &desired);
        }
    }
}

async fn recompute(state: &DaemonState) -> Option<HashSet<PathBuf>> {
    let guard = state.config.lock().await;
    let (router, wordpress_sites, laravel_sites, watch_roots) = match startup::build_routing(
        &guard,
        &state.dirs,
        &state.detect_cache,
    ) {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, "watcher router rebuild failed; keeping previous routing");
            return None;
        }
    };
    *state.router.write().await = router;
    *state.wordpress_sites.write().await = wordpress_sites;
    *state.laravel_sites.write().await = laravel_sites;

    let mut desired: HashSet<PathBuf> = watch_roots.into_iter().collect();
    for p in &guard.parked.paths {
        desired.insert(PathBuf::from(p));
    }
    Some(desired)
}

fn reconcile(
    watcher: &mut dyn Watcher,
    tracked: &mut HashSet<PathBuf>,
    desired: &HashSet<PathBuf>,
) {
    let stale: Vec<PathBuf> = tracked.difference(desired).cloned().collect();
    for path in stale {
        if let Err(e) = watcher.unwatch(&path) {
            tracing::debug!(path = %path.display(), error = %e, "unwatch failed");
        }
        tracked.remove(&path);
    }
    let additions: Vec<PathBuf> = desired.difference(tracked).cloned().collect();
    for path in additions {
        match watcher.watch(&path, RecursiveMode::NonRecursive) {
            Ok(()) => {
                tracked.insert(path);
            }
            Err(e) => {
                tracing::debug!(path = %path.display(), error = %e, "watch failed (will retry)");
            }
        }
    }
}
