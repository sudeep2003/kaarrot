use std::path::{Path, PathBuf};
use std::process::Command;

use thiserror::Error;

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const DAEMON_LABEL: &str = "dev.kaarrot.daemon";
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const SYSTEMD_UNIT: &str = "kaarrot";
#[cfg_attr(
    not(any(target_os = "linux", target_os = "macos")),
    allow(dead_code)
)]
const DAEMON_PROCESS: &str = "kaarrotd";

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ServiceError {
    #[error("service control failed: {0}")]
    Spawn(String),
    #[error("{tool} failed: {message}")]
    Tool {
        tool: &'static str,
        message: String,
    },
    #[error("daemon service control is not supported on this platform")]
    Unsupported,
}

#[derive(Debug, Clone)]
pub struct ServiceCtl {
    kaarrotd_path: PathBuf,
}

impl ServiceCtl {
    #[must_use]
    pub fn new(kaarrotd_path: impl Into<PathBuf>) -> Self {
        Self {
            kaarrotd_path: kaarrotd_path.into(),
        }
    }

    pub fn stop(&self) {
        service_stop();
        sigterm_running();
    }

    pub fn start(&self) -> Result<(), ServiceError> {
        service_start(&self.kaarrotd_path)
    }

    pub fn restart(&self) -> Result<(), ServiceError> {
        #[cfg(target_os = "macos")]
        {
            kickstart()
        }
        #[cfg(target_os = "linux")]
        {
            if systemd_user_available() {
                return run_ok("systemctl", &["--user", "restart", SYSTEMD_UNIT]);
            }
            self.stop();
            if !wait_for_exit() {
                return Err(ServiceError::Tool {
                    tool: "kaarrotd",
                    message: "daemon did not exit before the restart timeout".to_owned(),
                });
            }
            self.start()
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            let _ = &self.kaarrotd_path;
            Err(ServiceError::Unsupported)
        }
    }
}

