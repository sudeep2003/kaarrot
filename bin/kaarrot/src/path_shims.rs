use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, Context, Result};
use kaarrot_client::DaemonClient;
use kaarrot_ipc::types::{Project, ToolPlan};
use kaarrot_ipc::Request;
use kaarrot_platform::{shims, ActivePaths, ActiveUserPath, PathChange, Paths, UserPath};

/// Sub-actions of `kaarrot path`.
#[derive(clap::Subcommand)]
pub enum PathCmd {
    /// Write the shims and add them to your user PATH.
    Install,
    /// Remove the shims and take them back off your user PATH.
    Uninstall,
    /// Show what is installed and whether it is on your PATH.
    Status,
    /// Put the folder Kaarrot is installed in on your user PATH, so `kaarrot`
    /// runs from any terminal. Run by the installer.
    AddSelf,
    /// Take that folder back off your user PATH. Run by the uninstaller.
    RemoveSelf,
}

/// Run `kaarrot path <action>`.
///
/// Daemon-free on purpose: putting a directory on `PATH` is a local edit to
/// files and settings the user owns, and it must work whether or not `kaarrotd`
/// is up.
pub fn run(cmd: PathCmd) -> Result<()> {
    let data = data_dir()?;
    let dir = shims::shim_dir(&data);
    match cmd {
        PathCmd::Install => install(&data, &dir),
        PathCmd::Uninstall => uninstall(&data, &dir),
        PathCmd::Status => status(&dir),
        PathCmd::AddSelf => change_self(&data, true),
        PathCmd::RemoveSelf => change_self(&data, false),
    }
}

/// Add or remove the folder this executable runs from on the user's `PATH`.
///
/// Only that one folder, which holds Kaarrot's own programs: it makes a bare
/// `kaarrot` resolve and shadows nothing the user already had. The `php`,
/// `composer` and `wp` shims stay opt-in through `path install`.
fn change_self(data: &Path, add: bool) -> Result<()> {
    let exe = std::env::current_exe().context("could not locate the running kaarrot binary")?;
    let dir = exe
        .parent()
        .ok_or_else(|| anyhow!("{} has no parent folder", exe.display()))?;
    let store = ActiveUserPath::new();
    let backup = save_backup(data, &store, if add { "add-self" } else { "remove-self" })?;

    let change = if add {
        store.add_entry(dir)
    } else {
        store.remove_entry(dir)
    }
    .map_err(|e| anyhow!("could not update your user PATH: {e}"))?;
    println!("user PATH: {change:?} — {}", dir.display());
    report_backup(&backup);
    report_visibility(&store, change);
    Ok(())
}

/// The resolved app data directory.
fn data_dir() -> Result<PathBuf> {
    Ok(ActivePaths::new()
        .resolve()
        .map_err(|e| anyhow!("could not resolve Kaarrot's directories: {e}"))?
        .data)
}

fn install(data: &Path, dir: &Path) -> Result<()> {
    let exe = std::env::current_exe().context("could not locate the running kaarrot binary")?;
    let store = ActiveUserPath::new();

    let backup = save_backup(data, &store, "install")?;

    let written = shims::install(dir, &exe)?;
    println!("Wrote {} shim(s) to {}:", written.len(), dir.display());
    for file in &written {
        println!("  {}", file.display());
    }

    let change = store
        .add_entry(dir)
        .map_err(|e| anyhow!("could not update your user PATH: {e}"))?;
    println!();
    match change {
        PathChange::Added => println!("Added to your user PATH:  {}", dir.display()),
        PathChange::AlreadyPresent => {
            println!("Already on your user PATH: {}", dir.display());
        }
        other => println!("user PATH: {other:?}"),
    }
    report_backup(&backup);
    report_visibility(&store, change);
    println!();
    println!("Inside a Kaarrot site, `php`, `composer` and `wp` now use that site's");
    println!("pinned PHP. Anywhere else they fall through to whatever you had before.");
    Ok(())
}

