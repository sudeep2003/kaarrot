mod laravel;
mod registration;
mod wordpress;

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::watch;

use kaarrot_ipc::base::{CreateSiteSpec, ErrorCode, Framework, JobState, Response};

use crate::base::state::DaemonState;
use crate::base::tools::{self, Tool};

const STEP_TIMEOUT: Duration = Duration::from_secs(20 * 60);

pub async fn start(spec: CreateSiteSpec, state: Arc<DaemonState>) -> Response {
    match &spec.framework {
        Framework::Laravel { .. } | Framework::Wordpress { .. } => {}
        _ => return error(ErrorCode::Internal, "unsupported framework".to_owned()),
    }

    let name = match kaarrot_core::domain::Site::linked(&spec.name, spec.parent_dir.clone(), spec.php) {
        Ok(site) => site.name().to_owned(),
        Err(e) => return error(ErrorCode::InvalidPath, e.to_string()),
    };

    let (job_id, cancel_rx) = state.jobs.create().await;
    let id = job_id.clone();
    tokio::spawn(async move {
        run_job(id, name, spec, state, cancel_rx).await;
    });
    Response::JobStarted { job_id }
}

async fn run_job(
    id: String,
    name: String,
    spec: CreateSiteSpec,
    state: Arc<DaemonState>,
    cancel_rx: watch::Receiver<bool>,
) {
    if !state.reserved_names.lock().await.insert(name.clone()) {
        state
            .jobs
            .finish(
                &id,
                JobState::Failed,
                Some(format!("a site named \"{name}\" is already being created")),
            )
            .await;
        return;
    }

    let job_dir = state.dirs.cache.join(format!("create-{id}"));
    let outcome = run_inner(&id, &name, &spec, &job_dir, &state, cancel_rx).await;

    state.reserved_names.lock().await.remove(&name);
    let _ = std::fs::remove_dir_all(&job_dir);

    match outcome {
        Outcome::Succeeded => {
            state.jobs.set_phase(&id, "Done").await;
            state.jobs.finish(&id, JobState::Succeeded, None).await;
        }
        Outcome::Cancelled => {
            state.jobs.push_log(&id, "cancelled".to_owned()).await;
            state.jobs.finish(&id, JobState::Cancelled, None).await;
        }
        Outcome::Failed(msg) => {
            state.jobs.push_log(&id, format!("error: {msg}")).await;
            state.jobs.finish(&id, JobState::Failed, Some(msg)).await;
        }
    }
}

enum Outcome {
    Succeeded,
    Failed(String),
    Cancelled,
}

async fn run_inner(
    id: &str,
    name: &str,
    spec: &CreateSiteSpec,
    job_dir: &Path,
    state: &Arc<DaemonState>,
    cancel_rx: watch::Receiver<bool>,
) -> Outcome {
    match &spec.framework {
        Framework::Laravel { options } => {
            laravel::run(id, name, spec, options, job_dir, state, cancel_rx).await
        }
        Framework::Wordpress { options } => {
            wordpress::run(id, name, spec, options, state, cancel_rx).await
        }
        _ => Outcome::Failed("unsupported framework".to_owned()),
    }
}

fn is_cancelled(cancel_rx: &watch::Receiver<bool>) -> bool {
    *cancel_rx.borrow()
}

fn check_target_dir(project_dir: &Path) -> Result<(), String> {
    match std::fs::read_dir(project_dir) {
        Ok(mut entries) => {
            if entries.next().is_some() {
                Err(format!(
                    "{} already exists and is not empty",
                    project_dir.display()
                ))
            } else {
                Ok(())
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("cannot read {}: {e}", project_dir.display())),
    }
}

fn probe_writable(parent: &Path) -> Result<(), String> {
    if !parent.is_dir() {
        return Err(format!("{} is not a directory", parent.display()));
    }
    let probe = parent.join(format!(".kaarrot-write-probe-{}", std::process::id()));
    match std::fs::File::create(&probe) {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            Ok(())
        }
        Err(e) => Err(format!("cannot write to {}: {e}", parent.display())),
    }
}

