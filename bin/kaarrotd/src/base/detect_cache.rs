use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use kaarrot_core::domain::Detection;
use kaarrot_platform::gather_project_signals;

#[derive(Default)]
pub struct DetectCache {
    inner: Mutex<HashMap<PathBuf, (SystemTime, Detection)>>,
}

impl DetectCache {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn detect(&self, project_root: &Path) -> Detection {
        let Some(stamp) = freshness_stamp(project_root) else {
            return kaarrot_core::domain::detect(&gather_project_signals(project_root));
        };
        let mut guard = self.lock();
        if let Some((cached_stamp, det)) = guard.get(project_root) {
            if *cached_stamp == stamp {
                return det.clone();
            }
        }
        let det = kaarrot_core::domain::detect(&gather_project_signals(project_root));
        guard.insert(project_root.to_path_buf(), (stamp, det.clone()));
        det
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<PathBuf, (SystemTime, Detection)>> {
        match self.inner.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        }
    }
}

fn freshness_stamp(root: &Path) -> Option<SystemTime> {
    let dir = std::fs::metadata(root).and_then(|m| m.modified()).ok();
    let composer = std::fs::metadata(root.join("composer.json"))
        .and_then(|m| m.modified())
        .ok();
    match (dir, composer) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (Some(a), None) | (None, Some(a)) => Some(a),
        (None, None) => None,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    #[test]
    fn detects_and_caches() {
        let dir = TempDir::new().unwrap();
        fs::create_dir_all(dir.path().join("public")).unwrap();
        fs::write(dir.path().join("public/index.php"), b"").unwrap();
        let cache = DetectCache::new();
        let first = cache.detect(dir.path());
        assert_eq!(first.subpath, PathBuf::from("public"));
        let second = cache.detect(dir.path());
        assert_eq!(first, second);
    }

    #[test]
    fn unreadable_root_returns_unresolved_without_caching() {
        let cache = DetectCache::new();
        let det = cache.detect(Path::new("/nonexistent/kaarrot/xyz"));
        assert!(!det.resolved);
    }
}
