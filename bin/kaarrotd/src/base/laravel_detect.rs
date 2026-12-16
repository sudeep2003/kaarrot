use std::path::Path;

pub(crate) fn is_laravel(document_root: &Path) -> bool {
    document_root.join("artisan").is_file()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn absent_when_no_artisan() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(!is_laravel(tmp.path()));
    }

    #[test]
    fn present_via_artisan_at_project_root() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("artisan"), b"#!/usr/bin/env php").unwrap();
        assert!(is_laravel(tmp.path()));
    }

    #[test]
    fn artisan_under_public_does_not_count_for_project_root() {
        let tmp = tempfile::tempdir().unwrap();
        let public = tmp.path().join("public");
        std::fs::create_dir_all(&public).unwrap();
        std::fs::write(public.join("artisan"), b"x").unwrap();
        assert!(!is_laravel(tmp.path()));
    }
}
