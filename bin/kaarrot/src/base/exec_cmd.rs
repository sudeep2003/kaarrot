use std::ffi::OsString;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use kaarrot_platform::{ActivePaths, Paths, PlatformDirs};

use crate::base::cli::{ExecTool, WhichTool};
use crate::base::shim::{cli_phprc, resolve_default_php};
use crate::base::site_scope::{
    site_scope, site_scope_by_name, NamedScopeError, ScopeResolution, SiteScope,
};

#[derive(Debug, PartialEq, Eq)]
pub struct SelectError {
    pub message: String,
    pub code: u8,
}

impl SelectError {
    fn usage(message: String) -> Self {
        Self { message, code: 2 }
    }

    fn daemon(message: String) -> Self {
        Self { message, code: 69 }
    }

    fn report(&self) -> ExitCode {
        eprintln!("kaarrot: {}", self.message);
        ExitCode::from(self.code)
    }
}

#[derive(Debug)]
pub enum PhpSelection {
    Site(SiteScope),
    Default {
        php_bin: PathBuf,
        minor: String,
    },
}

impl PhpSelection {
    #[must_use]
    pub fn php_bin(&self) -> &Path {
        match self {
            PhpSelection::Site(scope) => &scope.php_bin,
            PhpSelection::Default { php_bin, .. } => php_bin,
        }
    }

    #[must_use]
    pub fn minor(&self) -> &str {
        match self {
            PhpSelection::Site(scope) => &scope.php_minor,
            PhpSelection::Default { minor, .. } => minor,
        }
    }
}

pub fn select_php(
    dirs: &PlatformDirs,
    cwd: Option<&Path>,
    site: Option<&str>,
) -> Result<PhpSelection, SelectError> {
    if let Some(name) = site {
        return match site_scope_by_name(dirs, name) {
            Ok(scope) => Ok(PhpSelection::Site(scope)),
            Err(NamedScopeError::NotFound) => Err(SelectError::usage(format!(
                "no site named '{name}' — run `kaarrot sites` to see the registered sites"
            ))),
            Err(NamedScopeError::PhpMissing { php_version }) => Err(SelectError::usage(
                missing_php_message(&php_version.to_string()),
            )),
            Err(NamedScopeError::DaemonUnavailable) => Err(SelectError::daemon(
                "cannot reach the kaarrot daemon to look up that site — is it running?".to_owned(),
            )),
        };
    }

    let resolution = match cwd {
        Some(cwd) => site_scope(dirs, cwd),
        None => ScopeResolution::NoScope {
            daemon_unavailable: false,
        },
    };
    match resolution {
        ScopeResolution::Scoped(scope) => Ok(PhpSelection::Site(scope)),
        ScopeResolution::MatchedPhpMissing { php_version } => Err(SelectError::usage(
            missing_php_message(&php_version.to_string()),
        )),
        ScopeResolution::NoScope { daemon_unavailable } => {
            if daemon_unavailable {
                crate::base::site_scope::warn_daemon_unavailable();
            }
            match resolve_default_php(dirs) {
                Some((php_bin, minor)) => Ok(PhpSelection::Default { php_bin, minor }),
                None => Err(SelectError::usage(crate::base::shim::no_default_php_message(
                    dirs,
                ))),
            }
        }
    }
}

fn missing_php_message(version: &str) -> String {
    format!(
        "this site is pinned to PHP {version}, which is not installed — run \
         `kaarrot install php {version}`"
    )
}

async fn resolve(site: Option<&str>) -> Result<(PlatformDirs, PhpSelection), SelectError> {
    let dirs = ActivePaths::new().resolve().map_err(|e| SelectError {
        message: format!("cannot resolve kaarrot directories: {e}"),
        code: 74,
    })?;
    let owned_site = site.map(ToOwned::to_owned);
    let for_lookup = dirs.clone();
    let selection = tokio::task::spawn_blocking(move || {
        let cwd = current_dir();
        select_php(&for_lookup, cwd.as_deref(), owned_site.as_deref())
    })
    .await
    .map_err(|e| SelectError {
        message: format!("php resolution task failed: {e}"),
        code: 74,
    })??;
    Ok((dirs, selection))
}

pub async fn run_exec(tool: ExecTool, site: Option<&str>, args: &[OsString]) -> ExitCode {
    let (dirs, selection) = match resolve(site).await {
        Ok(pair) => pair,
        Err(e) => return e.report(),
    };

    let php_bin = selection.php_bin().to_path_buf();
    let mut cmd = Command::new(&php_bin);
    if let ExecTool::Composer = tool {
        let phar = crate::base::shim::composer_phar(&dirs);
        if !phar.is_file() {
            return SelectError::usage(crate::base::shim::composer_missing_message()).report();
        }
        cmd.arg(&phar);
    }
    cmd.args(args);
    if let Some(phprc) = cli_phprc(&dirs, selection.minor()) {
        cmd.env("PHPRC", phprc);
    }

    let err = cmd.exec();
    if err.kind() == std::io::ErrorKind::NotFound {
        return SelectError::usage(format!(
            "PHP binary not found at {} ({err}) — reinstall with `kaarrot install php`",
            php_bin.display()
        ))
        .report();
    }
    SelectError {
        message: format!("failed to exec {}: {err}", php_bin.display()),
        code: 74,
    }
    .report()
}

pub async fn run_which(tool: WhichTool, site: Option<&str>, json: bool) -> ExitCode {
    let WhichTool::Php = tool;
    let selection = match resolve(site).await {
        Ok((_dirs, selection)) => selection,
        Err(e) => return e.report(),
    };
    println!("{}", which_output(&selection, json));
    ExitCode::SUCCESS
}

fn current_dir() -> Option<PathBuf> {
    std::env::current_dir()
        .ok()
        .and_then(|cwd| std::fs::canonicalize(cwd).ok())
}

