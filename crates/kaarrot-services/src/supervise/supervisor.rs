use std::time::Duration;

use super::error::ExitReason;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Elapsed(pub Duration);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SupervisorPolicy {
    pub health_check_window: Duration,
    pub backoff_initial: Duration,
    pub backoff_max: Duration,
    pub max_restart_attempts: u32,
    pub stop_grace: Duration,
}

impl SupervisorPolicy {
    #[must_use]
    pub const fn fpm() -> Self {
        Self {
            health_check_window: Duration::from_secs(5),
            backoff_initial: Duration::from_millis(100),
            backoff_max: Duration::from_secs(10),
            max_restart_attempts: 3,
            stop_grace: Duration::from_secs(2),
        }
    }

    #[must_use]
    pub const fn database() -> Self {
        Self {
            health_check_window: Duration::from_secs(60),
            backoff_initial: Duration::from_millis(250),
            backoff_max: Duration::from_secs(10),
            max_restart_attempts: 3,
            stop_grace: Duration::from_secs(10),
        }
    }

    #[must_use]
    pub const fn reverb() -> Self {
        Self {
            health_check_window: Duration::from_secs(20),
            backoff_initial: Duration::from_millis(250),
            backoff_max: Duration::from_secs(10),
            max_restart_attempts: 3,
            stop_grace: Duration::from_secs(3),
        }
    }

    #[must_use]
    pub const fn worker() -> Self {
        Self {
            health_check_window: Duration::from_secs(30),
            backoff_initial: Duration::from_secs(1),
            backoff_max: Duration::from_secs(30),
            max_restart_attempts: 5,
            stop_grace: Duration::from_secs(5),
        }
    }

