#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use interprocess::local_socket::tokio::prelude::*;
use interprocess::local_socket::{GenericNamespaced, ListenerOptions, ToNsName};
use kaarrot_ipc::{addr, ClientMessage, Request, ServerMessage};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

#[tokio::test]
async fn a_daemon_running_as_this_user_is_trusted() {
    std::env::set_var("USER", format!("kaarrotownertest{}", std::process::id()));
    let name = addr::socket_name().to_ns_name::<GenericNamespaced>().unwrap();
    let listener = ListenerOptions::new().name(name).create_tokio().unwrap();

    let server = tokio::spawn(async move {
        let conn = listener.accept().await.unwrap();
        let (r, mut w) = tokio::io::split(conn);
        let mut lines = BufReader::new(r).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let msg: ClientMessage = serde_json::from_str(&line).unwrap();
            let mut out = serde_json::to_string(&ServerMessage::ok(msg.id, serde_json::json!("pong"))).unwrap();
            out.push('\n');
            if w.write_all(out.as_bytes()).await.is_err() {
                break;
            }
        }
    });

    let client = kaarrot_client::connect().await.expect("a same-user server must be accepted");
    let reply = tokio::time::timeout(std::time::Duration::from_secs(5), client.call(Request::Ping))
        .await
        .expect("no reply")
        .unwrap();
    assert_eq!(reply, serde_json::json!("pong"));
    server.abort();
}
