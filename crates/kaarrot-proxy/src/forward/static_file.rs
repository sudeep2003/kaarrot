use std::path::{Path, PathBuf};

use bytes::Bytes;
use http::{header, HeaderValue, Method, StatusCode};
use http_body_util::BodyExt;
use hyper::Response;

use crate::forward::{empty_body, owned_bytes_body, BoxBody};
use crate::pure::try_files::{
    content_type_for, directory_candidate, is_php_source, static_candidate,
};

pub enum StaticOutcome {
    Served(Response<BoxBody>),
    NotFound,
    SymlinkEscape {
        requested_path: String,
        resolved: PathBuf,
        allowed_root: PathBuf,
    },
}

pub async fn try_serve(
    method: &Method,
    uri_path: &str,
    served_root: &Path,
    allowed_root: &Path,
    symlink_protection: bool,
) -> StaticOutcome {
    let Some(rel) = static_candidate(uri_path) else {
        return StaticOutcome::NotFound;
    };

    serve_contained_file(
        method,
        uri_path,
        served_root,
        allowed_root,
        &rel,
        symlink_protection,
    )
    .await
}

async fn serve_contained_file(
    method: &Method,
    requested_path: &str,
    served_root: &Path,
    allowed_root: &Path,
    rel: &Path,
    symlink_protection: bool,
) -> StaticOutcome {
    if *method != Method::GET && *method != Method::HEAD {
        return StaticOutcome::NotFound;
    }

    let Ok(real_root) = tokio::fs::canonicalize(allowed_root).await else {
        return StaticOutcome::NotFound;
    };

    let real_file = match canonical_within(&served_root.join(rel), &real_root).await {
        Some(Containment::Ok(path)) => path,
        Some(Containment::Escaped(resolved)) if !symlink_protection => resolved,
        Some(Containment::Escaped(resolved)) => {
            return StaticOutcome::SymlinkEscape {
                requested_path: requested_path.to_owned(),
                resolved,
                allowed_root: real_root,
            };
        }
        None => return StaticOutcome::NotFound,
    };

    if is_php_source(&real_file) {
        return StaticOutcome::NotFound;
    }

    let Ok(meta) = tokio::fs::metadata(&real_file).await else {
        return StaticOutcome::NotFound;
    };
    if !meta.is_file() {
        return StaticOutcome::NotFound;
    }

    match respond_with_file(method, &real_file).await {
        Some(resp) => StaticOutcome::Served(resp),
        None => StaticOutcome::NotFound,
    }
}

pub async fn try_serve_index(
    method: &Method,
    uri_path: &str,
    served_root: &Path,
    allowed_root: &Path,
    symlink_protection: bool,
) -> StaticOutcome {
    if *method != Method::GET && *method != Method::HEAD {
        return StaticOutcome::NotFound;
    }

    let Some(rel) = directory_candidate(uri_path) else {
        return StaticOutcome::NotFound;
    };
    let Ok(real_root) = tokio::fs::canonicalize(allowed_root).await else {
        return StaticOutcome::NotFound;
    };

    let real_dir = match canonical_within(&served_root.join(&rel), &real_root).await {
        Some(Containment::Ok(path)) => path,
        Some(Containment::Escaped(resolved)) if !symlink_protection => resolved,
        Some(Containment::Escaped(resolved)) => {
            return StaticOutcome::SymlinkEscape {
                requested_path: uri_path.to_owned(),
                resolved,
                allowed_root: real_root,
            };
        }
        None => return StaticOutcome::NotFound,
    };

    let Ok(dir_meta) = tokio::fs::metadata(&real_dir).await else {
        return StaticOutcome::NotFound;
    };
    if !dir_meta.is_dir() {
        return StaticOutcome::NotFound;
    }
    if tokio::fs::metadata(real_dir.join("index.php"))
        .await
        .is_ok()
    {
        return StaticOutcome::NotFound;
    }

    let mut first_escape: Option<PathBuf> = None;

    for name in ["index.html", "index.htm"] {
        let probe = canonical_within(&real_dir.join(name), &real_root).await;
        let candidate = match probe {
            Some(Containment::Ok(real_file)) => Some(real_file),
            Some(Containment::Escaped(resolved)) if !symlink_protection => Some(resolved),
            Some(Containment::Escaped(resolved)) => {
                if first_escape.is_none() {
                    first_escape = Some(resolved);
                }
                None
            }
            None => None,
        };
        if let Some(real_file) = candidate {
            if is_php_source(&real_file) {
                continue;
            }
            let is_file = tokio::fs::metadata(&real_file)
                .await
                .is_ok_and(|meta| meta.is_file());
            if !is_file {
                continue;
            }
            if let Some(resp) = respond_with_file(method, &real_file).await {
                return StaticOutcome::Served(resp);
            }
        }
    }

    match first_escape {
        Some(resolved) => StaticOutcome::SymlinkEscape {
            requested_path: uri_path.to_owned(),
            resolved,
            allowed_root: real_root,
        },
        None => StaticOutcome::NotFound,
    }
}

