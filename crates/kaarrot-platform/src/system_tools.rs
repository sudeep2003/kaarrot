#[cfg(target_os = "windows")]
use std::ffi::{OsStr, OsString};
#[cfg(target_os = "windows")]
use std::path::PathBuf;

#[cfg(target_os = "windows")]
pub const TARGET_ENV: &str = "KAARROT_SHELL_TARGET";

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[cfg(target_os = "windows")]
#[must_use]
pub fn powershell_program() -> OsString {
    let system_root = std::env::var("SystemRoot").ok();
    for candidate in powershell_candidates(system_root.as_deref()) {
        if candidate.is_file() {
            return candidate.into_os_string();
        }
    }
    tracing::warn!("no powershell.exe found under %SystemRoot%; falling back to a PATH lookup");
    OsString::from("powershell.exe")
}

#[cfg(target_os = "windows")]
#[must_use]
pub fn powershell_candidates(system_root: Option<&str>) -> Vec<PathBuf> {
    const DEFAULT_SYSTEM_ROOT: &str = r"C:\Windows";

    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(root) = system_root.map(str::trim).filter(|r| !r.is_empty()) {
        roots.push(PathBuf::from(root));
    }
    let default = PathBuf::from(DEFAULT_SYSTEM_ROOT);
    if !roots.contains(&default) {
        roots.push(default);
    }

    roots
        .into_iter()
        .flat_map(|root| {
            [
                root.join(r"System32\WindowsPowerShell\v1.0\powershell.exe"),
                root.join(r"Sysnative\WindowsPowerShell\v1.0\powershell.exe"),
            ]
        })
        .collect()
}

#[cfg(target_os = "windows")]
#[must_use]
pub fn powershell_with_target(script: &'static str, target: &OsStr) -> std::process::Command {
    use std::os::windows::process::CommandExt;
    use std::process::Stdio;

    let mut command = std::process::Command::new(powershell_program());
    command
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env(TARGET_ENV, target)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

#[cfg(all(test, target_os = "windows"))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn powershell_is_resolved_absolutely_from_system_root() {
        let candidates = powershell_candidates(Some(r"D:\Windows"));
        assert_eq!(
            candidates.first(),
            Some(&PathBuf::from(
                r"D:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe"
            ))
        );
        assert!(
            candidates.iter().all(|c| c.is_absolute()),
            "a relative candidate would be resolved against the working directory"
        );
        assert!(
            candidates.contains(&PathBuf::from(
                r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe"
            )),
            "the documented default must remain a fallback"
        );
    }

    #[test]
    fn powershell_candidates_survive_a_missing_or_blank_system_root() {
        for absent in [None, Some(""), Some("   ")] {
            let candidates = powershell_candidates(absent);
            assert_eq!(
                candidates.first(),
                Some(&PathBuf::from(
                    r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe"
                )),
                "{absent:?} should fall back to the documented default"
            );
            assert!(candidates.iter().all(|c| c.is_absolute()));
        }
        let candidates = powershell_candidates(Some(r"C:\Windows"));
        assert_eq!(candidates.len(), 2, "got {candidates:?}");
    }

    #[test]
    fn the_target_travels_in_the_environment_never_on_the_command_line() {
        let target = OsStr::new(r"C:\dev\shop&calc");
        let command = powershell_with_target("Invoke-Item -LiteralPath $env:KAARROT_SHELL_TARGET", target);

        let program = std::path::Path::new(command.get_program());
        assert_eq!(
            program.file_name().and_then(OsStr::to_str).map(str::to_ascii_lowercase),
            Some("powershell.exe".to_owned())
        );
        assert!(
            command.get_args().all(|a| a != target && !a.to_string_lossy().contains("shop&calc")),
            "the target reached the command line: {:?}",
            command.get_args().collect::<Vec<_>>()
        );
        assert!(command
            .get_envs()
            .any(|(k, v)| k == OsStr::new(TARGET_ENV) && v == Some(target)));
    }
}
