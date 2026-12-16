use std::fs::Metadata;
use std::time::UNIX_EPOCH;

pub const LAUNCHED_ENV: &str = "KAARROT_LAUNCHED_BUILD";

pub const UNVERIFIED: &str = "unverified";

#[must_use]
pub fn of(meta: &Metadata) -> Option<String> {
    let written = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some(format!("{}-{}", meta.len(), written.as_nanos()))
}

#[must_use]
pub fn reported(on_disk: Option<String>, launched: Option<&str>) -> Option<String> {
    match (on_disk, launched) {
        (Some(on_disk), Some(launched)) if on_disk != launched => Some(UNVERIFIED.to_owned()),
        (on_disk, _) => on_disk,
    }
}

#[must_use]
pub fn same(expected: Option<&str>, reported: Option<&str>) -> bool {
    match (expected, reported) {
        (Some(expected), Some(reported)) => expected == reported,
        _ => true,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::types::HelloReply;
    use std::path::PathBuf;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str, contents: &[u8]) -> Self {
            let path = std::env::temp_dir()
                .join(format!("kaarrot-build-stamp-{}-{name}", std::process::id()));
            std::fs::write(&path, contents).unwrap();
            Self(path)
        }

        fn stamp(&self) -> String {
            of(&std::fs::metadata(&self.0).unwrap()).unwrap()
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    #[test]
    fn a_stamp_is_the_size_and_the_last_write() {
        let file = Scratch::new("shape", b"0123456789");
        let stamp = file.stamp();
        let (size, written) = stamp.split_once('-').unwrap();
        assert_eq!(size, "10");
        assert!(written.parse::<u128>().unwrap() > 0, "{stamp}");
        assert_eq!(file.stamp(), stamp, "reading it again changes nothing");
    }

    #[test]
    fn writing_the_file_again_changes_its_stamp() {
        let file = Scratch::new("rewrite", b"first build");
        let before = file.stamp();
        std::thread::sleep(std::time::Duration::from_millis(50));
        std::fs::write(&file.0, b"later build").unwrap();
        assert_ne!(file.stamp(), before);
    }

    #[cfg(windows)]
    #[test]
    fn a_copy_keeps_its_stamp() {
        let original = Scratch::new("original", b"one build");
        std::thread::sleep(std::time::Duration::from_millis(50));
        let copy = Scratch::new("copy", b"");
        std::fs::copy(&original.0, &copy.0).unwrap();
        assert_eq!(copy.stamp(), original.stamp());
    }

    #[test]
    fn a_daemon_reports_its_file_unless_it_changed_during_the_launch() {
        let file = Some("10-500".to_owned());
        assert_eq!(reported(file.clone(), None), file);
        assert_eq!(reported(file.clone(), Some("10-500")), file);
        assert_eq!(reported(file, Some("10-400")).as_deref(), Some(UNVERIFIED));
        assert_eq!(reported(None, Some("10-400")), None);
        assert_eq!(reported(None, None), None);
    }

    #[test]
    fn builds_compare_only_when_both_ends_know_theirs() {
        assert!(same(Some("10-500"), Some("10-500")));
        assert!(!same(Some("10-500"), Some("10-400")), "another build");
        assert!(!same(Some("10-500"), Some(UNVERIFIED)), "a daemon that cannot say");
        assert!(same(Some("10-500"), None), "a daemon from before stamps");
        assert!(same(None, Some("10-400")), "a client that cannot stamp its own daemon");
        assert!(same(None, None));
    }

    #[test]
    fn the_build_is_optional_on_the_wire() {
        let old: HelloReply =
            serde_json::from_str(r#"{"daemon_version":"0.1.0","same_version":true}"#).unwrap();
        assert_eq!(old.daemon_build, None);
        assert_eq!(
            serde_json::to_string(&old).unwrap(),
            r#"{"daemon_version":"0.1.0","same_version":true}"#
        );

        let new = HelloReply { daemon_build: Some("10-500".to_owned()), ..old };
        let line = serde_json::to_string(&new).unwrap();
        assert_eq!(
            line,
            r#"{"daemon_version":"0.1.0","same_version":true,"daemon_build":"10-500"}"#
        );
        assert_eq!(serde_json::from_str::<HelloReply>(&line).unwrap(), new);
    }
}
