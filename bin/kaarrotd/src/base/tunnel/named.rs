use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, BufReader};

use kaarrot_ipc::base::{ErrorCode, NamedTunnelMeta, Response, SiteHostname};
use kaarrot_platform::PlatformDirs;
use kaarrot_tunnel::parse::{find_auth_url, find_tunnel_id};
use kaarrot_tunnel::{OriginTarget, TunnelKind};

use super::install;
use crate::base::state::DaemonState;

const ONESHOT_TIMEOUT: Duration = Duration::from_secs(60);

const LOGIN_TIMEOUT: Duration = Duration::from_secs(300);

const NAMED_KEY: &str = "@named";

enum LoginEnd {
    Exited,
    Cancelled,
    TimedOut,
}

pub(super) fn origincert(dirs: &PlatformDirs) -> PathBuf {
    install::tunnel_dir(dirs)
        .join(".cloudflared")
        .join("cert.pem")
}

fn creds_dir(dirs: &PlatformDirs) -> PathBuf {
    install::tunnel_dir(dirs).join("creds")
}

fn creds_file(dirs: &PlatformDirs, name: &str) -> PathBuf {
    creds_dir(dirs).join(format!("{name}.json"))
}

fn is_valid_tunnel_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
        && name != "."
        && name != ".."
}

fn is_safe_cli_value(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 253
        && !s.starts_with('-')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.' || b == b'_')
}

#[must_use]
pub fn is_logged_in(dirs: &PlatformDirs) -> bool {
    origincert(dirs).is_file()
}

fn ensure_secret_dirs(dirs: &PlatformDirs) -> Result<(), String> {
    crate::base::secure_fs::create_private_dir(&install::tunnel_dir(dirs))
        .and_then(|()| crate::base::secure_fs::create_private_dir(&creds_dir(dirs)))
        .map_err(|e| format!("could not prepare tunnel dir: {e}"))
}

fn not_installed() -> Response {
    Response::Error {
        code: ErrorCode::NotFound,
        message: "cloudflared is not installed - install it from Integrations first".into(),
    }
}

fn need_login() -> Response {
    Response::Error {
        code: ErrorCode::NotFound,
        message: "not logged in to Cloudflare - run the account login first".into(),
    }
}

fn internal(message: String) -> Response {
    Response::Error {
        code: ErrorCode::Internal,
        message,
    }
}

async fn run_oneshot(
    dirs: &PlatformDirs,
    binary: &Path,
    args: Vec<OsString>,
) -> Result<std::process::Output, String> {
    let mut cmd = tokio::process::Command::new(binary);
    cmd.args(&args)
        .env("HOME", install::tunnel_dir(dirs))
        .env("TUNNEL_ORIGIN_CERT", origincert(dirs))
        .stdin(Stdio::null())
        .kill_on_drop(true);
    match tokio::time::timeout(ONESHOT_TIMEOUT, cmd.output()).await {
        Ok(Ok(out)) => Ok(out),
        Ok(Err(e)) => Err(format!("spawn cloudflared: {e}")),
        Err(_) => Err("cloudflared timed out".into()),
    }
}

fn last_error_line(out: &std::process::Output) -> String {
    let text = String::from_utf8_lossy(&out.stderr);
    text.lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("cloudflared failed")
        .to_owned()
}

