use std::future::Future;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

use crate::error::MailError;
use crate::io::store::Store;
use crate::pure::smtp::{Reply, Session};

const MAX_MESSAGE_BYTES: usize = 25 * 1024 * 1024;

const COMMAND_LINE_LIMIT: usize = 4096;

const DATA_CHUNK: usize = 64 * 1024;

const IDLE_TIMEOUT: Duration = Duration::from_secs(5 * 60);

pub async fn bind(port: u16) -> Result<TcpListener, MailError> {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    TcpListener::bind(addr)
        .await
        .map_err(|source| MailError::Bind { port, source })
}

pub async fn serve<S>(
    listener: TcpListener,
    store: Arc<Store>,
    shutdown: S,
) -> Result<(), MailError>
where
    S: Future<Output = ()> + Send + 'static,
{
    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            biased;
            () = &mut shutdown => break,
            accepted = listener.accept() => match accepted {
                Ok((stream, _peer)) => {
                    let store = store.clone();
                    tokio::spawn(async move {
                        if let Err(e) = handle_conn(stream, store).await {
                            tracing::debug!(error = %e, "mail connection ended with error");
                        }
                    });
                }
                Err(e) => tracing::debug!(error = %e, "mail accept failed"),
            },
        }
    }
    Ok(())
}

async fn handle_conn(stream: TcpStream, store: Arc<Store>) -> std::io::Result<()> {
    let (read_half, write_half) = stream.into_split();
    run_session(read_half, write_half, store).await
}

async fn run_session<R, W>(read_half: R, mut write_half: W, store: Arc<Store>) -> std::io::Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut reader = BufReader::new(read_half);

    write_half.write_all(Session::greeting().as_bytes()).await?;

    let mut session = Session::new();
    let mut line = Vec::new();
    loop {
        line.clear();
        let n = read_bounded(&mut reader, &mut line, COMMAND_LINE_LIMIT).await?;
        if n == 0 {
            break;
        }
        if !line.ends_with(b"\n") {
            if n >= COMMAND_LINE_LIMIT {
                write_half.write_all(b"500 5.5.2 Line too long\r\n").await?;
            }
            break;
        }
        let text = String::from_utf8_lossy(&line);
        match session.command(&text) {
            Reply::Line(r) => write_half.write_all(r.as_bytes()).await?,
            Reply::Close(r) => {
                write_half.write_all(r.as_bytes()).await?;
                break;
            }
            Reply::StartData(r) => {
                write_half.write_all(r.as_bytes()).await?;
                let Some(data) = read_data(&mut reader).await? else {
                    break;
                };
                let msg = session.finish_data(&data);
                match store.append(&msg.raw).await {
                    Ok(()) => write_half.write_all(b"250 OK: queued\r\n").await?,
                    Err(e) => {
                        tracing::warn!(error = %e, "failed to store captured mail");
                        write_half.write_all(b"451 storage error\r\n").await?;
                    }
                }
            }
        }
    }
    Ok(())
}

async fn read_bounded<R>(reader: &mut BufReader<R>, buf: &mut Vec<u8>, limit: usize) -> std::io::Result<usize>
where
    R: AsyncRead + Unpin,
{
    let mut limited = (&mut *reader).take(limit as u64);
    let read = limited.read_until(b'\n', buf);
    match tokio::time::timeout(IDLE_TIMEOUT, read).await {
        Ok(result) => result,
        Err(_) => Err(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "SMTP client was idle too long",
        )),
    }
}

