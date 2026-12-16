use std::path::{Path, PathBuf};

use tokio::sync::Mutex;
use crate::types::{MailDetail, MailSummary};

use crate::error::MailError;
use crate::pure::{mime, retention};

const CAPTURED_CHANNEL: usize = 256;

pub struct Store {
    dir: PathBuf,
    cap: usize,
    inner: Mutex<Inner>,
    captured: tokio::sync::broadcast::Sender<MailSummary>,
}

struct Inner {
    entries: Vec<MailSummary>,
    next_id: u64,
}

impl Store {
    pub fn open(dir: PathBuf) -> Result<Self, MailError> {
        Self::open_with_cap(dir, retention::DEFAULT_CAP)
    }

    pub fn open_with_cap(dir: PathBuf, cap: usize) -> Result<Self, MailError> {
        std::fs::create_dir_all(&dir).map_err(|source| MailError::Io {
            path: dir.clone(),
            source,
        })?;
        let entries = load_index(&dir)?;
        let max_index = entries
            .iter()
            .filter_map(|e| e.id.parse::<u64>().ok())
            .max();
        let max_disk = max_eml_id(&dir);
        let next_id = max_index.max(max_disk).map_or(0, |m| m + 1);
        let (captured, _) = tokio::sync::broadcast::channel(CAPTURED_CHANNEL);
        Ok(Self {
            dir,
            cap,
            inner: Mutex::new(Inner { entries, next_id }),
            captured,
        })
    }

    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<MailSummary> {
        self.captured.subscribe()
    }

    pub async fn append(&self, raw: &[u8]) -> Result<(), MailError> {
        let mut inner = self.inner.lock().await;
        let id = format!("{:06}", inner.next_id);
        inner.next_id += 1;

        let eml = self.eml_path(&id);
        tokio::fs::write(&eml, raw)
            .await
            .map_err(|source| MailError::Io { path: eml, source })?;

        let summary = mime::summary(&id, raw);
        inner.entries.push(summary.clone());

        let evict = retention::evict_count(inner.entries.len(), self.cap);
        for old in inner.entries.drain(0..evict).collect::<Vec<_>>() {
            let p = self.eml_path(&old.id);
            let _ = tokio::fs::remove_file(&p).await;
        }

        self.write_index(&inner.entries).await?;
        let _ = self.captured.send(summary);
        Ok(())
    }

    pub async fn list(&self) -> Vec<MailSummary> {
        let inner = self.inner.lock().await;
        inner.entries.iter().rev().cloned().collect()
    }

    pub async fn count(&self) -> u32 {
        let inner = self.inner.lock().await;
        u32::try_from(inner.entries.len()).unwrap_or(u32::MAX)
    }

    pub async fn counts(&self) -> (u32, u32) {
        let inner = self.inner.lock().await;
        let total = u32::try_from(inner.entries.len()).unwrap_or(u32::MAX);
        let unread =
            u32::try_from(inner.entries.iter().filter(|e| !e.read).count()).unwrap_or(u32::MAX);
        (total, unread)
    }

    pub async fn get(&self, id: &str) -> Result<Option<MailDetail>, MailError> {
        let inner = self.inner.lock().await;
        if !inner.entries.iter().any(|e| e.id == id) {
            return Ok(None);
        }
        let eml = self.eml_path(id);
        let raw = tokio::fs::read(&eml)
            .await
            .map_err(|source| MailError::Io { path: eml, source })?;
        Ok(Some(mime::detail(id, &raw)))
    }

    pub async fn raw(&self, id: &str) -> Result<Option<Vec<u8>>, MailError> {
        let inner = self.inner.lock().await;
        if !inner.entries.iter().any(|e| e.id == id) {
            return Ok(None);
        }
        let eml = self.eml_path(id);
        tokio::fs::read(&eml)
            .await
            .map(Some)
            .map_err(|source| MailError::Io { path: eml, source })
    }

    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub async fn delete_many(&self, ids: &[String]) -> Result<usize, MailError> {
        let mut inner = self.inner.lock().await;
        let remove: std::collections::HashSet<&str> = ids.iter().map(String::as_str).collect();
        let (drop, keep): (Vec<MailSummary>, Vec<MailSummary>) = std::mem::take(&mut inner.entries)
            .into_iter()
            .partition(|e| remove.contains(e.id.as_str()));
        inner.entries = keep;
        let removed = drop.len();
        if removed == 0 {
            return Ok(0);
        }
        for e in drop {
            let p = self.eml_path(&e.id);
            let _ = tokio::fs::remove_file(&p).await;
        }
        self.write_index(&inner.entries).await?;
        Ok(removed)
    }

