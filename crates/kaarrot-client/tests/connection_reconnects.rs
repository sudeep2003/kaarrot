#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use std::time::Duration;

use interprocess::local_socket::tokio::prelude::*;
use interprocess::local_socket::{GenericNamespaced, ListenerOptions, ToNsName};
use kaarrot_client::{Connection, Link, CLIENT_VERSION};
use kaarrot_ipc::{addr, Request};
use serde_json::json;
use support::{serve, wait_for};
use tokio::sync::oneshot;

#[tokio::test]
async fn a_lost_connection_is_re_established_and_its_version_checked() {
    std::env::set_var("USER", format!("kaarrotreconnecttest{}", std::process::id()));
    let name = addr::socket_name().to_ns_name::<GenericNamespaced>().unwrap();
    let listener = ListenerOptions::new().name(name).create_tokio().unwrap();

    let (crash_tx, crash_rx) = oneshot::channel();
    let server = tokio::spawn(async move {
        let conn = listener.accept().await.unwrap();
        serve(conn, CLIENT_VERSION, Some(crash_rx)).await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        let conn = listener.accept().await.unwrap();
        serve(conn, "0.0.0-older", None).await;
    });

    let connection = Connection::start_with(Box::new(|| Box::pin(kaarrot_client::connect())))
        .await
        .unwrap();
    assert_eq!(
        connection.current_link(),
        Link::Connected {
            daemon_version: CLIENT_VERSION.to_owned(),
            same_version: true,
            same_build: true,
        }
    );
    assert_eq!(connection.call(Request::Ping).await.unwrap(), json!("pong"));

    let mut link = connection.link();
    crash_tx.send(()).unwrap();

    wait_for(&mut link, |l| matches!(l, Link::Reconnecting { .. })).await;
    let meanwhile = tokio::time::timeout(Duration::from_millis(500), connection.call(Request::Ping))
        .await
        .expect("a call during the reconnect hung");
    assert_eq!(meanwhile.unwrap_err(), kaarrot_client::RECONNECTING);
    let back = wait_for(&mut link, |l| matches!(l, Link::Connected { .. })).await;
    assert_eq!(
        back,
        Link::Connected {
            daemon_version: "0.0.0-older".to_owned(),
            same_version: false,
            same_build: true,
        }
    );
    assert_eq!(connection.call(Request::Ping).await.unwrap(), json!("pong"));

    server.abort();
}