async fn read_data<R>(reader: &mut BufReader<R>) -> std::io::Result<Option<Vec<u8>>>
where
    R: AsyncRead + Unpin,
{
    let mut data = Vec::new();
    let mut chunk = Vec::new();
    let mut at_line_start = true;
    loop {
        chunk.clear();
        let n = read_bounded(reader, &mut chunk, DATA_CHUNK).await?;
        if n == 0 {
            return Ok(None);
        }
        let ends_line = chunk.ends_with(b"\n");
        if at_line_start && ends_line && (chunk == b".\r\n" || chunk == b".\n") {
            return Ok(Some(data));
        }
        let room = MAX_MESSAGE_BYTES.saturating_sub(data.len());
        data.extend_from_slice(chunk.get(..room.min(chunk.len())).unwrap_or_default());
        at_line_start = ends_line;
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::items_after_statements
)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;

    #[tokio::test]
    async fn captures_a_message_over_tcp() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(dir.path().to_path_buf()).unwrap());
        let listener = bind(0).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let serve_store = store.clone();
        let handle = tokio::spawn(async move {
            serve(listener, serve_store, async move {
                let _ = rx.await;
            })
            .await
            .unwrap();
        });

        let mut client = TcpStream::connect(addr).await.unwrap();
        let mut buf = [0u8; 256];
        let n = client.read(&mut buf).await.unwrap();
        assert!(buf[..n].starts_with(b"220 "));

        async fn cmd(c: &mut TcpStream, line: &str) {
            c.write_all(line.as_bytes()).await.unwrap();
            let mut b = [0u8; 256];
            let _ = c.read(&mut b).await.unwrap();
        }
        cmd(&mut client, "EHLO test\r\n").await;
        cmd(&mut client, "MAIL FROM:<a@b.c>\r\n").await;
        cmd(&mut client, "RCPT TO:<d@e.f>\r\n").await;
        cmd(&mut client, "DATA\r\n").await;
        client
            .write_all(b"Subject: Hello\r\n\r\nWorld\r\n.\r\n")
            .await
            .unwrap();
        let mut b = [0u8; 256];
        let n = client.read(&mut b).await.unwrap();
        assert!(b[..n].starts_with(b"250 "), "expected 250 after data");
        cmd(&mut client, "QUIT\r\n").await;

        for _ in 0..50 {
            if store.count().await == 1 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        let list = store.list().await;
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].subject, "Hello");

        let _ = tx.send(());
        let _ = handle.await;
    }

    async fn data_of(bytes: &[u8]) -> Option<Vec<u8>> {
        let mut reader = BufReader::new(bytes);
        read_data(&mut reader).await.unwrap()
    }

    #[tokio::test]
    async fn a_long_data_line_is_kept_whole() {
        let long = vec![b'A'; DATA_CHUNK * 3 + 17];
        let mut input = long.clone();
        input.extend_from_slice(b"\r\n.\r\n");
        let data = data_of(&input).await.expect("terminated");
        let mut want = long;
        want.extend_from_slice(b"\r\n");
        assert_eq!(data, want);
    }

    #[tokio::test]
    async fn a_dot_that_continues_a_line_does_not_end_data() {
        let mut input = vec![b'A'; DATA_CHUNK];
        input.extend_from_slice(b".\r\nnext\r\n.\r\n");
        let data = data_of(&input).await.expect("terminated");
        assert!(data.ends_with(b".\r\nnext\r\n"), "ended early at the chunk boundary");
    }

    #[tokio::test]
    async fn data_cut_off_by_disconnect_is_not_a_message() {
        assert_eq!(data_of(b"Subject: half\r\n\r\nbody without end").await, None);
    }

    #[tokio::test]
    async fn an_oversized_message_is_capped_and_still_terminates() {
        let mut input = Vec::new();
        for _ in 0..((MAX_MESSAGE_BYTES / DATA_CHUNK) + 4) {
            input.extend_from_slice(&vec![b'B'; DATA_CHUNK - 2]);
            input.extend_from_slice(b"\r\n");
        }
        input.extend_from_slice(b".\r\n");
        let data = data_of(&input).await.expect("terminated");
        assert_eq!(data.len(), MAX_MESSAGE_BYTES);
    }

    #[tokio::test]
    async fn an_endless_command_line_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(dir.path().to_path_buf()).unwrap());
        let (client, server) = tokio::io::duplex(64 * 1024);
        let (server_read, server_write) = tokio::io::split(server);
        let session = tokio::spawn(run_session(server_read, server_write, store));

        let (mut client_read, mut client_write) = tokio::io::split(client);
        let writer = tokio::spawn(async move {
            let _ = client_write.write_all(&vec![b'A'; 8 * 1024 * 1024]).await;
        });

        let mut reply = Vec::new();
        tokio::time::timeout(std::time::Duration::from_secs(10), client_read.read_to_end(&mut reply))
            .await
            .expect("the session must end instead of buffering the line")
            .unwrap();
        let reply = String::from_utf8_lossy(&reply).into_owned();
        assert!(reply.starts_with("220 "), "got {reply:?}");
        assert!(reply.contains("\r\n500 "), "got {reply:?}");

        session.await.unwrap().unwrap();
        writer.await.unwrap();
    }
}
