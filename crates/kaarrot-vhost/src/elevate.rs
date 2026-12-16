use std::fmt;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, Result};
use uuid::Uuid;

#[derive(Debug)]
pub enum ElevationError {
    NotStarted(String),
    Exited(i32),
}

impl fmt::Display for ElevationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotStarted(reason) => {
                write!(f, "The step that needs administrator rights did not run: {reason}")
            }
            Self::Exited(code) => write!(
                f,
                "Elevated command failed (UAC denied or process exited non-zero). Exit code: {code}"
            ),
        }
    }
}

impl std::error::Error for ElevationError {}

const HOSTS_CHANGED_EXIT: i32 = 75;

#[derive(Debug)]
pub struct HostsChanged;

impl fmt::Display for HostsChanged {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(
            "The hosts file changed while Kaarrot was waiting for administrator approval, \
             so Kaarrot left it as it is. Nothing was written — try again.",
        )
    }
}

impl std::error::Error for HostsChanged {}

pub async fn write_hosts(read: &str, new_content: &str) -> Result<()> {
    match crate::hosts_task::apply(new_content).await {
        Ok(true) => return Ok(()),
        Ok(false) => {}
        Err(e) => tracing::warn!("the prompt-free hosts edit did not finish ({e:#}); asking for approval"),
    }

    let temp = std::env::temp_dir().join(format!("kaarrot-hosts-{}.txt", Uuid::new_v4()));
    tokio::fs::write(&temp, new_content).await?;

    let helper = helper_path()?;
    let temp_str = temp.to_string_lossy().to_string();
    let digest = sha256_hex(new_content.as_bytes());
    let read_digest = sha256_hex(read.as_bytes());
    let result = run_elevated(
        &helper,
        &[
            "write-hosts",
            "--from",
            temp_str.as_str(),
            "--sha256",
            digest.as_str(),
            "--expect-current",
            read_digest.as_str(),
        ],
    )
    .await;

    let _ = tokio::fs::remove_file(&temp).await;
    match result {
        Err(e)
            if matches!(
                e.downcast_ref::<ElevationError>(),
                Some(ElevationError::Exited(HOSTS_CHANGED_EXIT))
            ) =>
        {
            Err(HostsChanged.into())
        }
        other => other,
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = kaarrot_platform::pure::pem_match::sha256(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push(hex_nibble(byte >> 4));
        out.push(hex_nibble(byte & 0x0f));
    }
    out
}

fn hex_nibble(nibble: u8) -> char {
    match nibble & 0x0f {
        n @ 0..=9 => char::from(b'0' + n),
        n => char::from(b'a' + n - 10),
    }
}

pub fn helper_path() -> Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let dir = exe
        .parent()
        .ok_or_else(|| anyhow!("cannot locate executable directory"))?;
    let name = if cfg!(windows) {
        "kaarrot-helper.exe"
    } else {
        "kaarrot-helper"
    };
    let path = dir.join(name);
    if !path.exists() {
        return Err(anyhow!("privileged helper not found at {}", path.display()));
    }
    Ok(path)
}

pub async fn run_elevated(exe: &Path, args: &[&str]) -> Result<()> {
    #[cfg(target_os = "windows")]
    {
        let output = tokio::process::Command::new(powershell_program())
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                &elevation_script(exe, args, "RunAs"),
            ])
            .output()
            .await
            .map_err(|e| anyhow!("Failed to invoke PowerShell for elevation: {e}"))?;
        return match output.status.code() {
            Some(0) => Ok(()),
            Some(NOT_STARTED_EXIT) => Err(ElevationError::NotStarted(
                String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            )
            .into()),
            code => Err(ElevationError::Exited(code.unwrap_or(-1)).into()),
        };
    }

    #[cfg(target_os = "macos")]
    {
        let exe_str = exe.display().to_string().replace('\'', "'\\''");
        let arg_str = args
            .iter()
            .map(|a| format!("'{}'", a.replace('\'', "'\\''")))
            .collect::<Vec<_>>()
            .join(" ");
        let shell_cmd = format!("'{exe_str}' {arg_str}");
        let applescript = format!(
            "do shell script \"{}\" with administrator privileges",
            shell_cmd.replace('"', "\\\"")
        );
        let status = tokio::process::Command::new("osascript")
            .args(["-e", &applescript])
            .status()
            .await
            .map_err(|e| anyhow!("Failed to invoke osascript for elevation: {e}"))?;
        if !status.success() {
            return Err(anyhow!(
                "Elevated command failed (admin password declined). Exit code: {}",
                status.code().unwrap_or(-1)
            ));
        }
        return Ok(());
    }

    #[cfg(target_os = "linux")]
    {
        let mut cmd = tokio::process::Command::new("pkexec");
        cmd.arg(exe);
        for a in args {
            cmd.arg(a);
        }
        let status = cmd
            .status()
            .await
            .map_err(|e| anyhow!("Failed to invoke pkexec: {e}"))?;
        if !status.success() {
            return Err(anyhow!(
                "Elevated command failed (pkexec denied). Exit code: {}",
                status.code().unwrap_or(-1)
            ));
        }
        Ok(())
    }
}