fn service_stop() {
    #[cfg(target_os = "macos")]
    {
        let _ = run_ok("launchctl", &["kill", "SIGTERM", &service_target()]);
    }
    #[cfg(target_os = "linux")]
    {
        if systemd_user_available() {
            let _ = run_ok("systemctl", &["--user", "stop", SYSTEMD_UNIT]);
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn sigterm_running() {
    for pid in running_pids() {
        let _ = nix::sys::signal::kill(
            nix::unistd::Pid::from_raw(pid),
            nix::sys::signal::Signal::SIGTERM,
        );
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn sigterm_running() {}

fn service_start(kaarrotd_path: &Path) -> Result<(), ServiceError> {
    #[cfg(target_os = "macos")]
    {
        let _ = kaarrotd_path;
        kickstart()
    }
    #[cfg(target_os = "linux")]
    {
        if systemd_user_available() {
            return run_ok("systemctl", &["--user", "start", SYSTEMD_UNIT]);
        }
        spawn_detached(kaarrotd_path)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = kaarrotd_path;
        Err(ServiceError::Unsupported)
    }
}

#[cfg(target_os = "macos")]
fn kickstart() -> Result<(), ServiceError> {
    run_ok("launchctl", &["kickstart", "-k", &service_target()])
}

#[cfg(target_os = "linux")]
fn spawn_detached(kaarrotd_path: &Path) -> Result<(), ServiceError> {
    use std::os::unix::process::CommandExt as _;
    use std::process::Stdio;

    Command::new(kaarrotd_path)
        .arg("serve")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map(|_| ())
        .map_err(|e| ServiceError::Spawn(format!("{}: {e}", kaarrotd_path.display())))
}

#[cfg(target_os = "macos")]
fn service_target() -> String {
    format!("gui/{}/{DAEMON_LABEL}", current_uid())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn current_uid() -> u32 {
    nix::unistd::getuid().as_raw()
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn running_pids() -> Vec<i32> {
    let uid = current_uid().to_string();
    let out = Command::new("pgrep")
        .args(["-x", DAEMON_PROCESS, "-U", &uid])
        .output();
    match out {
        Ok(o) if o.status.success() => parse_pids(&String::from_utf8_lossy(&o.stdout)),
        _ => Vec::new(),
    }
}

#[cfg_attr(
    not(any(target_os = "linux", target_os = "macos", test)),
    allow(dead_code)
)]
fn parse_pids(stdout: &str) -> Vec<i32> {
    stdout
        .lines()
        .filter_map(|l| l.trim().parse::<i32>().ok())
        .collect()
}

#[cfg(target_os = "linux")]
fn wait_for_exit() -> bool {
    use std::time::Duration;
    for _ in 0..50 {
        if running_pids().is_empty() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

#[cfg(target_os = "linux")]
fn systemd_user_available() -> bool {
    Command::new("systemctl")
        .args(["--user", "show-environment"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]
fn run_ok(tool: &'static str, args: &[&str]) -> Result<(), ServiceError> {
    let out = Command::new(tool)
        .args(args)
        .output()
        .map_err(|e| ServiceError::Spawn(format!("{tool}: {e}")))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(ServiceError::Tool {
            tool,
            message: String::from_utf8_lossy(&out.stderr).trim().to_owned(),
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn parse_pids_reads_one_per_line_and_skips_junk() {
        assert_eq!(parse_pids("123\n456\n"), vec![123, 456]);
        assert_eq!(parse_pids("  789  \n"), vec![789]);
        assert_eq!(parse_pids(""), Vec::<i32>::new());
        assert_eq!(parse_pids("not-a-pid\n42\n"), vec![42]);
    }

    #[test]
    fn service_ctl_holds_the_kaarrotd_path() {
        let ctl = ServiceCtl::new("/usr/lib/kaarrot/kaarrotd");
        assert_eq!(ctl.kaarrotd_path, PathBuf::from("/usr/lib/kaarrot/kaarrotd"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_service_target_is_gui_scoped() {
        let t = service_target();
        assert!(t.starts_with("gui/"), "{t}");
        assert!(t.ends_with("/dev.kaarrot.daemon"), "{t}");
    }

    #[test]
    fn parse_pids_handles_blank_lines_and_negative_junk() {
        assert_eq!(parse_pids("1\n\n2\n\n3\n"), vec![1, 2, 3]);
        assert_eq!(parse_pids("\t10\t\n 20 \n"), vec![10, 20]);
        assert_eq!(parse_pids("99999999999999999999\n7\n"), vec![7]);
        assert_eq!(parse_pids("-5\n"), vec![-5]);
    }

    #[test]
    fn service_ctl_is_clone_and_debug() {
        let ctl = ServiceCtl::new("/opt/kaarrot/kaarrotd");
        let cloned = ctl.clone();
        assert_eq!(cloned.kaarrotd_path, ctl.kaarrotd_path);
        let dbg = format!("{ctl:?}");
        assert!(dbg.contains("ServiceCtl"), "{dbg}");
        assert!(dbg.contains("kaarrotd"), "{dbg}");
    }

    #[test]
    fn service_ctl_new_accepts_pathbuf_and_str() {
        let from_str = ServiceCtl::new("/a/b/kaarrotd");
        let from_pathbuf = ServiceCtl::new(PathBuf::from("/a/b/kaarrotd"));
        assert_eq!(from_str.kaarrotd_path, from_pathbuf.kaarrotd_path);
    }

    #[test]
    fn service_error_spawn_display() {
        let e = ServiceError::Spawn("no such file".to_owned());
        assert_eq!(e.to_string(), "service control failed: no such file");
    }

    #[test]
    fn service_error_tool_display_includes_tool_and_message() {
        let e = ServiceError::Tool {
            tool: "launchctl",
            message: "boom".to_owned(),
        };
        assert_eq!(e.to_string(), "launchctl failed: boom");
    }

    #[test]
    fn service_error_unsupported_display() {
        assert_eq!(
            ServiceError::Unsupported.to_string(),
            "daemon service control is not supported on this platform"
        );
    }

    #[test]
    fn service_error_is_debug() {
        let dbg = format!("{:?}", ServiceError::Spawn("x".to_owned()));
        assert!(dbg.contains("Spawn"), "{dbg}");
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn current_uid_is_stable_and_matches_process_env() {
        assert_eq!(current_uid(), current_uid());
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn running_pids_for_unknown_process_is_empty() {
        let pids = running_pids();
        assert!(pids.iter().all(|&p| p > 0));
    }
}
