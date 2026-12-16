use std::future::Future;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, Result};

#[must_use]
pub fn staging_dir(data_dir: &Path) -> PathBuf {
    let mut name = data_dir
        .file_name()
        .map(std::ffi::OsStr::to_os_string)
        .unwrap_or_default();
    name.push(".init");
    data_dir.with_file_name(name)
}

pub async fn ensure_initialized<F, Fut>(
    data_dir: &Path,
    is_initialized: fn(&Path) -> bool,
    init: F,
) -> Result<bool>
where
    F: FnOnce(PathBuf) -> Fut,
    Fut: Future<Output = Result<()>>,
{
    if is_initialized(data_dir) {
        return Ok(false);
    }
    if data_dir.exists() {
        if !is_empty_dir(data_dir).await? {
            return Err(anyhow!(
                "{} exists but does not hold an initialised database. Move it aside \
                 (or delete it if it holds nothing you need), then start the server again.",
                data_dir.display()
            ));
        }
        tokio::fs::remove_dir(data_dir).await?;
    }

    let staging = staging_dir(data_dir);
    if staging.exists() {
        tokio::fs::remove_dir_all(&staging).await?;
    }
    if let Some(parent) = staging.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }

    if let Err(e) = init(staging.clone()).await {
        let _ = tokio::fs::remove_dir_all(&staging).await;
        return Err(e);
    }
    if !is_initialized(&staging) {
        let _ = tokio::fs::remove_dir_all(&staging).await;
        return Err(anyhow!(
            "initialisation reported success but left no database in {}",
            staging.display()
        ));
    }
    tokio::fs::rename(&staging, data_dir).await?;
    Ok(true)
}

async fn is_empty_dir(dir: &Path) -> Result<bool> {
    let mut entries = tokio::fs::read_dir(dir).await?;
    Ok(entries.next_entry().await?.is_none())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn has_marker(dir: &Path) -> bool {
        dir.join("marker").is_file()
    }

    async fn write_marker(dir: PathBuf) -> Result<()> {
        tokio::fs::create_dir_all(&dir).await?;
        tokio::fs::write(dir.join("marker"), b"ok").await?;
        Ok(())
    }

    #[test]
    fn staging_sits_beside_the_data_dir() {
        let data = Path::new("root").join("mariadb-data");
        assert_eq!(staging_dir(&data), Path::new("root").join("mariadb-data.init"));
    }

    #[tokio::test]
    async fn a_missing_data_dir_is_initialised_through_staging() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        assert!(ensure_initialized(&data, has_marker, write_marker).await.unwrap());
        assert!(has_marker(&data));
        assert!(!staging_dir(&data).exists(), "staging must be renamed away");
        let ran = ensure_initialized(&data, has_marker, |_| async {
            Err(anyhow!("must not run"))
        })
        .await
        .unwrap();
        assert!(!ran);
    }

    #[tokio::test]
    async fn a_failed_init_leaves_neither_directory_behind() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let err = ensure_initialized(&data, has_marker, |dir| async move {
            tokio::fs::create_dir_all(&dir).await?;
            tokio::fs::write(dir.join("half"), b"").await?;
            Err(anyhow!("init died"))
        })
        .await
        .unwrap_err();
        assert!(err.to_string().contains("init died"));
        assert!(!data.exists());
        assert!(!staging_dir(&data).exists());
    }

    #[tokio::test]
    async fn a_stale_staging_dir_is_replaced() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let staging = staging_dir(&data);
        tokio::fs::create_dir_all(&staging).await.unwrap();
        tokio::fs::write(staging.join("junk"), b"").await.unwrap();
        assert!(ensure_initialized(&data, has_marker, write_marker).await.unwrap());
        assert!(!data.join("junk").exists());
    }

    #[tokio::test]
    async fn a_non_empty_uninitialised_data_dir_is_refused_not_cleared() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        tokio::fs::create_dir_all(&data).await.unwrap();
        tokio::fs::write(data.join("theirs.txt"), b"keep me").await.unwrap();
        let err = ensure_initialized(&data, has_marker, write_marker)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("Move it aside"), "{err}");
        assert!(data.join("theirs.txt").is_file(), "someone's file was removed");
    }

    #[tokio::test]
    async fn an_empty_data_dir_counts_as_absent() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        tokio::fs::create_dir_all(&data).await.unwrap();
        assert!(ensure_initialized(&data, has_marker, write_marker).await.unwrap());
        assert!(has_marker(&data));
    }
}
