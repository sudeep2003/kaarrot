use std::path::{Path, PathBuf};

use crate::forward::static_file::{canonical_within, Containment};
use crate::pure::try_files::{directory_candidate, is_php_source, static_candidate};

#[derive(Debug, PartialEq, Eq)]
pub enum ScriptResolution {
    Script(PathBuf),
    DirectoryRedirect,
    Fallback,
}

pub async fn resolve_script(
    uri_path: &str,
    served_root: &Path,
    allowed_root: &Path,
    symlink_protection: bool,
) -> ScriptResolution {
    let Ok(real_root) = tokio::fs::canonicalize(allowed_root).await else {
        return ScriptResolution::Fallback;
    };

    if let Some(rel) = static_candidate(uri_path) {
        if let Some(script) =
            existing_php_file(served_root, &real_root, &rel, symlink_protection).await
        {
            return ScriptResolution::Script(script);
        }
        if is_existing_directory(served_root, &real_root, &rel, symlink_protection).await {
            return ScriptResolution::DirectoryRedirect;
        }
        return ScriptResolution::Fallback;
    }

    let Some(dir_rel) = directory_candidate(uri_path) else {
        return ScriptResolution::Fallback;
    };
    let script_rel = dir_rel.join("index.php");
    match existing_php_file(served_root, &real_root, &script_rel, symlink_protection).await {
        Some(script) => ScriptResolution::Script(script),
        None => ScriptResolution::Fallback,
    }
}

pub(crate) async fn existing_php_file(
    served_root: &Path,
    real_root: &Path,
    rel: &Path,
    symlink_protection: bool,
) -> Option<PathBuf> {
    if !is_php_source(rel) {
        return None;
    }
    let real_file = match canonical_within(&served_root.join(rel), real_root).await {
        Some(Containment::Ok(path)) => path,
        Some(Containment::Escaped(path)) if !symlink_protection => path,
        Some(Containment::Escaped(_)) | None => return None,
    };
    tokio::fs::metadata(&real_file)
        .await
        .ok()
        .filter(std::fs::Metadata::is_file)?;
    Some(rel.to_path_buf())
}

pub(crate) async fn resolve_rule_target(
    served_root: &Path,
    allowed_root: &Path,
    target_rel: &Path,
    symlink_protection: bool,
) -> Option<PathBuf> {
    let real_root = tokio::fs::canonicalize(allowed_root).await.ok()?;
    existing_php_file(served_root, &real_root, target_rel, symlink_protection).await
}