    pub async fn mark_read(&self, ids: &[String]) -> Result<(), MailError> {
        let mut inner = self.inner.lock().await;
        let target: std::collections::HashSet<&str> = ids.iter().map(String::as_str).collect();
        let mut changed = false;
        for e in &mut inner.entries {
            if !e.read && target.contains(e.id.as_str()) {
                e.read = true;
                changed = true;
            }
        }
        if !changed {
            return Ok(());
        }
        self.write_index(&inner.entries).await
    }

    pub async fn clear(&self) -> Result<(), MailError> {
        let mut inner = self.inner.lock().await;
        for e in inner.entries.drain(..).collect::<Vec<_>>() {
            let p = self.eml_path(&e.id);
            let _ = tokio::fs::remove_file(&p).await;
        }
        self.write_index(&inner.entries).await
    }

    fn eml_path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.eml"))
    }

    async fn write_index(&self, entries: &[MailSummary]) -> Result<(), MailError> {
        let path = self.dir.join("index.json");
        let tmp = self.dir.join("index.json.tmp");
        let json = serde_json::to_vec_pretty(entries)?;
        tokio::fs::write(&tmp, &json)
            .await
            .map_err(|source| MailError::Io {
                path: tmp.clone(),
                source,
            })?;
        tokio::fs::rename(&tmp, &path)
            .await
            .map_err(|source| MailError::Io { path, source })
    }
}

fn max_eml_id(dir: &Path) -> Option<u64> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name();
            let name = name.to_str()?;
            name.strip_suffix(".eml")?.parse::<u64>().ok()
        })
        .max()
}

