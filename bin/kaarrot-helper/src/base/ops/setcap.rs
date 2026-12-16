use std::path::Path;

use crate::base::error::HelperError;
#[cfg(target_os = "linux")]
use crate::base::ops::run_command;
#[cfg(target_os = "linux")]
use crate::base::validate;

#[cfg(target_os = "linux")]
pub fn setcap(binary: &Path) -> Result<(), HelperError> {
    validate::require_existing_file(binary)?;
    validate::require_basename_kaarrotd(binary)?;
    let binary_str = binary.to_string_lossy();
    run_command(
        "setcap",
        "setcap",
        ["cap_net_bind_service=+ep", binary_str.as_ref()],
    )
    .map(|_| ())
}

#[cfg(not(target_os = "linux"))]
pub fn setcap(_binary: &Path) -> Result<(), HelperError> {
    Err(HelperError::Unsupported {
        operation: kaarrot_platform::error::ops::SETCAP,
    })
}
