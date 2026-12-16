use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::process::Command as StdCommand;
use std::time::{Duration, Instant};

use kaarrot_core::domain::PhpVersion;
use kaarrot_platform::{ActivePortBinder, PlatformDirs};

use kaarrot_core::domain::php_settings;
use crate::base::error::{ExitReason, PhpError, SpawnFailureReason};
use crate::base::io::atomic_write;
use crate::base::listen::{AllocatedListen, Listen};
use crate::base::pool::{ExtLoad, PoolConfig};
use crate::base::pure::supervisor::{
    transition, Action, Elapsed, ErrorTag, Event, KillSignal, PoolState, StopProtocol,
    SupervisorPolicy,
};
use crate::base::pure::{env_scrub, fpm_conf};
use crate::base::traits::{ChildHandle, Clock, HealthProbe, ProcessSpawner};

const MAX_BIND_ATTEMPTS: usize = 5;
const HEALTH_PROBE_TIMEOUT: Duration = Duration::from_millis(500);
const HEALTH_PROBE_GAP: Duration = Duration::from_millis(100);

struct Pool<Ch: ChildHandle> {
    state: PoolState,
    state_since: Instant,
    cfg: PoolConfig,
    child: Option<Ch>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PoolRunState {
    Running,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolSnapshot {
    pub version: PhpVersion,
    pub state: PoolRunState,
    pub pid: Option<u32>,
    pub listen: Option<Listen>,
}

struct DriveResult<Ch: ChildHandle> {
    outcome: Outcome<Ch>,
    state_since: Instant,
}

enum Outcome<Ch: ChildHandle> {
    Running { child: Ch, pid: u32 },
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DumpExtSettings {
    pub so_dir: PathBuf,
    pub ini_defines: Vec<(String, String)>,
}

pub struct PhpManager<S, C, P>
where
    S: ProcessSpawner,
    C: Clock,
    P: HealthProbe,
{
    spawner: S,
    clock: C,
    probe: P,
    dirs: PlatformDirs,
    binder: ActivePortBinder,
    pools: BTreeMap<PhpVersion, Pool<S::Child>>,
    binaries: BTreeMap<PhpVersion, PathBuf>,
    ini_settings: BTreeMap<String, String>,
    ini_overrides: BTreeMap<PhpVersion, BTreeMap<String, String>>,
    directives: BTreeMap<PhpVersion, BTreeMap<String, String>>,
    pool_overrides: BTreeMap<PhpVersion, BTreeMap<String, String>>,
    dump_ext: Option<DumpExtSettings>,
    extensions: BTreeMap<PhpVersion, Vec<ExtLoad>>,
    ca_bundle: Option<PathBuf>,
    instance_id: u32,
    policy: SupervisorPolicy,
}

impl<S, C, P> PhpManager<S, C, P>
where
    S: ProcessSpawner,
    C: Clock,
    P: HealthProbe,
{
    pub fn new(
        spawner: S,
        clock: C,
        probe: P,
        dirs: PlatformDirs,
        binder: ActivePortBinder,
        instance_id: u32,
        binaries: BTreeMap<PhpVersion, PathBuf>,
    ) -> Self {
        Self {
            spawner,
            clock,
            probe,
            dirs,
            binder,
            pools: BTreeMap::new(),
            binaries,
            ini_settings: BTreeMap::new(),
            ini_overrides: BTreeMap::new(),
            directives: BTreeMap::new(),
            pool_overrides: BTreeMap::new(),
            dump_ext: None,
            extensions: BTreeMap::new(),
            ca_bundle: None,
            instance_id,
            policy: SupervisorPolicy::fpm(),
        }
    }

    pub fn set_binaries(&mut self, binaries: BTreeMap<PhpVersion, PathBuf>) {
        self.binaries = binaries;
    }

    pub fn set_ini_settings(&mut self, settings: BTreeMap<String, String>) {
        self.ini_settings = settings;
    }

    pub fn set_ini_overrides(&mut self, overrides: BTreeMap<PhpVersion, BTreeMap<String, String>>) {
        self.ini_overrides = overrides;
    }

    pub fn set_directives(&mut self, directives: BTreeMap<PhpVersion, BTreeMap<String, String>>) {
        self.directives = directives;
    }

    pub fn set_pool_overrides(
        &mut self,
        overrides: BTreeMap<PhpVersion, BTreeMap<String, String>>,
    ) {
        self.pool_overrides = overrides;
    }

    pub fn set_dump_ext(&mut self, settings: Option<DumpExtSettings>) {
        self.dump_ext = settings;
    }

    pub fn set_extensions(&mut self, extensions: BTreeMap<PhpVersion, Vec<ExtLoad>>) {
        self.extensions = extensions;
    }

    fn resolve_user_extensions(&self, v: PhpVersion) -> Vec<ExtLoad> {
        let Some(exts) = self.extensions.get(&v) else {
            return Vec::new();
        };
        exts.iter()
            .filter(|e| {
                let present = e.path.is_file();
                if !present {
                    tracing::warn!(
                        version = %v,
                        path = %e.path.display(),
                        "skipping registered PHP extension: file not found"
                    );
                }
                present
            })
            .cloned()
            .collect()
    }

    pub fn set_ca_bundle(&mut self, path: Option<PathBuf>) {
        self.ca_bundle = path;
    }

    pub async fn ensure(&mut self, v: PhpVersion) -> Result<Listen, PhpError> {
        let binary = self
            .binaries
            .get(&v)
            .cloned()
            .ok_or(PhpError::VersionNotInstalled { version: v })?;

        if let Some(listen) = self.running_listen(v)? {
            return Ok(listen);
        }

        let listen = self.plan_listen(v)?;

        if let Listen::UnixSocket(ref path) = listen {
            let _ = fs::remove_file(path);
        }

        let mut cfg = PoolConfig::dev_defaults(v, listen, &self.dirs, self.instance_id);
        let no_overrides = BTreeMap::new();
        let overrides = self.ini_overrides.get(&v).unwrap_or(&no_overrides);
        cfg.ini = php_settings::merge_effective(&self.ini_settings, overrides)
            .into_iter()
            .collect();
        cfg.directives = self
            .directives
            .get(&v)
            .map(|m| m.iter().map(|(k, val)| (k.clone(), val.clone())).collect())
            .unwrap_or_default();
        if let Some(n) =
            kaarrot_core::domain::php_pool::override_max_children(self.pool_overrides.get(&v))
        {
            cfg.max_children = n;
        }
        cfg.ca_bundle = self.ca_bundle.clone();

        if let Some(ext) = &self.dump_ext {
            let so = ext.so_dir.join(format!("php-{v}")).join("kaarrot-dump.so");
            if so.is_file() {
                cfg.extension = Some(so);
                cfg.ini_defines = ext.ini_defines.clone();
            }
        }

        cfg.user_extensions = self.resolve_user_extensions(v);

        for path in [&cfg.config_path, &cfg.pid_file, &cfg.error_log] {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).map_err(|source| PhpError::ConfigWrite {
                    path: parent.to_path_buf(),
                    source,
                })?;
            }
        }

        let rendered = fpm_conf::render_fpm_conf(&cfg);
        atomic_write::write(&cfg.config_path, rendered.as_bytes()).map_err(|source| {
            PhpError::ConfigWrite {
                path: cfg.config_path.clone(),
                source,
            }
        })?;

        let env = env_scrub::allowlist(&std::env::vars().collect::<Vec<_>>());
        let extension = cfg.extension.clone();
        let ini_defines = cfg.ini_defines.clone();
        let user_extensions = cfg.user_extensions.clone();
        let cmd_builder = || {
            build_cmd(
                &binary,
                &cfg.config_path,
                &env,
                extension.as_deref(),
                &ini_defines,
                &user_extensions,
            )
        };

        let initial_state = PoolState::Stopped;
        let initial_since = self.clock.now();
        let result = self
            .drive(
                v,
                initial_state,
                initial_since,
                None,
                Event::EnsureRequested,
                &cfg,
                Some(&cmd_builder),
            )
            .await?;

        match result.outcome {
            Outcome::Running { child, pid } => {
                let listen = cfg.listen.clone();
                self.pools.insert(
                    v,
                    Pool {
                        state: PoolState::Running { pid },
                        state_since: result.state_since,
                        cfg,
                        child: Some(child),
                    },
                );
                Ok(listen)
            }
            Outcome::Stopped => Err(PhpError::Spawn {
                version: v,
                reason: SpawnFailureReason::Other,
                source: io::Error::other("ensure: drive returned Stopped"),
            }),
        }
    }

    fn running_listen(&mut self, v: PhpVersion) -> Result<Option<Listen>, PhpError> {
        let Some(pool) = self.pools.get_mut(&v) else {
            return Ok(None);
        };
        if !matches!(pool.state, PoolState::Running { .. }) {
            return Ok(None);
        }
        let still_alive = match pool.child.as_mut() {
            Some(ch) => ch
                .try_wait()
                .map_err(|source| PhpError::Spawn {
                    version: v,
                    reason: SpawnFailureReason::WaitFailed,
                    source,
                })?
                .is_none(),
            None => false,
        };
        Ok(still_alive.then(|| pool.cfg.listen.clone()))
    }

    fn plan_listen(&self, v: PhpVersion) -> Result<Listen, PhpError> {
        let mut last_err: Option<PhpError> = None;
        for _ in 0..MAX_BIND_ATTEMPTS {
            match AllocatedListen::plan(v, &self.dirs, self.instance_id, &self.binder) {
                Ok(p) => return Ok(p.listen),
                Err(e) => last_err = Some(e),
            }
        }
        Err(last_err.unwrap_or(PhpError::Bind {
            source: kaarrot_platform::PlatformError::Unsupported {
                operation: "AllocatedListen::plan",
            },
        }))
    }

    pub async fn restart(&mut self, v: PhpVersion) -> Result<Listen, PhpError> {
        let _ = self.stop(v).await;
        self.ensure(v).await
    }

    pub async fn stop(&mut self, v: PhpVersion) -> Result<(), PhpError> {
        let Some(mut pool) = self.pools.remove(&v) else {
            return Ok(());
        };

        let child = pool.child.take();
        let cfg = pool.cfg.clone();
        let result = self
            .drive(
                v,
                pool.state,
                pool.state_since,
                child,
                Event::StopRequested,
                &cfg,
                None,
            )
            .await;

        if let Listen::UnixSocket(ref path) = cfg.listen {
            let _ = fs::remove_file(path);
        }

        result.map(|_| ())
    }

    pub async fn shutdown(&mut self) -> Result<(), PhpError> {
        let versions: Vec<PhpVersion> = self.pools.keys().copied().collect();
        let mut first_err: Option<PhpError> = None;
        for v in versions {
            if let Err(e) = self.stop(v).await {
                if first_err.is_none() {
                    first_err = Some(e);
                }
            }
        }
        match first_err {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    pub fn snapshots(&mut self) -> Vec<PoolSnapshot> {
        let mut out = Vec::with_capacity(self.pools.len());
        for (version, pool) in &mut self.pools {
            let listen = Some(pool.cfg.listen.clone());
            let (state, pid) = match (&pool.state, pool.child.as_mut()) {
                (PoolState::Running { pid }, Some(child)) => match child.try_wait() {
                    Ok(None) => (PoolRunState::Running, Some(*pid)),
                    _ => (PoolRunState::Failed, None),
                },
                _ => (PoolRunState::Failed, None),
            };
            out.push(PoolSnapshot {
                version: *version,
                state,
                pid,
                listen,
            });
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    async fn drive(
        &mut self,
        v: PhpVersion,
        mut state: PoolState,
        mut state_since: Instant,
        mut child: Option<S::Child>,
        initial: Event,
        cfg: &PoolConfig,
        cmd_builder: Option<&(dyn Fn() -> StdCommand + Sync)>,
    ) -> Result<DriveResult<S::Child>, PhpError> {
        let mut pending = initial;
        loop {
            let (next, action) = transition(state, pending, &self.policy);
            if next != state {
                state = next;
                state_since = self.clock.now();
            }

            match action {
                Action::None => {
                    return Self::finish_terminal(state, &mut child, v, state_since);
                }

                Action::Spawn => {
                    pending = self.spawn_child(v, cmd_builder, &mut child)?;
                }

                Action::HealthCheck => {
                    pending = self.health_check(v, cfg, state_since, &mut child).await?;
                }

                Action::Backoff { wait } => {
                    tokio::time::sleep(wait).await;
                    pending = Event::BackoffElapsed;
                }

                Action::Kill { signal } => {
                    if let Some(ch) = child.as_mut() {
                        ch.kill(signal, StopProtocol::GroupTerm)
                            .await
                            .map_err(|source| PhpError::Kill { version: v, source })?;
                    }
                    pending = wait_after_kill(&mut child, state, signal, v, self.policy.stop_grace)
                        .await?;
                }

                Action::EmitError(ErrorTag::HealthCheckTimedOut) => {
                    return Err(PhpError::HealthCheckTimedOut {
                        version: v,
                        attempts: starting_attempts(state),
                    });
                }
                Action::EmitError(ErrorTag::PermanentFailure) => {
                    let (reason, _) = failed_reason(state);
                    return Err(PhpError::PermanentFailure { version: v, reason });
                }
            }
        }
    }

    fn finish_terminal(
        state: PoolState,
        child: &mut Option<S::Child>,
        v: PhpVersion,
        state_since: Instant,
    ) -> Result<DriveResult<S::Child>, PhpError> {
        match state {
            PoolState::Running { pid } => {
                let ch = child.take().ok_or_else(|| PhpError::Spawn {
                    version: v,
                    reason: SpawnFailureReason::Other,
                    source: io::Error::other("drive: Running with no child handle"),
                })?;
                Ok(DriveResult {
                    outcome: Outcome::Running { child: ch, pid },
                    state_since,
                })
            }
            PoolState::Stopped => Ok(DriveResult {
                outcome: Outcome::Stopped,
                state_since,
            }),
            other => Err(PhpError::Spawn {
                version: v,
                reason: SpawnFailureReason::Other,
                source: io::Error::other(format!(
                    "supervisor: Action::None in non-terminal state {other:?}; \
                     driver invariant violated"
                )),
            }),
        }
    }

    fn spawn_child(
        &mut self,
        v: PhpVersion,
        cmd_builder: Option<&(dyn Fn() -> StdCommand + Sync)>,
        child: &mut Option<S::Child>,
    ) -> Result<Event, PhpError> {
        let builder = cmd_builder.ok_or_else(|| PhpError::Spawn {
            version: v,
            reason: SpawnFailureReason::Other,
            source: io::Error::other("drive: Spawn without cmd_builder (entry point bug)"),
        })?;
        let cmd = builder();
        match self.spawner.spawn(cmd) {
            Ok(ch) => {
                let pid = ch.id();
                *child = Some(ch);
                Ok(Event::SpawnSucceeded { pid })
            }
            Err(source) => Err(PhpError::Spawn {
                version: v,
                reason: SpawnFailureReason::from_kind(source.kind()),
                source,
            }),
        }
    }

    async fn health_check(
        &mut self,
        v: PhpVersion,
        cfg: &PoolConfig,
        state_since: Instant,
        child: &mut Option<S::Child>,
    ) -> Result<Event, PhpError> {
        let elapsed_now = self.clock.now().saturating_duration_since(state_since);
        if elapsed_now > Duration::from_millis(0) {
            tokio::time::sleep(HEALTH_PROBE_GAP).await;
        }

        let ch = child.as_mut().ok_or_else(|| PhpError::Spawn {
            version: v,
            reason: SpawnFailureReason::Other,
            source: io::Error::other("HealthCheck with no child handle"),
        })?;

        let probe_fut = tokio::time::timeout(HEALTH_PROBE_TIMEOUT, self.probe.probe(&cfg.listen));
        let probe_outcome;
        let wait_outcome;
        tokio::select! {
            probe = probe_fut => { probe_outcome = Some(probe); wait_outcome = None; }
            exit = ch.wait() => { probe_outcome = None; wait_outcome = Some(exit); }
        }

        if let Some(p) = probe_outcome {
            if matches!(p, Ok(Ok(()))) {
                Ok(Event::HealthCheckOk)
            } else {
                let elapsed = Elapsed(self.clock.now().saturating_duration_since(state_since));
                Ok(Event::HealthCheckTick {
                    elapsed_since_starting: elapsed,
                })
            }
        } else if let Some(exit) = wait_outcome {
            let reason = exit.map_err(|source| PhpError::Spawn {
                version: v,
                reason: SpawnFailureReason::WaitFailed,
                source,
            })?;
            *child = None;
            Ok(Event::Crashed { reason })
        } else {
            Err(PhpError::Spawn {
                version: v,
                reason: SpawnFailureReason::Other,
                source: io::Error::other("HealthCheck: select resolved neither arm"),
            })
        }
    }
}

async fn wait_after_kill<Ch: ChildHandle>(
    child: &mut Option<Ch>,
    state: PoolState,
    signal: KillSignal,
    v: PhpVersion,
    stop_grace: std::time::Duration,
) -> Result<Event, PhpError> {
    match (state, signal) {
        (PoolState::Stopping { sigkilled: false }, KillSignal::Term) => {
            let Some(mut owned) = child.take() else {
                return Ok(Event::StopComplete);
            };
            let event = tokio::select! {
                exit = owned.wait() => {
                    exit.map_err(|source| PhpError::Spawn {
                        version: v,
                        reason: SpawnFailureReason::WaitFailed,
                        source,
                    })?;
                    Event::StopComplete
                }
                () = tokio::time::sleep(stop_grace) => {
                    *child = Some(owned);
                    return Ok(Event::StopTick {
                        elapsed_since_stopping: Elapsed(stop_grace),
                    });
                }
            };
            Ok(event)
        }
        (PoolState::Stopping { sigkilled: true }, _) => {
            if let Some(ch) = child.as_mut() {
                ch.wait().await.map_err(|source| PhpError::Spawn {
                    version: v,
                    reason: SpawnFailureReason::WaitFailed,
                    source,
                })?;
            }
            *child = None;
            Ok(Event::StopComplete)
        }
        (PoolState::Starting { .. }, KillSignal::Term) => {
            if let Some(ch) = child.as_mut() {
                ch.wait().await.map_err(|source| PhpError::Spawn {
                    version: v,
                    reason: SpawnFailureReason::WaitFailed,
                    source,
                })?;
            }
            *child = None;
            Ok(Event::Crashed {
                reason: ExitReason::Unknown,
            })
        }
        _ => Ok(Event::StopComplete),
    }
}

fn build_cmd(
    binary: &PathBuf,
    config_path: &PathBuf,
    env: &[(String, String)],
    extension: Option<&std::path::Path>,
    ini_defines: &[(String, String)],
    user_extensions: &[ExtLoad],
) -> StdCommand {
    let mut cmd = StdCommand::new(binary);
    if let Some(so) = extension {
        cmd.arg("-d").arg(format!("extension={}", so.display()));
        for (k, val) in ini_defines {
            cmd.arg("-d").arg(format!("{k}={val}"));
        }
    }
    for ext in user_extensions {
        let directive = if ext.zend {
            "zend_extension"
        } else {
            "extension"
        };
        cmd.arg("-d")
            .arg(format!("{directive}={}", ext.path.display()));
    }
    cmd.arg("--fpm-config").arg(config_path);
    cmd.env_clear();
    for (k, val) in env {
        cmd.env(k, val);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd
}

fn starting_attempts(s: PoolState) -> u32 {
    match s {
        PoolState::Starting { attempts, .. } => attempts,
        _ => 0,
    }
}

fn failed_reason(s: PoolState) -> (ExitReason, u32) {
    match s {
        PoolState::Failed {
            last_exit,
            attempts,
        } => (last_exit, attempts),
        _ => (ExitReason::Unknown, 0),
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod pure_helper_tests {
    use super::*;
    use std::ffi::OsStr;
    use std::path::Path;

    fn args_of(cmd: &StdCommand) -> Vec<String> {
        cmd.get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn build_cmd_without_extension_only_passes_fpm_config() {
        let binary = PathBuf::from("/opt/php/bin/php");
        let config = PathBuf::from("/run/kaarrot/fpm-8.3.conf");
        let env = vec![("PATH".to_owned(), "/usr/bin".to_owned())];
        let cmd = build_cmd(&binary, &config, &env, None, &[], &[]);

        assert_eq!(cmd.get_program(), OsStr::new("/opt/php/bin/php"));
        let args = args_of(&cmd);
        assert_eq!(args, vec!["--fpm-config", "/run/kaarrot/fpm-8.3.conf"]);
        assert!(!args.iter().any(|a| a == "-d"));

        let envs: Vec<_> = cmd
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|val| val.to_string_lossy().into_owned()),
                )
            })
            .collect();
        assert!(envs.contains(&("PATH".to_owned(), Some("/usr/bin".to_owned()))));
    }

    #[test]
    fn build_cmd_with_extension_emits_defines_before_fpm_config() {
        let binary = PathBuf::from("/opt/php/bin/php");
        let config = PathBuf::from("/run/kaarrot/fpm-8.3.conf");
        let env: Vec<(String, String)> = vec![];
        let so = Path::new("/lib/kaarrot-dump.so");
        let defines = vec![(
            "kaarrot_dump.state_path".to_owned(),
            "/var/state".to_owned(),
        )];
        let cmd = build_cmd(&binary, &config, &env, Some(so), &defines, &[]);

        let args = args_of(&cmd);
        assert_eq!(
            args,
            vec![
                "-d",
                "extension=/lib/kaarrot-dump.so",
                "-d",
                "kaarrot_dump.state_path=/var/state",
                "--fpm-config",
                "/run/kaarrot/fpm-8.3.conf",
            ]
        );
        let ext_pos = args
            .iter()
            .position(|a| a.starts_with("extension="))
            .unwrap();
        let conf_pos = args.iter().position(|a| a == "--fpm-config").unwrap();
        assert!(ext_pos < conf_pos);
    }

    #[test]
    fn build_cmd_emits_user_extensions_with_and_without_dump_ext() {
        let binary = PathBuf::from("/opt/php/bin/php");
        let config = PathBuf::from("/run/kaarrot/fpm-8.5.conf");
        let env: Vec<(String, String)> = vec![];
        let user = vec![
            ExtLoad {
                path: PathBuf::from("/lib/scrypt.so"),
                zend: false,
            },
            ExtLoad {
                path: PathBuf::from("/lib/xdebug.so"),
                zend: true,
            },
        ];
        let cmd = build_cmd(&binary, &config, &env, None, &[], &user);
        let args = args_of(&cmd);
        assert_eq!(
            args,
            vec![
                "-d",
                "extension=/lib/scrypt.so",
                "-d",
                "zend_extension=/lib/xdebug.so",
                "--fpm-config",
                "/run/kaarrot/fpm-8.5.conf",
            ]
        );

        let so = Path::new("/lib/kaarrot-dump.so");
        let cmd = build_cmd(&binary, &config, &env, Some(so), &[], &user);
        let args = args_of(&cmd);
        assert_eq!(
            args,
            vec![
                "-d",
                "extension=/lib/kaarrot-dump.so",
                "-d",
                "extension=/lib/scrypt.so",
                "-d",
                "zend_extension=/lib/xdebug.so",
                "--fpm-config",
                "/run/kaarrot/fpm-8.5.conf",
            ]
        );
    }

    #[test]
    fn starting_attempts_reads_attempts_from_starting_else_zero() {
        assert_eq!(
            starting_attempts(PoolState::Starting {
                attempts: 4,
                pid: Some(9),
            }),
            4
        );
        assert_eq!(starting_attempts(PoolState::Running { pid: 1 }), 0);
        assert_eq!(starting_attempts(PoolState::Stopped), 0);
    }

    #[test]
    fn failed_reason_extracts_exit_and_attempts_else_default() {
        let (reason, attempts) = failed_reason(PoolState::Failed {
            last_exit: ExitReason::Code(7),
            attempts: 3,
        });
        assert_eq!(reason, ExitReason::Code(7));
        assert_eq!(attempts, 3);

        let (reason, attempts) = failed_reason(PoolState::Running { pid: 1 });
        assert_eq!(reason, ExitReason::Unknown);
        assert_eq!(attempts, 0);
    }
}
