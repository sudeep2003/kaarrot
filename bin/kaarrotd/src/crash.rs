use std::panic::PanicHookInfo;
use std::path::{Path, PathBuf};

const KEEP: usize = 10;

pub fn install(log_dir: Option<PathBuf>) {
    if let Some(dir) = &log_dir {
        prune(dir, KEEP);
    }
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let report = report(info, &std::backtrace::Backtrace::force_capture().to_string());
        tracing::error!("kaarrotd panicked: {}", first_line(&report));
        if let Some(dir) = &log_dir {
            if let Some(path) = write(dir, &report) {
                tracing::error!("crash report written to {}", path.display());
            }
        }
        previous(info);
    }));
}

fn report(info: &PanicHookInfo<'_>, backtrace: &str) -> String {
    let message = info
        .payload()
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| info.payload().downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "(no message)".to_owned());
    let location = info
        .location()
        .map_or_else(|| "an unknown location".to_owned(), ToString::to_string);
    let thread = std::thread::current();
    format!(
        "kaarrotd {} panicked at {location} on thread `{}`: {message}\n\nBacktrace:\n{backtrace}\n",
        env!("CARGO_PKG_VERSION"),
        thread.name().unwrap_or("unnamed"),
    )
}

fn first_line(report: &str) -> &str {
    report.lines().next().unwrap_or(report)
}

fn write(dir: &Path, report: &str) -> Option<PathBuf> {
    let name = format!(
        "crash-{}-{}.log",
        chrono::Utc::now().format("%Y%m%d-%H%M%S"),
        std::process::id()
    );
    let path = dir.join(name);
    std::fs::create_dir_all(dir).ok()?;
    std::fs::write(&path, report).ok()?;
    Some(path)
}

fn prune(dir: &Path, keep: usize) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut reports: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("crash-") && n.ends_with(".log"))
        })
        .collect();
    reports.sort();
    for old in reports.iter().take(reports.len().saturating_sub(keep)) {
        let _ = std::fs::remove_file(old);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn a_report_is_written_where_the_logs_are() {
        let tmp = tempfile::tempdir().unwrap();
        let path = write(tmp.path(), "kaarrotd panicked at x.rs:1:1: boom\n").unwrap();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.starts_with("crash-") && name.ends_with(".log"), "{name}");
        assert!(std::fs::read_to_string(&path).unwrap().contains("boom"));
    }

    #[test]
    fn only_the_newest_reports_are_kept_and_nothing_else_is_touched() {
        let tmp = tempfile::tempdir().unwrap();
        for stamp in ["20261001-000000", "20261002-000000", "20261003-000000"] {
            std::fs::write(tmp.path().join(format!("crash-{stamp}-1.log")), "x").unwrap();
        }
        std::fs::write(tmp.path().join("kaarrot-daemon.2026-10-01.log"), "x").unwrap();
        prune(tmp.path(), 2);
        let mut names: Vec<String> = std::fs::read_dir(tmp.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(
            names,
            vec![
                "crash-20261002-000000-1.log",
                "crash-20261003-000000-1.log",
                "kaarrot-daemon.2026-10-01.log",
            ]
        );
    }
}
