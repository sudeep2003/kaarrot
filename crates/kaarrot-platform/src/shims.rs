use std::path::{Path, PathBuf};

use crate::osal::PlatformError;

pub const SHIM_TOOLS: [&str; 3] = ["php", "composer", "wp"];

#[must_use]
pub fn shim_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("bin")
}

#[must_use]
pub fn shim_name(tool: &str) -> String {
    format!("{tool}.cmd")
}

#[must_use]
pub fn shim_body(kaarrot_exe: &Path, tool: &str) -> String {
    format!(
        "@echo off\r\n\"{}\" shim {tool} %*\r\n",
        kaarrot_exe.display()
    )
}

pub fn install(dir: &Path, kaarrot_exe: &Path) -> Result<Vec<PathBuf>, PlatformError> {
    std::fs::create_dir_all(dir).map_err(|source| PlatformError::Io {
        path: dir.to_path_buf(),
        source,
    })?;
    let mut written = Vec::with_capacity(SHIM_TOOLS.len());
    for tool in SHIM_TOOLS {
        let file = dir.join(shim_name(tool));
        std::fs::write(&file, shim_body(kaarrot_exe, tool)).map_err(|source| {
            PlatformError::Io {
                path: file.clone(),
                source,
            }
        })?;
        written.push(file);
    }
    Ok(written)
}

pub fn remove(dir: &Path) -> Result<Vec<PathBuf>, PlatformError> {
    let mut deleted = Vec::new();
    for tool in SHIM_TOOLS {
        let file = dir.join(shim_name(tool));
        match std::fs::remove_file(&file) {
            Ok(()) => deleted.push(file),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(PlatformError::Io {
                    path: file,
                    source,
                })
            }
        }
    }
    let _ = std::fs::remove_dir(dir);
    Ok(deleted)
}

#[must_use]
pub fn installed(dir: &Path) -> Vec<PathBuf> {
    SHIM_TOOLS
        .iter()
        .map(|tool| dir.join(shim_name(tool)))
        .filter(|file| file.is_file())
        .collect()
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

    #[test]
    fn the_body_quotes_a_path_with_spaces_and_forwards_every_argument() {
        let body = shim_body(Path::new(r"C:\Program Files\Kaarrot\kaarrot.exe"), "php");
        assert!(body.starts_with("@echo off\r\n"), "{body}");
        assert!(
            body.contains(r#""C:\Program Files\Kaarrot\kaarrot.exe""#),
            "{body}"
        );
        assert!(body.trim_end().ends_with("%*"), "{body}");
    }

    #[test]
    fn the_body_re_enters_the_cli_with_the_tool_name() {
        let body = shim_body(Path::new(r"C:\k\kaarrot.exe"), "composer");
        assert!(body.contains("shim composer %*"), "{body}");
    }

    #[test]
    fn install_writes_one_shim_per_tool_and_remove_takes_them_all_back() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = shim_dir(tmp.path());
        let exe = Path::new(r"C:\k\kaarrot.exe");

        let written = install(&dir, exe).unwrap();
        assert_eq!(written.len(), SHIM_TOOLS.len());
        assert_eq!(installed(&dir).len(), SHIM_TOOLS.len());
        for tool in SHIM_TOOLS {
            assert!(dir.join(format!("{tool}.cmd")).is_file(), "missing {tool}");
        }

        let deleted = remove(&dir).unwrap();
        assert_eq!(deleted.len(), SHIM_TOOLS.len());
        assert!(installed(&dir).is_empty());
        assert!(!dir.exists(), "an empty shim dir should not be left behind");
    }

    #[test]
    fn install_is_idempotent_and_refreshes_a_stale_body() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = shim_dir(tmp.path());
        install(&dir, Path::new(r"C:\old\kaarrot.exe")).unwrap();
        install(&dir, Path::new(r"C:\new\kaarrot.exe")).unwrap();
        let body = std::fs::read_to_string(dir.join("php.cmd")).unwrap();
        assert!(body.contains(r"C:\new\kaarrot.exe"), "{body}");
        assert!(!body.contains(r"C:\old\kaarrot.exe"), "{body}");
    }

    #[test]
    fn remove_keeps_a_directory_that_holds_anything_else() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = shim_dir(tmp.path());
        install(&dir, Path::new(r"C:\k\kaarrot.exe")).unwrap();
        std::fs::write(dir.join("mine.txt"), b"keep me").unwrap();

        remove(&dir).unwrap();
        assert!(dir.exists());
        assert!(dir.join("mine.txt").is_file());
        assert!(installed(&dir).is_empty());
    }

    #[test]
    fn remove_on_a_directory_that_was_never_installed_is_not_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(remove(&shim_dir(tmp.path())).unwrap().is_empty());
    }
}