async fn ensure_tool(
    id: &str,
    tool: Tool,
    user_dirs: &[PathBuf],
    state: &Arc<DaemonState>,
) -> Result<(), String> {
    if tools::installed_version(&state.dirs, tool).is_some() {
        return Ok(());
    }
    let data_bin = tools::bin_dir(&state.dirs);
    if crate::base::tools::external::external_tool(user_dirs, tool, &data_bin, &state.dirs.data).is_some()
    {
        return Ok(());
    }
    install_tool_inline(id, tool, state).await
}

async fn ensure_managed_tool(id: &str, tool: Tool, state: &Arc<DaemonState>) -> Result<(), String> {
    if tools::installed_version(&state.dirs, tool).is_some() {
        return Ok(());
    }
    install_tool_inline(id, tool, state).await
}

async fn install_tool_inline(id: &str, tool: Tool, state: &Arc<DaemonState>) -> Result<(), String> {
    state
        .jobs
        .set_phase(id, format!("Installing {}", tool.display_name()))
        .await;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    let drain = {
        let state = state.clone();
        let id = id.to_owned();
        tokio::spawn(async move {
            while let Some(line) = rx.recv().await {
                state.jobs.push_log(&id, line).await;
            }
        })
    };

    let dl = crate::base::php_install::ReqwestDownloader::new();
    let guard = state.tool_mutate.lock().await;
    let result = tools::install(tool, &state.dirs, &dl, Some(&tx)).await;
    drop(guard);
    drop(tx);
    let _ = drain.await;

    result.map_err(|e| format!("failed to install {}: {e}", tool.display_name()))?;
    crate::base::ipc_server::reconcile_tool_shims_now(state).await;
    Ok(())
}

enum StreamedOutcome {
    Ok,
    Failed(String),
    Cancelled,
}

#[allow(clippy::too_many_arguments)]
async fn run_streamed(
    id: &str,
    php_cli: &Path,
    php_flags: &[String],
    entry_point: &Path,
    args: &[String],
    cwd: &Path,
    path_env: Option<&std::ffi::OsString>,
    composer_home: Option<&Path>,
    phprc: Option<&Path>,
    quiet_wp_cli_deprecations: bool,
    stdin_data: Option<&str>,
    state: &Arc<DaemonState>,
    cancel_rx: &mut watch::Receiver<bool>,
) -> StreamedOutcome {
    let mut cmd = tokio::process::Command::new(php_cli);
    cmd.args(php_flags)
        .arg(entry_point)
        .args(args)
        .current_dir(cwd)
        .env("NO_COLOR", "1")
        .env("TERM", "dumb")
        .stdin(if stdin_data.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(p) = path_env {
        cmd.env("PATH", p);
    }
    if let Some(home) = composer_home {
        cmd.env("COMPOSER_HOME", home)
            .env("COMPOSER_NO_INTERACTION", "1");
    }
    if let Some(phprc) = phprc {
        cmd.env("PHPRC", phprc);
    }
    if quiet_wp_cli_deprecations {
        if let Ok(dir) = crate::base::tools::wp_cli::ensure_quiet_deprecations_scan_dir(&state.dirs) {
            cmd.env(
                "PHP_INI_SCAN_DIR",
                crate::base::tools::wp_cli::quiet_deprecations_scan_dir_env(&dir),
            );
        }
    }
    #[cfg(unix)]
    cmd.process_group(0);

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return StreamedOutcome::Failed(format!(
                "failed to start {}: {e}",
                entry_point.display()
            ))
        }
    };
    let pgid = child.id();

    if let (Some(data), Some(mut stdin)) = (stdin_data, child.stdin.take()) {
        use tokio::io::AsyncWriteExt as _;
        let _ = stdin.write_all(data.as_bytes()).await;
        let _ = stdin.write_all(b"\n").await;
    }

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let mut readers = Vec::new();
    if let Some(out) = stdout {
        readers.push(spawn_reader(state.clone(), id.to_owned(), out));
    }
    if let Some(err) = stderr {
        readers.push(spawn_reader(state.clone(), id.to_owned(), err));
    }

    let result = tokio::select! {
        changed = cancel_rx.changed() => {
            let cancelled = changed.is_ok() && *cancel_rx.borrow();
            for r in &readers { r.abort(); }
            terminate_group(pgid, &mut child).await;
            if cancelled { StreamedOutcome::Cancelled } else { StreamedOutcome::Failed("cancel channel closed".to_owned()) }
        }
        timed = tokio::time::timeout(STEP_TIMEOUT, child.wait()) => {
            match timed {
                Ok(Ok(status)) if status.success() => StreamedOutcome::Ok,
                Ok(Ok(status)) => StreamedOutcome::Failed(format!("{} exited with {status}", entry_point.display())),
                Ok(Err(e)) => StreamedOutcome::Failed(format!("waiting for {}: {e}", entry_point.display())),
                Err(_) => {
                    for r in &readers { r.abort(); }
                    terminate_group(pgid, &mut child).await;
                    StreamedOutcome::Failed(format!("{} timed out", entry_point.display()))
                }
            }
        }
    };

    for r in readers {
        let _ = r.await;
    }
    result
}

