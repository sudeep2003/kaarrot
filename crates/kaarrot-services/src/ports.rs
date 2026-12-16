use anyhow::{anyhow, Result};
use std::collections::HashSet;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub fn is_port_available(host: &str, port: u16) -> bool {
    let addr: SocketAddr = match format!("{host}:{port}").parse() {
        Ok(a) => a,
        Err(_) => return false,
    };
    TcpListener::bind(addr).is_ok()
}

pub fn port_is_free(host: &str, port: u16) -> bool {
    is_port_available(host, port) && parse_wildcard_listeners(&listener_table(), port).is_empty()
}

const STATUS_TABLE_TTL: Duration = Duration::from_secs(30);

static STATUS_TABLE: Mutex<Option<(Instant, Arc<str>)>> = Mutex::new(None);

pub fn ports_in_use(host: &str, ports: &[u16]) -> HashSet<u16> {
    taken_given(ports, |p| !is_port_available(host, p), status_listener_table)
}

fn taken_given(
    ports: &[u16],
    bound: impl Fn(u16) -> bool,
    table: impl FnOnce() -> Arc<str>,
) -> HashSet<u16> {
    let (taken, unbound): (Vec<u16>, Vec<u16>) = ports.iter().partition(|&&p| bound(p));
    let mut taken: HashSet<u16> = taken.into_iter().collect();
    if !unbound.is_empty() {
        let table = table();
        taken.extend(
            unbound
                .into_iter()
                .filter(|&p| !parse_wildcard_listeners(&table, p).is_empty()),
        );
    }
    taken
}

fn status_listener_table() -> Arc<str> {
    let mut cache = match STATUS_TABLE.lock() {
        Ok(guard) => guard,
        Err(_) => return Arc::from(listener_table()),
    };
    if let Some((read_at, table)) = cache.as_ref() {
        if read_at.elapsed() < STATUS_TABLE_TTL {
            return Arc::clone(table);
        }
    }
    let table: Arc<str> = Arc::from(listener_table());
    *cache = Some((Instant::now(), Arc::clone(&table)));
    table
}

fn listener_table() -> String {
    #[cfg(windows)]
    {
        windows_netstat().unwrap_or_default()
    }
    #[cfg(not(windows))]
    {
        String::new()
    }
}

pub fn port_has_listener(host: &str, port: u16) -> bool {
    let addr: SocketAddr = match format!("{host}:{port}").parse() {
        Ok(a) => a,
        Err(_) => return false,
    };
    TcpStream::connect_timeout(&addr, Duration::from_millis(400)).is_ok()
}

pub fn ensure_port_available(host: &str, port: u16, for_service: &str) -> Result<()> {
    if port_is_free(host, port) {
        return Ok(());
    }

    let blockers = describe_port_blockers(host, port);
    let detail = if blockers.is_empty() {
        generic_port_hint(port, for_service)
    } else {
        format!(
            "Port {host}:{port} is already in use by {blockers} — {for_service} cannot start. \
             Close that program (or end it in Task Manager), then start {for_service} again."
        )
    };

    Err(anyhow!(detail))
}

fn generic_port_hint(port: u16, for_service: &str) -> String {
    match port {
        80 | 443 => format!(
            "Port 127.0.0.1:{port} is already in use — {for_service} cannot start. \
             Another web server (Herd, Laragon, IIS, orphaned nginx) may be bound to port {port}."
        ),
        8080 => format!(
            "Port 127.0.0.1:8080 is already in use — {for_service} cannot start. \
             Stop Kaarrot Nginx or another app using that port."
        ),
        _ => format!(
            "Port 127.0.0.1:{port} is already in use — {for_service} cannot start."
        ),
    }
}

pub fn listener_pids(host: &str, port: u16) -> Vec<u32> {
    #[cfg(windows)]
    {
        return windows_listener_pids(host, port);
    }
    #[cfg(not(windows))]
    {
        let _ = (host, port);
        Vec::new()
    }
}

pub fn port_held_by_install_root(host: &str, port: u16, install_root: &Path) -> Option<u32> {
    let root = install_root
        .canonicalize()
        .unwrap_or_else(|_| install_root.to_path_buf());
    let pids = listener_pids(host, port);
    if pids.is_empty() {
        return None;
    }

    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::everything(),
    );

    for pid in pids {
        let Some(proc) = sys.process(Pid::from_u32(pid)) else {
            continue;
        };
        let Some(exe) = proc.exe() else {
            continue;
        };
        let exe = exe
            .canonicalize()
            .unwrap_or_else(|_| exe.to_path_buf());
        if exe.starts_with(&root) {
            return Some(pid);
        }
    }
    None
}

