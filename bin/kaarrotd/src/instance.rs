use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

const LOCK_FILE: &str = "kaarrot.lock";

const PID_FILE: &str = "kaarrotd.pid";

#[derive(Debug, thiserror::Error)]
pub enum InstanceError {
    #[error(
        "another kaarrotd is already running{}; it holds the lock at {}. \
         Stop it first, or use the running one.",
        match pid { Some(p) => format!(" (pid {p})"), None => String::new() },
        path.display()
    )]
    AlreadyRunning {
        path: PathBuf,
        pid: Option<u32>,
    },
    #[error("could not take the single-instance lock at {}: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

#[derive(Debug)]
pub struct InstanceLock {
    _file: File,
    path: PathBuf,
    pid_path: PathBuf,
}

impl InstanceLock {
    pub fn acquire_in(runtime_dir: &Path) -> Result<Self, InstanceError> {
        use fs4::fs_std::FileExt as _;

        std::fs::create_dir_all(runtime_dir).map_err(|source| InstanceError::Io {
            path: runtime_dir.to_path_buf(),
            source,
        })?;

        let path = runtime_dir.join(LOCK_FILE);
        let pid_path = runtime_dir.join(PID_FILE);

        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&path)
            .map_err(|source| InstanceError::Io {
                path: path.clone(),
                source,
            })?;

        match file.try_lock_exclusive() {
            Ok(true) => {}
            Ok(false) => {
                return Err(InstanceError::AlreadyRunning {
                    path,
                    pid: read_pid(&pid_path),
                });
            }
            Err(source) => return Err(InstanceError::Io { path, source }),
        }

        if let Err(e) = write_pid(&pid_path) {
            tracing::debug!("could not write {}: {e}", pid_path.display());
        }

        Ok(Self {
            _file: file,
            path,
            pid_path,
        })
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    #[must_use]
    pub fn pid_path(&self) -> &Path {
        &self.pid_path
    }
}

impl Drop for InstanceLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.pid_path);
    }
}

fn read_pid(path: &Path) -> Option<u32> {
    std::fs::read_to_string(path)
        .ok()?
        .trim()
        .parse::<u32>()
        .ok()
}

fn write_pid(path: &Path) -> std::io::Result<()> {
    let mut f = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(path)?;
    write!(f, "{}", std::process::id())?;
    f.flush()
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

    #[test]
    fn acquire_creates_the_runtime_dir_and_the_lock_file() {
        let tmp = tempfile::tempdir().unwrap();
        let runtime = tmp.path().join("does-not-exist-yet");
        assert!(!runtime.exists());

        let lock = InstanceLock::acquire_in(&runtime).unwrap();

        assert!(runtime.is_dir());
        assert_eq!(lock.path(), runtime.join(LOCK_FILE));
        assert!(lock.path().is_file());
    }

    #[test]
    fn acquire_records_our_pid_and_clears_it_on_drop() {
        let tmp = tempfile::tempdir().unwrap();
        let lock = InstanceLock::acquire_in(tmp.path()).unwrap();
        let pid_path = lock.pid_path().to_path_buf();

        assert_eq!(read_pid(&pid_path), Some(std::process::id()));
        drop(lock);
        assert!(!pid_path.exists(), "pid file should be removed on drop");
    }

    #[test]
    fn releasing_the_lock_lets_the_next_acquire_succeed() {
        let tmp = tempfile::tempdir().unwrap();
        let first = InstanceLock::acquire_in(tmp.path()).unwrap();
        drop(first);
        let second = InstanceLock::acquire_in(tmp.path());
        assert!(second.is_ok(), "lock should be free after the holder drops");
    }

    #[cfg(windows)]
    #[test]
    fn a_second_acquire_is_refused_while_the_first_is_held() {
        let tmp = tempfile::tempdir().unwrap();
        let _held = InstanceLock::acquire_in(tmp.path()).unwrap();

        match InstanceLock::acquire_in(tmp.path()) {
            Err(InstanceError::AlreadyRunning { path, .. }) => {
                assert_eq!(path, tmp.path().join(LOCK_FILE));
            }
            Err(other) => panic!("expected AlreadyRunning, got {other}"),
            Ok(_) => panic!("second acquire should have been refused"),
        }
    }

    #[test]
    fn already_running_message_names_the_pid_and_the_path() {
        let e = InstanceError::AlreadyRunning {
            path: PathBuf::from("/tmp/kaarrot.lock"),
            pid: Some(4321),
        };
        let s = e.to_string();
        assert!(s.contains("already running"), "{s}");
        assert!(s.contains("pid 4321"), "{s}");
        assert!(s.contains("kaarrot.lock"), "{s}");
    }

    #[test]
    fn already_running_message_is_still_useful_without_a_pid() {
        let e = InstanceError::AlreadyRunning {
            path: PathBuf::from("/tmp/kaarrot.lock"),
            pid: None,
        };
        let s = e.to_string();
        assert!(s.contains("already running"), "{s}");
        assert!(!s.contains("pid"), "{s}");
    }

    #[test]
    fn a_malformed_pid_file_reads_as_none() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join(PID_FILE);
        std::fs::write(&p, "not-a-number").unwrap();
        assert_eq!(read_pid(&p), None);
        assert_eq!(read_pid(&tmp.path().join("absent")), None);
    }
}