pub(crate) async fn serve_target_file(
    method: &Method,
    requested_path: &str,
    served_root: &Path,
    allowed_root: &Path,
    target_rel: &Path,
    symlink_protection: bool,
) -> StaticOutcome {
    serve_contained_file(
        method,
        requested_path,
        served_root,
        allowed_root,
        target_rel,
        symlink_protection,
    )
    .await
}

pub(crate) enum Containment {
    Ok(PathBuf),
    Escaped(PathBuf),
}

pub(crate) async fn canonical_within(candidate: &Path, real_root: &Path) -> Option<Containment> {
    let real = tokio::fs::canonicalize(candidate).await.ok()?;
    if real.starts_with(real_root) {
        Some(Containment::Ok(real))
    } else {
        Some(Containment::Escaped(real))
    }
}

pub fn symlink_escape_response(
    requested_path: &str,
    resolved: &Path,
    allowed_root: &Path,
) -> Response<BoxBody> {
    tracing::warn!(
        target: "kaarrot_proxy::static_file",
        requested_path = %requested_path,
        resolved = %resolved.display(),
        allowed_root = %allowed_root.display(),
        "symlink escapes site's document root, refusing to serve",
    );

    let body = format!(
        "403 Forbidden\n\n\
The requested path \"{requested_path}\" resolves, via a symlink, to a location \
outside this site's root directory.\n\n\
See the kaarrotd daemon log for the resolved path and the site's document root.\n",
    );

    Response::builder()
        .status(StatusCode::FORBIDDEN)
        .header(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/plain; charset=utf-8"),
        )
        .header(
            header::SERVER,
            HeaderValue::from_static(kaarrot_core::domain::SERVER_ID),
        )
        .body(owned_bytes_body(body.into_bytes()))
        .unwrap_or_else(|_| Response::new(empty_body()))
}

