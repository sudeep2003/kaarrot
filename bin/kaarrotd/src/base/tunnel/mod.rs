pub mod credentials;
pub mod install;
pub mod named;

use std::path::PathBuf;
use std::sync::Arc;

use kaarrot_ipc::base::{
    CloudflaredStatus, ErrorCode, Response, TunnelInfo, TunnelKind as WireKind, TunnelRunState,
};
use kaarrot_platform::PlatformDirs;
use kaarrot_services::supervise::{SystemClock, TokioProcessSpawner};
use kaarrot_tunnel::manager::{TunnelSnapshot, TunnelState};
use kaarrot_tunnel::{OriginTarget, Step, TunnelKind, TunnelManager};

use crate::base::state::DaemonState;

pub type ProgressTx = tokio::sync::mpsc::UnboundedSender<String>;

pub type DaemonTunnelManager = TunnelManager<TokioProcessSpawner, SystemClock>;

#[must_use]
pub fn new_manager() -> DaemonTunnelManager {
    TunnelManager::new(TokioProcessSpawner, SystemClock)
}

pub(super) fn logfile(dirs: &PlatformDirs, site: &str) -> PathBuf {
    dirs.state.join("tunnel").join(format!("{site}.log"))
}

pub async fn cloudflared_status(state: &DaemonState) -> CloudflaredStatus {
    let resolved = resolved_cloudflared(state).await;
    CloudflaredStatus {
        installed: resolved.is_some(),
        version: resolved.as_ref().and_then(|r| r.version.clone()),
        source: resolved.map(|r| source_to_wire(r.source)),
        logged_in: named::is_logged_in(&state.dirs),
    }
}

fn source_to_wire(source: install::CloudflaredSource) -> kaarrot_ipc::base::CloudflaredSource {
    match source {
        install::CloudflaredSource::Managed => kaarrot_ipc::base::CloudflaredSource::Managed,
        install::CloudflaredSource::System => kaarrot_ipc::base::CloudflaredSource::System,
    }
}

pub(super) async fn resolved_cloudflared(state: &DaemonState) -> Option<install::Resolved> {
    if let Some(cached) = cached_cloudflared_if_valid(state).await {
        return Some(cached);
    }

    let fresh = install::resolve(
        &state.dirs,
        &install::RealVersionProbe,
        &install::RealPathSearch,
    )
    .await;

    let mut guard = state.cloudflared_resolution.write().await;
    if is_downgrade(guard.as_ref(), fresh.as_ref()) {
        return guard.clone();
    }
    guard.clone_from(&fresh);
    fresh
}

async fn cached_cloudflared_if_valid(state: &DaemonState) -> Option<install::Resolved> {
    let cached = state.cloudflared_resolution.read().await;
    let resolved = cached.as_ref()?;
    match resolved.source {
        install::CloudflaredSource::Managed => Some(resolved.clone()),
        install::CloudflaredSource::System => {
            install::is_executable(&resolved.binary).then(|| resolved.clone())
        }
    }
}

fn is_downgrade(existing: Option<&install::Resolved>, fresh: Option<&install::Resolved>) -> bool {
    let existing_is_managed = matches!(
        existing.map(|r| r.source),
        Some(install::CloudflaredSource::Managed)
    );
    let fresh_is_managed = matches!(
        fresh.map(|r| r.source),
        Some(install::CloudflaredSource::Managed)
    );
    existing_is_managed && !fresh_is_managed
}

pub async fn start_quick_tunnel(site: &str, state: &DaemonState) -> Response {
    let Some(resolved) = resolved_cloudflared(state).await else {
        return Response::Error {
            code: ErrorCode::NotFound,
            message: "cloudflared is not installed - install it from Integrations first".into(),
        };
    };

    let Some((name, secure, _tld, host)) = resolve_site(state, site).await else {
        return Response::Error {
            code: ErrorCode::NotFound,
            message: format!("no site named {site:?}"),
        };
    };

    let origin = OriginTarget::for_site(&host, secure, state.http.bound, state.https.bound);
    let args = kaarrot_tunnel::args::quick_tunnel_args(&origin);
    run_to_ready(
        state,
        &name,
        resolved.binary,
        args,
        pinned_home_env(state),
        TunnelKind::Quick,
        None,
    )
    .await
}

const FORWARDED_ENV: [&str; 4] = ["PATH", "TMPDIR", "SSL_CERT_FILE", "SSL_CERT_DIR"];

pub(super) fn pinned_home_env(
    state: &DaemonState,
) -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
    let mut env = vec![(
        "HOME".into(),
        install::tunnel_dir(&state.dirs).into_os_string(),
    )];
    for key in FORWARDED_ENV {
        if let Some(val) = std::env::var_os(key) {
            env.push((key.into(), val));
        }
    }
    env
}

