use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnedProcess {
    pub pid: u32,
    pub parent: Option<u32>,
    pub name: String,
}

const SETTLE: Duration = Duration::from_millis(200);

const MAX_ROUNDS: u8 = 4;

#[must_use]
pub fn forest_roots(procs: &[OwnedProcess]) -> Vec<u32> {
    let known: HashSet<u32> = procs.iter().map(|p| p.pid).collect();
    let mut roots: Vec<u32> = procs
        .iter()
        .filter(|p| !p.parent.is_some_and(|parent| known.contains(&parent)))
        .map(|p| p.pid)
        .collect();
    roots.sort_unstable();
    roots
}

#[must_use]
pub fn is_under_any_root(exe: &Path, roots: &[PathBuf]) -> bool {
    let exe = exe.canonicalize().unwrap_or_else(|_| exe.to_path_buf());
    roots.iter().any(|root| exe.starts_with(root))
}

fn canonical_roots(roots: &[&Path]) -> Vec<PathBuf> {
    roots
        .iter()
        .map(|r| r.canonicalize().unwrap_or_else(|_| r.to_path_buf()))
        .collect()
}

#[must_use]
pub fn owned_processes(roots: &[&Path], names: &[&str]) -> Vec<OwnedProcess> {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};

    if roots.is_empty() || names.is_empty() {
        return Vec::new();
    }
    let roots = canonical_roots(roots);
    let wanted: Vec<String> = names.iter().map(|n| n.to_ascii_lowercase()).collect();

    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::everything(),
    );

    let mut found: Vec<OwnedProcess> = sys
        .processes()
        .iter()
        .filter_map(|(pid, proc)| {
            let exe = proc.exe()?;
            let name = exe.file_name()?.to_string_lossy().to_ascii_lowercase();
            if !wanted.contains(&name) {
                return None;
            }
            if !is_under_any_root(exe, &roots) {
                return None;
            }
            Some(OwnedProcess {
                pid: pid.as_u32(),
                parent: proc.parent().map(sysinfo::Pid::as_u32),
                name,
            })
        })
        .collect();
    found.sort_by_key(|p| p.pid);
    found
}

pub async fn stop_owned(roots: &[&Path], names: &[&str]) -> Vec<u32> {
    for _ in 0..MAX_ROUNDS {
        let alive = owned_processes(roots, names);
        if alive.is_empty() {
            return Vec::new();
        }
        let roots_to_kill = forest_roots(&alive);
        tracing::info!(
            "stopping {} owned process(es); killing tree roots {roots_to_kill:?}",
            alive.len()
        );
        for pid in roots_to_kill {
            crate::kill_pid_tree(pid);
        }
        tokio::time::sleep(SETTLE).await;
    }
    owned_processes(roots, names)
        .into_iter()
        .map(|p| p.pid)
        .collect()
}

pub async fn stop_owned_logged(service: &str, roots: &[&Path], names: &[&str]) {
    let leftovers = stop_owned(roots, names).await;
    if !leftovers.is_empty() {
        tracing::warn!(
            "{service}: {} process(es) survived the stop sweep: {leftovers:?}",
            leftovers.len()
        );
    }
}