async fn is_existing_directory(
    served_root: &Path,
    real_root: &Path,
    rel: &Path,
    symlink_protection: bool,
) -> bool {
    let real_dir = match canonical_within(&served_root.join(rel), real_root).await {
        Some(Containment::Ok(path)) => path,
        Some(Containment::Escaped(path)) if !symlink_protection => path,
        Some(Containment::Escaped(_)) | None => return false,
    };
    tokio::fs::metadata(&real_dir)
        .await
        .is_ok_and(|meta| meta.is_dir())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn resolves_exact_php_file_match() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("wp-login.php"), b"<?php").unwrap();

        let rel = resolve_script("/wp-login.php", root.path(), root.path(), true).await;
        assert_eq!(rel, ScriptResolution::Script(PathBuf::from("wp-login.php")));
    }

    #[tokio::test]
    async fn resolves_subdirectory_index_for_trailing_slash() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("wp-admin")).unwrap();
        std::fs::write(root.path().join("wp-admin/index.php"), b"<?php").unwrap();

        let rel = resolve_script("/wp-admin/", root.path(), root.path(), true).await;
        assert_eq!(
            rel,
            ScriptResolution::Script(PathBuf::from("wp-admin/index.php"))
        );
    }

    #[tokio::test]
    async fn subdirectory_with_no_index_php_falls_back() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("empty")).unwrap();

        assert_eq!(
            resolve_script("/empty/", root.path(), root.path(), true).await,
            ScriptResolution::Fallback
        );
    }

    #[tokio::test]
    async fn directory_without_trailing_slash_redirects() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("sub")).unwrap();
        std::fs::write(root.path().join("sub/index.php"), b"<?php").unwrap();

        assert_eq!(
            resolve_script("/sub", root.path(), root.path(), true).await,
            ScriptResolution::DirectoryRedirect
        );
    }

    #[tokio::test]
    async fn directory_without_index_php_still_redirects() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("assets")).unwrap();
        std::fs::write(root.path().join("assets/index.html"), b"<h1>").unwrap();

        assert_eq!(
            resolve_script("/assets", root.path(), root.path(), true).await,
            ScriptResolution::DirectoryRedirect
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn symlinked_directory_escaping_document_root_is_not_a_redirect_candidate() {
        let docroot = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir(outside.path().join("secrets")).unwrap();
        std::os::unix::fs::symlink(outside.path().join("secrets"), docroot.path().join("sub"))
            .unwrap();

        assert_eq!(
            resolve_script("/sub", docroot.path(), docroot.path(), true).await,
            ScriptResolution::Fallback
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn symlinked_directory_escaping_document_root_redirects_when_protection_off() {
        let docroot = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir(outside.path().join("shared")).unwrap();
        std::os::unix::fs::symlink(outside.path().join("shared"), docroot.path().join("sub"))
            .unwrap();

        assert_eq!(
            resolve_script("/sub", docroot.path(), docroot.path(), false).await,
            ScriptResolution::DirectoryRedirect,
            "protection off treats the escaping symlink as the real directory it points at"
        );
    }

    #[tokio::test]
    async fn missing_exact_file_falls_back() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(
            resolve_script("/wp-login.php", root.path(), root.path(), true).await,
            ScriptResolution::Fallback
        );
    }

    #[tokio::test]
    async fn non_php_exact_match_falls_back() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("app.css"), b"body{}").unwrap();

        assert_eq!(
            resolve_script("/app.css", root.path(), root.path(), true).await,
            ScriptResolution::Fallback
        );
    }

    #[tokio::test]
    async fn root_path_resolves_to_root_index_php() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("index.php"), b"<?php").unwrap();

        let rel = resolve_script("/", root.path(), root.path(), true).await;
        assert_eq!(rel, ScriptResolution::Script(PathBuf::from("index.php")));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn symlinked_script_escaping_document_root_falls_back() {
        let docroot = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("shell.php"), b"<?php").unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("shell.php"),
            docroot.path().join("wp-login.php"),
        )
        .unwrap();

        assert_eq!(
            resolve_script("/wp-login.php", docroot.path(), docroot.path(), true).await,
            ScriptResolution::Fallback
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn symlinked_script_escaping_document_root_resolves_when_protection_off() {
        let docroot = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("shared.php"), b"<?php").unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("shared.php"),
            docroot.path().join("wp-login.php"),
        )
        .unwrap();

        assert_eq!(
            resolve_script("/wp-login.php", docroot.path(), docroot.path(), false).await,
            ScriptResolution::Script(PathBuf::from("wp-login.php")),
            "protection off resolves the escaping script by its served-root-relative path"
        );
    }

    #[tokio::test]
    async fn traversal_attempt_falls_back() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(
            resolve_script("/../../etc/passwd", root.path(), root.path(), true).await,
            ScriptResolution::Fallback
        );
    }

    #[tokio::test]
    async fn rule_target_resolves_to_a_nested_front_controller() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("api")).unwrap();
        std::fs::write(root.path().join("api/index.php"), b"<?php").unwrap();

        assert_eq!(
            resolve_rule_target(root.path(), root.path(), Path::new("api/index.php"), true).await,
            Some(PathBuf::from("api/index.php"))
        );
    }

    #[tokio::test]
    async fn rule_target_missing_or_not_php_is_none() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("index.html"), b"spa").unwrap();

        assert_eq!(
            resolve_rule_target(root.path(), root.path(), Path::new("api/index.php"), true).await,
            None,
            "missing target"
        );
        assert_eq!(
            resolve_rule_target(root.path(), root.path(), Path::new("index.html"), true).await,
            None,
            "target is not PHP source"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn rule_target_escaping_document_root_is_refused_unless_protection_is_off() {
        let docroot = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("shared.php"), b"<?php").unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("shared.php"),
            docroot.path().join("api.php"),
        )
        .unwrap();

        assert_eq!(
            resolve_rule_target(docroot.path(), docroot.path(), Path::new("api.php"), true).await,
            None,
            "protection on refuses the escaping target"
        );
        assert_eq!(
            resolve_rule_target(docroot.path(), docroot.path(), Path::new("api.php"), false).await,
            Some(PathBuf::from("api.php")),
            "protection off resolves it by its served-root-relative path"
        );
    }
}