pub(super) async fn resolve_site(
    state: &DaemonState,
    site: &str,
) -> Option<(String, bool, String, String)> {
    let router = state.router.read().await;
    let s = router.resolve(site).or_else(|| router.get(site))?;
    let host = router.primary_fqdn(s.name());
    if router.resolve(&host).map(kaarrot_core::domain::Site::name) != Some(s.name()) {
        return None;
    }
    let tld = router.config().tld().to_owned();
    Some((s.name().to_owned(), s.secure(), tld, host))
}

pub(super) async fn run_to_ready(
    state: &DaemonState,
    name: &str,
    binary: PathBuf,
    args: Vec<std::ffi::OsString>,
    env: Vec<(std::ffi::OsString, std::ffi::OsString)>,
    kind: TunnelKind,
    hostname: Option<String>,
) -> Response {
    let logfile = logfile(&state.dirs, name);
    if let Some(parent) = logfile.parent() {
        if let Err(e) = crate::base::secure_fs::create_private_dir(parent) {
            return Response::Error {
                code: ErrorCode::Internal,
                message: format!("could not prepare tunnel log dir: {e}"),
            };
        }
    }

    let spec = kaarrot_tunnel::LaunchSpec {
        binary,
        args,
        env,
        logfile,
    };
    let started = {
        let mut mgr = state.tunnel_manager.lock().await;
        mgr.begin(name, spec, kind, hostname).await
    };
    match started {
        Ok(false) => return tunnels_response(state).await,
        Ok(true) => {}
        Err(e) => {
            return Response::Error {
                code: ErrorCode::Internal,
                message: format!("could not start tunnel for {name}: {e}"),
            }
        }
    }

    loop {
        let step = {
            let mut mgr = state.tunnel_manager.lock().await;
            mgr.advance(name).await
        };
        match step {
            Ok(Step::Continue) => {}
            Ok(Step::Sleep(d)) => tokio::time::sleep(d).await,
            Ok(Step::Ready | Step::Gone) => return tunnels_response(state).await,
            Err(e) => {
                let _ = state.tunnel_manager.lock().await.stop(name).await;
                return Response::Error {
                    code: ErrorCode::Internal,
                    message: format!("could not start tunnel for {name}: {e}"),
                };
            }
        }
    }
}

pub async fn stop_tunnel(site: &str, state: &DaemonState) -> Response {
    {
        let mut mgr = state.tunnel_manager.lock().await;
        if let Err(e) = mgr.stop(site).await {
            return Response::Error {
                code: ErrorCode::Internal,
                message: format!("could not stop tunnel for {site}: {e}"),
            };
        }
    }
    tunnels_response(state).await
}

pub async fn tunnel_status(state: &DaemonState) -> Response {
    tunnels_response(state).await
}

pub async fn shared_site_count(state: &DaemonState) -> u32 {
    let (mut shared, named_running) = {
        let mut mgr = state.tunnel_manager.lock().await;
        let snaps = mgr.snapshots();
        let shared: std::collections::BTreeSet<String> = snaps
            .iter()
            .filter(|s| matches!(s.kind, TunnelKind::Quick) && s.state == TunnelState::Running)
            .map(|s| s.site.clone())
            .collect();
        let named_running = snaps
            .iter()
            .any(|s| matches!(s.kind, TunnelKind::Named) && s.state == TunnelState::Running);
        (shared, named_running)
    };
    if named_running {
        for site in state.config.lock().await.tunnel.sites.keys() {
            shared.insert(site.clone());
        }
    }
    u32::try_from(shared.len()).unwrap_or(u32::MAX)
}

pub(super) async fn tunnels_response(state: &DaemonState) -> Response {
    let tunnels = {
        let mut mgr = state.tunnel_manager.lock().await;
        mgr.snapshots().into_iter().map(to_wire).collect()
    };
    Response::Tunnels {
        tunnels,
        cloudflared: cloudflared_status(state).await,
    }
}

fn to_wire(s: TunnelSnapshot) -> TunnelInfo {
    TunnelInfo {
        site: s.site,
        kind: match s.kind {
            TunnelKind::Quick => WireKind::Quick,
            TunnelKind::Named => WireKind::Named,
            TunnelKind::Ngrok => WireKind::Quick,
        },
        state: match s.state {
            TunnelState::Running => TunnelRunState::Running,
            TunnelState::Failed => TunnelRunState::Failed,
        },
        url: s.url,
        hostname: s.hostname,
    }
}

async fn refresh_cloudflared_cache_after_install(state: &DaemonState) {
    let resolved = install::Resolved {
        binary: install::binary_path(&state.dirs),
        source: install::CloudflaredSource::Managed,
        version: install::installed_version(&state.dirs),
    };
    *state.cloudflared_resolution.write().await = Some(resolved);
}

