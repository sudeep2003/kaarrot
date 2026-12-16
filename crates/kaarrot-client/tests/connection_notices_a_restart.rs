#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use interprocess::local_socket::tokio::prelude::*;
use interprocess::local_socket::{GenericNamespaced, ListenerOptions, ToNsName};
use kaarrot_client::{Connection, Link, CLIENT_VERSION};
use kaarrot_ipc::{addr, Request};
use serde_json::json;
use support::{serve, wait_for};

#[tokio::test]
async fn a_daemon_started_again_elsewhere_is_joined_without_being_asked() {
    std::env::set_var("USER", format!("kaarrotrejointest{}", std::process::id()));
    let name = addr::socket_name().to_ns_name::<GenericNamespaced>().unwrap();
    let listener = ListenerOptions::new().name(name.clone()).create_tokio().unwrap();

    let accepted = Arc::new(AtomicUsize::new(0));
    let server = {
        let accepted = Arc::clone(&accepted);
        tokio::spawn(async move {
            let conn = listener.accept().await.unwrap();
            accepted.fetch_add(1, Ordering::SeqCst);
            serve(conn, CLIENT_VERSION, None).await;
            drop(listener);
            tokio::time::sleep(Duration::from_secs(3)).await;
            let listener = ListenerOptions::new().name(name).create_tokio().unwrap();
            loop {
                let conn = listener.accept().await.unwrap();
                accepted.fetch_add(1, Ordering::SeqCst);
                serve(conn, "0.2.0-newer", None).await;
            }
        })
    };

    let connection = Connection::start_with(Box::new(|| Box::pin(kaarrot_client::connect())))
        .await
        .unwrap();
    let mut link = connection.link();

    connection.stop_daemon().await.unwrap();
    wait_for(&mut link, |l| *l == Link::Stopped).await;
    assert_eq!(
        connection.call(Request::Ping).await.unwrap_err(),
        kaarrot_client::STOPPED
    );

    let joined = wait_for(&mut link, |l| matches!(l, Link::Connected { .. })).await;
    assert_eq!(accepted.load(Ordering::SeqCst), 2, "it joined more than once");
    assert!(
        matches!(&joined, Link::Connected { daemon_version, same_version: false, .. } if daemon_version == "0.2.0-newer"),
        "the new daemon's version was not checked: {joined:?}"
    );
    assert_eq!(connection.call(Request::Ping).await.unwrap(), json!("pong"));

    server.abort();
}
