pub mod bun;
pub mod composer;
pub mod external;
pub mod laravel;
pub mod node;
pub mod wp_cli;

use std::path::{Path, PathBuf};

use kaarrot_ipc::base::ToolStatus;
use kaarrot_php::base::Downloader;
use kaarrot_platform::PlatformDirs;

use crate::base::ext_install::sha256_hex;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Composer,
    Node,
    Bun,
    Laravel,
    WpCli,
}

const VERSION_MARKER: &str = ".version";

impl Tool {
    pub const ALL: [Tool; 5] = [
        Tool::Composer,
        Tool::Node,
        Tool::Bun,
        Tool::Laravel,
        Tool::WpCli,
    ];

    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Tool::Composer => "composer",
            Tool::Node => "node",
            Tool::Bun => "bun",
            Tool::Laravel => "laravel",
            Tool::WpCli => "wp-cli",
        }
    }

    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Tool::Composer => "Composer",
            Tool::Node => "Node.js",
            Tool::Bun => "Bun",
            Tool::Laravel => "Laravel Installer",
            Tool::WpCli => "WP-CLI",
        }
    }

    #[must_use]
    pub const fn primary_bin(self) -> &'static str {
        match self {
            Tool::Composer => "composer",
            Tool::Node => "node",
            Tool::Bun => "bun",
            Tool::Laravel => "laravel",
            Tool::WpCli => "wp",
        }
    }

    #[must_use]
    pub const fn exposed_bins(self) -> &'static [&'static str] {
        match self {
            Tool::Composer => &["composer"],
            Tool::Node => &["node", "npm", "npx"],
            Tool::Bun => &["bun", "bunx"],
            Tool::Laravel => &["laravel"],
            Tool::WpCli => &["wp"],
        }
    }

    #[must_use]
    pub const fn accepts_external(self) -> bool {
        match self {
            Tool::Composer | Tool::Node | Tool::Bun | Tool::Laravel => true,
            Tool::WpCli => false,
        }
    }

    #[must_use]
    pub fn parse(id: &str) -> Option<Tool> {
        Self::ALL.into_iter().find(|t| t.id() == id)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ToolError {
    #[error("download failed: {0}")]
    Download(String),
    #[error("integrity check failed: {0}")]
    Sha256Mismatch(String),
    #[error("unpack failed: {0}")]
    Unpack(String),
    #[error("{0} is not available for this platform")]
    UnsupportedHost(&'static str),
    #[error("{0}")]
    Io(String),
    #[error("unknown tool {0:?}")]
    Unknown(String),
}

pub(crate) fn tool_dir(dirs: &PlatformDirs, tool: Tool) -> PathBuf {
    dirs.data.join("tools").join(tool.id())
}

pub(crate) fn bin_dir(dirs: &PlatformDirs) -> PathBuf {
    dirs.data.join("bin")
}

pub(crate) fn installed_version(dirs: &PlatformDirs, tool: Tool) -> Option<String> {
    let v = std::fs::read_to_string(tool_dir(dirs, tool).join(VERSION_MARKER)).ok()?;
    let v = v.trim().to_owned();
    if v.is_empty() {
        None
    } else {
        Some(v)
    }
}

#[must_use]
pub fn status(dirs: &PlatformDirs, tool: Tool) -> ToolStatus {
    let version = installed_version(dirs, tool);
    ToolStatus {
        id: tool.id().to_owned(),
        display_name: tool.display_name().to_owned(),
        installed: version.is_some(),
        version,
        binaries: tool
            .exposed_bins()
            .iter()
            .map(|s| (*s).to_owned())
            .collect(),
        external: false,
        external_path: None,
    }
}

#[must_use]
pub fn list_status(dirs: &PlatformDirs) -> Vec<ToolStatus> {
    Tool::ALL.iter().map(|&t| status(dirs, t)).collect()
}

pub type ProgressTx = tokio::sync::mpsc::UnboundedSender<String>;

fn note(progress: Option<&ProgressTx>, msg: impl Into<String>) {
    if let Some(tx) = progress {
        let _ = tx.send(msg.into());
    }
}

pub async fn install(
    tool: Tool,
    dirs: &PlatformDirs,
    dl: &dyn Downloader,
    progress: Option<&ProgressTx>,
) -> Result<(), ToolError> {
    note(progress, format!("Installing {}…", tool.display_name()));
    let result = match tool {
        Tool::Composer => composer::install(dirs, dl).await,
        Tool::Node => node::install(dirs, dl).await,
        Tool::Bun => bun::install(dirs, dl).await,
        Tool::Laravel => laravel::install(dirs, progress).await,
        Tool::WpCli => wp_cli::install(dirs, progress).await,
    };
    match &result {
        Ok(()) => note(progress, format!("Installed {}", tool.display_name())),
        Err(e) => note(progress, format!("Error: {e}")),
    }
    result
}

pub fn uninstall(dirs: &PlatformDirs, tool: Tool) -> Result<(), ToolError> {
    let d = tool_dir(dirs, tool);
    if d.exists() {
        std::fs::remove_dir_all(&d).map_err(|e| ToolError::Io(format!("{}: {e}", d.display())))?;
    }
    Ok(())
}

#[cfg(unix)]
fn shim_links(dirs: &PlatformDirs, tool: Tool, kaarrot_bin: &Path) -> Vec<(String, PathBuf)> {
    match tool {
        Tool::Composer => vec![("composer".to_owned(), kaarrot_bin.to_path_buf())],
        Tool::Node => node::shim_links(dirs),
        Tool::Bun => bun::shim_links(dirs),
        Tool::Laravel => vec![("laravel".to_owned(), kaarrot_bin.to_path_buf())],
        Tool::WpCli => vec![("wp".to_owned(), kaarrot_bin.to_path_buf())],
    }
}

#[cfg(unix)]
pub fn reconcile_tool_shims(dirs: &PlatformDirs, kaarrot_bin: &Path) -> Result<(), ToolError> {
    let bin = bin_dir(dirs);
    std::fs::create_dir_all(&bin).map_err(|e| ToolError::Io(format!("{}: {e}", bin.display())))?;

    for &tool in &Tool::ALL {
        if installed_version(dirs, tool).is_some() {
            for (name, target) in shim_links(dirs, tool, kaarrot_bin) {
                crate::base::php_install::place_symlink(&bin.join(&name), &target)
                    .map_err(|e| ToolError::Io(e.to_string()))?;
            }
        } else {
            for &name in tool.exposed_bins() {
                let p = bin.join(name);
                let is_link =
                    std::fs::symlink_metadata(&p).is_ok_and(|m| m.file_type().is_symlink());
                if is_link {
                    let _ = std::fs::remove_file(&p);
                }
            }
        }
    }
    Ok(())
}

#[cfg(not(unix))]
pub fn reconcile_tool_shims(_dirs: &PlatformDirs, _kaarrot_bin: &Path) -> Result<(), ToolError> {
    Ok(())
}

pub(crate) fn sha_for_asset(sums_text: &str, exact_filename: &str) -> Option<String> {
    for raw in sums_text.lines() {
        let line = raw.trim_start_matches('\u{feff}').trim();
        let mut parts = line.split_whitespace();
        let hex = parts.next()?;
        let Some(name) = parts.last() else { continue };
        let name = name.strip_prefix('*').unwrap_or(name);
        if name == exact_filename && hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Some(hex.to_ascii_lowercase());
        }
    }
    None
}

pub(crate) fn verify_sha256(bytes: &[u8], want_sha: &str, label: &str) -> Result<(), ToolError> {
    let got = sha256_hex(bytes);
    if got.eq_ignore_ascii_case(want_sha) {
        Ok(())
    } else {
        Err(ToolError::Sha256Mismatch(format!(
            "{label}: got {got}, want {want_sha}"
        )))
    }
}

#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) fn extract_root_dir(dir: &Path) -> Result<PathBuf, ToolError> {
    let mut found: Option<PathBuf> = None;
    let entries =
        std::fs::read_dir(dir).map_err(|e| ToolError::Unpack(format!("{}: {e}", dir.display())))?;
    for entry in entries.flatten() {
        if entry.path().is_dir() {
            if found.is_some() {
                return Err(ToolError::Unpack(format!(
                    "expected one top-level dir in {}, found multiple",
                    dir.display()
                )));
            }
            found = Some(entry.path());
        }
    }
    found.ok_or_else(|| ToolError::Unpack(format!("no top-level dir in {}", dir.display())))
}