pub async fn install_cloudflared_streamed(state: Arc<DaemonState>) -> Response {
    let (job_id, mut cancel) = state.jobs.create().await;
    let id = job_id.clone();
    tokio::spawn(async move {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        let drain = {
            let state = state.clone();
            let id = id.clone();
            tokio::spawn(async move {
                while let Some(line) = rx.recv().await {
                    state.jobs.push_log(&id, line).await;
                }
            })
        };

        state.jobs.set_phase(&id, "Installing cloudflared").await;
        let dl = crate::base::php_install::ReqwestDownloader::new();
        let guard = tokio::select! {
            g = state.tunnel_mutate.lock() => g,
            _ = cancel.changed() => {
                drop(tx);
                let _ = drain.await;
                state
                    .jobs
                    .finish(&id, kaarrot_ipc::base::JobState::Cancelled, None)
                    .await;
                return;
            }
        };
        let result = tokio::select! {
            r = install::install(&state.dirs, &dl, Some(&tx)) => Some(r),
            _ = cancel.changed() => None,
        };
        drop(guard);
        drop(tx);
        let _ = drain.await;

        match result {
            Some(Ok(())) => {
                refresh_cloudflared_cache_after_install(&state).await;
                state
                    .jobs
                    .finish(&id, kaarrot_ipc::base::JobState::Succeeded, None)
                    .await;
            }
            Some(Err(e)) => {
                state
                    .jobs
                    .finish(&id, kaarrot_ipc::base::JobState::Failed, Some(e.to_string()))
                    .await;
            }
            None => {
                state
                    .jobs
                    .finish(&id, kaarrot_ipc::base::JobState::Cancelled, None)
                    .await;
            }
        }
    });
    Response::JobStarted { job_id }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::base::test_support::state_in;

    #[tokio::test]
    async fn resolved_cloudflared_reflects_a_fresh_install_without_restart() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());

        let before = resolved_cloudflared(&state).await;
        assert!(
            before
                .as_ref()
                .is_none_or(|r| r.source == install::CloudflaredSource::System),
            "nothing is installed, so any resolution must have come from PATH: {before:?}"
        );

        install::install_binary_for_test(&state.dirs, "2026.6.1", b"#!/bin/sh\n");
        refresh_cloudflared_cache_after_install(&state).await;

        let resolved = resolved_cloudflared(&state).await.unwrap();
        assert_eq!(resolved.source, install::CloudflaredSource::Managed);
        assert_eq!(resolved.version.as_deref(), Some("2026.6.1"));
    }

    fn managed(version: &str) -> install::Resolved {
        install::Resolved {
            binary: PathBuf::from("/managed/cloudflared"),
            source: install::CloudflaredSource::Managed,
            version: Some(version.to_owned()),
        }
    }

    fn system(version: &str) -> install::Resolved {
        install::Resolved {
            binary: PathBuf::from("/usr/local/bin/cloudflared"),
            source: install::CloudflaredSource::System,
            version: Some(version.to_owned()),
        }
    }

    #[test]
    fn is_downgrade_covers_every_existing_fresh_combination() {
        assert!(is_downgrade(Some(&managed("1")), Some(&system("2"))));
        assert!(is_downgrade(Some(&managed("1")), None));
        assert!(!is_downgrade(Some(&managed("1")), Some(&managed("2"))));
        assert!(!is_downgrade(None, Some(&system("1"))));
        assert!(!is_downgrade(None, Some(&managed("1"))));
        assert!(!is_downgrade(None, None));
        assert!(!is_downgrade(Some(&system("1")), Some(&system("2"))));
        assert!(!is_downgrade(Some(&system("1")), Some(&managed("1"))));
        assert!(!is_downgrade(Some(&system("1")), None));
    }

    #[tokio::test]
    async fn resolved_cloudflared_never_downgrades_a_cached_managed_entry() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());

        install::install_binary_for_test(&state.dirs, "2026.6.1", b"#!/bin/sh\n");
        refresh_cloudflared_cache_after_install(&state).await;
        assert_eq!(
            resolved_cloudflared(&state).await.unwrap().source,
            install::CloudflaredSource::Managed
        );

        for _ in 0..3 {
            assert_eq!(
                resolved_cloudflared(&state).await.unwrap().source,
                install::CloudflaredSource::Managed
            );
        }
    }

    #[tokio::test]
    async fn a_removed_system_binary_is_dropped_from_the_cache_on_next_read() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        let candidate = tmp.path().join("cloudflared");
        std::fs::write(&candidate, b"#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&candidate, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        *state.cloudflared_resolution.write().await = Some(install::Resolved {
            binary: candidate.clone(),
            source: install::CloudflaredSource::System,
            version: Some("2024.6.1".into()),
        });
        assert!(
            cached_cloudflared_if_valid(&state).await.is_some(),
            "precondition: the cached System entry should still be valid"
        );

        std::fs::remove_file(&candidate).unwrap();
        assert!(
            cached_cloudflared_if_valid(&state).await.is_none(),
            "a System entry whose binary has disappeared must not be served from cache"
        );
    }
}
