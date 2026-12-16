#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::time::Duration;

use interprocess::local_socket::tokio::prelude::*;
use interprocess::local_socket::{GenericNamespaced, ListenerOptions, ToNsName};
use kaarrot_ipc::{addr, Request};
use tokio::io::{AsyncBufReadExt, BufReader};

#[tokio::test]
async fn calls_fail_when_the_daemon_disconnects() {
    std::env::set_var("USER", format!("kaarrotlosstest{}", std::process::id()));
    let name = addr::socket_name().to_ns_name::<GenericNamespaced>().unwrap();
    let listener = ListenerOptions::new().name(name).create_tokio().unwrap();

    let server = tokio::spawn(async move {
        let conn = listener.accept().await.unwrap();
        let mut reader = BufReader::new(conn);
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
    });

    let client = kaarrot_client::connect().await.unwrap();
    let in_flight = tokio::time::timeout(Duration::from_secs(5), client.call(Request::Ping)).await;
    server.await.unwrap();
    let afterwards = tokio::time::timeout(Duration::from_secs(5), client.call(Request::Ping)).await;

    let in_flight = in_flight.expect("the call in flight was still waiting 5 s after the pipe closed");
    assert!(in_flight.is_err(), "no reply was ever sent, yet the call succeeded: {in_flight:?}");
    let afterwards = afterwards.expect("a call made after the connection was lost hung");
    assert!(afterwards.is_err());
}