pub(crate) fn stage_and_swap(
    dirs: &PlatformDirs,
    tool: Tool,
    version: &str,
    unpack: impl FnOnce(&Path) -> Result<(), ToolError>,
) -> Result<(), ToolError> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);

    let tools_root = dirs.data.join("tools");
    std::fs::create_dir_all(&tools_root)
        .map_err(|e| ToolError::Io(format!("{}: {e}", tools_root.display())))?;
    let staging = tools_root.join(format!(
        ".staging-{}-{}-{seq}",
        tool.id(),
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging)
        .map_err(|e| ToolError::Io(format!("{}: {e}", staging.display())))?;

    let result = (|| {
        unpack(&staging)?;
        let marker = staging.join(VERSION_MARKER);
        std::fs::write(&marker, version)
            .map_err(|e| ToolError::Io(format!("{}: {e}", marker.display())))
    })();
    if let Err(e) = result {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(e);
    }

    let final_dir = tool_dir(dirs, tool);
    let backup = tools_root.join(format!(
        ".previous-{}-{}-{seq}",
        tool.id(),
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&backup);
    if final_dir.exists() {
        if let Err(e) = std::fs::rename(&final_dir, &backup) {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(ToolError::Io(format!("{}: {e}", final_dir.display())));
        }
    }
    if let Err(e) = std::fs::rename(&staging, &final_dir) {
        if backup.exists() {
            let _ = std::fs::rename(&backup, &final_dir);
        }
        let _ = std::fs::remove_dir_all(&staging);
        return Err(ToolError::Io(format!("{}: {e}", final_dir.display())));
    }
    let _ = std::fs::remove_dir_all(&backup);
    Ok(())
}

pub(crate) async fn drain<R: tokio::io::AsyncRead + Unpin>(
    pipe: Option<R>,
    progress: Option<ProgressTx>,
) {
    use tokio::io::{AsyncBufReadExt, BufReader};
    let Some(pipe) = pipe else { return };
    let mut lines = BufReader::new(pipe).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        if let Some(tx) = &progress {
            let _ = tx.send(line);
        }
    }
}