fn load_index(dir: &Path) -> Result<Vec<MailSummary>, MailError> {
    let path = dir.join("index.json");
    match std::fs::read(&path) {
        Ok(bytes) => match serde_json::from_slice(&bytes) {
            Ok(entries) => Ok(entries),
            Err(e) => {
                tracing::warn!(path = %path.display(), error = %e, "mail index corrupt; starting empty");
                Ok(Vec::new())
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(source) => Err(MailError::Io { path, source }),
    }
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

    fn msg(subject: &str) -> Vec<u8> {
        format!("From: a@b.c\r\nTo: d@e.f\r\nSubject: {subject}\r\n\r\nbody\r\n").into_bytes()
    }

    #[tokio::test]
    async fn append_list_get_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().to_path_buf()).unwrap();
        store.append(&msg("First")).await.unwrap();
        store.append(&msg("Second")).await.unwrap();

        let list = store.list().await;
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].subject, "Second");
        assert_eq!(list[1].subject, "First");
        assert_eq!(store.count().await, 2);

        let detail = store.get(&list[0].id).await.unwrap().unwrap();
        assert_eq!(detail.subject, "Second");
        assert!(store.get("999999").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn raw_returns_the_verbatim_bytes_and_none_for_unknown_ids() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().to_path_buf()).unwrap();
        let sent = msg("Verbatim");
        store.append(&sent).await.unwrap();

        let id = &store.list().await[0].id;
        assert_eq!(store.raw(id).await.unwrap().as_deref(), Some(sent.as_slice()));
        assert!(store.raw("999999").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn raw_refuses_an_id_that_is_not_in_the_index() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("secret.txt"), b"top secret").unwrap();
        let store = Store::open(dir.path().to_path_buf()).unwrap();

        for hostile in ["../secret.txt", "..\\secret.txt", "secret.txt", "000000"] {
            assert!(
                store.raw(hostile).await.unwrap().is_none(),
                "{hostile} must not resolve"
            );
        }
    }

    #[tokio::test]
    async fn dir_reports_the_directory_the_store_was_opened_at() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().to_path_buf()).unwrap();
        assert_eq!(store.dir(), dir.path());

        store.append(&msg("A")).await.unwrap();
        let id = &store.list().await[0].id;
        assert!(store.dir().join(format!("{id}.eml")).is_file());
    }

    #[tokio::test]
    async fn clear_empties_but_keeps_id_monotonic() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().to_path_buf()).unwrap();
        store.append(&msg("A")).await.unwrap();
        store.clear().await.unwrap();
        assert_eq!(store.count().await, 0);
        store.append(&msg("B")).await.unwrap();
        assert_eq!(store.list().await[0].id, "000001");
    }

    #[tokio::test]
    async fn a_subscriber_hears_each_capture_after_it_is_committed() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().to_path_buf()).unwrap();
        let mut heard = store.subscribe();

        store.append(&msg("first")).await.unwrap();
        store.append(&msg("second")).await.unwrap();

        let one = heard.recv().await.unwrap();
        assert_eq!(one.subject, "first");
        assert!(dir.path().join(format!("{}.eml", one.id)).exists());
        assert_eq!(heard.recv().await.unwrap().subject, "second");
        assert!(heard.try_recv().is_err());
    }

    #[tokio::test]
    async fn delete_many_removes_only_the_given_ids() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().to_path_buf()).unwrap();
        for s in ["a", "b", "c"] {
            store.append(&msg(s)).await.unwrap();
        }
        let removed = store
            .delete_many(&["000000".to_string(), "000002".to_string()])
            .await
            .unwrap();
        assert_eq!(removed, 2);
        let list = store.list().await;
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].subject, "b");
        assert!(!dir.path().join("000000.eml").exists());
        assert!(dir.path().join("000001.eml").exists());
        assert!(!dir.path().join("000002.eml").exists());
        assert_eq!(store.delete_many(&["999999".to_string()]).await.unwrap(), 0);
        assert_eq!(store.count().await, 1);
    }

    #[tokio::test]
    async fn retention_cap_evicts_oldest() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_with_cap(dir.path().to_path_buf(), 2).unwrap();
        for s in ["one", "two", "three"] {
            store.append(&msg(s)).await.unwrap();
        }
        let list = store.list().await;
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].subject, "three");
        assert_eq!(list[1].subject, "two");
        assert!(!dir.path().join("000000.eml").exists());
    }

    #[tokio::test]
    async fn reopen_loads_existing_index() {
        let dir = tempfile::tempdir().unwrap();
        {
            let store = Store::open(dir.path().to_path_buf()).unwrap();
            store.append(&msg("Persisted")).await.unwrap();
        }
        let store = Store::open(dir.path().to_path_buf()).unwrap();
        let list = store.list().await;
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].subject, "Persisted");
        store.append(&msg("Next")).await.unwrap();
        assert_eq!(store.list().await[0].id, "000001");
    }

    #[tokio::test]
    async fn next_id_skips_orphaned_eml_not_in_index() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("000007.eml"), msg("orphan")).unwrap();
        let store = Store::open(dir.path().to_path_buf()).unwrap();
        store.append(&msg("fresh")).await.unwrap();
        assert_eq!(store.list().await[0].id, "000008");
    }

    #[tokio::test]
    async fn concurrent_appends_do_not_lose_updates() {
        let dir = tempfile::tempdir().unwrap();
        let store = std::sync::Arc::new(Store::open(dir.path().to_path_buf()).unwrap());
        let mut handles = Vec::new();
        for i in 0..20 {
            let s = store.clone();
            handles.push(tokio::spawn(async move {
                s.append(&msg(&format!("m{i}"))).await.unwrap();
            }));
        }
        for h in handles {
            h.await.unwrap();
        }
        assert_eq!(store.count().await, 20);
    }

    #[tokio::test]
    async fn append_starts_unread() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().to_path_buf()).unwrap();
        store.append(&msg("A")).await.unwrap();
        store.append(&msg("B")).await.unwrap();
        assert!(store.list().await.iter().all(|e| !e.read));
        assert_eq!(store.counts().await, (2, 2));
    }

    #[tokio::test]
    async fn mark_read_marks_only_given_ids_and_persists() {
        let dir = tempfile::tempdir().unwrap();
        {
            let store = Store::open(dir.path().to_path_buf()).unwrap();
            store.append(&msg("a")).await.unwrap();
            store.append(&msg("b")).await.unwrap();
            store.append(&msg("c")).await.unwrap();
            store
                .mark_read(&["000000".to_string(), "000002".to_string()])
                .await
                .unwrap();
        }
        let store = Store::open(dir.path().to_path_buf()).unwrap();
        let list = store.list().await;
        let read: std::collections::HashMap<&str, bool> =
            list.iter().map(|e| (e.id.as_str(), e.read)).collect();
        assert!(read["000000"]);
        assert!(!read["000001"]);
        assert!(read["000002"]);
    }

    #[tokio::test]
    async fn counts_reflects_marks() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().to_path_buf()).unwrap();
        for s in ["a", "b", "c"] {
            store.append(&msg(s)).await.unwrap();
        }
        assert_eq!(store.counts().await, (3, 3));
        store.mark_read(&["000001".to_string()]).await.unwrap();
        assert_eq!(store.counts().await, (3, 2));
    }

    #[tokio::test]
    async fn mark_read_unknown_ids_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().to_path_buf()).unwrap();
        store.append(&msg("a")).await.unwrap();
        store.mark_read(&["999999".to_string()]).await.unwrap();
        assert_eq!(store.counts().await, (1, 1));
    }

    #[tokio::test]
    async fn mark_read_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().to_path_buf()).unwrap();
        store.append(&msg("a")).await.unwrap();
        store.mark_read(&["000000".to_string()]).await.unwrap();
        store.mark_read(&["000000".to_string()]).await.unwrap();
        assert_eq!(store.counts().await, (1, 0));
    }
}
