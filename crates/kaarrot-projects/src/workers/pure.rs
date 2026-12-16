use std::time::Duration;

use kaarrot_core::{WorkerKind, WorkerState};
use kaarrot_services::supervise::{backoff_for, PoolState, SupervisorPolicy};

pub const SETTLE: Duration = Duration::from_secs(3);

pub const STABLE_RUN: Duration = Duration::from_secs(60);

#[must_use]
pub fn flap_delay(short_runs: u32, policy: &SupervisorPolicy) -> Duration {
    if short_runs == 0 {
        Duration::ZERO
    } else {
        backoff_for(short_runs, policy)
    }
}

pub const MAX_EXTRA_ARGS_LEN: usize = 512;

pub const MAX_EXTRA_ARGS: usize = 32;

pub const PHP_HAS_PCNTL: bool = !cfg!(windows);

pub const QUEUE_DEFAULTS: [&str; 3] = ["--tries=3", "--timeout=90", "--sleep=3"];

#[must_use]
pub fn is_laravel(app_type: &str) -> bool {
    app_type.trim().eq_ignore_ascii_case("laravel")
}

#[must_use]
pub fn is_safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

pub fn parse_extra_args(raw: &str) -> Result<Vec<String>, String> {
    let raw = raw.trim();
    if raw.len() > MAX_EXTRA_ARGS_LEN {
        return Err(format!(
            "extra arguments are limited to {MAX_EXTRA_ARGS_LEN} characters"
        ));
    }
    if raw.chars().any(char::is_control) {
        return Err("extra arguments must be on one line".to_owned());
    }

    let mut args = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut quote: Option<char> = None;
    for c in raw.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => current.push(c),
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                in_token = true;
            }
            None if c.is_whitespace() => {
                if in_token {
                    args.push(std::mem::take(&mut current));
                    in_token = false;
                }
            }
            None if matches!(c, '|' | '&' | '<' | '>' | '`') => {
                return Err(format!(
                    "`{c}` is a shell operator — extra arguments go straight to artisan, \
                     with no shell in between, so it would do nothing here"
                ));
            }
            None => {
                current.push(c);
                in_token = true;
            }
        }
    }
    if quote.is_some() {
        return Err("a quote in the extra arguments is never closed".to_owned());
    }
    if in_token {
        args.push(current);
    }
    if args.len() > MAX_EXTRA_ARGS {
        return Err(format!("at most {MAX_EXTRA_ARGS} extra arguments are accepted"));
    }
    Ok(args)
}

fn option_name(arg: &str) -> Option<&str> {
    let name = arg.strip_prefix("--")?;
    Some(name.split_once('=').map_or(name, |(n, _)| n))
}

#[must_use]
pub fn artisan_args(kind: WorkerKind, extra: &[String]) -> Vec<String> {
    let mut out = vec!["artisan".to_owned(), kind.artisan_command().to_owned()];
    if kind == WorkerKind::Queue {
        for default in QUEUE_DEFAULTS {
            let name = option_name(default);
            if !extra.iter().any(|e| option_name(e) == name) {
                out.push(default.to_owned());
            }
        }
    }
    out.extend(extra.iter().cloned());
    out
}