    #[must_use]
    pub const fn tunnel() -> Self {
        Self {
            health_check_window: Duration::from_secs(60),
            backoff_initial: Duration::from_millis(250),
            backoff_max: Duration::from_secs(10),
            max_restart_attempts: 3,
            stop_grace: Duration::from_secs(5),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PoolState {
    Stopped,
    Starting {
        attempts: u32,
        pid: Option<u32>,
    },
    Running {
        pid: u32,
    },
    Failed {
        last_exit: ExitReason,
        attempts: u32,
    },
    Stopping {
        sigkilled: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    EnsureRequested,
    SpawnSucceeded {
        pid: u32,
    },
    HealthCheckOk,
    HealthCheckTick {
        elapsed_since_starting: Elapsed,
    },
    Crashed {
        reason: ExitReason,
    },
    StopRequested,
    StopComplete,
    StopTick {
        elapsed_since_stopping: Elapsed,
    },
    BackoffElapsed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    None,
    Spawn,
    HealthCheck,
    Backoff {
        wait: Duration,
    },
    Kill {
        signal: KillSignal,
    },
    EmitError(ErrorTag),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorTag {
    HealthCheckTimedOut,
    PermanentFailure,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KillSignal {
    Term,
    Kill,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StopProtocol {
    #[default]
    GroupTerm,
    MasterInterrupt,
}

#[must_use]
pub fn backoff_for(attempts: u32, policy: &SupervisorPolicy) -> Duration {
    let n = attempts.max(1).saturating_sub(1);
    let factor: u64 = 1u64.checked_shl(n).unwrap_or(u64::MAX);
    let scaled = policy
        .backoff_initial
        .saturating_mul(u32::try_from(factor).unwrap_or(u32::MAX));
    scaled.min(policy.backoff_max)
}

#[must_use]
#[allow(clippy::too_many_lines, clippy::match_same_arms)]
pub fn transition(
    state: PoolState,
    event: Event,
    policy: &SupervisorPolicy,
) -> (PoolState, Action) {
    match (state, event) {
        (PoolState::Stopped, Event::EnsureRequested) => (
            PoolState::Starting {
                attempts: 1,
                pid: None,
            },
            Action::Spawn,
        ),

        (PoolState::Starting { attempts, .. }, Event::SpawnSucceeded { pid }) => (
            PoolState::Starting {
                attempts,
                pid: Some(pid),
            },
            Action::HealthCheck,
        ),
        (PoolState::Starting { pid: Some(pid), .. }, Event::HealthCheckOk) => {
            (PoolState::Running { pid }, Action::None)
        }
        (PoolState::Starting { .. }, Event::HealthCheckOk) => (state, Action::None),
        (
            PoolState::Starting { .. },
            Event::HealthCheckTick {
                elapsed_since_starting,
            },
        ) if elapsed_since_starting.0 < policy.health_check_window => (state, Action::HealthCheck),
        (PoolState::Starting { .. }, Event::HealthCheckTick { .. }) => (
            state,
            Action::Kill {
                signal: KillSignal::Term,
            },
        ),
        (PoolState::Starting { attempts, .. }, Event::Crashed { reason }) => (
            PoolState::Failed {
                last_exit: reason,
                attempts,
            },
            Action::Backoff {
                wait: backoff_for(attempts, policy),
            },
        ),
        (PoolState::Starting { .. }, Event::StopRequested) => (
            PoolState::Stopping { sigkilled: false },
            Action::Kill {
                signal: KillSignal::Term,
            },
        ),

        (PoolState::Running { .. }, Event::Crashed { reason }) => (
            PoolState::Failed {
                last_exit: reason,
                attempts: 1,
            },
            Action::Backoff {
                wait: backoff_for(1, policy),
            },
        ),
        (PoolState::Running { .. }, Event::EnsureRequested) => (state, Action::None),
        (PoolState::Running { .. }, Event::StopRequested) => (
            PoolState::Stopping { sigkilled: false },
            Action::Kill {
                signal: KillSignal::Term,
            },
        ),

        (
            PoolState::Failed {
                last_exit,
                attempts,
            },
            Event::BackoffElapsed,
        ) => {
            if attempts < policy.max_restart_attempts {
                (
                    PoolState::Starting {
                        attempts: attempts + 1,
                        pid: None,
                    },
                    Action::Spawn,
                )
            } else {
                (
                    PoolState::Failed {
                        last_exit,
                        attempts,
                    },
                    Action::EmitError(ErrorTag::PermanentFailure),
                )
            }
        }
        (PoolState::Failed { .. }, Event::EnsureRequested) => (
            PoolState::Starting {
                attempts: 1,
                pid: None,
            },
            Action::Spawn,
        ),
        (PoolState::Failed { .. }, Event::StopRequested) => (PoolState::Stopped, Action::None),

        (
            PoolState::Stopping { sigkilled: false },
            Event::StopTick {
                elapsed_since_stopping,
            },
        ) if elapsed_since_stopping.0 >= policy.stop_grace => (
            PoolState::Stopping { sigkilled: true },
            Action::Kill {
                signal: KillSignal::Kill,
            },
        ),
        (PoolState::Stopping { sigkilled: true }, Event::StopTick { .. }) => (state, Action::None),
        (PoolState::Stopping { .. }, Event::StopComplete) => (PoolState::Stopped, Action::None),
        (PoolState::Stopping { .. }, Event::EnsureRequested) => (state, Action::None),

        _ => (state, Action::None),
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

    #[test]
    fn backoff_for_table_fpm() {
        let p = SupervisorPolicy::fpm();
        let cases = [
            (1u32, Duration::from_millis(100)),
            (2, Duration::from_millis(200)),
            (3, Duration::from_millis(400)),
            (4, Duration::from_millis(800)),
            (5, Duration::from_millis(1600)),
            (6, Duration::from_millis(3200)),
            (7, Duration::from_millis(6400)),
            (8, Duration::from_secs(10)),
            (100, Duration::from_secs(10)),
        ];
        for (n, want) in cases {
            assert_eq!(backoff_for(n, &p), want, "attempts={n}");
        }
    }

    #[test]
    fn policy_profiles_differ_as_documented() {
        let fpm = SupervisorPolicy::fpm();
        let db = SupervisorPolicy::database();
        assert!(db.health_check_window > fpm.health_check_window);
        assert!(db.stop_grace > fpm.stop_grace);
        assert_eq!(fpm.health_check_window, Duration::from_secs(5));
        assert_eq!(db.health_check_window, Duration::from_secs(60));
    }

    #[test]
    fn tunnel_policy_tolerates_slow_connect_with_short_stop() {
        let t = SupervisorPolicy::tunnel();
        let fpm = SupervisorPolicy::fpm();
        assert_eq!(t.health_check_window, Duration::from_secs(60));
        assert!(t.health_check_window > fpm.health_check_window);
        assert_eq!(t.stop_grace, Duration::from_secs(5));
        assert_eq!(t.max_restart_attempts, 3);
        assert_eq!(
            transition(
                starting(1, Some(42)),
                Event::HealthCheckTick {
                    elapsed_since_starting: elapsed(10)
                },
                &t
            ),
            (starting(1, Some(42)), Action::HealthCheck)
        );
    }

    fn elapsed(secs: u64) -> Elapsed {
        Elapsed(Duration::from_secs(secs))
    }

    fn elapsed_ms(ms: u64) -> Elapsed {
        Elapsed(Duration::from_millis(ms))
    }

    fn starting(attempts: u32, pid: Option<u32>) -> PoolState {
        PoolState::Starting { attempts, pid }
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn transitions_table() {
        let p = SupervisorPolicy::fpm();
        let r1 = ExitReason::Code(1);

        assert_eq!(
            transition(PoolState::Stopped, Event::EnsureRequested, &p),
            (starting(1, None), Action::Spawn)
        );

        assert_eq!(
            transition(starting(1, None), Event::SpawnSucceeded { pid: 42 }, &p),
            (starting(1, Some(42)), Action::HealthCheck)
        );
        assert_eq!(
            transition(starting(1, Some(42)), Event::HealthCheckOk, &p),
            (PoolState::Running { pid: 42 }, Action::None)
        );
        assert_eq!(
            transition(starting(1, None), Event::HealthCheckOk, &p),
            (starting(1, None), Action::None)
        );
        assert_eq!(
            transition(
                starting(1, Some(42)),
                Event::HealthCheckTick {
                    elapsed_since_starting: elapsed_ms(100)
                },
                &p
            ),
            (starting(1, Some(42)), Action::HealthCheck)
        );
        assert_eq!(
            transition(
                starting(1, Some(42)),
                Event::HealthCheckTick {
                    elapsed_since_starting: elapsed(6)
                },
                &p
            ),
            (
                starting(1, Some(42)),
                Action::Kill {
                    signal: KillSignal::Term
                }
            )
        );
        assert_eq!(
            transition(starting(2, Some(42)), Event::Crashed { reason: r1 }, &p),
            (
                PoolState::Failed {
                    last_exit: r1,
                    attempts: 2
                },
                Action::Backoff {
                    wait: backoff_for(2, &p)
                }
            )
        );
        assert_eq!(
            transition(starting(1, Some(42)), Event::StopRequested, &p),
            (
                PoolState::Stopping { sigkilled: false },
                Action::Kill {
                    signal: KillSignal::Term
                }
            )
        );

        assert_eq!(
            transition(
                PoolState::Running { pid: 42 },
                Event::Crashed { reason: r1 },
                &p
            ),
            (
                PoolState::Failed {
                    last_exit: r1,
                    attempts: 1
                },
                Action::Backoff {
                    wait: backoff_for(1, &p)
                }
            )
        );
        assert_eq!(
            transition(PoolState::Running { pid: 42 }, Event::EnsureRequested, &p),
            (PoolState::Running { pid: 42 }, Action::None)
        );
        assert_eq!(
            transition(PoolState::Running { pid: 42 }, Event::StopRequested, &p),
            (
                PoolState::Stopping { sigkilled: false },
                Action::Kill {
                    signal: KillSignal::Term
                }
            )
        );

        assert_eq!(
            transition(
                PoolState::Failed {
                    last_exit: r1,
                    attempts: 1
                },
                Event::BackoffElapsed,
                &p
            ),
            (starting(2, None), Action::Spawn)
        );
        assert_eq!(
            transition(
                PoolState::Failed {
                    last_exit: r1,
                    attempts: p.max_restart_attempts
                },
                Event::BackoffElapsed,
                &p
            ),
            (
                PoolState::Failed {
                    last_exit: r1,
                    attempts: p.max_restart_attempts
                },
                Action::EmitError(ErrorTag::PermanentFailure)
            )
        );
        assert_eq!(
            transition(
                PoolState::Failed {
                    last_exit: r1,
                    attempts: p.max_restart_attempts
                },
                Event::EnsureRequested,
                &p
            ),
            (starting(1, None), Action::Spawn)
        );
        assert_eq!(
            transition(
                PoolState::Failed {
                    last_exit: r1,
                    attempts: 1
                },
                Event::StopRequested,
                &p
            ),
            (PoolState::Stopped, Action::None)
        );

        assert_eq!(
            transition(
                PoolState::Stopping { sigkilled: false },
                Event::StopTick {
                    elapsed_since_stopping: elapsed(3)
                },
                &p
            ),
            (
                PoolState::Stopping { sigkilled: true },
                Action::Kill {
                    signal: KillSignal::Kill
                }
            )
        );
        assert_eq!(
            transition(
                PoolState::Stopping { sigkilled: false },
                Event::StopTick {
                    elapsed_since_stopping: elapsed_ms(500)
                },
                &p
            ),
            (PoolState::Stopping { sigkilled: false }, Action::None)
        );
        assert_eq!(
            transition(
                PoolState::Stopping { sigkilled: true },
                Event::StopTick {
                    elapsed_since_stopping: elapsed(10)
                },
                &p
            ),
            (PoolState::Stopping { sigkilled: true }, Action::None)
        );
        assert_eq!(
            transition(
                PoolState::Stopping { sigkilled: false },
                Event::StopComplete,
                &p
            ),
            (PoolState::Stopped, Action::None)
        );
        assert_eq!(
            transition(
                PoolState::Stopping { sigkilled: true },
                Event::EnsureRequested,
                &p
            ),
            (PoolState::Stopping { sigkilled: true }, Action::None)
        );
    }

    #[test]
    fn database_policy_tolerates_slow_startup() {
        let db = SupervisorPolicy::database();
        assert_eq!(
            transition(
                starting(1, Some(42)),
                Event::HealthCheckTick {
                    elapsed_since_starting: elapsed(6)
                },
                &db
            ),
            (starting(1, Some(42)), Action::HealthCheck)
        );
    }

    #[test]
    fn no_accidental_transitions() {
        let p = SupervisorPolicy::fpm();
        let (next, act) = transition(
            PoolState::Stopped,
            Event::HealthCheckTick {
                elapsed_since_starting: elapsed_ms(10),
            },
            &p,
        );
        assert_eq!(next, PoolState::Stopped);
        assert_eq!(act, Action::None);

        let (next, act) = transition(PoolState::Running { pid: 7 }, Event::BackoffElapsed, &p);
        assert_eq!(next, PoolState::Running { pid: 7 });
        assert_eq!(act, Action::None);
    }
}
