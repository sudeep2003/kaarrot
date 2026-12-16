use crate::base::error::ClientError;
use kaarrot_ipc::base::{Request, Response};

#[cfg(unix)]
pub async fn exchange(req: &Request) -> Result<Response, ClientError> {
    use kaarrot_platform::{ActivePaths, Paths};
    let dirs = ActivePaths::new().resolve()?;
    exchange_at(&dirs.runtime.join("kaarrot.sock"), req).await
}

#[cfg(unix)]
pub async fn exchange_at(sock: &std::path::Path, req: &Request) -> Result<Response, ClientError> {
    use interprocess::local_socket::tokio::Stream as IpcStream;
    use interprocess::local_socket::traits::tokio::Stream as _;
    use interprocess::local_socket::{GenericFilePath, ToFsName};

    let name = sock
        .to_fs_name::<GenericFilePath>()
        .map_err(|e| ClientError::DaemonUnreachable(format!("{}: {e}", sock.display())))?;
    let stream = IpcStream::connect(name)
        .await
        .map_err(|e| ClientError::DaemonUnreachable(format!("{}: {e}", sock.display())))?;
    frame_exchange(stream, req).await
}

#[cfg(not(unix))]
pub async fn exchange(req: &Request) -> Result<Response, ClientError> {
    use interprocess::local_socket::tokio::Stream as IpcStream;
    use interprocess::local_socket::traits::tokio::Stream as _;
    use interprocess::local_socket::{GenericNamespaced, ToNsName};

    let raw = kaarrot_ipc::addr::socket_name();
    let name = raw
        .clone()
        .to_ns_name::<GenericNamespaced>()
        .map_err(|e| ClientError::DaemonUnreachable(format!("{raw}: {e}")))?;
    let stream = IpcStream::connect(name)
        .await
        .map_err(|e| ClientError::DaemonUnreachable(format!("{raw}: {e}")))?;
    frame_exchange(stream, req).await
}

async fn frame_exchange(
    stream: interprocess::local_socket::tokio::Stream,
    req: &Request,
) -> Result<Response, ClientError> {
    use interprocess::local_socket::traits::tokio::Stream as _;
    use kaarrot_ipc::base::{read_message, write_message, FrameDecoder, DEFAULT_MAX_FRAME};

    let (mut reader, mut writer) = stream.split();
    write_message(&mut writer, req, DEFAULT_MAX_FRAME).await?;
    let mut decoder = FrameDecoder::new();
    match read_message::<_, Response>(&mut reader, &mut decoder).await? {
        Some(resp) => Ok(resp),
        None => Err(ClientError::ConnectionClosed(
            "daemon closed the connection without responding".to_owned(),
        )),
    }
}
