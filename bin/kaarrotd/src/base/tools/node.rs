use std::path::Path;
#[cfg(unix)]
use std::path::PathBuf;

use serde::Deserialize;

use kaarrot_php::base::{is_safe_member, Downloader};
use kaarrot_platform::PlatformDirs;

#[cfg(unix)]
use super::{extract_root_dir, tool_dir};
use super::{sha_for_asset, stage_and_swap, verify_sha256, Tool, ToolError};

const DIST_INDEX: &str = "https://nodejs.org/dist/index.json";
const DIST_BASE: &str = "https://nodejs.org/dist";

#[derive(Debug, Deserialize)]
struct Release {
    version: String,
    lts: serde_json::Value,
}

fn host_platform() -> Option<&'static str> {
    Some(
        match (std::env::consts::OS, std::env::consts::ARCH) {
            ("macos", "aarch64") => "darwin-arm64",
            ("macos", "x86_64") => "darwin-x64",
            ("linux", "x86_64") => "linux-x64",
            ("linux", "aarch64") => "linux-arm64",
            _ => return None,
        },
    )
}

fn latest_lts(index_json: &[u8]) -> Option<String> {
    let releases: Vec<Release> = serde_json::from_slice(index_json).ok()?;
    releases
        .into_iter()
        .find(|r| r.lts.as_str().is_some())
        .map(|r| r.version)
}

pub async fn install(dirs: &PlatformDirs, dl: &dyn Downloader) -> Result<(), ToolError> {
    let plat = host_platform().ok_or(ToolError::UnsupportedHost("Node.js"))?;
    let index = dl
        .download(DIST_INDEX)
        .await
        .map_err(|e| ToolError::Download(format!("node index.json: {e}")))?;
    let version = latest_lts(&index)
        .ok_or_else(|| ToolError::Download("node: no LTS release found".to_owned()))?;

    let asset = format!("node-{version}-{plat}.tar.gz");
    let tarball_url = format!("{DIST_BASE}/{version}/{asset}");
    let sums_url = format!("{DIST_BASE}/{version}/SHASUMS256.txt");

    let sums = dl
        .download(&sums_url)
        .await
        .map_err(|e| ToolError::Download(format!("node SHASUMS256.txt: {e}")))?;
    let want_sha = sha_for_asset(&String::from_utf8_lossy(&sums), &asset)
        .ok_or_else(|| ToolError::Download(format!("node: {asset} not in SHASUMS256.txt")))?;

    let bytes = dl
        .download(&tarball_url)
        .await
        .map_err(|e| ToolError::Download(format!("{asset}: {e}")))?;
    verify_sha256(&bytes, &want_sha, &asset)?;

    stage_and_swap(dirs, Tool::Node, &version, |staging| {
        unpack_tar_gz(&bytes, staging, &asset)
    })?;
    tracing::info!(version = %version, "installed Node.js");
    Ok(())
}

#[cfg(unix)]
pub(crate) fn shim_links(dirs: &PlatformDirs) -> Vec<(String, PathBuf)> {
    let Ok(root) = extract_root_dir(&tool_dir(dirs, Tool::Node)) else {
        return Vec::new();
    };
    let bin = root.join("bin");
    ["node", "npm", "npx"]
        .into_iter()
        .map(|n| (n.to_owned(), bin.join(n)))
        .collect()
}

fn unpack_tar_gz(gz_bytes: &[u8], dest: &Path, label: &str) -> Result<(), ToolError> {
    let decoder = flate2::read::GzDecoder::new(gz_bytes);
    let mut archive = tar::Archive::new(decoder);
    archive.set_preserve_permissions(true);
    let entries = archive
        .entries()
        .map_err(|e| ToolError::Unpack(format!("{label}: {e}")))?;
    for entry in entries {
        let mut entry = entry.map_err(|e| ToolError::Unpack(format!("{label}: {e}")))?;
        let path = entry
            .path()
            .map_err(|e| ToolError::Unpack(format!("{label}: {e}")))?
            .into_owned();
        let name = path.to_string_lossy().into_owned();
        if !is_safe_member(&name) {
            return Err(ToolError::Unpack(format!("unsafe archive member {name:?}")));
        }
        let out = dest.join(&path);
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| ToolError::Unpack(format!("{}: {e}", parent.display())))?;
        }
        entry
            .unpack(&out)
            .map_err(|e| ToolError::Unpack(format!("{name}: {e}")))?;
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn latest_lts_picks_first_string_lts() {
        let json = br#"[
            {"version":"v26.3.1","lts":false},
            {"version":"v24.17.0","lts":"Krypton"},
            {"version":"v22.9.0","lts":"Jod"}
        ]"#;
        assert_eq!(latest_lts(json).as_deref(), Some("v24.17.0"));
    }

    #[test]
    fn latest_lts_none_when_no_lts() {
        let json = br#"[{"version":"v26.0.0","lts":false}]"#;
        assert_eq!(latest_lts(json), None);
    }

    #[test]
    fn host_platform_known() {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        assert!(host_platform().is_some());
        #[cfg(target_os = "windows")]
        assert_eq!(
            host_platform(),
            None,
            "Node ships a .zip on Windows; a token without the zip path would 404"
        );
    }
}
