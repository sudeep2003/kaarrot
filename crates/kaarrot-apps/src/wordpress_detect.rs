use std::path::Path;

const MARKERS: &[&str] = &["wp-load.php", "wp-config.php"];

#[must_use]
pub fn is_wordpress(served_root: &Path) -> bool {
    MARKERS.iter().any(|m| served_root.join(m).is_file())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn touch(dir: &Path, name: &str) {
        std::fs::write(dir.join(name), "<?php\n").unwrap();
    }

    #[test]
    fn an_empty_directory_is_not_wordpress() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(!is_wordpress(tmp.path()));
    }

    #[test]
    fn a_missing_directory_is_not_wordpress() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(!is_wordpress(&tmp.path().join("nope")));
    }

    #[test]
    fn wp_load_alone_is_enough() {
        let tmp = tempfile::tempdir().unwrap();
        touch(tmp.path(), "wp-load.php");
        assert!(is_wordpress(tmp.path()));
    }

    #[test]
    fn wp_config_alone_is_enough() {
        let tmp = tempfile::tempdir().unwrap();
        touch(tmp.path(), "wp-config.php");
        assert!(is_wordpress(tmp.path()));
    }

    #[test]
    fn another_php_app_is_not_wordpress() {
        let tmp = tempfile::tempdir().unwrap();
        touch(tmp.path(), "index.php");
        touch(tmp.path(), "artisan");
        touch(tmp.path(), "composer.json");
        assert!(!is_wordpress(tmp.path()));
    }

    #[test]
    fn a_directory_named_like_a_marker_does_not_count() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir(tmp.path().join("wp-load.php")).unwrap();
        assert!(!is_wordpress(tmp.path()));
    }
}
