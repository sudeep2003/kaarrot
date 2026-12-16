use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::osal::error::IdeErrorReason;
use crate::osal::PlatformError;

#[derive(Clone, Debug, PartialEq)]
pub enum LaunchTarget {
    Cli(PathBuf),
    Application(PathBuf),
}

#[derive(Clone, Debug, PartialEq)]
pub struct DetectedIde {
    pub id: &'static str,
    pub display_name: &'static str,
    pub launch: LaunchTarget,
}

pub trait IdeLauncher {
    fn detect(&self) -> Vec<DetectedIde>;

    fn launch(&self, ide: &DetectedIde, path: &Path) -> Result<(), PlatformError>;
}

#[derive(Debug, Default)]
pub struct FakeIdeLauncher {
    detected: Vec<DetectedIde>,
    launch_error: Option<std::io::ErrorKind>,
    launches: Mutex<Vec<(String, PathBuf)>>,
}

impl FakeIdeLauncher {
    #[must_use]
    pub fn new(detected: Vec<DetectedIde>) -> Self {
        Self {
            detected,
            launch_error: None,
            launches: Mutex::new(Vec::new()),
        }
    }

    #[must_use]
    pub fn failing(detected: Vec<DetectedIde>, kind: std::io::ErrorKind) -> Self {
        Self {
            detected,
            launch_error: Some(kind),
            launches: Mutex::new(Vec::new()),
        }
    }

    #[must_use]
    pub fn launches(&self) -> Vec<(String, PathBuf)> {
        self.guard().clone()
    }

    fn guard(&self) -> MutexGuard<'_, Vec<(String, PathBuf)>> {
        self.launches.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl IdeLauncher for FakeIdeLauncher {
    fn detect(&self) -> Vec<DetectedIde> {
        self.detected.clone()
    }

    fn launch(&self, ide: &DetectedIde, path: &Path) -> Result<(), PlatformError> {
        self.guard().push((ide.id.to_owned(), path.to_path_buf()));
        match self.launch_error {
            None => Ok(()),
            Some(kind) => Err(PlatformError::Ide {
                reason: IdeErrorReason::Launch {
                    ide: ide.display_name.to_owned(),
                    source: std::io::Error::from(kind),
                },
            }),
        }
    }
}
