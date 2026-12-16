use std::process::ExitCode;

use clap::Parser;

use super::cli::Cli;

/// Run the command line: shim dispatch, then argument parsing, then [`super::run`]
/// on a current-thread tokio runtime.
///
/// Returns `70` (`EX_SOFTWARE`) if the runtime cannot be built.
#[must_use]
pub fn run_cli() -> ExitCode {
    #[cfg(unix)]
    if let Some(code) = super::composer_shim::dispatch() {
        return code;
    }
    #[cfg(unix)]
    if let Some(code) = super::cover_shim::dispatch() {
        return code;
    }
    #[cfg(unix)]
    if let Some(code) = super::laravel_shim::dispatch() {
        return code;
    }
    #[cfg(unix)]
    if let Some(code) = super::cli_shim::dispatch() {
        return code;
    }
    #[cfg(unix)]
    if let Some(code) = super::wp_shim::dispatch() {
        return code;
    }
    if let Some(code) = super::apply::run_from_env() {
        return code;
    }
    if let Some(code) = super::apply::run_install_deb_from_args() {
        return code;
    }
    if let Some(code) = super::apply::run_install_pacman_from_args() {
        return code;
    }
    if let Some(code) = super::apply::run_install_rpm_from_args() {
        return code;
    }

    let cli = Cli::parse();
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(r) => r,
        Err(e) => {
            eprintln!("kaarrot: cannot build tokio runtime: {e}");
            return ExitCode::from(70);
        }
    };
    runtime.block_on(super::run(cli))
}
