#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::time::Duration;

use interprocess::local_socket::tokio::prelude::*;
use interprocess::local_socket::{GenericNamespaced, ListenerOptions, ToNsName};
use kaarrot_ipc::{addr, ClientMessage, Request, ServerMessage, MAX_FRAME_BYTES};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

#[tokio::test]
async fn an_oversized_reply_fails_the_call_instead_of_hanging_it() {
    std::env::set_var("USER", format!("kaarrotbigtest{}", std::process::id()));
    let name = addr::socket_name().to_ns_name::<GenericNamespaced>().unwrap();
    let listener = ListenerOptions::new().name(name).create_tokio().unwrap();

    let server = tokio::spawn(async move {
        let conn = listener.accept().await.unwrap();
        let (r, mut w) = tokio::io::split(conn);
        let mut lines = BufReader::new(r).lines();
        if let Ok(Some(line)) = lines.next_line().await {
            let msg: ClientMessage = serde_json::from_str(&line).unwrap();
            let big = ServerMessage::ok(msg.id, serde_json::Value::String("x".repeat(MAX_FRAME_BYTES)));
            let mut out = serde_json::to_string(&big).unwrap();
            out.push('\n');
            let _ = w.write_all(out.as_bytes()).await;
        }
        tokio::time::sleep(Duration::from_secs(120)).await;
    });

    let client = kaarrot_client::connect().await.unwrap();
    let result = tokio::time::timeout(Duration::from_secs(90), client.call(Request::Ping))
        .await
        .expect("the call whose reply exceeded the frame limit never resolved");
    assert!(result.is_err());
    server.abort();
}
