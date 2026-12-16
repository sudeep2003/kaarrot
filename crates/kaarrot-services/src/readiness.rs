use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

use tokio::process::Child;

use crate::supervise::supervisor::{
    transition, Action, Elapsed, Event, PoolState, SupervisorPolicy,
};
use crate::supervise::{ExitReason, Listen};
use crate::base::health::ServiceProbes;
use crate::base::{ReadinessKind, ReadinessProbe};

pub const PROBE_TIMEOUT: Duration = Duration::from_secs(2);

pub const POLL_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Readiness {
    Ready {
        waited: Duration,
    },
    Exited {
        reason: ExitReason,
        waited: Duration,
    },
    TimedOut {
        waited: Duration,
    },
}

impl Readiness {
    #[must_use]
    pub const fn exited(&self) -> bool {
        matches!(self, Self::Exited { .. })
    }
}

#[must_use]
pub fn readiness_kind(service: &str) -> ReadinessKind {
    match service {
        "mysql" | "mariadb" => ReadinessKind::MySqlHandshake,
        "postgres" => ReadinessKind::PostgresStartup,
        "redis" => ReadinessKind::RedisPing,
        _ => ReadinessKind::TcpConnect,
    }
}

#[must_use]
pub fn policy_for(service: &str) -> SupervisorPolicy {
    match service {
        "mysql" | "mariadb" | "postgres" => SupervisorPolicy::database(),
        _ => SupervisorPolicy::fpm(),
    }
}

#[must_use]
pub fn loopback(port: u16) -> Listen {
    Listen::TcpLoopback(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))
}

pub async fn wait_until_ready(
    service: &str,
    child: &mut Child,
    port: u16,
) -> Result<Readiness, io::Error> {
    await_ready(
        child,
        readiness_kind(service),
        &loopback(port),
        &policy_for(service),
        POLL_INTERVAL,
    )
    .await
}