async fn respond_with_file(method: &Method, path: &Path) -> Option<Response<BoxBody>> {
    let content_type = content_type_for(path);

    let (body, len): (BoxBody, u64) = if *method == Method::HEAD {
        (empty_body(), tokio::fs::metadata(path).await.ok()?.len())
    } else {
        let bytes = tokio::fs::read(path).await.ok()?;
        let len = bytes.len() as u64;
        let body = if bytes.is_empty() {
            empty_body()
        } else {
            http_body_util::Full::new(Bytes::from(bytes))
                .map_err(|never| match never {})
                .boxed()
        };
        (body, len)
    };

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, HeaderValue::from_static(content_type))
        .header(header::CONTENT_LENGTH, len.to_string())
        .header(
            header::SERVER,
            HeaderValue::from_static(kaarrot_core::domain::SERVER_ID),
        )
        .body(body)
        .ok()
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

    async fn body_bytes(resp: Response<BoxBody>) -> Vec<u8> {
        resp.into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec()
    }

    #[tokio::test]
    async fn try_serve_serves_plain_file_under_served_root() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("app.css"), b"body{}").unwrap();

        let outcome = try_serve(&Method::GET, "/app.css", root.path(), root.path(), true).await;
        match outcome {
            StaticOutcome::Served(resp) => {
                assert_eq!(resp.status(), StatusCode::OK);
                assert_eq!(body_bytes(resp).await, b"body{}");
            }
            _ => panic!("expected Served"),
        }
    }

    #[tokio::test]
    async fn try_serve_missing_file_is_not_found() {
        let root = tempfile::tempdir().unwrap();
        let outcome = try_serve(&Method::GET, "/nope.css", root.path(), root.path(), true).await;
        assert!(matches!(outcome, StaticOutcome::NotFound));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn try_serve_serves_symlink_inside_document_root_but_outside_served_root() {
        let docroot = tempfile::tempdir().unwrap();
        let storage_dir = docroot.path().join("storage/app/public");
        std::fs::create_dir_all(&storage_dir).unwrap();
        std::fs::write(storage_dir.join("logo.png"), b"logo-bytes").unwrap();

        let served_root = docroot.path().join("public");
        std::fs::create_dir_all(&served_root).unwrap();
        std::os::unix::fs::symlink(&storage_dir, served_root.join("storage")).unwrap();

        let outcome = try_serve(
            &Method::GET,
            "/storage/logo.png",
            &served_root,
            docroot.path(),
            true,
        )
        .await;
        match outcome {
            StaticOutcome::Served(resp) => {
                assert_eq!(body_bytes(resp).await, b"logo-bytes");
            }
            _ => panic!("expected Served"),
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn try_serve_symlink_escaping_document_root_is_reported() {
        let docroot = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secret.txt"), b"leaked").unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("secret.txt"),
            docroot.path().join("evil.txt"),
        )
        .unwrap();

        let outcome = try_serve(
            &Method::GET,
            "/evil.txt",
            docroot.path(),
            docroot.path(),
            true,
        )
        .await;
        match outcome {
            StaticOutcome::SymlinkEscape {
                requested_path,
                resolved,
                allowed_root,
            } => {
                assert_eq!(requested_path, "/evil.txt");
                assert_eq!(
                    resolved,
                    tokio::fs::canonicalize(outside.path().join("secret.txt"))
                        .await
                        .unwrap()
                );
                assert_eq!(
                    allowed_root,
                    tokio::fs::canonicalize(docroot.path()).await.unwrap()
                );
            }
            _ => panic!("expected SymlinkEscape"),
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn try_serve_serves_escaping_symlink_when_protection_off() {
        let docroot = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("shared.css"), b"shared-bytes").unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("shared.css"),
            docroot.path().join("shared.css"),
        )
        .unwrap();

        let outcome = try_serve(
            &Method::GET,
            "/shared.css",
            docroot.path(),
            docroot.path(),
            false,
        )
        .await;
        match outcome {
            StaticOutcome::Served(resp) => {
                assert_eq!(body_bytes(resp).await, b"shared-bytes");
            }
            _ => panic!("expected Served with protection off"),
        }
    }

    #[tokio::test]
    async fn try_serve_index_serves_index_html() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("index.html"), b"<h1>hi</h1>").unwrap();

        let outcome = try_serve_index(&Method::GET, "/", root.path(), root.path(), true).await;
        match outcome {
            StaticOutcome::Served(resp) => {
                assert_eq!(body_bytes(resp).await, b"<h1>hi</h1>");
            }
            _ => panic!("expected Served"),
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn try_serve_index_falls_back_to_index_htm_when_index_html_escapes() {
        let docroot = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secret.html"), b"leaked").unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("secret.html"),
            docroot.path().join("index.html"),
        )
        .unwrap();
        std::fs::write(docroot.path().join("index.htm"), b"fallback").unwrap();

        let outcome =
            try_serve_index(&Method::GET, "/", docroot.path(), docroot.path(), true).await;
        match outcome {
            StaticOutcome::Served(resp) => {
                assert_eq!(body_bytes(resp).await, b"fallback");
            }
            _ => panic!("expected Served"),
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn try_serve_index_reports_escape_when_no_candidate_is_servable() {
        let docroot = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secret.html"), b"leaked").unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("secret.html"),
            docroot.path().join("index.html"),
        )
        .unwrap();

        let outcome =
            try_serve_index(&Method::GET, "/", docroot.path(), docroot.path(), true).await;
        assert!(matches!(outcome, StaticOutcome::SymlinkEscape { .. }));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn try_serve_index_directory_symlink_escaping_document_root_is_reported() {
        let docroot = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("index.html"), b"leaked").unwrap();
        std::os::unix::fs::symlink(outside.path(), docroot.path().join("photos")).unwrap();

        let outcome = try_serve_index(
            &Method::GET,
            "/photos/",
            docroot.path(),
            docroot.path(),
            true,
        )
        .await;
        assert!(matches!(outcome, StaticOutcome::SymlinkEscape { .. }));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn try_serve_index_serves_escaping_directory_symlink_when_protection_off() {
        let docroot = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("index.html"), b"shared-index").unwrap();
        std::os::unix::fs::symlink(outside.path(), docroot.path().join("photos")).unwrap();

        let outcome = try_serve_index(
            &Method::GET,
            "/photos/",
            docroot.path(),
            docroot.path(),
            false,
        )
        .await;
        match outcome {
            StaticOutcome::Served(resp) => {
                assert_eq!(body_bytes(resp).await, b"shared-index");
            }
            _ => panic!("expected Served with protection off"),
        }
    }

    #[tokio::test]
    async fn symlink_escape_response_shape() {
        let resp = symlink_escape_response(
            "/storage/x.png",
            Path::new("/outside/x.png"),
            Path::new("/project"),
        );
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        assert_eq!(
            resp.headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("text/plain; charset=utf-8")
        );
        assert_eq!(
            resp.headers()
                .get(header::SERVER)
                .and_then(|v| v.to_str().ok()),
            Some(kaarrot_core::domain::SERVER_ID)
        );
        let body = String::from_utf8(body_bytes(resp).await).unwrap();
        assert!(body.contains("/storage/x.png"));
        assert!(!body.contains("/outside/x.png"));
        assert!(!body.contains("/project"));
    }

    #[tokio::test]
    async fn serve_target_file_serves_the_rule_target() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("index.html"), b"<html>spa</html>").unwrap();

        let outcome = serve_target_file(
            &Method::GET,
            "/dashboard/settings",
            root.path(),
            root.path(),
            Path::new("index.html"),
            true,
        )
        .await;
        match outcome {
            StaticOutcome::Served(resp) => {
                assert_eq!(resp.status(), StatusCode::OK);
                assert_eq!(body_bytes(resp).await, b"<html>spa</html>");
            }
            _ => panic!("expected Served"),
        }
    }

    #[tokio::test]
    async fn serve_target_file_head_has_no_body() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("index.html"), b"<html>spa</html>").unwrap();

        let outcome = serve_target_file(
            &Method::HEAD,
            "/dashboard",
            root.path(),
            root.path(),
            Path::new("index.html"),
            true,
        )
        .await;
        match outcome {
            StaticOutcome::Served(resp) => {
                assert_eq!(resp.status(), StatusCode::OK);
                assert!(body_bytes(resp).await.is_empty());
            }
            _ => panic!("expected Served"),
        }
    }

    #[tokio::test]
    async fn serve_target_file_refuses_non_get_head() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("index.html"), b"spa").unwrap();

        let outcome = serve_target_file(
            &Method::POST,
            "/dashboard",
            root.path(),
            root.path(),
            Path::new("index.html"),
            true,
        )
        .await;
        assert!(matches!(outcome, StaticOutcome::NotFound));
    }

    #[tokio::test]
    async fn serve_target_file_missing_target_is_not_found() {
        let root = tempfile::tempdir().unwrap();
        let outcome = serve_target_file(
            &Method::GET,
            "/dashboard",
            root.path(),
            root.path(),
            Path::new("index.html"),
            true,
        )
        .await;
        assert!(matches!(outcome, StaticOutcome::NotFound));
    }

    #[tokio::test]
    async fn serve_target_file_refuses_a_directory_target() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("assets")).unwrap();
        let outcome = serve_target_file(
            &Method::GET,
            "/x",
            root.path(),
            root.path(),
            Path::new("assets"),
            true,
        )
        .await;
        assert!(matches!(outcome, StaticOutcome::NotFound));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn serve_target_file_refuses_php_source_reached_through_a_symlink() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("secret.php"), b"<?php $key = 1;").unwrap();
        std::os::unix::fs::symlink(
            root.path().join("secret.php"),
            root.path().join("index.html"),
        )
        .unwrap();

        let outcome = serve_target_file(
            &Method::GET,
            "/dashboard",
            root.path(),
            root.path(),
            Path::new("index.html"),
            true,
        )
        .await;
        assert!(matches!(outcome, StaticOutcome::NotFound));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn serve_target_file_reports_escape_with_protection_on() {
        let docroot = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secret.html"), b"leaked").unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("secret.html"),
            docroot.path().join("index.html"),
        )
        .unwrap();

        let outcome = serve_target_file(
            &Method::GET,
            "/dashboard",
            docroot.path(),
            docroot.path(),
            Path::new("index.html"),
            true,
        )
        .await;
        match outcome {
            StaticOutcome::SymlinkEscape {
                requested_path,
                resolved,
                ..
            } => {
                assert_eq!(requested_path, "/dashboard");
                assert!(resolved.ends_with("secret.html"));
            }
            _ => panic!("expected SymlinkEscape"),
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn serve_target_file_serves_escape_with_protection_off() {
        let docroot = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secret.html"), b"shared").unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("secret.html"),
            docroot.path().join("index.html"),
        )
        .unwrap();

        let outcome = serve_target_file(
            &Method::GET,
            "/dashboard",
            docroot.path(),
            docroot.path(),
            Path::new("index.html"),
            false,
        )
        .await;
        match outcome {
            StaticOutcome::Served(resp) => {
                assert_eq!(body_bytes(resp).await, b"shared");
            }
            _ => panic!("expected Served"),
        }
    }
}