pub async fn login_streamed(state: Arc<DaemonState>) -> Response {
    let Some(resolved) = super::resolved_cloudflared(&state).await else {
        return not_installed();
    };
    if let Err(e) = ensure_secret_dirs(&state.dirs) {
        return internal(e);
    }
    let (job_id, mut cancel) = state.jobs.create().await;
    let id = job_id.clone();
    tokio::spawn(async move {
        let _guard = state.tunnel_mutate.lock().await;
        state
            .jobs
            .set_phase(&id, "Waiting for Cloudflare login")
            .await;
        let binary = resolved.binary;
        let args = kaarrot_tunnel::args::login_args(&origincert(&state.dirs));
        let mut cmd = tokio::process::Command::new(&binary);
        cmd.args(&args)
            .env("HOME", install::tunnel_dir(&state.dirs))
            .env("TUNNEL_ORIGIN_CERT", origincert(&state.dirs))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                state
                    .jobs
                    .finish(&id, kaarrot_ipc::base::JobState::Failed, Some(format!("spawn: {e}")))
                    .await;
                return;
            }
        };

        let mut tasks = Vec::new();
        if let Some(out) = child.stdout.take() {
            tasks.push(tokio::spawn(drain_lines(state.clone(), id.clone(), out)));
        }
        if let Some(err) = child.stderr.take() {
            tasks.push(tokio::spawn(drain_lines(state.clone(), id.clone(), err)));
        }

        let end = tokio::select! {
            _ = child.wait() => LoginEnd::Exited,
            _ = cancel.changed() => { let _ = child.kill().await; LoginEnd::Cancelled }
            () = tokio::time::sleep(LOGIN_TIMEOUT) => { let _ = child.kill().await; LoginEnd::TimedOut }
        };
        for t in tasks {
            let _ = t.await;
        }

        if matches!(end, LoginEnd::Cancelled) {
            state
                .jobs
                .finish(&id, kaarrot_ipc::base::JobState::Cancelled, None)
                .await;
        } else if matches!(end, LoginEnd::TimedOut) {
            state
                .jobs
                .finish(
                    &id,
                    kaarrot_ipc::base::JobState::Failed,
                    Some("login timed out - the browser authorization wasn't completed".into()),
                )
                .await;
        } else if is_logged_in(&state.dirs) {
            if let Err(e) = crate::base::secure_fs::restrict_to_owner(&origincert(&state.dirs)) {
                tracing::warn!(error = %e, "could not tighten permissions on cloudflared cert");
            }
            state
                .jobs
                .finish(&id, kaarrot_ipc::base::JobState::Succeeded, None)
                .await;
        } else {
            state
                .jobs
                .finish(
                    &id,
                    kaarrot_ipc::base::JobState::Failed,
                    Some("login did not complete (no certificate written)".into()),
                )
                .await;
        }
    });
    Response::JobStarted { job_id }
}

async fn drain_lines<R>(state: Arc<DaemonState>, id: kaarrot_ipc::base::JobId, reader: R)
where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    let mut lines = BufReader::new(reader).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        if let Some(url) = find_auth_url(&line) {
            state
                .jobs
                .push_log(&id, format!("Open this URL to authorize Kaarrot: {url}"))
                .await;
        }
        state.jobs.push_log(&id, line).await;
    }
}

pub async fn create(name: &str, state: &DaemonState) -> Response {
    let Some(resolved) = super::resolved_cloudflared(state).await else {
        return not_installed();
    };
    if !is_logged_in(&state.dirs) {
        return need_login();
    }
    if !is_valid_tunnel_name(name) {
        return Response::Error {
            code: ErrorCode::InvalidPath,
            message: "invalid tunnel name - use letters, digits, '-', '_' or '.'".into(),
        };
    }
    if let Err(e) = ensure_secret_dirs(&state.dirs) {
        return internal(e);
    }

    let creds = creds_file(&state.dirs, name);
    let _guard = state.tunnel_mutate.lock().await;
    if state
        .config
        .lock()
        .await
        .tunnel
        .named
        .keys()
        .any(|n| n != name)
    {
        return Response::Error {
            code: ErrorCode::AlreadyExists,
            message: "a named tunnel already exists - Kaarrot supports one tunnel; \
                      remove the existing one first"
                .into(),
        };
    }
    let args = kaarrot_tunnel::args::create_args(name, &origincert(&state.dirs), &creds);
    let out = match run_oneshot(&state.dirs, &resolved.binary, args).await {
        Ok(o) => o,
        Err(e) => return internal(e),
    };
    if !out.status.success() {
        return internal(format!("create tunnel failed: {}", last_error_line(&out)));
    }
    if let Err(e) = crate::base::secure_fs::restrict_to_owner(&creds) {
        tracing::warn!(error = %e, "could not tighten permissions on tunnel credentials");
    }

    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let Some(uuid) = find_tunnel_id(&combined) else {
        return internal("could not parse tunnel id from cloudflared output".into());
    };

    let mut cfg_guard = state.config.lock().await;
    let mut new = cfg_guard.clone();
    new.tunnel.named.insert(name.to_owned(), uuid.clone());
    if let Err(e) = new.validate() {
        return internal(format!("config validation failed: {e}"));
    }
    if let Err(e) = new.save(&state.config_path) {
        return internal(format!("config save failed: {e}"));
    }
    *cfg_guard = new;
    tracing::info!(name, uuid = %uuid, "created named tunnel");
    Response::Ok
}