pub(crate) fn move_dir_contents(from: &Path, to: &Path) -> Result<(), ToolError> {
    let entries =
        std::fs::read_dir(from).map_err(|e| ToolError::Io(format!("{}: {e}", from.display())))?;
    for entry in entries {
        let entry = entry.map_err(|e| ToolError::Io(e.to_string()))?;
        let dest = to.join(entry.file_name());
        std::fs::rename(entry.path(), &dest)
            .map_err(|e| ToolError::Io(format!("{}: {e}", dest.display())))?;
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_ids_round_trip() {
        for t in Tool::ALL {
            assert_eq!(Tool::parse(t.id()), Some(t));
        }
        assert_eq!(Tool::parse("yarn"), None);
    }

    #[test]
    fn tool_metadata_is_consistent() {
        for t in Tool::ALL {
            assert!(!t.display_name().is_empty());
            assert!(!t.primary_bin().is_empty());
            assert!(
                t.exposed_bins().contains(&t.primary_bin()),
                "{t:?} primary_bin not in exposed_bins",
            );
        }
        assert_eq!(Tool::Node.exposed_bins(), &["node", "npm", "npx"]);
        assert_eq!(Tool::Bun.exposed_bins(), &["bun", "bunx"]);
        assert_eq!(Tool::Composer.primary_bin(), "composer");
        assert_eq!(Tool::Laravel.display_name(), "Laravel Installer");
    }

    #[test]
    fn wp_cli_never_accepts_an_external_copy() {
        assert!(!Tool::WpCli.accepts_external());
        for t in Tool::ALL {
            if t != Tool::WpCli {
                assert!(t.accepts_external(), "{t:?} should accept an external copy");
            }
        }
    }

    #[test]
    fn installed_version_ignores_blank_marker() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = dirs_in(tmp.path());
        let d = tool_dir(&dirs, Tool::Composer);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join(VERSION_MARKER), "   \n").unwrap();
        assert_eq!(installed_version(&dirs, Tool::Composer), None);
        std::fs::write(d.join(VERSION_MARKER), "  2.10.1\n").unwrap();
        assert_eq!(
            installed_version(&dirs, Tool::Composer).as_deref(),
            Some("2.10.1")
        );
    }

    #[test]
    fn uninstall_removes_tool_dir_and_is_idempotent() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = dirs_in(tmp.path());
        let d = tool_dir(&dirs, Tool::Bun);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join(VERSION_MARKER), "bun-v1.0.0").unwrap();
        uninstall(&dirs, Tool::Bun).unwrap();
        assert!(!d.exists());
        uninstall(&dirs, Tool::Bun).unwrap();
    }

    #[test]
    fn list_status_covers_every_tool() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = dirs_in(tmp.path());
        let all = list_status(&dirs);
        assert_eq!(all.len(), Tool::ALL.len());
        assert!(all.iter().all(|s| !s.installed && !s.external));
    }

    #[test]
    fn sha_for_asset_matches_exact_filename_among_decoys() {
        let h = "a".repeat(64);
        let want = "b".repeat(64);
        let body = format!(
            "\u{feff}{h}  bun-linux-x64-baseline.zip\r\n\
             {h}  bun-linux-x64-musl.zip\n\
             {want} *bun-linux-x64.zip\n\
             {h}  bun-linux-x64-profile.zip\n",
        );
        assert_eq!(
            sha_for_asset(&body, "bun-linux-x64.zip").as_deref(),
            Some(want.as_str())
        );
        assert_eq!(sha_for_asset(&body, "bun-darwin-aarch64.zip"), None);
    }

    #[test]
    fn sha_for_asset_rejects_non_hex() {
        let body = "nothex  node-v1-darwin-arm64.tar.gz\n";
        assert_eq!(sha_for_asset(body, "node-v1-darwin-arm64.tar.gz"), None);
    }

    fn dirs_in(tmp: &std::path::Path) -> PlatformDirs {
        PlatformDirs {
            config: tmp.join("c"),
            data: tmp.join("d"),
            state: tmp.join("s"),
            cache: tmp.join("ca"),
            runtime: tmp.join("r"),
        }
    }

    #[test]
    fn status_reflects_marker() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = dirs_in(tmp.path());
        let s = status(&dirs, Tool::Node);
        assert!(!s.installed);
        assert_eq!(s.binaries, vec!["node", "npm", "npx"]);
        let d = tool_dir(&dirs, Tool::Node);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join(VERSION_MARKER), "v24.17.0").unwrap();
        let s = status(&dirs, Tool::Node);
        assert!(s.installed);
        assert_eq!(s.version.as_deref(), Some("v24.17.0"));
    }

    #[test]
    fn extract_root_dir_requires_exactly_one() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        assert!(extract_root_dir(root).is_err());
        std::fs::create_dir(root.join("node-v24.17.0-darwin-arm64")).unwrap();
        std::fs::write(root.join(".version"), "x").unwrap();
        assert_eq!(
            extract_root_dir(root).unwrap(),
            root.join("node-v24.17.0-darwin-arm64")
        );
        std::fs::create_dir(root.join("second")).unwrap();
        assert!(extract_root_dir(root).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn reconcile_creates_and_prunes_tool_shims() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = dirs_in(tmp.path());
        let kaarrot_bin = tmp.path().join("kaarrot");
        std::fs::write(&kaarrot_bin, b"#!fake").unwrap();
        let bin = bin_dir(&dirs);

        let node_root = tool_dir(&dirs, Tool::Node).join("node-v24.17.0-darwin-arm64");
        std::fs::create_dir_all(node_root.join("bin")).unwrap();
        std::fs::write(node_root.join("bin").join("node"), b"n").unwrap();
        std::fs::write(node_root.join("bin").join("npm"), b"m").unwrap();
        std::fs::write(node_root.join("bin").join("npx"), b"x").unwrap();
        std::fs::write(tool_dir(&dirs, Tool::Node).join(VERSION_MARKER), "v24.17.0").unwrap();
        let composer_dir = tool_dir(&dirs, Tool::Composer);
        std::fs::create_dir_all(&composer_dir).unwrap();
        std::fs::write(composer_dir.join("composer.phar"), b"phar").unwrap();
        std::fs::write(composer_dir.join(VERSION_MARKER), "2.10.1").unwrap();

        std::fs::create_dir_all(&bin).unwrap();
        std::os::unix::fs::symlink(&kaarrot_bin, bin.join("bun")).unwrap();

        reconcile_tool_shims(&dirs, &kaarrot_bin).unwrap();

        assert_eq!(
            std::fs::read_link(bin.join("node")).unwrap(),
            node_root.join("bin").join("node")
        );
        assert!(bin.join("npm").exists());
        assert!(bin.join("npx").exists());
        assert_eq!(std::fs::read_link(bin.join("composer")).unwrap(), kaarrot_bin);
        assert!(!bin.join("bun").exists());
    }

    #[test]
    fn stage_and_swap_places_and_replaces() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = dirs_in(tmp.path());
        stage_and_swap(&dirs, Tool::Bun, "bun-v1.0.0", |s| {
            std::fs::create_dir(s.join("bun-darwin-aarch64")).unwrap();
            std::fs::write(s.join("bun-darwin-aarch64").join("bun"), b"v1").unwrap();
            Ok(())
        })
        .unwrap();
        assert_eq!(
            installed_version(&dirs, Tool::Bun).as_deref(),
            Some("bun-v1.0.0")
        );
        stage_and_swap(&dirs, Tool::Bun, "bun-v1.1.0", |s| {
            std::fs::create_dir(s.join("bun-darwin-aarch64")).unwrap();
            std::fs::write(s.join("bun-darwin-aarch64").join("bun"), b"v2").unwrap();
            Ok(())
        })
        .unwrap();
        assert_eq!(
            installed_version(&dirs, Tool::Bun).as_deref(),
            Some("bun-v1.1.0")
        );
        assert!(extract_root_dir(&tool_dir(&dirs, Tool::Bun)).is_ok());
    }

    #[test]
    fn move_dir_contents_moves_all_entries() {
        let tmp = tempfile::tempdir().unwrap();
        let from = tmp.path().join("from");
        let to = tmp.path().join("to");
        std::fs::create_dir_all(from.join("vendor")).unwrap();
        std::fs::write(from.join("composer.json"), b"{}").unwrap();
        std::fs::create_dir_all(&to).unwrap();
        move_dir_contents(&from, &to).unwrap();
        assert!(to.join("vendor").is_dir());
        assert!(to.join("composer.json").is_file());
    }
}
