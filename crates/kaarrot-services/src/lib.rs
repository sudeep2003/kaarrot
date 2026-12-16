pub mod apache;
pub mod datadir;
pub mod db_port;
pub mod logging;
pub mod mailpit;
pub mod manifest;
pub mod mariadb;
pub mod mysql;
pub mod nginx;
pub mod orchestrator;
pub mod php;
pub mod port_alloc;
pub mod postgres;
pub mod ports;
pub mod procs;
pub mod pure;
pub mod readiness;
pub mod redis;
pub mod supervise;
pub mod base;
pub mod watchdog;

use std::path::Path;

pub use apache::ApacheManager;
pub use mailpit::MailpitManager;
pub use mariadb::MariadbManager;
pub use mysql::MysqlManager;
pub use nginx::NginxManager;
pub use orchestrator::Orchestrator;
pub use php::PhpManager;
pub use postgres::PostgresManager;
pub use redis::RedisManager;

pub use kaarrot_core::ServiceStatus;

pub use supervise::supervisor::{
    backoff_for, transition, Action, Elapsed, ErrorTag, Event as SupervisorEvent, KillSignal,
    PoolState, StopProtocol, SupervisorPolicy,
};
pub use supervise::{ChildHandle, Clock, ExitReason, HealthProbe, Listen, ProcessSpawner};
pub use readiness::{await_ready, wait_until_ready, Readiness};
pub use watchdog::{Supervised, Watchdog};

pub use procs::{
    forest_roots, owned_processes, stop_owned, stop_owned_logged, stop_service_processes,
    OwnedProcess,
};

pub use kaarrot_platform::find_in_tree;

pub fn enrich_memory(statuses: &mut [ServiceStatus]) {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, RefreshKind, System};

    if statuses.iter().all(|s| s.pid.is_none()) {
        return;
    }
    let mut sys = System::new_with_specifics(
        RefreshKind::nothing().with_processes(ProcessRefreshKind::nothing().with_memory()),
    );
    sys.refresh_processes(ProcessesToUpdate::All, true);
    for s in statuses.iter_mut() {
        if let Some(pid) = s.pid {
            if let Some(proc) = sys.process(Pid::from_u32(pid)) {
                s.memory_mb = Some(proc.memory() / 1024 / 1024);
            }
        }
    }
}

pub fn executable_name(service: &str) -> &'static str {
    match service {
        "apache" => {
            if cfg!(target_os = "windows") {
                "httpd.exe"
            } else {
                "httpd"
            }
        }
        "mysql" => {
            if cfg!(target_os = "windows") {
                "mysqld.exe"
            } else {
                "mysqld"
            }
        }
        "mariadb" => {
            if cfg!(target_os = "windows") {
                "mariadbd.exe"
            } else {
                "mariadbd"
            }
        }
        "postgres" => {
            if cfg!(target_os = "windows") {
                "postgres.exe"
            } else {
                "postgres"
            }
        }
        "mailpit" => {
            if cfg!(target_os = "windows") {
                "mailpit.exe"
            } else {
                "mailpit"
            }
        }
        "redis" => {
            if cfg!(target_os = "windows") {
                "redis-server.exe"
            } else {
                "redis-server"
            }
        }
        "nginx" => {
            if cfg!(target_os = "windows") {
                "nginx.exe"
            } else {
                "nginx"
            }
        }
        "php-cgi" => {
            if cfg!(target_os = "windows") {
                "php-cgi.exe"
            } else {
                "php-cgi"
            }
        }
        "kaarrot-pool" => {
            if cfg!(target_os = "windows") {
                "kaarrot-pool.exe"
            } else {
                "kaarrot-pool"
            }
        }
        _ => "",
    }
}

pub fn status_if_port_held_by_us(
    name: &str,
    display_name: &str,
    port: u16,
    install_root: &Path,
) -> Option<ServiceStatus> {
    ports::port_held_by_install_root("127.0.0.1", port, install_root)
        .map(|pid| ServiceStatus::adopted_running(name, display_name, port, pid))
}

