#[derive(Debug)]
pub struct ProcessTree {
    #[cfg(windows)]
    _job: win32job::Job,
}

impl ProcessTree {
    #[cfg(windows)]
    pub fn adopt(process_handle: isize) -> Result<Self, String> {
        let mut limits = win32job::ExtendedLimitInfo::new();
        limits.limit_kill_on_job_close();
        let job = win32job::Job::create_with_limit_info(&limits)
            .map_err(|e| format!("could not create a job object: {e}"))?;
        job.assign_process(process_handle)
            .map_err(|e| format!("could not put the process in its job object: {e}"))?;
        Ok(Self { _job: job })
    }

    #[cfg(not(windows))]
    pub fn adopt(_process_handle: isize) -> Result<Self, String> {
        Err("process trees are not implemented on this platform".to_owned())
    }
}

#[cfg(all(test, windows))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    fn alive(pid: u32) -> bool {
        let out = Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).contains(&format!("\"{pid}\""))
    }

    #[test]
    fn dropping_the_tree_ends_a_grandchild_whose_parent_is_gone() {
        let marker = format!("{}", 40_000 + std::process::id() % 20_000);
        let mut shell = Command::new("cmd")
            .args(["/C", "start", "/B", "ping", "-n", "60", "-w", &marker, "127.0.0.1"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .unwrap();
        let tree = ProcessTree::adopt(shell.as_raw_handle() as isize).unwrap();
        shell.wait().unwrap();

        let find = || -> Option<u32> {
            let out = Command::new("wmic")
                .args(["process", "where", &format!("CommandLine like '%-w {marker}%' and Name='PING.EXE'"), "get", "ProcessId", "/value"])
                .creation_flags(CREATE_NO_WINDOW)
                .output()
                .ok()?;
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .find_map(|l| l.trim().strip_prefix("ProcessId=")?.parse().ok())
        };
        let started = Instant::now();
        let mut grandchild = None;
        while grandchild.is_none() && started.elapsed() < Duration::from_secs(10) {
            grandchild = find();
            std::thread::sleep(Duration::from_millis(100));
        }
        let Some(pid) = grandchild else {
            drop(tree);
            return;
        };
        assert!(alive(pid), "the grandchild outlives its shell");

        drop(tree);
        let started = Instant::now();
        while alive(pid) && started.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(!alive(pid), "dropping the tree must end the grandchild");
    }
}
