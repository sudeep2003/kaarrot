use std::io;

use async_trait::async_trait;

use super::error::{DownloadError, ExitReason};
use super::listen::Listen;
use super::supervisor::{KillSignal, StopProtocol};

pub trait ProcessSpawner: Send + Sync + 'static {
    type Child: ChildHandle;
    fn spawn(&self, cmd: std::process::Command) -> Result<Self::Child, io::Error>;
}

#[async_trait]
pub trait ChildHandle: Send + 'static {
    fn id(&self) -> u32;

    fn raw_handle(&self) -> Option<isize> {
        None
    }

    fn try_wait(&mut self) -> Result<Option<ExitReason>, io::Error>;

    async fn wait(&mut self) -> Result<ExitReason, io::Error>;

    async fn kill(&mut self, signal: KillSignal, protocol: StopProtocol) -> Result<(), io::Error>;
}

pub trait Clock: Send + Sync + 'static {
    fn now(&self) -> std::time::Instant;
}

#[async_trait]
pub trait HealthProbe: Send + Sync + 'static {
    async fn probe(&self, listen: &Listen) -> Result<(), io::Error>;
}

#[async_trait]
pub trait Downloader: Send + Sync + 'static {
    async fn download(&self, url: &str) -> Result<Vec<u8>, DownloadError>;

    async fn download_with_progress(
        &self,
        url: &str,
        progress: &(dyn Fn(u64, Option<u64>) + Send + Sync),
    ) -> Result<Vec<u8>, DownloadError> {
        let _ = progress;
        self.download(url).await
    }
}
