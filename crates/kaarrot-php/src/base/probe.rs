use std::io;
use std::path::Path;
use std::process::{Command, Stdio};

use async_trait::async_trait;

use crate::base::pure::ext_probe::{interpret_probe, ExtLoadError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeOutput {
    pub status_ok: bool,
    pub stdout: String,
    pub stderr: String,
}

#[async_trait]
pub trait CommandRunner: Send + Sync + 'static {
    async fn run(&self, cmd: Command) -> Result<ProbeOutput, io::Error>;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct TokioCommandRunner;

#[async_trait]
impl CommandRunner for TokioCommandRunner {
    async fn run(&self, cmd: Command) -> Result<ProbeOutput, io::Error> {
        let out = tokio::process::Command::from(cmd).output().await?;
        Ok(ProbeOutput {
            status_ok: out.status.success(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        })
    }
}

pub async fn probe_extension(
    runner: &dyn CommandRunner,
    php_bin: &Path,
    ext_path: &Path,
    zend: bool,
) -> Result<(), ExtLoadError> {
    let directive = if zend { "zend_extension" } else { "extension" };
    let mut cmd = Command::new(php_bin);
    cmd.arg("-n")
        .arg("-d")
        .arg("display_errors=stderr")
        .arg("-d")
        .arg(format!("{directive}={}", ext_path.display()))
        .arg("-m")
        .stdin(Stdio::null());
    let out = runner
        .run(cmd)
        .await
        .map_err(|_| ExtLoadError::SpawnFailed)?;
    let diagnostics = format!("{}{}", out.stdout, out.stderr);
    interpret_probe(out.status_ok, &diagnostics)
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

    struct FakeRunner {
        status_ok: bool,
        stdout: String,
        stderr: String,
    }

    #[async_trait]
    impl CommandRunner for FakeRunner {
        async fn run(&self, _cmd: Command) -> Result<ProbeOutput, io::Error> {
            Ok(ProbeOutput {
                status_ok: self.status_ok,
                stdout: self.stdout.clone(),
                stderr: self.stderr.clone(),
            })
        }
    }

    struct FailingRunner;

    #[async_trait]
    impl CommandRunner for FailingRunner {
        async fn run(&self, _cmd: Command) -> Result<ProbeOutput, io::Error> {
            Err(io::Error::from(io::ErrorKind::NotFound))
        }
    }

    #[tokio::test]
    async fn clean_probe_accepts() {
        let runner = FakeRunner {
            status_ok: true,
            stdout: "[PHP Modules]\nscrypt\nstandard\n".to_owned(),
            stderr: String::new(),
        };
        probe_extension(&runner, Path::new("/php"), Path::new("/a/scrypt.so"), false)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn unable_to_load_on_stdout_rejects() {
        let runner = FakeRunner {
            status_ok: true,
            stdout: "PHP Warning:  PHP Startup: Unable to load dynamic library 'scrypt.so'"
                .to_owned(),
            stderr: String::new(),
        };
        let e = probe_extension(&runner, Path::new("/php"), Path::new("/a/scrypt.so"), false)
            .await
            .unwrap_err();
        assert_eq!(e, ExtLoadError::NotLoadable);
    }

    #[tokio::test]
    async fn abi_mismatch_on_stdout_rejects() {
        let runner = FakeRunner {
            status_ok: true,
            stdout: "PHP Warning:  PHP Startup: scrypt: Unable to initialize module\n\
                 Module compiled with module API=20210902\nPHP    module API=20230831"
                .to_owned(),
            stderr: String::new(),
        };
        let e = probe_extension(&runner, Path::new("/php"), Path::new("/a/scrypt.so"), false)
            .await
            .unwrap_err();
        assert_eq!(e, ExtLoadError::AbiMismatch);
    }

    #[tokio::test]
    async fn zend_flag_hint_surfaces() {
        let runner = FakeRunner {
            status_ok: true,
            stdout: String::new(),
            stderr: "doesn't appear to be a valid Zend extension".to_owned(),
        };
        let e = probe_extension(&runner, Path::new("/php"), Path::new("/a/scrypt.so"), true)
            .await
            .unwrap_err();
        assert_eq!(e, ExtLoadError::NotZend);
    }

    #[tokio::test]
    async fn spawn_failure_maps_to_spawn_failed() {
        let e = probe_extension(
            &FailingRunner,
            Path::new("/php"),
            Path::new("/a/x.so"),
            false,
        )
        .await
        .unwrap_err();
        assert_eq!(e, ExtLoadError::SpawnFailed);
    }
}
