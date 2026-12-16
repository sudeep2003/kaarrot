use std::io;
use std::process::Command as StdCommand;
use std::time::Instant;

use async_trait::async_trait;

use super::error::ExitReason;
use super::supervisor::{KillSignal, StopProtocol};
use super::traits::{ChildHandle, Clock, ProcessSpawner};

pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
}

#[cfg(unix)]
pub fn kill_process_group(leader_pid: u32) {
    use nix::sys::signal::{killpg, Signal};
    use nix::unistd::Pid;
    if let Some(pid) = group_signal_target(leader_pid) {
        let _ = killpg(Pid::from_raw(pid), Signal::SIGKILL);
    }
}

#[cfg(unix)]
fn group_signal_target(leader_pid: u32) -> Option<i32> {
    if leader_pid == 0 {
        return None;
    }
    i32::try_from(leader_pid).ok()
}

#[cfg(not(unix))]
pub fn kill_process_group(_leader_pid: u32) {}

pub struct TokioProcessSpawner;

impl ProcessSpawner for TokioProcessSpawner {
    type Child = TokioChild;

    fn spawn(&self, cmd: StdCommand) -> Result<TokioChild, io::Error> {
        let mut tokio_cmd = tokio::process::Command::from(cmd);
        tokio_cmd.kill_on_drop(true);
        let child = spawn_retrying_text_file_busy(&mut tokio_cmd)?;
        let pid = child
            .id()
            .ok_or_else(|| io::Error::other("child has no pid"))?;
        Ok(TokioChild { inner: child, pid })
    }
}

fn spawn_retrying_text_file_busy(
    cmd: &mut tokio::process::Command,
) -> io::Result<tokio::process::Child> {
    const MAX_ATTEMPTS: usize = 20;
    let mut result = cmd.spawn();
    let mut attempts = 1;
    while attempts < MAX_ATTEMPTS && matches!(&result, Err(e) if is_text_file_busy(e)) {
        std::thread::yield_now();
        result = cmd.spawn();
        attempts += 1;
    }
    result
}

#[cfg(unix)]
fn is_text_file_busy(e: &io::Error) -> bool {
    e.raw_os_error() == Some(nix::libc::ETXTBSY)
}

#[cfg(not(unix))]
fn is_text_file_busy(_e: &io::Error) -> bool {
    false
}

pub struct TokioChild {
    inner: tokio::process::Child,
    pid: u32,
}

#[async_trait]
impl ChildHandle for TokioChild {
    fn id(&self) -> u32 {
        self.pid
    }

    fn try_wait(&mut self) -> Result<Option<ExitReason>, io::Error> {
        Ok(self.inner.try_wait()?.map(ExitReason::from_status))
    }

    async fn wait(&mut self) -> Result<ExitReason, io::Error> {
        Ok(ExitReason::from_status(self.inner.wait().await?))
    }

    async fn kill(&mut self, signal: KillSignal, protocol: StopProtocol) -> Result<(), io::Error> {
        #[cfg(unix)]
        {
            use nix::sys::signal::{kill, killpg, Signal};
            use nix::unistd::Pid;
            let pid_i32 =
                i32::try_from(self.pid).map_err(|_| io::Error::other("pid overflows i32"))?;
            let pid = Pid::from_raw(pid_i32);
            let result = match (signal, protocol) {
                (KillSignal::Kill, _) => killpg(pid, Signal::SIGKILL),
                (KillSignal::Term, StopProtocol::GroupTerm) => killpg(pid, Signal::SIGTERM),
                (KillSignal::Term, StopProtocol::MasterInterrupt) => kill(pid, Signal::SIGINT),
            };
            result.map_err(|e| io::Error::other(e.to_string()))
        }
        #[cfg(windows)]
        {
            let _ = (signal, protocol);
            self.inner.kill().await
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::{group_signal_target, is_text_file_busy};
    use std::io;

    #[test]
    fn group_signal_target_rejects_zero_and_overflow() {
        assert_eq!(group_signal_target(0), None);
        assert_eq!(group_signal_target(1234), Some(1234));
        assert_eq!(
            group_signal_target(u32::MAX),
            None,
            "a PID that overflows i32 must not be signalled"
        );
    }

    #[test]
    fn is_text_file_busy_matches_only_etxtbsy() {
        assert!(is_text_file_busy(&io::Error::from_raw_os_error(
            nix::libc::ETXTBSY
        )));
        assert!(!is_text_file_busy(&io::Error::from_raw_os_error(
            nix::libc::ENOENT
        )));
        assert!(!is_text_file_busy(&io::Error::other("not an os error")));
    }
}
