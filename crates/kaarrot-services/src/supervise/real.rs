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

    #[cfg(windows)]
    fn raw_handle(&self) -> Option<isize> {
        self.inner.raw_handle().map(|h| h as isize)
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

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;
    use std::io;
    use std::time::Duration;

    #[cfg(unix)]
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

    #[cfg(unix)]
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

    #[cfg(not(unix))]
    #[test]
    fn nothing_is_text_file_busy_off_unix() {
        assert!(!is_text_file_busy(&io::Error::from_raw_os_error(26)));
        assert!(!is_text_file_busy(&io::Error::new(
            io::ErrorKind::NotFound,
            "missing"
        )));
        assert!(!is_text_file_busy(&io::Error::other("not an os error")));
    }

    #[cfg(not(unix))]
    #[test]
    fn kill_process_group_is_an_inert_stub_off_unix() {
        kill_process_group(0);
        kill_process_group(u32::MAX);
        kill_process_group(4242);
    }

    #[test]
    fn system_clock_is_monotonic() {
        let clock = SystemClock;
        let first = clock.now();
        let second = clock.now();
        assert!(second >= first, "Instant went backwards");
    }

    fn sleeper() -> StdCommand {
        let mut cmd = if cfg!(windows) {
            let mut c = StdCommand::new("ping");
            c.args(["-n", "30", "127.0.0.1"]);
            c
        } else {
            let mut c = StdCommand::new("sleep");
            c.arg("30");
            c
        };
        cmd.stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        isolate(&mut cmd);
        cmd
    }

    fn isolate(cmd: &mut StdCommand) {
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        #[cfg(not(unix))]
        let _ = cmd;
    }

    fn exits_with(code: u8) -> StdCommand {
        let mut cmd = if cfg!(windows) {
            let mut c = StdCommand::new("cmd");
            c.args(["/C", "exit"]).arg(code.to_string());
            c
        } else {
            let mut c = StdCommand::new("sh");
            c.arg("-c").arg(format!("exit {code}"));
            c
        };
        cmd.stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        isolate(&mut cmd);
        cmd
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn spawner_reports_a_pid_and_the_real_exit_code() {
        let spawner = TokioProcessSpawner;
        let mut child = spawner.spawn(exits_with(7)).unwrap();
        assert_ne!(child.id(), 0, "a spawned child always has a pid");

        let reason = child.wait().await.unwrap();
        assert_eq!(
            reason,
            ExitReason::Code(7),
            "the exit code must survive the ExitStatus round-trip"
        );

        assert_eq!(child.try_wait().unwrap(), Some(ExitReason::Code(7)));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn try_wait_reports_alive_before_the_child_exits() {
        let spawner = TokioProcessSpawner;
        let mut child = spawner.spawn(sleeper()).unwrap();
        assert_eq!(
            child.try_wait().unwrap(),
            None,
            "a live child must not report an exit"
        );
        child
            .kill(KillSignal::Kill, StopProtocol::GroupTerm)
            .await
            .unwrap();
        let _ = child.wait().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn kill_terminates_a_live_child() {
        let spawner = TokioProcessSpawner;
        let mut child = spawner.spawn(sleeper()).unwrap();
        assert_eq!(child.try_wait().unwrap(), None);

        child
            .kill(KillSignal::Term, StopProtocol::GroupTerm)
            .await
            .unwrap();

        let reason = tokio::time::timeout(Duration::from_secs(10), child.wait())
            .await
            .expect("a killed child must be reapable")
            .unwrap();
        let _ = reason;
    }

    #[test]
    fn spawning_a_missing_binary_reports_not_found() {
        let spawner = TokioProcessSpawner;
        let Err(err) = spawner.spawn(StdCommand::new("kaarrot-no-such-binary-4a7f")) else {
            panic!("a missing binary cannot spawn");
        };
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
        assert_eq!(
            super::super::error::SpawnFailureReason::from_kind(err.kind()),
            super::super::error::SpawnFailureReason::BinaryNotFound
        );
    }
}