fn uninstall(data: &Path, dir: &Path) -> Result<()> {
    let store = ActiveUserPath::new();
    let backup = save_backup(data, &store, "uninstall")?;

    let change = store
        .remove_entry(dir)
        .map_err(|e| anyhow!("could not update your user PATH: {e}"))?;
    match change {
        PathChange::Removed => println!("Removed from your user PATH: {}", dir.display()),
        PathChange::NotPresent => {
            println!("Not on your user PATH:       {}", dir.display());
        }
        other => println!("user PATH: {other:?}"),
    }

    let deleted = shims::remove(dir)?;
    if deleted.is_empty() {
        println!("No shims to delete in {}", dir.display());
    } else {
        println!("Deleted {} shim(s) from {}:", deleted.len(), dir.display());
        for file in &deleted {
            println!("  {}", file.display());
        }
    }
    report_backup(&backup);
    report_visibility(&store, change);
    Ok(())
}

fn status(dir: &Path) -> Result<()> {
    let store = ActiveUserPath::new();
    println!("shim directory: {}", dir.display());

    let present = shims::installed(dir);
    if present.is_empty() {
        println!("shims:          none (`kaarrot path install` writes them)");
    } else {
        let names: Vec<String> = present
            .iter()
            .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .collect();
        println!("shims:          {}", names.join(", "));
    }

    match store.read() {
        Ok(Some(value)) => {
            let listed = kaarrot_platform::pure::path_entry::contains(
                &value.value,
                &dir.to_string_lossy(),
            );
            println!("user PATH:      {}", if listed { "listed" } else { "not listed" });
            println!(
                "stored as:      {}",
                if value.expandable {
                    "expandable (variable references are resolved at use)"
                } else {
                    "plain text"
                }
            );
            println!("stored value:   {}", value.value);
        }
        Ok(None) => println!("user PATH:      you have no user PATH of your own yet"),
        Err(e) => println!("user PATH:      could not be read — {e}"),
    }

    let visible_here = std::env::var_os("PATH").is_some_and(|p| {
        std::env::split_paths(&p).any(|entry| {
            kaarrot_platform::pure::path_entry::key(&entry.to_string_lossy())
                == kaarrot_platform::pure::path_entry::key(&dir.to_string_lossy())
        })
    });
    println!(
        "this shell:     {}",
        if visible_here {
            "sees it"
        } else {
            "does not see it (a shell only picks up a change when it starts)"
        }
    );
    Ok(())
}

/// Write the current stored `PATH` to a timestamped file and return its path.
///
/// Runs *before* any modification and never overwrites: every install and
/// uninstall leaves its own record, so a user can always get back to any earlier
/// state without this tool's help. A store that cannot be read is reported and
/// the command continues — refusing to act because a backup failed would be the
/// wrong trade when the write itself is still reversible by `path uninstall`.
fn save_backup(data: &Path, store: &ActiveUserPath, action: &str) -> Result<Option<PathBuf>> {
    let Some(value) = store
        .read()
        .map_err(|e| anyhow!("could not read your user PATH: {e}"))?
    else {
        return Ok(None);
    };
    let dir = data.join("path-backups");
    std::fs::create_dir_all(&dir)
        .with_context(|| format!("could not create {}", dir.display()))?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default();
    let file = dir.join(format!("user-path-before-{action}-{stamp}.txt"));
    let kind = if value.expandable {
        "REG_EXPAND_SZ"
    } else {
        "REG_SZ"
    };
    let body = format!(
        "# HKEY_CURRENT_USER\\Environment\\Path, captured before `kaarrot path {action}`.\r\n\
         # Value type: {kind}\r\n\
         # To restore by hand, run in an ordinary (unelevated) command prompt:\r\n\
         #   reg add \"HKCU\\Environment\" /v Path /t {kind} /d \"<the line below>\" /f\r\n\
         {}\r\n",
        value.value
    );
    std::fs::write(&file, body).with_context(|| format!("could not write {}", file.display()))?;

    println!("Saved your current user PATH ({kind}) to:");
    println!("  {}", file.display());
    println!("  {}", value.value);
    println!();
    Ok(Some(file))
}

