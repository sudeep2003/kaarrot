use anyhow::Result;
use tauri::{AppHandle, Emitter};
use tokio::sync::broadcast::error::RecvError;

pub use kaarrot_client::Connection;

const LINK_EVENT: &str = "daemon:link";

pub async fn start(app: AppHandle) -> Result<Connection> {
    let connection = Connection::start().await?;

    let mut events = connection.subscribe();
    let events_app = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            match events.recv().await {
                Ok(event) => {
                    let _ = events_app.emit(event.tauri_name(), event.payload());
                }
                Err(RecvError::Lagged(n)) => {
                    tracing::warn!("GUI lagged, dropped {n} daemon events");
                }
                Err(RecvError::Closed) => break,
            }
        }
    });

    let mut link = connection.link();
    tauri::async_runtime::spawn(async move {
        while link.changed().await.is_ok() {
            let current = link.borrow_and_update().clone();
            if let Err(e) = app.emit(LINK_EVENT, &current) {
                tracing::error!("could not tell the window about the daemon link: {e}");
            }
        }
    });

    Ok(connection)
}
