#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::time::Duration;

use interprocess::local_socket::tokio::Stream;
use kaarrot_ipc::event::DaemonStopping;
use kaarrot_ipc::{ClientMessage, Event, Request, ServerMessage};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{oneshot, watch};

pub async fn serve(conn: Stream, version: &str, crash: Option<oneshot::Receiver<()>>) {
    serve_build(conn, version, None, crash).await;
}

pub async fn serve_build(
    conn: Stream,
    version: &str,
    build: Option<&str>,
    crash: Option<oneshot::Receiver<()>>,
) {
    let (read_half, mut write_half) = tokio::io::split(conn);
    let mut lines = BufReader::new(read_half).lines();
    let crash = async move {
        match crash {
            Some(rx) => {
                let _ = rx.await;
            }
            None => std::future::pending::<()>().await,
        }
    };
    tokio::pin!(crash);
    loop {
        tokio::select! {
            () = &mut crash => return,
            line = lines.next_line() => {
                let Ok(Some(line)) = line else { return };
                let msg: ClientMessage = serde_json::from_str(&line).unwrap();
                match msg.request {
                    Request::Hello { client_version } => {
                        let mut reply = json!({
                            "daemon_version": version,
                            "same_version": client_version == version,
                        });
                        if let (Some(build), Some(fields)) = (build, reply.as_object_mut()) {
                            fields.insert("daemon_build".to_owned(), json!(build));
                        }
                        send(&mut write_half, ServerMessage::ok(msg.id, reply)).await;
                    }
                    Request::Ping => send(&mut write_half, ServerMessage::ok(msg.id, json!("pong"))).await,
                    Request::Shutdown => {
                        send(&mut write_half, ServerMessage::ok(msg.id, Value::Null)).await;
                        let stopping = Event::DaemonStopping(DaemonStopping { requested: true });
                        send(&mut write_half, ServerMessage::Event { event: stopping }).await;
                        return;
                    }
                    other => {
                        let err = ServerMessage::err(msg.id, format!("unexpected {other:?}"));
                        send(&mut write_half, err).await;
                    }
                }
            }
        }
    }
}

async fn send<W: AsyncWriteExt + Unpin>(w: &mut W, msg: ServerMessage) {
    let mut line = serde_json::to_string(&msg).unwrap();
    line.push('\n');
    let _ = w.write_all(line.as_bytes()).await;
    let _ = w.flush().await;
}

pub async fn wait_for<T: Clone>(rx: &mut watch::Receiver<T>, pred: impl FnMut(&T) -> bool) -> T {
    tokio::time::timeout(Duration::from_secs(15), rx.wait_for(pred))
        .await
        .expect("the link never reached the expected state")
        .expect("the link was dropped")
        .clone()
}
