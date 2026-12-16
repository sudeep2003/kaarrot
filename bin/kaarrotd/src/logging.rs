use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::fmt;
use tracing_subscriber::prelude::*;
use tracing_subscriber::registry;
use tracing_subscriber::EnvFilter;

const DEFAULT_DIRECTIVES: &str = "warn,kaarrotd=info,kaarrot_services=info,kaarrot_projects=info,\
     kaarrot_db=info,kaarrot_tls=info";

const LOG_SUBDIR: &str = "logs";

const FILE_PREFIX: &str = "kaarrot-daemon";

const FILE_SUFFIX: &str = "log";

const MAX_LOG_FILES: usize = 7;

static LOG_DIR: OnceLock<PathBuf> = OnceLock::new();

#[derive(Debug)]
pub struct Logging {
    dir: Option<PathBuf>,
    _guard: Option<WorkerGuard>,
    to_stderr: bool,
}

impl Logging {
    #[must_use]
    pub fn lines_reach_stderr(&self) -> bool {
        self.to_stderr
    }

    #[must_use]
    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }
}

#[must_use]
pub fn log_dir_under(data_dir: &Path) -> PathBuf {
    data_dir.join(LOG_SUBDIR)
}

#[must_use]
pub fn resolve_log_dir() -> Option<PathBuf> {
    use kaarrot_platform::{ActivePaths, Paths as _};

    let dirs = match ActivePaths::new().resolve() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("kaarrotd: cannot resolve the data directory for logging: {e}");
            return None;
        }
    };
    let dir = log_dir_under(&dirs.data);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        eprintln!("kaarrotd: cannot create log dir {}: {e}", dir.display());
        return None;
    }
    Some(dir)
}

#[must_use]
pub fn dir() -> Option<PathBuf> {
    LOG_DIR.get().cloned().or_else(resolve_log_dir)
}

fn filter() -> EnvFilter {
    match std::env::var("RUST_LOG") {
        Ok(v) if !v.trim().is_empty() => EnvFilter::builder().parse_lossy(v),
        _ => EnvFilter::builder().parse_lossy(DEFAULT_DIRECTIVES),
    }
}

#[must_use]
pub fn init(log_dir: Option<&Path>) -> Logging {
    let (file_layer, guard, dir) = match log_dir {
        Some(dir) => match build_file_appender(dir) {
            Ok(appender) => {
                let (writer, guard) = tracing_appender::non_blocking(appender);
                let layer = fmt::layer()
                    .with_ansi(false)
                    .with_writer(writer)
                    .with_filter(filter());
                (Some(layer), Some(guard), Some(dir.to_path_buf()))
            }
            Err(e) => {
                eprintln!(
                    "kaarrotd: could not open a log file in {}: {e}; logging to stderr only",
                    dir.display()
                );
                (None, None, None)
            }
        },
        None => (None, None, None),
    };

    let to_stderr = {
        use std::io::IsTerminal as _;
        lines_to_stderr(file_layer.is_some(), std::io::stderr().is_terminal())
    };
    let stderr_layer = {
        to_stderr.then(|| {
            fmt::layer()
                .with_writer(std::io::stderr)
                .compact()
                .with_filter(filter())
        })
    };

    let _ = registry().with(stderr_layer).with(file_layer).try_init();

    if let Some(d) = dir.clone() {
        let _ = LOG_DIR.set(d);
    }
    Logging {
        dir,
        _guard: guard,
        to_stderr,
    }
}

fn lines_to_stderr(has_file_log: bool, stderr_is_terminal: bool) -> bool {
    !has_file_log || stderr_is_terminal
}

fn build_file_appender(
    dir: &Path,
) -> Result<tracing_appender::rolling::RollingFileAppender, tracing_appender::rolling::InitError> {
    tracing_appender::rolling::Builder::new()
        .rotation(tracing_appender::rolling::Rotation::DAILY)
        .max_log_files(MAX_LOG_FILES)
        .filename_prefix(FILE_PREFIX)
        .filename_suffix(FILE_SUFFIX)
        .build(dir)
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
    fn log_dir_is_the_logs_subdir_of_the_data_dir() {
        let data = Path::new("/tmp/kaarrot-data");
        assert_eq!(log_dir_under(data), data.join("logs"));
    }

    #[test]
    fn rolling_prefix_is_branded_and_cannot_capture_the_client_stdio_log() {
        assert!(
            FILE_PREFIX.starts_with("kaarrot"),
            "the log filename should name the product"
        );

        for path in [
            kaarrot_ipc::paths::daemon_log_file(),
            kaarrot_ipc::paths::previous_daemon_log_file(),
        ] {
            let client_log = path
                .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                .unwrap();
            assert!(
                !client_log.starts_with(FILE_PREFIX),
                "`{client_log}` matches the rolling prefix `{FILE_PREFIX}` and would be swept into retention"
            );
        }
    }

    #[test]
    fn appender_creates_a_dated_file_in_the_given_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let appender = build_file_appender(tmp.path()).expect("appender builds on a fresh dir");
        {
            use std::io::Write as _;
            let mut w = appender;
            writeln!(w, "hello from the appender").unwrap();
            w.flush().unwrap();
        }

        let files: Vec<String> = std::fs::read_dir(tmp.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(files.len(), 1, "expected exactly one log file, got {files:?}");
        let name = &files[0];
        assert!(
            name.starts_with(&format!("{FILE_PREFIX}.")),
            "unexpected log filename {name}"
        );
        assert!(
            name.ends_with(&format!(".{FILE_SUFFIX}")),
            "unexpected log filename {name}"
        );
    }

    #[test]
    fn lines_reach_the_file_once_the_guard_is_dropped() {
        let tmp = tempfile::tempdir().unwrap();
        let appender = build_file_appender(tmp.path()).unwrap();
        let (writer, guard) = tracing_appender::non_blocking(appender);
        let subscriber = tracing_subscriber::registry().with(
            fmt::layer()
                .with_ansi(false)
                .with_writer(writer)
                .with_filter(EnvFilter::builder().parse_lossy("trace")),
        );

        tracing::subscriber::with_default(subscriber, || {
            tracing::info!("marker-line-for-the-guard-test");
        });
        drop(guard);

        let body: String = std::fs::read_dir(tmp.path())
            .unwrap()
            .flatten()
            .map(|e| std::fs::read_to_string(e.path()).unwrap_or_default())
            .collect();
        assert!(
            body.contains("marker-line-for-the-guard-test"),
            "log file did not contain the emitted line; got {body:?}"
        );
    }

    #[test]
    fn lines_go_to_stderr_only_when_it_is_all_there_is_or_a_terminal() {
        assert!(lines_to_stderr(false, false), "with no file log stderr is all there is");
        assert!(lines_to_stderr(false, true));
        assert!(lines_to_stderr(true, true), "a terminal keeps its live lines");
        assert!(
            !lines_to_stderr(true, false),
            "a redirected stderr (the client's kaarrotd.log) must not get a second copy"
        );
    }

    #[test]
    fn init_without_a_dir_installs_stderr_only_and_reports_no_dir() {
        let logging = init(None);
        assert!(logging.dir().is_none());
    }
}