fn report_backup(backup: &Option<PathBuf>) {
    if backup.is_none() {
        println!("(no previous user PATH to back up — you had none)");
    }
}

/// Say plainly whether the change is live, and what to do if it is not.
fn report_visibility(store: &ActiveUserPath, change: PathChange) {
    if !change.wrote() {
        return;
    }
    println!();
    match store.notify_change() {
        Ok(true) => println!(
            "Broadcast the environment change. Open a NEW terminal to pick it up —\n\
             shells that are already running keep the environment they started with."
        ),
        Ok(false) | Err(_) => println!(
            "Could not broadcast the environment change, so already-running programs\n\
             (including the desktop shell that launches your terminals) still hold the\n\
             old value. Sign out and back in, or restart the desktop shell, to pick it up."
        ),
    }
}

/// Run `tool` the way the site containing the current directory would.
///
/// Returns the exit code to leave the process with; the caller is responsible
/// for exiting with it, so a tool's failure is a failure in the user's shell.
pub async fn run_shim(client: &DaemonClient, tool: &str, args: &[String]) -> Result<i32> {
    let cwd = std::env::current_dir().context("could not read the current directory")?;
    let projects: Vec<Project> = serde_json::from_value(
        client
            .call(Request::GetProjects)
            .await
            .map_err(|e| anyhow!(e))?,
    )
    .context("unexpected response from daemon")?;

    let Some(project) = site_for(&projects, &cwd) else {
        return fall_through(tool, args, &cwd);
    };

    run_in_site(client, &project.id, tool, args).await
}

/// Run `program` in the site `project_id` the way the daemon resolves it — the
/// site's pinned PHP, the active Node — but started *here*, attached to this
/// terminal: live output, real input, Ctrl+C. The daemon used to run it and
/// hand back the output at the end, with no input at all, so an interactive
/// tool waited forever (and kept running inside the daemon after the command
/// was abandoned). Returns the tool's exit status.
pub async fn run_in_site(
    client: &DaemonClient,
    project_id: &str,
    program: &str,
    args: &[String],
) -> Result<i32> {
    let value = client
        .call(Request::PrepareTool {
            project_id: project_id.to_owned(),
            program: program.to_owned(),
            args: args.to_vec(),
        })
        .await
        .map_err(|e| anyhow!(e))?;
    let plan: ToolPlan = serde_json::from_value(value).context("unexpected response from daemon")?;
    run_plan(plan).await
}

/// Start `plan` attached to this terminal and wait for it. Ctrl+C is left to
/// the tool — it shares this console and receives it too — so the CLI stays to
/// report the tool's own exit status instead of dying first.
async fn run_plan(plan: ToolPlan) -> Result<i32> {
    let ignore_ctrl_c = tokio::spawn(async { while tokio::signal::ctrl_c().await.is_ok() {} });
    let outcome =
        tokio::task::spawn_blocking(move || kaarrot_platform::launch::run_attached(&plan)).await;
    ignore_ctrl_c.abort();
    outcome.map_err(|e| anyhow!("{e}"))?.map_err(|e| anyhow!(e))
}

/// The site whose root contains `cwd`, or `None`.
///
/// The *longest* matching root wins, so a site nested inside another resolves to
/// the inner one rather than to whichever happened to be listed first.
fn site_for<'a>(projects: &'a [Project], cwd: &Path) -> Option<&'a Project> {
    let cwd = real_path(cwd)?;
    projects
        .iter()
        .filter_map(|p| {
            let root = real_path(Path::new(&p.root_path))?;
            contains_dir(&root, &cwd).then_some((root.len(), p))
        })
        .max_by_key(|(len, _)| *len)
        .map(|(_, p)| p)
}

