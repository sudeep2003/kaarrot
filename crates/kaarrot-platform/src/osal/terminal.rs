use std::path::Path;

use crate::osal::PlatformError;

pub trait TerminalLauncher {
    fn open_terminal(&self, path: &Path) -> Result<(), PlatformError>;
}