pub async fn await_ready(
    child: &mut Child,
    kind: ReadinessKind,
    listen: &Listen,
    policy: &SupervisorPolicy,
    poll: Duration,
) -> Result<Readiness, io::Error> {
    let probes = ServiceProbes::new();
    let started = Instant::now();
    let mut state = PoolState::Starting {
        attempts: 1,
        pid: child.id(),
    };

    loop {
        if let Some(status) = child.try_wait()? {
            let reason = ExitReason::from_status(status);
            let (next, _) = transition(state, Event::Crashed { reason }, policy);
            state = next;
            debug_assert!(matches!(state, PoolState::Failed { .. }));
            return Ok(Readiness::Exited {
                reason,
                waited: started.elapsed(),
            });
        }

        let attempt = tokio::time::timeout(PROBE_TIMEOUT, probes.probe(kind, listen)).await;
        if matches!(attempt, Ok(Ok(()))) {
            let (next, _) = transition(state, Event::HealthCheckOk, policy);
            state = next;
            debug_assert!(matches!(state, PoolState::Running { .. }));
            return Ok(Readiness::Ready {
                waited: started.elapsed(),
            });
        }

        let (next, action) = transition(
            state,
            Event::HealthCheckTick {
                elapsed_since_starting: Elapsed(started.elapsed()),
            },
            policy,
        );
        state = next;
        if action != Action::HealthCheck {
            return Ok(Readiness::TimedOut {
                waited: started.elapsed(),
            });
        }
        tokio::time::sleep(poll).await;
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
    use std::process::Stdio;
    use tokio::net::TcpListener;
    use tokio::process::Command;

    fn sleeper() -> Command {
        let mut cmd = if cfg!(windows) {
            let mut c = Command::new("ping");
            c.args(["-n", "30", "127.0.0.1"]);
            c
        } else {
            let mut c = Command::new("sleep");
            c.arg("30");
            c
        };
        cmd.stdout(Stdio::null()).stderr(Stdio::null());
        cmd
    }

    fn quick_exit(code: u8) -> Command {
        let mut cmd = if cfg!(windows) {
            let mut c = Command::new("cmd");
            c.args(["/C", "exit"]).arg(code.to_string());
            c
        } else {
            let mut c = Command::new("sh");
            c.arg("-c").arg(format!("exit {code}"));
            c
        };
        cmd.stdout(Stdio::null()).stderr(Stdio::null());
        cmd
    }

    fn impatient() -> SupervisorPolicy {
        SupervisorPolicy {
            health_check_window: Duration::from_millis(300),
            ..SupervisorPolicy::fpm()
        }
    }

    async fn free_port() -> u16 {
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        l.local_addr().unwrap().port()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn ready_as_soon_as_the_port_answers() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut child = sleeper().spawn().unwrap();

        let verdict = await_ready(
            &mut child,
            ReadinessKind::TcpConnect,
            &loopback(port),
            &SupervisorPolicy::fpm(),
            POLL_INTERVAL,
        )
        .await
        .unwrap();

        let _ = child.kill().await;
        match verdict {
            Readiness::Ready { waited } => {
                assert!(waited < Duration::from_millis(250), "waited {waited:?}");
            }
            other => panic!("expected Ready, got {other:?}"),
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn alive_but_silent_times_out_without_failing() {
        let port = free_port().await;
        let mut child = sleeper().spawn().unwrap();

        let verdict = await_ready(
            &mut child,
            ReadinessKind::TcpConnect,
            &loopback(port),
            &impatient(),
            Duration::from_millis(20),
        )
        .await
        .unwrap();

        let _ = child.kill().await;
        assert!(
            matches!(verdict, Readiness::TimedOut { .. }),
            "expected TimedOut, got {verdict:?}"
        );
        assert!(!verdict.exited(), "a live process must not read as exited");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_child_that_dies_is_reported_with_its_exit_code() {
        let port = free_port().await;
        let mut child = quick_exit(3).spawn().unwrap();

        let verdict = await_ready(
            &mut child,
            ReadinessKind::TcpConnect,
            &loopback(port),
            &SupervisorPolicy::database(),
            Duration::from_millis(20),
        )
        .await
        .unwrap();

        match verdict {
            Readiness::Exited { reason, waited } => {
                assert_eq!(reason, ExitReason::Code(3));
                assert!(waited < Duration::from_secs(10), "waited {waited:?}");
            }
            other => panic!("expected Exited, got {other:?}"),
        }
        assert!(verdict.exited());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_socket_that_accepts_but_never_speaks_still_times_out() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((sock, _)) = listener.accept().await {
                held.push(sock);
            }
        });
        let mut child = sleeper().spawn().unwrap();

        let policy = SupervisorPolicy {
            health_check_window: Duration::from_millis(2_500),
            ..SupervisorPolicy::fpm()
        };
        let verdict = tokio::time::timeout(
            Duration::from_secs(20),
            await_ready(
                &mut child,
                ReadinessKind::MySqlHandshake,
                &loopback(port),
                &policy,
                Duration::from_millis(20),
            ),
        )
        .await
        .expect("the wait must not wedge inside a probe")
        .unwrap();

        let _ = child.kill().await;
        assert!(
            matches!(verdict, Readiness::TimedOut { .. }),
            "expected TimedOut, got {verdict:?}"
        );
    }

    #[test]
    fn each_service_gets_its_own_protocol_and_window() {
        assert_eq!(readiness_kind("mysql"), ReadinessKind::MySqlHandshake);
        assert_eq!(readiness_kind("mariadb"), ReadinessKind::MySqlHandshake);
        assert_eq!(readiness_kind("postgres"), ReadinessKind::PostgresStartup);
        assert_eq!(readiness_kind("redis"), ReadinessKind::RedisPing);
        for name in ["apache", "nginx", "mailpit"] {
            assert_eq!(readiness_kind(name), ReadinessKind::TcpConnect, "{name}");
        }

        for name in ["mysql", "mariadb", "postgres"] {
            assert_eq!(
                policy_for(name).health_check_window,
                Duration::from_secs(60),
                "{name}"
            );
        }
        for name in ["apache", "nginx", "redis", "mailpit"] {
            assert_eq!(
                policy_for(name).health_check_window,
                Duration::from_secs(5),
                "{name}"
            );
        }
    }

    #[test]
    fn loopback_never_leaves_the_local_machine() {
        match loopback(3306) {
            Listen::TcpLoopback(addr) => {
                assert!(addr.ip().is_loopback());
                assert_eq!(addr.port(), 3306);
            }
            Listen::UnixSocket(_) => panic!("services listen on TCP loopback"),
        }
    }
}