/// A path in a form two spellings of the same directory agree on: resolved
/// through the filesystem, lower-cased, without a trailing separator.
///
/// `None` when the path does not exist — a project row whose directory has been
/// deleted cannot contain the current directory.
fn real_path(p: &Path) -> Option<String> {
    let resolved = std::fs::canonicalize(p).ok()?;
    Some(
        resolved
            .to_string_lossy()
            .trim_end_matches(['\\', '/'])
            .to_lowercase(),
    )
}

/// Whether `cwd` is `root` or sits underneath it. Compares whole components, so
/// `…\shop` never matches `…\shop-admin`. Pure — unit-tested.
fn contains_dir(root: &str, cwd: &str) -> bool {
    cwd == root || cwd.starts_with(&format!("{root}\\")) || cwd.starts_with(&format!("{root}/"))
}

/// Not in a site: hand the command to whatever would have run before the shims
/// existed.
///
/// Our own directory is removed from the child's `PATH` as well as from the
/// search, so the tool we find cannot bounce straight back into this shim.
fn fall_through(tool: &str, args: &[String], cwd: &Path) -> Result<i32> {
    let ours = data_dir().map(|d| shims::shim_dir(&d)).ok();
    let entries: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    let searchable: Vec<PathBuf> = entries
        .into_iter()
        .filter(|entry| !same_dir(entry, ours.as_deref()))
        .collect();

    let Some(exe) = find_on_path(tool, &searchable) else {
        return Err(anyhow!(
            "`{tool}` is managed by Kaarrot only inside a site, and {} is not one.\n\
             There is no other `{tool}` on your PATH either.\n\
             Run it from a site's directory, or `kaarrot run <site> {tool} …`.",
            cwd.display()
        ));
    };

    let mut command = std::process::Command::new(&exe);
    command.args(args);
    if let Ok(path) = std::env::join_paths(&searchable) {
        command.env("PATH", path);
    }
    let status = command
        .status()
        .map_err(|e| anyhow!("failed to run {}: {e}", exe.display()))?;
    Ok(status.code().unwrap_or(1))
}

/// Whether `entry` is the directory `ours` names.
fn same_dir(entry: &Path, ours: Option<&Path>) -> bool {
    ours.is_some_and(|ours| {
        kaarrot_platform::pure::path_entry::key(&entry.to_string_lossy())
            == kaarrot_platform::pure::path_entry::key(&ours.to_string_lossy())
    })
}