pub fn adopted_status(
    name: &str,
    display_name: &str,
    port: u16,
    install_root: Option<&Path>,
) -> Option<ServiceStatus> {
    let root = install_root?;
    adopted_status_from(name, display_name, port, &[root])
}

pub fn adopted_status_from(
    name: &str,
    display_name: &str,
    port: u16,
    roots: &[&Path],
) -> Option<ServiceStatus> {
    if ports::is_port_available("127.0.0.1", port) {
        return None;
    }
    roots
        .iter()
        .find_map(|root| status_if_port_held_by_us(name, display_name, port, root))
}

pub fn kill_pid_tree(pid: u32) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("taskkill")
            .args(["/F", "/T", "/PID", &pid.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
    #[cfg(not(windows))]
    {
        use sysinfo::{Pid, ProcessesToUpdate, System};
        let mut sys = System::new();
        sys.refresh_processes(ProcessesToUpdate::Some(&[Pid::from_u32(pid)]), true);
        if let Some(proc) = sys.process(Pid::from_u32(pid)) {
            proc.kill();
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn executable_name_resolves_php_cgi() {
        let name = executable_name("php-cgi");
        assert!(!name.is_empty(), "php-cgi must resolve to a binary name");
        assert!(name.ends_with("php-cgi") || name.ends_with("php-cgi.exe"));
        assert!(!executable_name("apache").is_empty());
        assert!(executable_name("bogus").is_empty());
        assert!(executable_name("mariadb").starts_with("mariadbd"));
        assert!(executable_name("postgres").starts_with("postgres"));
    }

    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn kill_pid_tree_reaps_the_grandchild_a_direct_kill_leaves_behind() {
        use std::time::Duration;
        use sysinfo::{Pid, ProcessesToUpdate, System};

        fn spawn_tree() -> tokio::process::Child {
            tokio::process::Command::new("cmd")
                .args(["/C", "ping", "-n", "30", "127.0.0.1"])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap()
        }

        fn alive(pid: u32) -> bool {
            let mut sys = System::new();
            sys.refresh_processes(ProcessesToUpdate::Some(&[Pid::from_u32(pid)]), true);
            sys.process(Pid::from_u32(pid)).is_some()
        }

        async fn grandchild_of(parent: u32) -> Option<u32> {
            for _ in 0..100 {
                let mut sys = System::new();
                sys.refresh_processes(ProcessesToUpdate::All, true);
                let found = sys.processes().iter().find_map(|(pid, proc)| {
                    (proc.parent() == Some(Pid::from_u32(parent))).then(|| pid.as_u32())
                });
                if found.is_some() {
                    return found;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            None
        }

        async fn settle() {
            tokio::time::sleep(Duration::from_millis(400)).await;
        }

        let mut leaky = spawn_tree();
        let leaky_pid = leaky.id().unwrap();
        let Some(orphan) = grandchild_of(leaky_pid).await else {
            let _ = leaky.kill().await;
            return;
        };
        let _ = leaky.kill().await;
        let _ = leaky.wait().await;
        settle().await;
        assert!(
            alive(orphan),
            "a direct kill is expected to leak the grandchild — if this now fails, \
             the tree-wide Windows kill path may be adoptable"
        );
        kill_pid_tree(orphan);
        settle().await;

        let mut whole = spawn_tree();
        let whole_pid = whole.id().unwrap();
        let Some(grandchild) = grandchild_of(whole_pid).await else {
            let _ = whole.kill().await;
            return;
        };
        kill_pid_tree(whole_pid);
        let _ = whole.wait().await;
        settle().await;
        assert!(!alive(grandchild), "kill_pid_tree left a grandchild running");
        assert!(!alive(whole_pid), "kill_pid_tree left the direct child running");
    }

    #[test]
    fn adopted_status_is_stopped_when_port_is_free() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);

        let root = Path::new("nonexistent-install-root");
        assert!(adopted_status("svc", "Svc", port, Some(root)).is_none());
        assert!(adopted_status("svc", "Svc", port, None).is_none());
    }
}
