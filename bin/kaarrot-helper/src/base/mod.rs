mod cli;
mod error;
mod exec;
mod ops;
mod privilege;
mod validate;

use std::process::ExitCode;

pub fn run() -> ExitCode {
    let parsed = match cli::parse(std::env::args_os()) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("kaarrot-helper: {e}");
            return ExitCode::from(error::exit_code(&e));
        }
    };

    #[cfg(unix)]
    let _ = std::env::set_current_dir("/");

    #[cfg(unix)]
    if !parsed.skip_priv_check && !privilege::is_privileged() {
        let e = error::HelperError::NotPrivileged;
        eprintln!("kaarrot-helper: {e}");
        return ExitCode::from(error::exit_code(&e));
    }

    if let Err(e) = exec::dispatch(parsed.invocation) {
        eprintln!("kaarrot-helper: {e}");
        return ExitCode::from(error::exit_code(&e));
    }
    ExitCode::SUCCESS
}
