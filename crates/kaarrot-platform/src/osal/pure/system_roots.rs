use std::path::{Path, PathBuf};

const LINUX_ROOT_CANDIDATES: &[&str] = &[
    "/etc/ssl/certs/ca-certificates.crt",
    "/etc/pki/tls/certs/ca-bundle.crt",
    "/etc/ssl/cert.pem",
    "/etc/ssl/ca-bundle.pem",
];

#[must_use]
pub fn linux_root_candidates() -> Vec<PathBuf> {
    LINUX_ROOT_CANDIDATES.iter().map(PathBuf::from).collect()
}

pub fn pick_first_readable(
    candidates: &[PathBuf],
    read: impl Fn(&Path) -> Option<String>,
) -> Option<String> {
    candidates
        .iter()
        .filter_map(|c| read(c))
        .find(|s| !s.trim().is_empty())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn linux_candidates_are_absolute_and_ordered() {
        let c = linux_root_candidates();
        assert_eq!(
            c.first().unwrap(),
            Path::new("/etc/ssl/certs/ca-certificates.crt")
        );
        assert!(c.iter().all(|p| p.to_string_lossy().starts_with('/')));
        assert_eq!(c.len(), 4);
    }

    #[test]
    fn pick_returns_first_readable() {
        let present: HashMap<PathBuf, String> = [
            (PathBuf::from("/b"), "roots-b".to_owned()),
            (PathBuf::from("/c"), "roots-c".to_owned()),
        ]
        .into_iter()
        .collect();
        let candidates = [
            PathBuf::from("/a"),
            PathBuf::from("/b"),
            PathBuf::from("/c"),
        ];
        let got = pick_first_readable(&candidates, |p| present.get(p).cloned());
        assert_eq!(got.as_deref(), Some("roots-b"));
    }

    #[test]
    fn pick_returns_none_when_all_absent() {
        let candidates = [PathBuf::from("/a"), PathBuf::from("/b")];
        assert!(pick_first_readable(&candidates, |_| None).is_none());
    }

    #[test]
    fn pick_skips_empty_and_whitespace_only() {
        let present: HashMap<PathBuf, String> = [
            (PathBuf::from("/a"), "   \n".to_owned()),
            (PathBuf::from("/b"), "real".to_owned()),
        ]
        .into_iter()
        .collect();
        let candidates = [PathBuf::from("/a"), PathBuf::from("/b")];
        let got = pick_first_readable(&candidates, |p| present.get(p).cloned());
        assert_eq!(got.as_deref(), Some("real"));
    }
}