#[must_use]
pub fn display_command(kind: WorkerKind, extra: &[String]) -> String {
    let mut out = String::from("php");
    for arg in artisan_args(kind, extra) {
        out.push(' ');
        if arg.contains(char::is_whitespace) || arg.is_empty() {
            out.push('"');
            out.push_str(&arg);
            out.push('"');
        } else {
            out.push_str(&arg);
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ProjectProbe {
    pub artisan: bool,
    pub vendor: bool,
    pub horizon: bool,
    pub pcntl: bool,
}

#[must_use]
pub fn horizon_in_listing<I, S>(entries: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    entries
        .into_iter()
        .any(|e| e.as_ref().eq_ignore_ascii_case("horizon"))
}

#[must_use]
pub fn blocked_reason(
    kind: WorkerKind,
    probe: ProjectProbe,
    horizon_enabled: bool,
) -> Option<String> {
    if !probe.artisan {
        return Some(
            "this project has no `artisan` file, so it has no Laravel commands to run".to_owned(),
        );
    }
    if !probe.vendor {
        return Some(
            "this project's dependencies are not installed (there is no vendor/ folder) — \
             run `composer install` in it first"
                .to_owned(),
        );
    }
    match kind {
        WorkerKind::Horizon if !probe.horizon => Some(
            "Horizon is not installed in this project — add it with \
             `composer require laravel/horizon` first"
                .to_owned(),
        ),
        WorkerKind::Horizon if !probe.pcntl => Some(
            "Horizon needs PHP's pcntl extension, which PHP on Windows does not have, \
             so Horizon cannot run here — use the queue worker instead"
                .to_owned(),
        ),
        WorkerKind::Queue if horizon_enabled => Some(
            "Horizon runs this project's queue workers — turn Horizon off to use queue:work"
                .to_owned(),
        ),
        _ => None,
    }
}

#[must_use]
pub fn worker_state(state: PoolState, gave_up: bool) -> WorkerState {
    match state {
        PoolState::Stopped | PoolState::Stopping { .. } => WorkerState::Stopped,
        PoolState::Starting { .. } => WorkerState::Starting,
        PoolState::Running { .. } => WorkerState::Running,
        PoolState::Failed { .. } if gave_up => WorkerState::Failed,
        PoolState::Failed { .. } => WorkerState::BackingOff,
    }
}

#[must_use]
pub fn seconds(d: Duration) -> String {
    let ms = d.as_millis();
    if ms.is_multiple_of(1000) {
        format!("{}s", ms / 1000)
    } else {
        format!("{:.1}s", d.as_secs_f64())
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
    use kaarrot_services::supervise::ExitReason;

    fn strings(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn queue_work_runs_with_its_defaults_and_the_env_connection() {
        assert_eq!(
            artisan_args(WorkerKind::Queue, &[]),
            strings(&["artisan", "queue:work", "--tries=3", "--timeout=90", "--sleep=3"])
        );
        assert_eq!(artisan_args(WorkerKind::Schedule, &[]), strings(&["artisan", "schedule:work"]));
        assert_eq!(artisan_args(WorkerKind::Horizon, &[]), strings(&["artisan", "horizon"]));
    }

    #[test]
    fn an_extra_argument_replaces_the_default_of_the_same_name() {
        let extra = strings(&["--tries=5", "--queue=high,default", "--timeout", "120"]);
        assert_eq!(
            artisan_args(WorkerKind::Queue, &extra),
            strings(&[
                "artisan",
                "queue:work",
                "--sleep=3",
                "--tries=5",
                "--queue=high,default",
                "--timeout",
                "120"
            ])
        );
        assert_eq!(
            artisan_args(WorkerKind::Schedule, &strings(&["-v"])),
            strings(&["artisan", "schedule:work", "-v"])
        );
    }

    #[test]
    fn the_display_command_quotes_an_argument_with_a_space() {
        let extra = parse_extra_args(r#"--queue="high, default""#).unwrap();
        assert_eq!(
            display_command(WorkerKind::Queue, &extra),
            r#"php artisan queue:work --tries=3 --timeout=90 --sleep=3 "--queue=high, default""#
        );
    }

    #[test]
    fn extra_args_split_on_whitespace_and_group_on_quotes() {
        assert_eq!(parse_extra_args("").unwrap(), Vec::<String>::new());
        assert_eq!(parse_extra_args("   ").unwrap(), Vec::<String>::new());
        assert_eq!(
            parse_extra_args("  redis   --queue=emails  --memory=256 ").unwrap(),
            strings(&["redis", "--queue=emails", "--memory=256"])
        );
        assert_eq!(
            parse_extra_args(r#"--name="nightly worker" 'a b'"#).unwrap(),
            strings(&["--name=nightly worker", "a b"])
        );
        assert_eq!(parse_extra_args(r#"--x="""#).unwrap(), strings(&["--x="]));
    }

    #[test]
    fn extra_args_refuse_what_cannot_work() {
        for bad in ["--a | more", "--a && --b", "--a > out.txt", "--a`whoami`", "--a\n--b"] {
            assert!(parse_extra_args(bad).is_err(), "{bad:?} was accepted");
        }
        assert!(parse_extra_args(r#"--queue="open"#).unwrap_err().contains("never closed"));
        assert!(parse_extra_args(&"x".repeat(MAX_EXTRA_ARGS_LEN + 1)).is_err());
        let many = vec!["-v"; MAX_EXTRA_ARGS + 1].join(" ");
        assert!(parse_extra_args(&many).is_err());
        assert_eq!(parse_extra_args(r#""a|b""#).unwrap(), strings(&["a|b"]));
    }

    #[test]
    fn horizon_is_found_in_the_vendor_listing_without_case() {
        assert!(horizon_in_listing(["framework", "horizon", "tinker"]));
        assert!(horizon_in_listing(vec!["Horizon".to_owned()]));
        assert!(!horizon_in_listing(["framework", "horizon-ui"]));
        assert!(!horizon_in_listing(Vec::<String>::new()));
    }

    #[test]
    fn a_project_that_cannot_run_a_worker_says_why_before_anything_starts() {
        let ready = ProjectProbe { artisan: true, vendor: true, horizon: true, pcntl: true };
        for kind in WorkerKind::ALL {
            assert_eq!(blocked_reason(kind, ready, false), None, "{kind:?}");
        }

        let no_artisan = ProjectProbe { artisan: false, ..ready };
        assert!(blocked_reason(WorkerKind::Queue, no_artisan, false).unwrap().contains("artisan"));

        let no_vendor = ProjectProbe { vendor: false, ..ready };
        assert!(blocked_reason(WorkerKind::Schedule, no_vendor, false)
            .unwrap()
            .contains("composer install"));

        let no_horizon = ProjectProbe { horizon: false, ..ready };
        assert!(blocked_reason(WorkerKind::Horizon, no_horizon, false)
            .unwrap()
            .contains("laravel/horizon"));
        assert_eq!(blocked_reason(WorkerKind::Queue, no_horizon, false), None);

        assert!(blocked_reason(WorkerKind::Queue, ready, true).unwrap().contains("Horizon"));
        assert_eq!(blocked_reason(WorkerKind::Schedule, ready, true), None);
        assert_eq!(blocked_reason(WorkerKind::Horizon, ready, true), None);

        let no_pcntl = ProjectProbe { pcntl: false, ..ready };
        assert!(blocked_reason(WorkerKind::Horizon, no_pcntl, false)
            .unwrap()
            .contains("pcntl"));
        assert_eq!(blocked_reason(WorkerKind::Queue, no_pcntl, false), None);
    }

    #[test]
    fn horizon_is_never_runnable_on_windows() {
        assert_eq!(PHP_HAS_PCNTL, !cfg!(windows));
    }

    #[test]
    fn supervisor_states_map_onto_the_five_a_client_shows() {
        assert_eq!(worker_state(PoolState::Stopped, false), WorkerState::Stopped);
        assert_eq!(
            worker_state(PoolState::Stopping { sigkilled: false }, false),
            WorkerState::Stopped
        );
        assert_eq!(
            worker_state(PoolState::Starting { attempts: 1, pid: None }, false),
            WorkerState::Starting
        );
        assert_eq!(worker_state(PoolState::Running { pid: 7 }, false), WorkerState::Running);
        let failed = PoolState::Failed { last_exit: ExitReason::Code(1), attempts: 2 };
        assert_eq!(worker_state(failed, false), WorkerState::BackingOff);
        assert_eq!(worker_state(failed, true), WorkerState::Failed);
    }

    #[test]
    fn only_laravel_projects_and_safe_ids_qualify() {
        assert!(is_laravel("laravel"));
        assert!(is_laravel(" Laravel "));
        assert!(!is_laravel("wordpress"));
        assert!(!is_laravel("blank"));
        assert!(is_safe_id("2b9e0c5e-1f7a-4d0e-9a52-7a1d2b3c4d5e"));
        for bad in ["", "..", "a/b", r"a\b", "a b"] {
            assert!(!is_safe_id(bad), "{bad:?}");
        }
    }

    #[test]
    fn a_worker_that_keeps_exiting_soon_after_starting_slows_down_but_never_stops() {
        let p = SupervisorPolicy::worker();
        assert_eq!(flap_delay(0, &p), Duration::ZERO);
        assert_eq!(flap_delay(1, &p), Duration::from_secs(1));
        assert_eq!(flap_delay(2, &p), Duration::from_secs(2));
        assert_eq!(flap_delay(3, &p), Duration::from_secs(4));
        assert_eq!(flap_delay(6, &p), Duration::from_secs(30));
        assert_eq!(flap_delay(500, &p), Duration::from_secs(30));
    }

    #[test]
    fn delays_read_as_seconds() {
        assert_eq!(seconds(Duration::from_secs(1)), "1s");
        assert_eq!(seconds(Duration::from_millis(2500)), "2.5s");
        assert_eq!(seconds(Duration::from_secs(30)), "30s");
    }
}
