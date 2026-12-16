use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Mutex as StdMutex;

use kaarrot_core::{TunnelInfo, TunnelProvider};
use kaarrot_services::supervise::{Clock, ProcessSpawner, SystemClock, TokioProcessSpawner};

use crate::args::{ngrok_args, ngrok_config, quick_tunnel_args};
use crate::manager::{LaunchSpec, Step, TunnelManager, TunnelState};
use crate::origin::OriginTarget;
use crate::parse::last_error;
use crate::TunnelKind;

#[derive(Debug, Clone)]
pub struct ShareSpec {
    pub key: String,
    pub domain: String,
    pub provider: TunnelProvider,
    pub origin_port: u16,
    pub binary: PathBuf,
    pub work_dir: PathBuf,
    pub env: Vec<(OsString, OsString)>,
}

#[derive(Debug, Clone)]
struct Meta {
    domain: String,
    provider: TunnelProvider,
    started_at: String,
    logfile: PathBuf,
    ready: bool,
}

pub struct Tunnels<S: ProcessSpawner = TokioProcessSpawner, C: Clock = SystemClock> {
    manager: tokio::sync::Mutex<TunnelManager<S, C>>,
    meta: StdMutex<BTreeMap<String, Meta>>,
}

impl Tunnels {
    #[must_use]
    pub fn new() -> Self {
        Self::with(TokioProcessSpawner, SystemClock)
    }
}

impl Default for Tunnels {
    fn default() -> Self {
        Self::new()
    }
}

#[must_use]
pub fn ngrok_config_path(work_dir: &Path) -> PathBuf {
    work_dir.join("ngrok.yml")
}

#[must_use]
pub fn ngrok_token_saved(work_dir: &Path) -> bool {
    ngrok_config_path(work_dir).is_file()
}

pub fn save_ngrok_token(work_dir: &Path, token: &str) -> Result<(), String> {
    let path = ngrok_config_path(work_dir);
    let token = token.trim();
    if token.is_empty() {
        return match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("could not delete {}: {e}", path.display())),
        };
    }
    if !token.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        return Err("that doesn't look like an ngrok authtoken (letters, digits, `_` and `-` only)".to_owned());
    }
    std::fs::create_dir_all(work_dir).map_err(|e| format!("could not create {}: {e}", work_dir.display()))?;
    std::fs::write(&path, ngrok_config(token)).map_err(|e| format!("could not write {}: {e}", path.display()))
}

fn launch_for(spec: &ShareSpec) -> Result<(Vec<OsString>, TunnelKind), String> {
    let origin = OriginTarget::for_site(&spec.domain, false, spec.origin_port, 443);
    match spec.provider {
        TunnelProvider::Cloudflare => Ok((quick_tunnel_args(&origin), TunnelKind::Quick)),
        TunnelProvider::Ngrok => {
            if !ngrok_token_saved(&spec.work_dir) {
                return Err(
                    "ngrok needs your authtoken first — save it with `kaarrot tunnel token <token>` \
                     or on the Tooling screen (it is on your ngrok dashboard)"
                        .to_owned(),
                );
            }
            Ok((ngrok_args(&origin, &ngrok_config_path(&spec.work_dir)), TunnelKind::Ngrok))
        }
    }
}

fn is_safe_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 64
        && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn logged_error(logfile: &Path) -> Option<String> {
    std::fs::read(logfile)
        .ok()
        .and_then(|b| last_error(&String::from_utf8_lossy(&b)))
}

impl<S: ProcessSpawner, C: Clock> Tunnels<S, C> {
    pub fn with(spawner: S, clock: C) -> Self {
        Self {
            manager: tokio::sync::Mutex::new(TunnelManager::new(spawner, clock)),
            meta: StdMutex::new(BTreeMap::new()),
        }
    }