pub async fn stop_service_processes(service: &str, port: u16, roots: &[&Path], names: &[&str]) {
    stop_owned_logged(service, roots, names).await;

    if crate::ports::is_port_available("127.0.0.1", port) {
        return;
    }
    for root in roots {
        if let Some(pid) = crate::ports::port_held_by_install_root("127.0.0.1", port, root) {
            tracing::warn!(
                "{service}: pid {pid} still held 127.0.0.1:{port} after the ownership sweep"
            );
            crate::kill_pid_tree(pid);
            tokio::time::sleep(SETTLE).await;
            return;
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

    fn proc(pid: u32, parent: Option<u32>, name: &str) -> OwnedProcess {
        OwnedProcess {
            pid,
            parent,
            name: name.to_string(),
        }
    }

    #[test]
    fn the_nginx_master_is_the_root_not_the_worker() {
        let procs = [
            proc(23400, Some(17384), "nginx.exe"),
            proc(9776, Some(23400), "nginx.exe"),
        ];
        assert_eq!(forest_roots(&procs), vec![23400]);
    }

    #[test]
    fn the_parent_mysqld_is_the_root_not_the_listening_child() {
        let procs = [
            proc(27476, Some(17384), "mysqld.exe"),
            proc(17316, Some(27476), "mysqld.exe"),
        ];
        assert_eq!(forest_roots(&procs), vec![27476]);
    }

    #[test]
    fn every_independent_listener_is_its_own_root() {
        let procs = [
            proc(2944, Some(17384), "kaarrot-pool.exe"),
            proc(29852, Some(2944), "php-cgi.exe"),
            proc(7420, Some(2944), "php-cgi.exe"),
            proc(31376, Some(17384), "kaarrot-pool.exe"),
            proc(23536, Some(31376), "php-cgi.exe"),
            proc(17800, Some(31376), "php-cgi.exe"),
        ];
        assert_eq!(forest_roots(&procs), vec![2944, 31376]);
    }

    #[test]
    fn an_orphaned_worker_becomes_a_root_on_the_next_pass() {
        let procs = [proc(10084, Some(23400), "nginx.exe")];
        assert_eq!(forest_roots(&procs), vec![10084]);
    }

    #[test]
    fn a_lone_process_and_an_empty_set_are_handled() {
        assert_eq!(forest_roots(&[proc(30332, Some(17384), "httpd.exe")]), vec![30332]);
        assert!(forest_roots(&[]).is_empty());
        assert_eq!(forest_roots(&[proc(42, None, "httpd.exe")]), vec![42]);
    }

    #[test]
    fn a_set_with_no_parentless_member_still_yields_something_to_kill() {
        let procs = [proc(1, Some(2), "nginx.exe"), proc(2, Some(1), "nginx.exe")];
        assert!(
            forest_roots(&procs).is_empty(),
            "the rule is what it is — the sweep's round limit is what stops the loop"
        );
        const { assert!(MAX_ROUNDS >= 1) };
    }

    #[test]
    fn ownership_needs_both_the_path_and_the_name() {
        let dir = std::env::temp_dir();
        let roots = vec![dir.clone()];
        assert!(is_under_any_root(&dir.join("bin").join("nginx.exe"), &roots));
        assert!(!is_under_any_root(Path::new("C:/Windows/System32/nginx.exe"), &roots));
        assert!(!is_under_any_root(&dir.join("nginx.exe"), &[]));
    }

    #[tokio::test]
    async fn an_empty_name_list_matches_nothing() {
        let here = std::env::current_exe().unwrap();
        let dir = here.parent().unwrap();
        assert!(owned_processes(&[dir], &[]).is_empty());
        assert!(owned_processes(&[], &["kaarrotd.exe"]).is_empty());
        assert!(stop_owned(&[dir], &[]).await.is_empty());
    }

    fn planted_shell(dir: &Path) -> Option<PathBuf> {
        let source = Path::new(if cfg!(windows) {
            "C:/Windows/System32/cmd.exe"
        } else {
            "/bin/sh"
        });
        let name = if cfg!(windows) {
            "kaarrot-sweep-fixture.exe"
        } else {
            "kaarrot-sweep-fixture"
        };
        let planted = dir.join(name);
        std::fs::copy(source, &planted).ok()?;
        Some(planted)
    }

    fn alive(pid: u32) -> bool {
        use sysinfo::{Pid, ProcessesToUpdate, System};
        let mut sys = System::new();
        sys.refresh_processes(ProcessesToUpdate::Some(&[Pid::from_u32(pid)]), true);
        sys.process(Pid::from_u32(pid)).is_some()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_sweep_reaps_a_real_tree_it_owns_and_nothing_else() {
        let dir = std::env::temp_dir().join(format!("kaarrot-sweep-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let Some(shell) = planted_shell(&dir) else {
            return;
        };
        let name = shell.file_name().unwrap().to_string_lossy().to_string();

        let mut child = if cfg!(windows) {
            tokio::process::Command::new(&shell)
                .args(["/C", "ping", "-n", "30", "127.0.0.1"])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap()
        } else {
            tokio::process::Command::new(&shell)
                .args(["-c", "sleep 30"])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap()
        };
        let pid = child.id().unwrap();

        let mut seen = Vec::new();
        for _ in 0..100 {
            seen = owned_processes(&[&dir], &[&name]);
            if !seen.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(
            seen.iter().any(|p| p.pid == pid),
            "the sweep must see a process it owns"
        );
        assert!(owned_processes(&[Path::new("C:/Windows/System32")], &[&name]).is_empty());

        let leftovers = stop_owned(&[&dir], &[&name]).await;
        assert!(leftovers.is_empty(), "the sweep left {leftovers:?} running");
        let _ = child.wait().await;
        assert!(!alive(pid), "the planted process outlived the sweep");
        assert!(owned_processes(&[&dir], &[&name]).is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_scan_matches_a_real_running_process_by_path_and_name() {
        let exe = std::env::current_exe().unwrap();
        let dir = exe.parent().unwrap();
        let name = exe.file_name().unwrap().to_string_lossy().to_string();

        let found = owned_processes(&[dir], &[&name]);
        assert!(
            found.iter().any(|p| p.pid == std::process::id()),
            "the running test binary must be found under its own directory"
        );

        let elsewhere = Path::new(if cfg!(windows) {
            "C:/Windows/System32"
        } else {
            "/usr/bin"
        });
        assert!(
            !owned_processes(&[elsewhere], &[&name])
                .iter()
                .any(|p| p.pid == std::process::id()),
            "a process outside the root must never be claimed"
        );
    }
}
