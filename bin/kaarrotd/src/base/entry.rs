use std::process::ExitCode;

use clap::Parser;

use kaarrot_platform::{ActivePaths, Paths};
use crate::base::args::{Cli, Command, ServeArgs};
use crate::base::{error, run, tracing_init, Outcome};

pub fn run_daemon() -> ExitCode {
    let cli = Cli::parse();
    if cli.pkg_format {
        println!("{}", pkg_format_str());
        return ExitCode::SUCCESS;
    }
    let Command::Serve(args) = cli
        .command
        .unwrap_or_else(|| Command::Serve(ServeArgs::default()));

    let log_dir = resolve_log_dir();
    let log_guard = tracing_init::init(args.verbose, log_dir.as_deref());

    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(r) => r,
        Err(e) => {
            tracing::error!(error = %e, "kaarrotd: cannot build tokio runtime");
            return ExitCode::from(70);
        }
    };

    let outcome = runtime.block_on(run(args));
    match outcome {
        Ok(Outcome::Exit) => ExitCode::SUCCESS,
        Ok(Outcome::Restart) => {
            drop(runtime);
            tracing::info!("restarting daemon (re-exec)");
            drop(log_guard);
            match restart_in_place() {
                Ok(()) => unreachable!("exec replaces the process on success"),
                Err(e) => {
                    eprintln!("kaarrotd: re-exec failed: {e}");
                    ExitCode::from(70)
                }
            }
        }
        Err(e) => {
            tracing::error!(error = %e, "kaarrotd exiting with error");
            ExitCode::from(error::exit_code(&e))
        }
    }
}

/// The build's self-update package format as a stable lowercase string
/// (`"pacman"` under the `pacman` feature, `"rpm"` under the `rpm` feature, else
/// `"deb"`). Used by the hidden `--pkg-format` diagnostic the release pipeline
/// asserts on.
fn pkg_format_str() -> &'static str {
    match kaarrot_update::PkgFormat::current() {
        kaarrot_update::PkgFormat::Pacman => "pacman",
        kaarrot_update::PkgFormat::Rpm => "rpm",
        kaarrot_update::PkgFormat::Deb => "deb",
    }
}

/// Resolve `{cache}/` for the daemon log and ensure it exists. Returns `None`
/// (→ stderr-only logging) if dirs can't be resolved or the directory can't be
/// created - logging must never be a hard failure for the daemon.
fn resolve_log_dir() -> Option<std::path::PathBuf> {
    let dirs = match ActivePaths::new().resolve() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("kaarrotd: cannot resolve cache dir for logging: {e}");
            return None;
        }
    };
    if let Err(e) = std::fs::create_dir_all(&dirs.cache) {
        eprintln!("kaarrotd: cannot create log dir {}: {e}", dirs.cache.display());
        return None;
    }
    Some(dirs.cache)
}

/// Re-exec this binary in place with the original argv (same PID). On success
/// the process image is replaced and this never returns; an `Err` means the
/// `exec` failed. Unix-only - the daemon refuses `RestartDaemon` elsewhere, so
/// `Outcome::Restart` is unreachable on non-Unix.
#[cfg(unix)]
fn restart_in_place() -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    let exe = std::env::current_exe()?;
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    Err(std::process::Command::new(exe).args(args).exec())
}

#[cfg(not(unix))]
fn restart_in_place() -> std::io::Result<()> {
    Err(std::io::Error::other(
        "daemon restart is not supported on this platform",
    ))
}