pub fn describe_port_blockers(host: &str, port: u16) -> String {
    #[cfg(windows)]
    {
        if let Some(desc) = windows_listener_description(host, port) {
            return desc;
        }
    }
    String::new()
}

#[cfg(windows)]
fn windows_listener_pids(host: &str, port: u16) -> Vec<u32> {
    windows_netstat()
        .map(|table| parse_netstat_listeners(&table, host, port))
        .unwrap_or_default()
}

#[cfg(windows)]
fn windows_netstat() -> Option<String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_owned());
    let output = std::process::Command::new(Path::new(&root).join(r"System32\netstat.exe"))
        .arg("-ano")
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(any(windows, test))]
fn parse_netstat_listeners(text: &str, host: &str, port: u16) -> Vec<u32> {
    listeners_matching(text, port, |bound| addr_answers_for(bound, host))
}

fn parse_wildcard_listeners(text: &str, port: u16) -> Vec<u32> {
    listeners_matching(text, port, is_wildcard)
}

fn listeners_matching(text: &str, port: u16, keep: impl Fn(&str) -> bool) -> Vec<u32> {
    let mut pids: HashSet<u32> = HashSet::new();

    for line in text.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let [proto, local, foreign, _state, pid, ..] = fields.as_slice() else {
            continue;
        };
        if !proto.eq_ignore_ascii_case("tcp") || !matches!(*foreign, "0.0.0.0:0" | "[::]:0") {
            continue;
        }
        let Some((bound_addr, bound_port)) = split_host_port(local) else {
            continue;
        };
        if bound_port != port || !keep(bound_addr) {
            continue;
        }
        if let Ok(pid) = pid.parse::<u32>() {
            pids.insert(pid);
        }
    }

    let mut out: Vec<u32> = pids.into_iter().collect();
    out.sort_unstable();
    out
}

fn split_host_port(field: &str) -> Option<(&str, u16)> {
    let colon = field.rfind(':')?;
    let (addr, rest) = field.split_at(colon);
    Some((addr, rest.strip_prefix(':')?.parse().ok()?))
}

#[cfg(any(windows, test))]
fn addr_answers_for(bound: &str, wanted: &str) -> bool {
    bound.trim_start_matches('[').trim_end_matches(']') == wanted || is_wildcard(bound)
}

fn is_wildcard(bound: &str) -> bool {
    matches!(bound.trim_start_matches('[').trim_end_matches(']'), "0.0.0.0" | "::")
}

#[cfg(windows)]
fn windows_listener_description(host: &str, port: u16) -> Option<String> {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

    let pids = windows_listener_pids(host, port);
    if pids.is_empty() {
        return None;
    }

    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::everything(),
    );

    let mut parts = Vec::new();
    for pid in pids {
        if let Some(proc) = sys.process(Pid::from_u32(pid)) {
            let name = proc.name().to_string_lossy();
            let exe = proc.exe().map(|p| p.display().to_string()).unwrap_or_default();
            if exe.to_ascii_lowercase().contains("herd") {
                parts.push(format!("{name} (Laravel Herd, pid {pid})"));
            } else if exe.to_ascii_lowercase().contains("laragon") {
                parts.push(format!("{name} (Laragon, pid {pid})"));
            } else if name.eq_ignore_ascii_case("nginx.exe") {
                parts.push(format!("nginx.exe (pid {pid})"));
            } else {
                parts.push(format!("{name} (pid {pid})"));
            }
        } else {
            parts.push(format!("pid {pid}"));
        }
    }
    parts.sort();
    parts.dedup();
    Some(parts.join(", "))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn loopback_bind_check_works() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(!is_port_available("127.0.0.1", port));
        drop(listener);
        assert!(is_port_available("127.0.0.1", port));
    }

    #[cfg(windows)]
    #[test]
    fn a_held_port_is_refused_with_advice_about_its_holder() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        let message = ensure_port_available("127.0.0.1", port, "Redis")
            .unwrap_err()
            .to_string();
        assert!(message.contains(&format!("pid {}", std::process::id())), "{message}");
        assert!(message.contains("Close that program"), "{message}");
        assert!(!message.contains("nginx.exe"), "{message}");
    }

    #[test]
    fn a_bound_port_is_not_free() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(!port_is_free("127.0.0.1", port));
        drop(listener);
        assert!(port_is_free("127.0.0.1", port));
    }

    #[test]
    fn connect_probe_detects_a_listener() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(port_has_listener("127.0.0.1", port));
        drop(listener);
        assert!(!port_has_listener("127.0.0.1", port));
    }

    const NETSTAT: &str = "\
Active Connections

  Proto  Local Address          Foreign Address        State           PID
  TCP    0.0.0.0:80             0.0.0.0:0              LISTENING       4
  TCP    127.0.0.1:8080         0.0.0.0:0              LISTENING       17556
  TCP    127.0.0.1:8025         0.0.0.0:0              LISTENING       9120
  TCP    127.0.0.1:9000         0.0.0.0:0              LISTENING       4188
  TCP    127.0.0.1:52100        127.0.0.1:9000         ESTABLISHED     6612
  TCP    [::1]:9001             [::]:0                 LISTENING       7331
  TCP    [::]:443               [::]:0                 LISTENING       900
  UDP    0.0.0.0:5353           *:*                                    2200