    fn meta(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Meta>> {
        match self.meta.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    pub async fn start(&self, spec: ShareSpec) -> Result<TunnelInfo, String> {
        if !is_safe_key(&spec.key) {
            return Err(format!("`{}` is not a project id", spec.key));
        }
        if !spec.binary.is_file() {
            return Err(format!(
                "{} is not installed — install it first (`kaarrot binary install {}`)",
                spec.provider.binary(),
                spec.provider.binary()
            ));
        }
        let (args, kind) = launch_for(&spec)?;

        let logfile = spec.work_dir.join("logs").join(format!("{}.log", spec.key));
        let home = spec.work_dir.join("home");
        std::fs::create_dir_all(&home).map_err(|e| format!("could not create {}: {e}", home.display()))?;
        let mut env = spec.env.clone();
        for name in ["HOME", "USERPROFILE"] {
            env.retain(|(k, _)| !k.eq_ignore_ascii_case(name));
            env.push((name.into(), home.clone().into_os_string()));
        }
        let launch = LaunchSpec { binary: spec.binary.clone(), args, env, logfile: logfile.clone() };

        {
            let mut manager = self.manager.lock().await;
            let fresh = manager.begin(&spec.key, launch, kind, None).await.map_err(|e| e.to_string())?;
            if !fresh {
                drop(manager);
                let running = self.meta().get(&spec.key).map(|m| m.provider);
                if let Some(other) = running.filter(|p| *p != spec.provider) {
                    return Err(format!(
                        "{} is already shared via {} — stop that tunnel first",
                        spec.domain,
                        other.as_str()
                    ));
                }
                return self
                    .get(&spec.key)
                    .await
                    .ok_or_else(|| "a tunnel for this project is already starting".to_owned());
            }
        }
        self.meta().insert(
            spec.key.clone(),
            Meta {
                domain: spec.domain.clone(),
                provider: spec.provider,
                started_at: chrono::Utc::now().to_rfc3339(),
                logfile: logfile.clone(),
                ready: false,
            },
        );

        loop {
            let step = self.manager.lock().await.advance(&spec.key).await;
            match step {
                Ok(Step::Continue) => {}
                Ok(Step::Sleep(wait)) => tokio::time::sleep(wait).await,
                Ok(Step::Ready) => break,
                Ok(Step::Gone) => {
                    self.meta().remove(&spec.key);
                    return Err("the tunnel was stopped before it was ready".to_owned());
                }
                Err(e) => {
                    let why = logged_error(&logfile);
                    let _ = self.manager.lock().await.stop(&spec.key).await;
                    self.meta().remove(&spec.key);
                    let what = e.to_string().replace(&spec.key, &spec.domain);
                    return Err(match why {
                        Some(why) => format!("{} could not connect — {why}", spec.provider.binary()),
                        None => what,
                    });
                }
            }
        }

        if let Some(m) = self.meta().get_mut(&spec.key) {
            m.ready = true;
        }
        self.get(&spec.key)
            .await
            .ok_or_else(|| "the tunnel was stopped as it came up".to_owned())
    }

    pub async fn stop(&self, key: &str) -> Result<Option<TunnelInfo>, String> {
        let before = self.get(key).await;
        self.manager.lock().await.stop(key).await.map_err(|e| e.to_string())?;
        self.meta().remove(key);
        Ok(before.map(|mut t| {
            t.running = false;
            t.pid = None;
            t
        }))
    }

    pub async fn shutdown(&self) {
        let _ = self.manager.lock().await.shutdown().await;
        self.meta().clear();
    }

    pub async fn get(&self, key: &str) -> Option<TunnelInfo> {
        self.list().await.into_iter().find(|t| t.project_id == key)
    }

    pub async fn list(&self) -> Vec<TunnelInfo> {
        let snapshots = self.manager.lock().await.snapshots();
        let meta = self.meta().clone();
        snapshots
            .into_iter()
            .filter_map(|s| {
                let m = meta.get(&s.site)?;
                Some(TunnelInfo {
                    project_id: s.site,
                    domain: m.domain.clone(),
                    provider: m.provider,
                    url: s.url,
                    running: s.state == TunnelState::Running,
                    pid: s.pid,
                    started_at: m.started_at.clone(),
                })
            })
            .collect()
    }

    pub async fn any_running(&self) -> bool {
        self.list().await.iter().any(|t| t.running)
    }

    pub async fn reap(&self) -> Vec<(TunnelInfo, String)> {
        let dead: Vec<TunnelInfo> = self
            .list()
            .await
            .into_iter()
            .filter(|t| !t.running)
            .filter(|t| self.meta().get(&t.project_id).is_some_and(|m| m.ready))
            .collect();
        let mut out = Vec::new();
        for t in dead {
            let logfile = self.meta().get(&t.project_id).map(|m| m.logfile.clone());
            let _ = self.manager.lock().await.stop(&t.project_id).await;
            self.meta().remove(&t.project_id);
            let why = logfile
                .as_deref()
                .and_then(logged_error)
                .unwrap_or_else(|| format!("{} exited", t.provider.binary()));
            out.push((t, why));
        }
        out
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use kaarrot_services::supervise::supervisor::{KillSignal, StopProtocol};
    use kaarrot_services::supervise::{ChildHandle, ExitReason};
    use std::io;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::Instant;

    struct Now;
    impl Clock for Now {
        fn now(&self) -> Instant {
            Instant::now()
        }
    }

    struct Child {
        dead: Arc<AtomicBool>,
    }

    #[async_trait]
    impl ChildHandle for Child {
        fn id(&self) -> u32 {
            4242
        }
        fn try_wait(&mut self) -> Result<Option<ExitReason>, io::Error> {
            Ok(self.dead.load(Ordering::SeqCst).then_some(ExitReason::Code(1)))
        }
        async fn wait(&mut self) -> Result<ExitReason, io::Error> {
            Ok(ExitReason::Code(0))
        }
        async fn kill(&mut self, _: KillSignal, _: StopProtocol) -> Result<(), io::Error> {
            self.dead.store(true, Ordering::SeqCst);
            Ok(())
        }
    }

    struct Fake {
        log: PathBuf,
        text: String,
        dead: Arc<AtomicBool>,
        seen: Arc<StdMutex<Vec<String>>>,
    }

    impl ProcessSpawner for Fake {
        type Child = Child;
        fn spawn(&self, cmd: std::process::Command) -> Result<Child, io::Error> {
            let mut line: Vec<String> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
            for (k, v) in cmd.get_envs() {
                line.push(format!(
                    "{}={}",
                    k.to_string_lossy(),
                    v.map(|v| v.to_string_lossy().into_owned()).unwrap_or_default()
                ));
            }
            self.seen.lock().unwrap().push(line.join(" "));
            std::fs::write(&self.log, &self.text)?;
            Ok(Child { dead: Arc::clone(&self.dead) })
        }
    }

    struct Rig {
        tunnels: Tunnels<Fake, Now>,
        spec: ShareSpec,
        dead: Arc<AtomicBool>,
        seen: Arc<StdMutex<Vec<String>>>,
        _tmp: tempfile::TempDir,
    }

    fn rig(provider: TunnelProvider, log_text: &str) -> Rig {
        let tmp = tempfile::tempdir().unwrap();
        let work = tmp.path().join("tunnels");
        std::fs::create_dir_all(work.join("logs")).unwrap();
        let binary = tmp.path().join("client.exe");
        std::fs::write(&binary, "x").unwrap();
        let dead = Arc::new(AtomicBool::new(false));
        let seen = Arc::new(StdMutex::new(Vec::new()));
        let fake = Fake {
            log: work.join("logs").join("p1.log"),
            text: log_text.to_owned(),
            dead: Arc::clone(&dead),
            seen: Arc::clone(&seen),
        };
        Rig {
            tunnels: Tunnels::with(fake, Now),
            spec: ShareSpec {
                key: "p1".into(),
                domain: "shop.test".into(),
                provider,
                origin_port: 80,
                binary,
                work_dir: work,
                env: vec![("SystemRoot".into(), r"C:\Windows".into())],
            },
            dead,
            seen,
            _tmp: tmp,
        }
    }

    const QUICK_LOG: &str = "INF |  https://calm-river-1234.trycloudflare.com  |\n";

    #[tokio::test]
    async fn a_quick_tunnel_starts_lists_and_stops() {
        let r = rig(TunnelProvider::Cloudflare, QUICK_LOG);
        let t = r.tunnels.start(r.spec.clone()).await.unwrap();
        assert_eq!(t.url.as_deref(), Some("https://calm-river-1234.trycloudflare.com"));
        assert!(t.running);
        assert_eq!(t.domain, "shop.test");

        let cmd = r.seen.lock().unwrap()[0].clone();
        assert!(cmd.contains("--url http://127.0.0.1:80"), "{cmd}");
        assert!(cmd.contains("--http-host-header shop.test"), "{cmd}");
        assert!(cmd.contains("USERPROFILE="), "a home of its own: {cmd}");
        assert!(r.tunnels.any_running().await);

        let again = r.tunnels.start(r.spec.clone()).await.unwrap();
        assert_eq!(again.url, t.url);
        assert_eq!(r.seen.lock().unwrap().len(), 1);

        let stopped = r.tunnels.stop("p1").await.unwrap().unwrap();
        assert!(!stopped.running);
        assert!(r.tunnels.list().await.is_empty());
        assert!(r.tunnels.stop("p1").await.unwrap().is_none(), "stopping twice is fine");
    }

    #[tokio::test]
    async fn ngrok_needs_a_saved_token_and_then_reports_its_url() {
        let log = "lvl=info msg=\"started tunnel\" obj=tunnels addr=http://127.0.0.1:80 url=https://ab12.ngrok-free.app\n";
        let r = rig(TunnelProvider::Ngrok, log);
        let err = r.tunnels.start(r.spec.clone()).await.unwrap_err();
        assert!(err.contains("authtoken"), "{err}");

        assert!(save_ngrok_token(&r.spec.work_dir, "bad\ntoken").is_err());
        save_ngrok_token(&r.spec.work_dir, "2abcDEF_123-x").unwrap();
        assert!(ngrok_token_saved(&r.spec.work_dir));
        let t = r.tunnels.start(r.spec.clone()).await.unwrap();
        assert_eq!(t.url.as_deref(), Some("https://ab12.ngrok-free.app"));
        let cmd = r.seen.lock().unwrap()[0].clone();
        assert!(!cmd.contains("2abcDEF"), "the token stays off the command line: {cmd}");
        assert!(cmd.contains("--host-header=shop.test"), "{cmd}");

        save_ngrok_token(&r.spec.work_dir, "").unwrap();
        assert!(!ngrok_token_saved(&r.spec.work_dir));
    }

    #[tokio::test]
    async fn another_provider_for_a_shared_project_is_refused_not_substituted() {
        let r = rig(TunnelProvider::Cloudflare, QUICK_LOG);
        r.tunnels.start(r.spec.clone()).await.unwrap();
        let mut ngrok = r.spec.clone();
        ngrok.provider = TunnelProvider::Ngrok;
        save_ngrok_token(&ngrok.work_dir, "tok_1").unwrap();
        let err = r.tunnels.start(ngrok).await.unwrap_err();
        assert!(err.contains("already shared via cloudflare"), "{err}");
        assert_eq!(r.seen.lock().unwrap().len(), 1, "no second client was started");
    }

    #[tokio::test]
    async fn a_missing_client_is_named_with_its_install_command() {
        let mut r = rig(TunnelProvider::Cloudflare, QUICK_LOG);
        r.spec.binary = r.spec.work_dir.join("nope.exe");
        let err = r.tunnels.start(r.spec.clone()).await.unwrap_err();
        assert!(err.contains("kaarrot binary install cloudflared"), "{err}");
    }

    #[tokio::test]
    async fn a_client_that_dies_after_coming_up_is_reaped_with_its_reason() {
        let log = format!("{QUICK_LOG}2026 ERR connection to the edge lost\n");
        let r = rig(TunnelProvider::Cloudflare, &log);
        r.tunnels.start(r.spec.clone()).await.unwrap();
        assert!(r.tunnels.reap().await.is_empty(), "alive: nothing to reap");
        r.dead.store(true, Ordering::SeqCst);
        let reaped = r.tunnels.reap().await;
        assert_eq!(reaped.len(), 1);
        assert!(reaped[0].1.contains("edge lost"), "{}", reaped[0].1);
        assert!(r.tunnels.list().await.is_empty());
    }

    #[test]
    fn keys_are_single_safe_segments() {
        assert!(is_safe_key("2b9e0c5e-1f7a-4d0e-9a52-7a1d2b3c4d5e"));
        for bad in ["", "..", "a/b", r"a\b", "a b"] {
            assert!(!is_safe_key(bad), "{bad:?}");
        }
    }
}
