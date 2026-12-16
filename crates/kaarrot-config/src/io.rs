use std::fs;
use std::io::Write;
use std::path::Path;
use std::time::Duration;

use tempfile::NamedTempFile;

use crate::{Config, ConfigError};

pub(crate) fn load(path: &Path) -> Result<Config, ConfigError> {
    let s = fs::read_to_string(path).map_err(|source| ConfigError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    Config::from_toml(&s)
}

pub(crate) fn save(cfg: &Config, path: &Path) -> Result<(), ConfigError> {
    let serialised = cfg.to_toml()?;

    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));

    fs::create_dir_all(parent).map_err(|source| ConfigError::Io {
        path: path.to_path_buf(),
        source,
    })?;

    let mut tmp = NamedTempFile::new_in(parent).map_err(|source| ConfigError::Io {
        path: path.to_path_buf(),
        source,
    })?;

    tmp.write_all(serialised.as_bytes())
        .and_then(|()| tmp.flush())
        .map_err(|source| ConfigError::Io {
            path: path.to_path_buf(),
            source,
        })?;

    let mut attempts = 1;
    loop {
        match tmp.persist(path) {
            Ok(_) => return Ok(()),
            Err(e)
                if e.error.kind() == std::io::ErrorKind::PermissionDenied
                    && attempts < PERSIST_ATTEMPTS
                    && !path.is_dir() =>
            {
                attempts += 1;
                std::thread::sleep(PERSIST_RETRY_DELAY);
                tmp = e.file;
            }
            Err(e) => {
                return Err(ConfigError::Io {
                    path: path.to_path_buf(),
                    source: e.error,
                })
            }
        }
    }
}

const PERSIST_ATTEMPTS: u32 = 10;

const PERSIST_RETRY_DELAY: Duration = Duration::from_millis(20);