/// The first executable named `tool` in `dirs`.
///
/// Windows has no executable bit — the extension *is* the signal — so a bare
/// name is probed against every entry of `PATHEXT`, plus the name as typed for
/// the case where the user already included one.
fn find_on_path(tool: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    let exts: Vec<String> = std::env::var("PATHEXT")
        .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_owned())
        .split(';')
        .map(|e| e.trim().to_lowercase())
        .filter(|e| !e.is_empty())
        .collect();
    for dir in dirs {
        let bare = dir.join(tool);
        if bare.is_file() {
            return Some(bare);
        }
        for ext in &exts {
            let candidate = dir.join(format!("{tool}{ext}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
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

    /// Built through serde rather than as a struct literal.
    ///
    /// Only `id` and `root_path` matter to the code under test, and the wire
    /// type gains fields as the product grows — each with a serde default, for
    /// exactly the same compatibility reason. Deserialising means a test that
    /// never cared about a field does not have to be edited when it appears.
    fn project(id: &str, root: &str) -> Project {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "name": id,
            "domain": format!("{id}.test"),
            "php_version": "8.3",
            "root_path": root,
            "ssl_enabled": false,
            "public_dir": null,
            "app_type": "blank",
            "created_database": null,
            "setup_options": null,
            "install_status": "ready",
            "created_at": "",
            "updated_at": "",
        }))
        .unwrap()
    }

    #[test]
    fn a_directory_contains_itself_and_its_children() {
        assert!(contains_dir(r"c:\sites\shop", r"c:\sites\shop"));
        assert!(contains_dir(r"c:\sites\shop", r"c:\sites\shop\app\http"));
    }

    /// The prefix trap: a sibling whose name merely starts the same must not
    /// match, or commands in one site would run under another's PHP.
    #[test]
    fn a_sibling_with_a_shared_prefix_does_not_match() {
        assert!(!contains_dir(r"c:\sites\shop", r"c:\sites\shop-admin"));
        assert!(!contains_dir(r"c:\sites\shop", r"c:\sites"));
        assert!(!contains_dir(r"c:\sites\shop", r"c:\other\shop"));
    }

    /// Real directories, because matching goes through the filesystem: two
    /// spellings of one path must resolve to one site.
    #[test]
    fn the_site_is_found_from_a_subdirectory_whatever_the_case() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("shop");
        let deep = root.join("app").join("Http");
        std::fs::create_dir_all(&deep).unwrap();
        let projects = vec![project("shop", &root.to_string_lossy())];

        assert_eq!(site_for(&projects, &root).unwrap().id, "shop");
        assert_eq!(site_for(&projects, &deep).unwrap().id, "shop");
        assert_eq!(
            site_for(&projects, Path::new(&root.to_string_lossy().to_uppercase()))
                .map(|p| p.id.as_str()),
            Some("shop")
        );
    }

    /// A site inside another site: the innermost pin is the one that applies.
    #[test]
    fn the_innermost_site_wins() {
        let tmp = tempfile::tempdir().unwrap();
        let outer = tmp.path().join("outer");
        let inner = outer.join("packages").join("inner");
        std::fs::create_dir_all(&inner).unwrap();
        let projects = vec![
            project("outer", &outer.to_string_lossy()),
            project("inner", &inner.to_string_lossy()),
        ];
        assert_eq!(site_for(&projects, &inner).unwrap().id, "inner");
        assert_eq!(site_for(&projects, &outer).unwrap().id, "outer");
    }

    /// Outside every site there is no project, which is what sends the shim
    /// down the fall-through path instead of picking an arbitrary pin.
    #[test]
    fn outside_every_site_there_is_no_match() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("shop");
        let elsewhere = tmp.path().join("elsewhere");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&elsewhere).unwrap();
        let projects = vec![project("shop", &root.to_string_lossy())];
        assert!(site_for(&projects, &elsewhere).is_none());
    }

    /// A project row whose directory has been deleted must not swallow every
    /// lookup — it can contain nothing.
    #[test]
    fn a_project_whose_directory_is_gone_matches_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let projects = vec![project("ghost", &tmp.path().join("gone").to_string_lossy())];
        assert!(site_for(&projects, tmp.path()).is_none());
    }

    #[test]
    fn find_on_path_applies_the_executable_extensions() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_path_buf();
        std::fs::write(dir.join("thing.cmd"), b"@echo off\r\n").unwrap();
        let found = find_on_path("thing", std::slice::from_ref(&dir)).unwrap();
        assert_eq!(found, dir.join("thing.cmd"));
        assert!(find_on_path("absent", std::slice::from_ref(&dir)).is_none());
    }

    /// The recursion guard: our own shim directory is never a fall-through
    /// candidate, so a shim can never find itself.
    #[test]
    fn our_own_directory_is_recognised_whatever_the_spelling() {
        let ours = PathBuf::from(r"C:\data\kaarrot\bin");
        assert!(same_dir(Path::new(r"c:/data/kaarrot/bin\"), Some(&ours)));
        assert!(!same_dir(Path::new(r"C:\data\kaarrot"), Some(&ours)));
        assert!(!same_dir(Path::new(r"C:\data\kaarrot\bin"), None));
    }
}