";

    #[test]
    fn port_80_does_not_match_8080_or_8025() {
        assert_eq!(parse_netstat_listeners(NETSTAT, "127.0.0.1", 80), vec![4]);
        assert_eq!(parse_netstat_listeners(NETSTAT, "127.0.0.1", 8080), vec![17556]);
        assert_eq!(parse_netstat_listeners(NETSTAT, "127.0.0.1", 8025), vec![9120]);
    }

    #[test]
    fn established_connections_are_not_listeners() {
        assert_eq!(parse_netstat_listeners(NETSTAT, "127.0.0.1", 9000), vec![4188]);
    }

    #[test]
    fn bracketed_ipv6_rows_are_parsed_not_skipped() {
        assert_eq!(parse_netstat_listeners(NETSTAT, "::1", 9001), vec![7331]);
        assert!(parse_netstat_listeners(NETSTAT, "127.0.0.1", 9001).is_empty());
    }

    #[test]
    fn wildcard_binds_count_as_blockers() {
        assert_eq!(parse_netstat_listeners(NETSTAT, "127.0.0.1", 80), vec![4]);
        assert_eq!(parse_netstat_listeners(NETSTAT, "127.0.0.1", 443), vec![900]);
    }

    #[test]
    fn state_column_wording_is_not_relied_on() {
        let localized = NETSTAT.replace("LISTENING", "ABHÖREN");
        assert_eq!(parse_netstat_listeners(&localized, "127.0.0.1", 9000), vec![4188]);
    }

    #[test]
    fn wildcard_listeners_are_told_apart_from_specific_ones() {
        assert_eq!(parse_wildcard_listeners(NETSTAT, 80), vec![4]);
        assert_eq!(parse_wildcard_listeners(NETSTAT, 443), vec![900]);
        assert!(parse_wildcard_listeners(NETSTAT, 8080).is_empty());
        assert!(parse_wildcard_listeners(NETSTAT, 9001).is_empty());
        assert!(parse_wildcard_listeners(NETSTAT, 5353).is_empty(), "UDP is not a listener");
    }

    #[test]
    fn a_port_held_on_a_wildcard_address_is_in_use() {
        let taken = taken_given(&[80, 443, 3306, 8080], |p| p == 8080, || Arc::from(NETSTAT));
        let mut taken: Vec<u16> = taken.into_iter().collect();
        taken.sort_unstable();
        assert_eq!(taken, vec![80, 443, 8080]);
    }

    #[test]
    fn bound_ports_need_no_listener_table() {
        let taken = taken_given(&[80, 443], |_| true, || panic!("the table was read"));
        assert_eq!(taken.len(), 2);
    }

    #[test]
    fn unrelated_rows_and_ports_yield_nothing() {
        assert!(parse_netstat_listeners(NETSTAT, "127.0.0.1", 3306).is_empty());
        assert!(parse_netstat_listeners(NETSTAT, "127.0.0.1", 5353).is_empty());
        assert!(parse_netstat_listeners("", "127.0.0.1", 80).is_empty());
    }
}
