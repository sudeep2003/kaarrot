use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::osal::error::OpenErrorReason;
use crate::osal::PlatformError;

pub trait SystemOpener {
    fn open_path(&self, path: &Path) -> Result<(), PlatformError>;
}

#[derive(Debug, Default)]
pub struct FakeSystemOpener {
    open_error: Option<std::io::ErrorKind>,
    opened: Mutex<Vec<PathBuf>>,
}

impl FakeSystemOpener {
    #[must_use]
    pub fn new() -> Self {
        Self {
            open_error: None,
            opened: Mutex::new(Vec::new()),
        }
    }

    #[must_use]
    pub fn failing(kind: std::io::ErrorKind) -> Self {
        Self {
            open_error: Some(kind),
            opened: Mutex::new(Vec::new()),
        }
    }

    #[must_use]
    pub fn opened(&self) -> Vec<PathBuf> {
        self.guard().clone()
    }

    fn guard(&self) -> MutexGuard<'_, Vec<PathBuf>> {
        self.opened.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl SystemOpener for FakeSystemOpener {
    fn open_path(&self, path: &Path) -> Result<(), PlatformError> {
        self.guard().push(path.to_path_buf());
        match self.open_error {
            None => Ok(()),
            Some(kind) => Err(PlatformError::SystemOpen {
                reason: OpenErrorReason::Launch {
                    program: "fake-opener".to_owned(),
                    source: std::io::Error::from(kind),
                },
            }),
        }
    }
}
