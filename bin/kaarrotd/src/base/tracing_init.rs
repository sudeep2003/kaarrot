use std::path::Path;

use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::filter::Targets;
use tracing_subscriber::fmt;
use tracing_subscriber::prelude::*;
use tracing_subscriber::registry;

#[must_use]
pub fn init(verbose: u8, log_dir: Option<&Path>) -> Option<WorkerGuard> {
    let level = match verbose {
        0 => tracing::Level::INFO,
        1 => tracing::Level::DEBUG,
        _ => tracing::Level::TRACE,
    };
    let hickory_level = if verbose == 0 {
        tracing::Level::WARN
    } else {
        level
    };
    let filter = Targets::new()
        .with_default(level)
        .with_target("hickory_server", hickory_level);

    let stderr_layer = fmt::layer()
        .with_writer(std::io::stderr)
        .compact()
        .with_filter(filter.clone());

    let (file_layer, guard) = match log_dir {
        Some(dir) => match build_file_appender(dir) {
            Ok(appender) => {
                let (writer, guard) = tracing_appender::non_blocking(appender);
                let layer = fmt::layer()
                    .with_ansi(false)
                    .with_writer(writer)
                    .with_filter(filter);
                (Some(layer), Some(guard))
            }
            Err(e) => {
                eprintln!(
                    "kaarrotd: could not open log file in {}: {e}; logging to stderr only",
                    dir.display()
                );
                (None, None)
            }
        },
        None => (None, None),
    };

    let _ = registry().with(stderr_layer).with(file_layer).try_init();
    guard
}

fn build_file_appender(
    dir: &Path,
) -> Result<tracing_appender::rolling::RollingFileAppender, tracing_appender::rolling::InitError> {
    tracing_appender::rolling::Builder::new()
        .rotation(tracing_appender::rolling::Rotation::DAILY)
        .max_log_files(3)
        .filename_prefix("kaarrotd")
        .filename_suffix("log")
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
    fn init_is_idempotent() {
        assert!(init(0, None).is_none());
        assert!(init(1, None).is_none());
        assert!(init(2, None).is_none());
    }
}
