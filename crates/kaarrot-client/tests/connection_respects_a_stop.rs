#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use interprocess::local_socket::tokio::prelude::*;
use interprocess::local_socket::{GenericNamespaced, ListenerOptions, ToNsName};
use kaarrot_client::{Connection, Link, CLIENT_VERSION};
use kaarrot_ipc::{addr, Event, Request};
use serde_json::json;
use support::{serve, wait_for};
use tokio::sync::oneshot;

#[tokio::test]
async fn a_stop_waits_to_be_asked_and_a_restart_reconnects_at_once() {
    std::env::set_var("USER", format!("kaarrotstoptest{}", std::process::id()));
    let name = addr::socket_name().to_ns_name::<GenericNamespaced>().unwrap();
    let listener = ListenerOptions::new().name(name.clone()).create_tokio().unwrap();

    let accepted = Arc::new(AtomicUsize::new(0));
    let (resume_tx, resume_rx) = oneshot::channel::<()>();
    let server = {
        let accepted = Arc::clone(&accepted);
        tokio::spawn(async move {
            let conn = listener.accept().await.unwrap();
            accepted.fetch_add(1, Ordering::SeqCst);
            serve(conn, CLIENT_VERSION, None).await;
            drop(listener);
            let _ = resume_rx.await;
            let listener = ListenerOptions::new().name(name).create_tokio().unwrap();
            loop {
                let conn = listener.accept().await.unwrap();
                accepted.fetch_add(1, Ordering::SeqCst);
                serve(conn, CLIENT_VERSION, None).await;
            }
        })
    };

    let connection = Connection::start_with(Box::new(|| Box::pin(kaarrot_client::connect())))
        .await
        .unwrap();
    let mut events = connection.subscribe();
    let mut link = connection.link();

    connection.stop_daemon().await.unwrap();
    wait_for(&mut link, |l| *l == Link::Stopped).await;
    let announced = tokio::time::timeout(Duration::from_secs(5), events.recv()).await;
    assert!(
        matches!(announced, Ok(Ok(Event::DaemonStopping(ref s))) if s.requested),
        "the stop notice was not passed on: {announced:?}"
    );
    assert_eq!(
        connection.call(Request::Ping).await.unwrap_err(),
        kaarrot_client::STOPPED
    );
    tokio::time::sleep(Duration::from_millis(4500)).await;
    assert_eq!(accepted.load(Ordering::SeqCst), 1, "the stop was undone");
    assert_eq!(connection.current_link(), Link::Stopped);

    connection.reconnect();
    wait_for(&mut link, |l| matches!(l, Link::Reconnecting { .. })).await;
    resume_tx.send(()).unwrap();
    wait_for(&mut link, |l| matches!(l, Link::Connected { .. })).await;
    assert_eq!(accepted.load(Ordering::SeqCst), 2);
    assert_eq!(connection.call(Request::Ping).await.unwrap(), json!("pong"));

    connection.restart_daemon().await.unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    while accepted.load(Ordering::SeqCst) < 3 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the restart did not reconnect (link: {:?})",
            connection.current_link()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    wait_for(&mut link, |l| matches!(l, Link::Connected { .. })).await;
    assert_eq!(connection.call(Request::Ping).await.unwrap(), json!("pong"));

    server.abort();
}
