#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use interprocess::local_socket::tokio::prelude::*;
use interprocess::local_socket::{GenericNamespaced, ListenerOptions, ToNsName};
use kaarrot_client::{Connection, Link, CLIENT_VERSION};
use kaarrot_ipc::addr;
use support::{serve_build, wait_for};

const EXPECTED: &str = "the-build-beside-the-client";

#[tokio::test]
async fn a_daemon_of_another_build_is_flagged_until_restarted() {
    std::env::set_var("USER", format!("kaarrotbuildtest{}", std::process::id()));
    let name = addr::socket_name().to_ns_name::<GenericNamespaced>().unwrap();
    let listener = ListenerOptions::new().name(name).create_tokio().unwrap();

    let server = tokio::spawn(async move {
        let conn = listener.accept().await.unwrap();
        serve_build(conn, CLIENT_VERSION, Some("an-earlier-build"), None).await;
        let conn = listener.accept().await.unwrap();
        serve_build(conn, CLIENT_VERSION, Some(EXPECTED), None).await;
    });

    let connection = Connection::start_with_build(
        Box::new(|| Box::pin(kaarrot_client::connect())),
        Box::new(|| Some(EXPECTED.to_owned())),
    )
    .await
    .unwrap();
    assert_eq!(
        connection.current_link(),
        Link::Connected {
            daemon_version: CLIENT_VERSION.to_owned(),
            same_version: true,
            same_build: false,
        }
    );

    let mut link = connection.link();
    connection.restart_daemon().await.unwrap();
    let back = wait_for(&mut link, |l| matches!(l, Link::Connected { same_build: true, .. })).await;
    assert_eq!(
        back,
        Link::Connected {
            daemon_version: CLIENT_VERSION.to_owned(),
            same_version: true,
            same_build: true,
        }
    );

    server.abort();
}
