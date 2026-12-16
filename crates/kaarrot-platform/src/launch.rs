use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

use kaarrot_core::ToolPlan;

pub const PATH_SEP: &str = if cfg!(windows) { ";" } else { ":" };

fn launchable_extensions(pathext: Option<&OsStr>) -> Vec<String> {
    const LAUNCHABLE: [&str; 4] = [".com", ".exe", ".bat", ".cmd"];
    let listed: Vec<String> = pathext
        .map(|raw| {
            raw.to_string_lossy()
                .split(';')
                .map(|e| e.trim().to_ascii_lowercase())
                .filter(|e| LAUNCHABLE.contains(&e.as_str()))
                .collect()
        })
        .unwrap_or_default();
    if listed.is_empty() {
        LAUNCHABLE.iter().map(|e| (*e).to_owned()).collect()
    } else {
        listed
    }
}

#[must_use]
pub fn resolve_on_path(program: &OsStr, path: Option<&OsStr>, pathext: Option<&OsStr>) -> Option<PathBuf> {
    let extensions = launchable_extensions(pathext);
    let dirs: Vec<PathBuf> = path.map(|p| std::env::split_paths(p).collect()).unwrap_or_default();
    for dir in dirs.iter().filter(|d| d.is_absolute()) {
        for extension in &extensions {
            let mut name = program.to_os_string();
            name.push(extension);
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

#[must_use]
pub fn prefixed_path(prefix: &[PathBuf], current: Option<OsString>) -> Option<OsString> {
    if prefix.is_empty() {
        return None;
    }
    let mut out = OsString::new();
    for dir in prefix {
        out.push(dir.as_os_str());
        out.push(PATH_SEP);
    }
    if let Some(current) = current {
        out.push(current);
    }
    Some(out)
}

pub fn run_attached(plan: &ToolPlan) -> Result<i32, String> {
    let prefix: Vec<PathBuf> = plan.path_prefix.iter().map(PathBuf::from).collect();
    let child_path = prefixed_path(&prefix, std::env::var_os("PATH"));

    let program: OsString = if plan.search_path && cfg!(windows) {
        let search = child_path.clone().or_else(|| std::env::var_os("PATH"));
        resolve_on_path(
            OsStr::new(&plan.program),
            search.as_deref(),
            std::env::var_os("PATHEXT").as_deref(),
        )
        .ok_or_else(|| {
            format!(
                "`{}` was not found on PATH — install it, or check that its folder is on PATH",
                plan.program
            )
        })?
        .into_os_string()
    } else {
        OsString::from(&plan.program)
    };

    let mut command = std::process::Command::new(&program);
    command.args(&plan.args).current_dir(&plan.cwd);
    if let Some(path) = child_path {
        command.env("PATH", path);
    }
    for (key, value) in &plan.env {
        command.env(key, value);
    }
    let status = command
        .status()
        .map_err(|e| format!("failed to run `{}`: {e}", plan.program))?;
    Ok(status.code().unwrap_or(1))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn resolution_uses_only_absolute_path_entries_and_launchable_extensions() {
        let tmp = tempfile::tempdir().unwrap();
        let first = tmp.path().join("first");
        let second = tmp.path().join("second");
        std::fs::create_dir_all(&first).unwrap();
        std::fs::create_dir_all(&second).unwrap();
        std::fs::write(first.join("tool"), "").unwrap();
        std::fs::write(first.join("tool.js"), "").unwrap();
        std::fs::write(second.join("tool.cmd"), "").unwrap();

        let path = std::env::join_paths(["relative-entry".into(), first.clone(), second.clone()]).unwrap();
        let found = resolve_on_path(
            OsStr::new("tool"),
            Some(&path),
            Some(OsStr::new(".COM;.EXE;.BAT;.CMD;.JS")),
        );
        assert_eq!(found, Some(second.join("tool.cmd")));
    }

    #[test]
    fn resolution_follows_pathext_order_within_a_directory() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("tool.cmd"), "").unwrap();
        std::fs::write(tmp.path().join("tool.exe"), "").unwrap();
        let path = tmp.path().as_os_str().to_owned();
        let found = resolve_on_path(OsStr::new("tool"), Some(&path), Some(OsStr::new(".EXE;.CMD")));
        assert_eq!(found, Some(tmp.path().join("tool.exe")));
        assert_eq!(resolve_on_path(OsStr::new("absent"), Some(&path), None), None);
    }

    #[test]
    fn prefixed_path_is_none_when_there_is_nothing_to_add() {
        assert_eq!(prefixed_path(&[], Some(OsString::from("C:/win"))), None);
    }

    #[test]
    fn prefixed_path_joins_with_the_platform_separator() {
        let joined =
            prefixed_path(&[PathBuf::from("/a"), PathBuf::from("/b")], Some(OsString::from("/c")))
                .unwrap();
        assert_eq!(joined, OsString::from(format!("/a{PATH_SEP}/b{PATH_SEP}/c")));
    }

    #[cfg(windows)]
    #[test]
    fn a_plan_runs_where_and_how_it_says() {
        let tmp = tempfile::tempdir().unwrap();
        let tools = tmp.path().join("tools");
        let site = tmp.path().join("site");
        std::fs::create_dir_all(&tools).unwrap();
        std::fs::create_dir_all(&site).unwrap();
        std::fs::write(
            tools.join("probe.cmd"),
            "@echo off\r\necho %CD%^|%KAARROT_PLAN_VAR%^|%1> \"%~dp0out.txt\"\r\nexit /b 7\r\n",
        )
        .unwrap();
        let plan = ToolPlan {
            program: "probe".to_owned(),
            args: vec!["first-arg".to_owned()],
            cwd: site.display().to_string(),
            env: vec![("KAARROT_PLAN_VAR".to_owned(), "set-by-plan".to_owned())],
            path_prefix: vec![tools.display().to_string()],
            search_path: true,
        };
        assert_eq!(run_attached(&plan).unwrap(), 7);
        let out = std::fs::read_to_string(tools.join("out.txt")).unwrap();
        assert_eq!(out.trim(), format!("{}|set-by-plan|first-arg", site.display()));
    }

    #[cfg(windows)]
    #[test]
    fn a_missing_program_is_reported_by_name() {
        let tmp = tempfile::tempdir().unwrap();
        let plan = ToolPlan {
            program: "no-such-tool-4a7f".to_owned(),
            args: Vec::new(),
            cwd: tmp.path().display().to_string(),
            env: Vec::new(),
            path_prefix: vec![tmp.path().display().to_string()],
            search_path: true,
        };
        let err = run_attached(&plan).unwrap_err();
        assert!(err.contains("no-such-tool-4a7f") && err.contains("not found on PATH"), "{err}");
    }
}