pub async fn list(state: &DaemonState) -> Response {
    let (tunnels, sites) = {
        let cfg = state.config.lock().await;
        let tunnels = cfg
            .tunnel
            .named
            .iter()
            .map(|(name, uuid)| NamedTunnelMeta {
                name: name.clone(),
                uuid: uuid.clone(),
            })
            .collect();
        let sites = cfg
            .tunnel
            .sites
            .iter()
            .map(|(site, hostname)| SiteHostname {
                site: site.clone(),
                hostname: hostname.clone(),
            })
            .collect();
        (tunnels, sites)
    };
    let zone = if is_logged_in(&state.dirs) {
        super::credentials::resolve_zone(&state.dirs).await
    } else {
        None
    };
    Response::NamedTunnels {
        tunnels,
        sites,
        zone,
    }
}

pub async fn route_dns(tunnel: &str, hostname: &str, state: &DaemonState) -> Response {
    let Some(resolved) = super::resolved_cloudflared(state).await else {
        return not_installed();
    };
    if !is_logged_in(&state.dirs) {
        return need_login();
    }
    if !is_valid_tunnel_name(tunnel) || !is_safe_cli_value(hostname) {
        return Response::Error {
            code: ErrorCode::InvalidPath,
            message: "invalid tunnel name or hostname".into(),
        };
    }
    let args = kaarrot_tunnel::args::route_dns_args(tunnel, hostname, &origincert(&state.dirs));
    match run_oneshot(&state.dirs, &resolved.binary, args).await {
        Ok(out) if out.status.success() => Response::Ok,
        Ok(out) => internal(format!("route dns failed: {}", last_error_line(&out))),
        Err(e) => internal(e),
    }
}

pub async fn set_site_hostname(
    site: &str,
    hostname: Option<&str>,
    state: &DaemonState,
) -> Response {
    if hostname.is_some() && super::resolve_site(state, site).await.is_none() {
        return Response::Error {
            code: ErrorCode::NotFound,
            message: format!("no site named {site:?}"),
        };
    }
    let mut cfg_guard = state.config.lock().await;
    let mut new = cfg_guard.clone();
    match hostname {
        Some(h) => {
            new.tunnel.sites.insert(site.to_owned(), h.to_owned());
        }
        None => {
            new.tunnel.sites.remove(site);
        }
    }
    if let Err(e) = new.validate() {
        return Response::Error {
            code: ErrorCode::InvalidPath,
            message: format!("invalid hostname: {e}"),
        };
    }
    if let Err(e) = new.save(&state.config_path) {
        return internal(format!("config save failed: {e}"));
    }
    *cfg_guard = new;
    Response::Ok
}

