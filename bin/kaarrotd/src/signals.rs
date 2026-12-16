use tokio::sync::watch;

#[must_use]
pub fn channel() -> (watch::Sender<bool>, watch::Receiver<bool>) {
    watch::channel(false)
}

pub async fn shutdown_requested(rx: &mut watch::Receiver<bool>) {
    if *rx.borrow_and_update() {
        return;
    }
    let _ = rx.changed().await;
}

pub async fn wait_for_shutdown(tx: &watch::Sender<bool>) {
    match first_signal().await {
        Some(name) => tracing::info!("received {name}"),
        None => tracing::warn!("no termination handler could be installed; shutting down"),
    }
    tx.send_replace(true);
}

#[cfg(unix)]
async fn first_signal() -> Option<&'static str> {
    use tokio::signal::unix::{signal, SignalKind};

    let mut term = match signal(SignalKind::terminate()) {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!("could not install a SIGTERM handler ({e}); Ctrl-C only");
            let _ = tokio::signal::ctrl_c().await;
            return Some("Ctrl-C");
        }
    };
    tokio::select! {
        _ = tokio::signal::ctrl_c() => Some("Ctrl-C"),
        _ = term.recv() => Some("SIGTERM"),
    }
}

#[cfg(windows)]
async fn first_signal() -> Option<&'static str> {
    use tokio::signal::windows;

    let mut break_ev = windows::ctrl_break().ok();
    let mut close_ev = windows::ctrl_close().ok();
    let mut shutdown_ev = windows::ctrl_shutdown().ok();

    async fn never() {
        std::future::pending::<()>().await;
    }

    tokio::select! {
        _ = tokio::signal::ctrl_c() => Some("Ctrl-C"),
        _ = async { match break_ev.as_mut() { Some(s) => { s.recv().await; } None => never().await } } => Some("CTRL_BREAK"),
        _ = async { match close_ev.as_mut() { Some(s) => { s.recv().await; } None => never().await } } => Some("CTRL_CLOSE"),
        _ = async { match shutdown_ev.as_mut() { Some(s) => { s.recv().await; } None => never().await } } => Some("CTRL_SHUTDOWN"),
    }
}

#[cfg(not(any(unix, windows)))]
async fn first_signal() -> Option<&'static str> {
    let _ = tokio::signal::ctrl_c().await;
    Some("Ctrl-C")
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
    use std::time::Duration;

    #[tokio::test]
    async fn shutdown_requested_waits_until_the_flag_flips() {
        let (tx, rx) = channel();
        let mut rx2 = rx.clone();

        assert!(
            tokio::time::timeout(Duration::from_millis(30), shutdown_requested(&mut rx2))
                .await
                .is_err(),
            "shutdown_requested resolved before any signal"
        );

        tx.send_replace(true);
        tokio::time::timeout(Duration::from_millis(500), shutdown_requested(&mut rx2))
            .await
            .expect("shutdown_requested should resolve once the flag is set");
    }

    #[tokio::test]
    async fn one_send_releases_every_receiver() {
        let (tx, rx) = channel();
        let mut early = rx.clone();
        let mut late = rx.clone();
        drop(rx);

        let waiter = tokio::spawn(async move { shutdown_requested(&mut early).await });
        tokio::time::sleep(Duration::from_millis(10)).await;
        tx.send_replace(true);

        tokio::time::timeout(Duration::from_secs(1), waiter)
            .await
            .expect("early receiver should be woken")
            .expect("waiter task should not panic");

        tokio::time::timeout(Duration::from_millis(50), shutdown_requested(&mut late))
            .await
            .expect("late receiver should resolve immediately");
    }

    #[tokio::test]
    async fn a_dropped_sender_also_means_stop() {
        let (tx, rx) = channel();
        let mut rx2 = rx.clone();
        drop(rx);
        drop(tx);

        tokio::time::timeout(Duration::from_millis(200), shutdown_requested(&mut rx2))
            .await
            .expect("a closed channel must not hang a task forever");
    }
}