fn spawn_reader<R>(state: Arc<DaemonState>, id: String, pipe: R) -> tokio::task::JoinHandle<()>
where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut lines = BufReader::new(pipe).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            state.jobs.push_log(&id, line).await;
        }
    })
}

async fn terminate_group(pgid: Option<u32>, child: &mut tokio::process::Child) {
    #[cfg(unix)]
    {
        kill_group(pgid, nix::sys::signal::Signal::SIGTERM);
        if tokio::time::timeout(Duration::from_secs(5), child.wait())
            .await
            .is_err()
        {
            kill_group(pgid, nix::sys::signal::Signal::SIGKILL);
            let _ = child.wait().await;
        }
    }
    #[cfg(not(unix))]
    {
        let _ = pgid;
        let _ = child.start_kill();
        let _ = child.wait().await;
    }
}

#[cfg(unix)]
fn kill_group(pgid: Option<u32>, signal: nix::sys::signal::Signal) {
    if let Some(p) = pgid {
        if let Ok(pid) = i32::try_from(p) {
            let _ = nix::sys::signal::killpg(nix::unistd::Pid::from_raw(pid), signal);
        }
    }
}

fn error(code: ErrorCode, message: String) -> Response {
    Response::Error { code, message }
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
    use kaarrot_core::domain::PhpVersion;
    use kaarrot_ipc::base::{
        AuthProvider, Database, JsRuntime, LaravelOptions, StarterKit, Testing, WordPressDatabase,
        WordPressDbEngine, WordPressOptions,
    };

    fn laravel_opts() -> LaravelOptions {
        LaravelOptions {
            starter_kit: StarterKit::None,
            auth: AuthProvider::Laravel,
            livewire_class_components: false,
            teams: false,
            testing: Testing::Pest,
            database: Database::Sqlite,
            js: JsRuntime::Skip,
            git: false,
            boost: false,
        }
    }

    fn wordpress_opts() -> WordPressOptions {
        WordPressOptions {
            core_version: None,
            locale: "en_GB".to_owned(),
            admin_user: "admin".to_owned(),
            admin_email: "admin@blog.test".to_owned(),
            admin_password: "hunter2hunter2".to_owned(),
            site_title: "My Blog".to_owned(),
            table_prefix: "wp_".to_owned(),
            database: WordPressDatabase {
                engine: WordPressDbEngine::Mysql,
                name: "blog".to_owned(),
            },
        }
    }

    fn laravel_spec(name: &str, parent: &Path) -> CreateSiteSpec {
        CreateSiteSpec {
            name: name.to_owned(),
            parent_dir: parent.to_path_buf(),
            php: PhpVersion::new(8, 3),
            secure: false,
            framework: Framework::Laravel {
                options: laravel_opts(),
            },
        }
    }

    fn wordpress_spec(name: &str, parent: &Path) -> CreateSiteSpec {
        CreateSiteSpec {
            name: name.to_owned(),
            parent_dir: parent.to_path_buf(),
            php: PhpVersion::new(8, 3),
            secure: true,
            framework: Framework::Wordpress {
                options: wordpress_opts(),
            },
        }
    }

    #[test]
    fn check_target_dir_accepts_absent_and_empty() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(check_target_dir(&tmp.path().join("nope")).is_ok());
        let empty = tmp.path().join("empty");
        std::fs::create_dir(&empty).unwrap();
        assert!(check_target_dir(&empty).is_ok());
        std::fs::write(empty.join("f"), b"x").unwrap();
        assert!(check_target_dir(&empty).is_err());
    }

    #[test]
    fn check_target_dir_errors_on_unreadable_path() {
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join("afile");
        std::fs::write(&f, b"x").unwrap();
        let err = check_target_dir(&f).unwrap_err();
        assert!(err.contains("cannot read"), "got {err:?}");
    }

    #[test]
    fn probe_writable_accepts_dir_and_rejects_non_dir() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(probe_writable(tmp.path()).is_ok());
        let leftovers: Vec<_> = std::fs::read_dir(tmp.path())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains("kaarrot-write-probe"))
            .collect();
        assert!(leftovers.is_empty(), "probe file should be removed");

        let f = tmp.path().join("afile");
        std::fs::write(&f, b"x").unwrap();
        assert!(probe_writable(&f).is_err());
        assert!(probe_writable(&tmp.path().join("missing")).is_err());
    }

    #[test]
    fn error_builds_response_error() {
        match error(ErrorCode::InvalidPath, "nope".to_owned()) {
            Response::Error { code, message } => {
                assert_eq!(code, ErrorCode::InvalidPath);
                assert_eq!(message, "nope");
            }
            other => panic!("expected error, got {other:?}"),
        }
    }

    #[test]
    fn is_cancelled_reflects_current_value() {
        let (tx, rx) = watch::channel(false);
        assert!(!is_cancelled(&rx));
        let _ = tx.send(true);
        assert!(is_cancelled(&rx));
    }

    #[tokio::test]
    async fn start_rejects_invalid_site_name() {
        let tmp = tempfile::tempdir().unwrap();
        let state = Arc::new(crate::base::test_support::state_in(tmp.path()));
        let spec = laravel_spec("Not A Valid Name!", tmp.path());
        match start(spec, state).await {
            Response::Error { code, .. } => assert_eq!(code, ErrorCode::InvalidPath),
            other => panic!("expected error, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn start_accepts_wordpress_framework() {
        let tmp = tempfile::tempdir().unwrap();
        let state = Arc::new(crate::base::test_support::state_in(tmp.path()));
        let spec = wordpress_spec("blog", tmp.path());
        match start(spec, state).await {
            Response::JobStarted { .. } => {}
            other => panic!("expected JobStarted, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn ensure_managed_tool_short_circuits_on_managed_marker() {
        let tmp = tempfile::tempdir().unwrap();
        let state = Arc::new(crate::base::test_support::state_in(tmp.path()));
        let tool_dir = state.dirs.data.join("tools").join("wp-cli");
        std::fs::create_dir_all(&tool_dir).unwrap();
        std::fs::write(tool_dir.join(".version"), "v2.12.0\n").unwrap();
        let result = ensure_managed_tool("job", Tool::WpCli, &state).await;
        assert!(result.is_ok());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn external_wp_satisfies_ensure_tool_but_not_ensure_managed_tool() {
        use std::os::unix::fs::PermissionsExt as _;

        let tmp = tempfile::tempdir().unwrap();
        let state = Arc::new(crate::base::test_support::state_in(tmp.path()));
        let ext = tmp.path().join("extbin");
        std::fs::create_dir_all(&ext).unwrap();
        let wp = ext.join("wp");
        std::fs::write(&wp, b"#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&wp, std::fs::Permissions::from_mode(0o755)).unwrap();

        let user_dirs = vec![ext];
        let external_ok = ensure_tool("job", Tool::WpCli, &user_dirs, &state).await;
        assert!(external_ok.is_ok());

        let err = ensure_managed_tool("job", Tool::WpCli, &state)
            .await
            .unwrap_err();
        assert!(err.contains("failed to install WP-CLI"), "{err}");
    }
}