pub async fn start(state: &DaemonState) -> Response {
    let Some(resolved) = super::resolved_cloudflared(state).await else {
        return not_installed();
    };
    if !is_logged_in(&state.dirs) {
        return need_login();
    }

    let _guard = state.tunnel_mutate.lock().await;

    let (uuid, tunnel_name, enabled) = {
        let cfg = state.config.lock().await;
        let Some((tunnel_name, uuid)) = cfg
            .tunnel
            .named
            .iter()
            .next()
            .map(|(n, u)| (n.clone(), u.clone()))
        else {
            return Response::Error {
                code: ErrorCode::NotFound,
                message: "no named tunnel created yet - create one first".into(),
            };
        };
        let enabled: Vec<(String, String)> = cfg
            .tunnel
            .sites
            .iter()
            .map(|(s, h)| (s.clone(), h.clone()))
            .collect();
        (uuid, tunnel_name, enabled)
    };

    if enabled.is_empty() {
        return Response::Error {
            code: ErrorCode::NotFound,
            message: "no sites enabled - set a hostname for a site first".into(),
        };
    }

    let mut rules = Vec::new();
    for (site, hostname) in &enabled {
        if let Some((_name, secure, _tld, host)) = super::resolve_site(state, site).await {
            let origin = OriginTarget::for_site(&host, secure, state.http.bound, state.https.bound);
            rules.push(kaarrot_tunnel::IngressRule {
                hostname: hostname.clone(),
                origin,
            });
        }
    }
    if rules.is_empty() {
        return Response::Error {
            code: ErrorCode::NotFound,
            message: "no enabled sites currently exist".into(),
        };
    }

    let creds = creds_file(&state.dirs, &tunnel_name);
    let config_yml = kaarrot_tunnel::config::render_ingress_config(&uuid, &creds, &rules);
    let config_path = install::tunnel_dir(&state.dirs).join("named.yml");
    if let Err(e) = ensure_secret_dirs(&state.dirs) {
        return internal(e);
    }
    if let Err(e) = kaarrot_php::base::io::atomic_write::write(&config_path, config_yml.as_bytes()) {
        return internal(format!("write tunnel config: {e}"));
    }

    if let Err(e) = state.tunnel_manager.lock().await.stop(NAMED_KEY).await {
        return internal(format!(
            "could not stop the running named tunnel to apply the new config: {e}"
        ));
    }
    let args = kaarrot_tunnel::args::named_run_args(&config_path, &origincert(&state.dirs));
    let mut env = super::pinned_home_env(state);
    env.push((
        "TUNNEL_ORIGIN_CERT".into(),
        origincert(&state.dirs).into_os_string(),
    ));
    super::run_to_ready(
        state,
        NAMED_KEY,
        resolved.binary,
        args,
        env,
        TunnelKind::Named,
        None,
    )
    .await
}

pub async fn stop(state: &DaemonState) -> Response {
    {
        let mut mgr = state.tunnel_manager.lock().await;
        if let Err(e) = mgr.stop(NAMED_KEY).await {
            return internal(format!("could not stop named tunnel: {e}"));
        }
    }
    super::tunnels_response(state).await
}

pub async fn delete(name: &str, state: &DaemonState) -> Response {
    let Some(resolved) = super::resolved_cloudflared(state).await else {
        return not_installed();
    };
    if !is_logged_in(&state.dirs) {
        return need_login();
    }
    if !is_valid_tunnel_name(name) {
        return Response::Error {
            code: ErrorCode::InvalidPath,
            message: "invalid tunnel name".into(),
        };
    }

    let _guard = state.tunnel_mutate.lock().await;

    let is_configured = state
        .config
        .lock()
        .await
        .tunnel
        .named
        .keys()
        .any(|n| n == name);
    if !is_configured {
        return Response::Error {
            code: ErrorCode::NotFound,
            message: "no such named tunnel".into(),
        };
    }

    if let Err(e) = state.tunnel_manager.lock().await.stop(NAMED_KEY).await {
        return internal(format!(
            "could not stop the named tunnel before deleting it: {e}"
        ));
    }

    let cert = origincert(&state.dirs);
    let _ = run_oneshot(
        &state.dirs,
        &resolved.binary,
        kaarrot_tunnel::args::cleanup_args(name, &cert),
    )
    .await;
    match run_oneshot(
        &state.dirs,
        &resolved.binary,
        kaarrot_tunnel::args::delete_args(name, &cert),
    )
    .await
    {
        Ok(out) if out.status.success() => {}
        Ok(out) => return internal(format!("delete tunnel failed: {}", last_error_line(&out))),
        Err(e) => return internal(e),
    }

    let _ = std::fs::remove_file(creds_file(&state.dirs, name));

    let mut cfg_guard = state.config.lock().await;
    let mut new = cfg_guard.clone();
    new.tunnel.named.remove(name);
    new.tunnel.sites.clear();
    if let Err(e) = new.validate() {
        return internal(format!("config validation failed: {e}"));
    }
    if let Err(e) = new.save(&state.config_path) {
        return internal(format!("config save failed: {e}"));
    }
    *cfg_guard = new;
    tracing::info!(name, "deleted named tunnel");
    Response::Ok
}
