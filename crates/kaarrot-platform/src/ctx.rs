use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{anyhow, Result};
use kaarrot_ipc::Event;

pub use kaarrot_ipc::paths::BUNDLE_IDENTIFIER;

pub trait EventSink: Send + Sync {
    fn emit(&self, event: Event);
}

pub struct NullSink;

impl EventSink for NullSink {
    fn emit(&self, _event: Event) {}
}

#[derive(Clone)]
pub struct Ctx {
    data_dir: PathBuf,
    home_dir: Option<PathBuf>,
    events: Arc<dyn EventSink>,
}

impl Ctx {
    pub fn new(events: Arc<dyn EventSink>) -> Result<Self> {
        use crate::osal::{ActivePaths, Paths as _};

        let dirs = ActivePaths::new()
            .resolve()
            .map_err(|e| anyhow!("could not resolve platform directories: {e}"))?;
        Ok(Self {
            data_dir: dirs.data,
            home_dir: directories::BaseDirs::new().map(|b| b.home_dir().to_path_buf()),
            events,
        })
    }

    pub fn with_dirs(
        data_dir: PathBuf,
        home_dir: Option<PathBuf>,
        events: Arc<dyn EventSink>,
    ) -> Self {
        Self {
            data_dir,
            home_dir,
            events,
        }
    }

    pub fn app_data_dir(&self) -> Result<PathBuf> {
        Ok(self.data_dir.clone())
    }

    pub fn home_dir(&self) -> Result<PathBuf> {
        self.home_dir
            .clone()
            .ok_or_else(|| anyhow!("could not resolve home directory"))
    }

    pub fn emit(&self, event: Event) {
        self.events.emit(event);
    }
}