#[cfg(target_os = "windows")]
const NOT_STARTED_EXIT: i32 = 1223;

#[cfg(target_os = "windows")]
fn elevation_script(exe: &Path, args: &[&str], verb: &str) -> String {
    format!(
        "$ErrorActionPreference = 'Stop'; \
         try {{ $p = Start-Process -FilePath {file}{list} -Verb {verb} -Wait -PassThru }} \
         catch {{ [Console]::Error.WriteLine($_.Exception.Message); exit {NOT_STARTED_EXIT} }}; \
         if ($null -eq $p -or $null -eq $p.ExitCode) {{ \
         [Console]::Error.WriteLine('It reported no exit status.'); exit {NOT_STARTED_EXIT} }}; \
         exit $p.ExitCode",
        file = powershell_single_quote(&exe.display().to_string()),
        list = argument_list_clause(args),
    )
}

#[cfg(target_os = "windows")]
fn argument_list_clause(args: &[&str]) -> String {
    if args.is_empty() {
        return String::new();
    }
    let quoted: Vec<String> = args
        .iter()
        .map(|a| powershell_single_quote(&quote_for_child_command_line(a)))
        .collect();
    format!(" -ArgumentList @({})", quoted.join(", "))
}

#[cfg(target_os = "windows")]
fn powershell_single_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

#[cfg(target_os = "windows")]
fn quote_for_child_command_line(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
        return arg.to_owned();
    }

    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut pending_backslashes = 0usize;
    for ch in arg.chars() {
        match ch {
            '\\' => {
                pending_backslashes += 1;
                out.push('\\');
            }
            '"' => {
                for _ in 0..=pending_backslashes {
                    out.push('\\');
                }
                pending_backslashes = 0;
                out.push('"');
            }
            _ => {
                pending_backslashes = 0;
                out.push(ch);
            }
        }
    }
    for _ in 0..pending_backslashes {
        out.push('\\');
    }
    out.push('"');
    out
}

