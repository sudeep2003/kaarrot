use std::path::Path;

pub(crate) fn is_wordpress(served_root: &Path) -> bool {
    served_root.join("wp-config.php").is_file() || served_root.join("wp-load.php").is_file()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn absent_when_no_marker_files() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(!is_wordpress(tmp.path()));
    }

    #[test]
    fn true_via_wp_config() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("wp-config.php"), b"<?php").unwrap();
        assert!(is_wordpress(tmp.path()));
    }

    #[test]
    fn true_via_wp_load() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("wp-load.php"), b"<?php").unwrap();
        assert!(is_wordpress(tmp.path()));
    }
}