#[must_use]
pub fn which_output(selection: &PhpSelection, json: bool) -> String {
    if !json {
        return selection.php_bin().display().to_string();
    }
    let (site, source) = match selection {
        PhpSelection::Site(scope) => (serde_json::Value::String(scope.site_name.clone()), "site"),
        PhpSelection::Default { .. } => (serde_json::Value::Null, "default"),
    };
    let value = serde_json::json!({
        "path": selection.php_bin().to_string_lossy(),
        "version": selection.minor(),
        "site": site,
        "source": source,
    });
    value.to_string()
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::match_wildcard_for_single_variants
)]
mod tests {
    use super::*;

    fn dirs_at(tmp: &Path) -> PlatformDirs {
        PlatformDirs {
            config: tmp.join("c"),
            data: tmp.join("d"),
            state: tmp.join("s"),
            cache: tmp.join("ca"),
            runtime: tmp.join("r"),
        }
    }

    fn fake_cli(dirs: &PlatformDirs, minor: &str) -> PathBuf {
        let base = dirs
            .data
            .join("php")
            .join(format!("php-{minor}"))
            .join("bin");
        std::fs::create_dir_all(&base).unwrap();
        let php = base.join("php");
        std::fs::write(&php, b"#!/bin/sh\n").unwrap();
        php
    }

    fn site_selection(name: &str, minor: &str) -> PhpSelection {
        PhpSelection::Site(SiteScope {
            site_name: name.to_owned(),
            php_bin: PathBuf::from(format!("/d/php/php-{minor}/bin/php")),
            php_minor: minor.to_owned(),
            served_root: Some(PathBuf::from("/srv/blog")),
        })
    }

    #[test]
    fn which_output_human_is_the_bare_path() {
        let selection = site_selection("blog", "8.3");
        assert_eq!(which_output(&selection, false), "/d/php/php-8.3/bin/php");
    }

    #[test]
    fn which_output_json_reports_the_site_as_the_source() {
        let selection = site_selection("blog", "8.3");
        let value: serde_json::Value =
            serde_json::from_str(&which_output(&selection, true)).unwrap();
        assert_eq!(value["path"], "/d/php/php-8.3/bin/php");
        assert_eq!(value["version"], "8.3");
        assert_eq!(value["site"], "blog");
        assert_eq!(value["source"], "site");
    }

    #[test]
    fn which_output_json_reports_a_null_site_for_the_default() {
        let selection = PhpSelection::Default {
            php_bin: PathBuf::from("/d/php/php-8.4/bin/php"),
            minor: "8.4".to_owned(),
        };
        let value: serde_json::Value =
            serde_json::from_str(&which_output(&selection, true)).unwrap();
        assert_eq!(value["site"], serde_json::Value::Null);
        assert_eq!(value["source"], "default");
        assert_eq!(value["version"], "8.4");
    }

    #[test]
    fn which_output_json_escapes_a_space_containing_path() {
        let selection = PhpSelection::Default {
            php_bin: PathBuf::from(
                "/Users/x/Library/Application Support/io.kaarrot.Kaarrot/php/php-8.4/bin/php",
            ),
            minor: "8.4".to_owned(),
        };
        let rendered = which_output(&selection, true);
        let value: serde_json::Value = serde_json::from_str(&rendered).unwrap();
        assert_eq!(
            value["path"],
            "/Users/x/Library/Application Support/io.kaarrot.Kaarrot/php/php-8.4/bin/php"
        );
    }

    #[test]
    fn select_php_falls_back_to_the_global_default() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = dirs_at(tmp.path());
        std::fs::create_dir_all(&dirs.runtime).unwrap();
        let php = fake_cli(&dirs, "8.3");
        let cwd = std::fs::canonicalize(tmp.path()).unwrap();

        match select_php(&dirs, Some(&cwd), None).unwrap() {
            PhpSelection::Default { php_bin, minor } => {
                assert_eq!(php_bin, php);
                assert_eq!(minor, "8.3");
            }
            other => panic!("expected Default, got {other:?}"),
        }
    }

    #[test]
    fn select_php_named_site_errors_without_a_daemon() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = dirs_at(tmp.path());
        std::fs::create_dir_all(&dirs.runtime).unwrap();
        fake_cli(&dirs, "8.3");
        let err = select_php(&dirs, None, Some("blog")).unwrap_err();
        assert!(
            err.message.contains("cannot reach the kaarrot daemon"),
            "got: {}",
            err.message
        );
        assert_eq!(err.code, 69, "an unreachable daemon is exit 69");
    }

    #[test]
    fn select_php_reports_no_installed_php() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = dirs_at(tmp.path());
        std::fs::create_dir_all(&dirs.runtime).unwrap();
        let err = select_php(&dirs, None, None).unwrap_err();
        assert!(
            err.message.contains("no PHP installed"),
            "got: {}",
            err.message
        );
        assert_eq!(err.code, 2, "a client-side resolution failure is exit 2");
    }

    #[test]
    fn select_error_codes_match_the_documented_table() {
        assert_eq!(SelectError::usage("x".to_owned()).code, 2);
        assert_eq!(SelectError::daemon("x".to_owned()).code, 69);
    }

    #[test]
    fn composer_phar_sits_under_the_tools_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = dirs_at(tmp.path());
        assert_eq!(
            crate::base::shim::composer_phar(&dirs),
            dirs.data
                .join("tools")
                .join("composer")
                .join("composer.phar")
        );
    }

    #[test]
    fn missing_php_message_names_the_install_command() {
        let msg = missing_php_message("8.1");
        assert!(msg.contains("pinned to PHP 8.1"));
        assert!(msg.contains("kaarrot install php 8.1"));
    }
}