#[cfg(target_os = "windows")]
use kaarrot_platform::system_tools::powershell_program;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::sha256_hex;

    #[test]
    fn sha256_hex_matches_the_published_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(sha256_hex(b"abc").len(), 64);
        assert!(
            sha256_hex(b"abc").bytes().all(|b| b.is_ascii_hexdigit()),
            "the helper only accepts 64 lowercase hex digits"
        );
        assert_ne!(
            sha256_hex(b"127.0.0.1 a.test\n"),
            sha256_hex(b"127.0.0.1 b.test\n"),
            "a hash that ignored its input would pass every other assertion here"
        );
    }

    #[cfg(target_os = "windows")]
    mod windows {
        use super::super::{
            argument_list_clause, powershell_single_quote,
            quote_for_child_command_line as quote,
        };

        fn unquote(command_line: &str) -> Vec<String> {
            let mut args = Vec::new();
            let mut current = String::new();
            let mut started = false;
            let mut in_quotes = false;
            let mut backslashes = 0usize;

            for ch in command_line.chars() {
                match ch {
                    '\\' => {
                        backslashes += 1;
                        started = true;
                    }
                    '"' => {
                        for _ in 0..backslashes / 2 {
                            current.push('\\');
                        }
                        if backslashes % 2 == 1 {
                            current.push('"');
                        } else {
                            in_quotes = !in_quotes;
                        }
                        backslashes = 0;
                        started = true;
                    }
                    ' ' | '\t' if !in_quotes => {
                        for _ in 0..backslashes {
                            current.push('\\');
                        }
                        backslashes = 0;
                        if started {
                            args.push(std::mem::take(&mut current));
                            started = false;
                        }
                    }
                    other => {
                        for _ in 0..backslashes {
                            current.push('\\');
                        }
                        backslashes = 0;
                        current.push(other);
                        started = true;
                    }
                }
            }
            for _ in 0..backslashes {
                current.push('\\');
            }
            if started {
                args.push(current);
            }
            args
        }

        fn joined(args: &[&str]) -> String {
            args.iter()
                .map(|a| quote(a))
                .collect::<Vec<_>>()
                .join(" ")
        }

        #[test]
        fn plain_argument_is_left_alone() {
            assert_eq!(quote("write-hosts"), "write-hosts");
            assert_eq!(quote("--from"), "--from");
            assert_eq!(quote(r"C:\Users\John\nope.txt"), r"C:\Users\John\nope.txt");
        }

        #[test]
        fn argument_with_spaces_survives_the_child_parser() {
            let path = r"C:\Users\John Smith\AppData\Local\Temp\kaarrot-hosts-x.txt";
            assert_eq!(
                quote(path),
                r#""C:\Users\John Smith\AppData\Local\Temp\kaarrot-hosts-x.txt""#
            );
            assert_eq!(unquote(&quote(path)), vec![path.to_owned()]);
            assert_eq!(unquote(path).len(), 2, "this is the bug being fixed");
        }

        #[test]
        fn embedded_double_quote_is_escaped() {
            assert_eq!(quote(r#"a"b"#), r#""a\"b""#);
            assert_eq!(unquote(&quote(r#"a"b"#)), vec![r#"a"b"#.to_owned()]);
            let nasty = r#"C:\a "b c" d"#;
            assert_eq!(unquote(&quote(nasty)), vec![nasty.to_owned()]);
        }

        #[test]
        fn trailing_backslash_does_not_escape_the_closing_quote() {
            assert_eq!(quote(r"C:\John Smith\"), r#""C:\John Smith\\""#);
            assert_eq!(
                unquote(&joined(&[r"C:\John Smith\", "--next"])),
                vec![r"C:\John Smith\".to_owned(), "--next".to_owned()]
            );
            assert_eq!(quote(r"C:\a\\b"), r"C:\a\\b");
            assert_eq!(unquote(&quote(r"C:\a\\b")), vec![r"C:\a\\b".to_owned()]);
        }

        #[test]
        fn single_quote_is_a_literal_for_the_child_and_doubled_for_powershell() {
            let path = r"C:\Users\O'Brien Jones\hosts.txt";
            assert_eq!(unquote(&quote(path)), vec![path.to_owned()]);
            assert_eq!(
                powershell_single_quote(&quote(path)),
                r#"'"C:\Users\O''Brien Jones\hosts.txt"'"#
            );
            assert_eq!(powershell_single_quote("it's"), "'it''s'");
        }

        #[test]
        fn empty_argument_is_preserved() {
            assert_eq!(quote(""), r#""""#);
            assert_eq!(
                unquote(&joined(&["--flag", "", "--next"])),
                vec!["--flag".to_owned(), String::new(), "--next".to_owned()]
            );
        }

        #[test]
        fn full_write_hosts_argv_round_trips() {
            let temp = r"C:\Users\John Smith\AppData\Local\Temp\kaarrot-hosts-9f.txt";
            let digest = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
            let args = ["write-hosts", "--from", temp, "--sha256", digest];
            assert_eq!(
                unquote(&joined(&args)),
                args.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>()
            );
        }

        fn run_script(exe: &std::path::Path, args: &[&str]) -> std::process::Output {
            std::process::Command::new(super::super::powershell_program())
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    &super::super::elevation_script(exe, args, "Open"),
                ])
                .output()
                .unwrap()
        }

        #[test]
        fn a_launch_that_fails_is_not_reported_as_success() {
            let dir = tempfile::tempdir().unwrap();
            let out = run_script(&dir.path().join("absent.exe"), &[]);
            assert_eq!(out.status.code(), Some(super::super::NOT_STARTED_EXIT));
            assert!(
                !String::from_utf8_lossy(&out.stderr).trim().is_empty(),
                "PowerShell's reason is carried to the caller"
            );
        }

        #[test]
        fn the_programs_exit_status_is_passed_through() {
            let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_owned());
            let cmd = std::path::Path::new(&root).join(r"System32\cmd.exe");
            let out = run_script(&cmd, &["/c", "exit 75"]);
            assert_eq!(out.status.code(), Some(75));
        }

        #[test]
        fn argument_list_clause_is_omitted_when_there_is_nothing_to_pass() {
            assert_eq!(argument_list_clause(&[]), "");
            assert_eq!(
                argument_list_clause(&["-install"]),
                " -ArgumentList @('-install')"
            );
            assert_eq!(
                argument_list_clause(&["--from", r"C:\John Smith\h.txt"]),
                r#" -ArgumentList @('--from', '"C:\John Smith\h.txt"')"#
            );
        }

    }
}
