use std::path::{Path, PathBuf};

#[must_use]
pub fn static_candidate(url_path: &str) -> Option<PathBuf> {
    let path = url_path.split('?').next().unwrap_or(url_path);
    if path.is_empty() || path.ends_with('/') {
        return None;
    }

    let rel = resolve_segments(path)?;
    if rel.as_os_str().is_empty() {
        return None;
    }
    Some(rel)
}

#[must_use]
pub fn directory_candidate(url_path: &str) -> Option<PathBuf> {
    let path = url_path.split('?').next().unwrap_or(url_path);
    if !path.starts_with('/') || (path != "/" && !path.ends_with('/')) {
        return None;
    }

    resolve_segments(path)
}

fn resolve_segments(path: &str) -> Option<PathBuf> {
    let mut rel = PathBuf::new();
    for raw in path.split('/') {
        if raw.is_empty() {
            continue;
        }
        let seg = percent_decode(raw)?;
        if seg.is_empty() || seg == "." || seg == ".." {
            return None;
        }
        if seg.bytes().any(|b| b == b'/' || b == b'\\' || b == 0) {
            return None;
        }
        rel.push(seg);
    }
    Some(rel)
}

#[must_use]
pub fn is_php_source(path: &Path) -> bool {
    matches!(
        ext_lower(path).as_deref(),
        Some("php" | "phtml" | "php3" | "php4" | "php5" | "php7" | "phps" | "pht")
    )
}

#[must_use]
pub fn content_type_for(path: &Path) -> &'static str {
    match ext_lower(path).as_deref() {
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("js" | "mjs" | "cjs") => "text/javascript; charset=utf-8",
        Some("json" | "map") => "application/json",
        Some("webmanifest") => "application/manifest+json",
        Some("svg") => "image/svg+xml",
        Some("ico") => "image/x-icon",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("avif") => "image/avif",
        Some("bmp") => "image/bmp",
        Some("woff") => "font/woff",
        Some("woff2") => "font/woff2",
        Some("ttf") => "font/ttf",
        Some("otf") => "font/otf",
        Some("eot") => "application/vnd.ms-fontobject",
        Some("txt") => "text/plain; charset=utf-8",
        Some("xml") => "application/xml",
        Some("pdf") => "application/pdf",
        Some("wasm") => "application/wasm",
        Some("mp4") => "video/mp4",
        Some("webm") => "video/webm",
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("zip") => "application/zip",
        _ => "application/octet-stream",
    }
}

fn ext_lower(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
}

fn percent_decode(s: &str) -> Option<String> {
    let mut out: Vec<u8> = Vec::with_capacity(s.len());
    let mut bytes = s.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let hi = hex_val(bytes.next()?)?;
            let lo = hex_val(bytes.next()?)?;
            out.push(hi * 16 + lo);
        } else {
            out.push(b);
        }
    }
    String::from_utf8(out).ok()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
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

    #[test]
    fn root_and_directories_go_to_front_controller() {
        assert_eq!(static_candidate("/"), None);
        assert_eq!(static_candidate(""), None);
        assert_eq!(static_candidate("/foo/"), None);
        assert_eq!(static_candidate("/foo/bar/"), None);
    }

    #[test]
    fn plain_file_paths_resolve() {
        assert_eq!(
            static_candidate("/favicon.ico"),
            Some(PathBuf::from("favicon.ico"))
        );
        assert_eq!(
            static_candidate("/build/assets/app.css"),
            Some(PathBuf::from("build/assets/app.css"))
        );
    }

    #[test]
    fn query_string_is_ignored() {
        assert_eq!(
            static_candidate("/app.js?v=123"),
            Some(PathBuf::from("app.js"))
        );
    }

    #[test]
    fn percent_encoded_segments_decode() {
        assert_eq!(
            static_candidate("/my%20file.png"),
            Some(PathBuf::from("my file.png"))
        );
    }

    #[test]
    fn traversal_is_rejected() {
        assert_eq!(static_candidate("/../etc/passwd"), None);
        assert_eq!(static_candidate("/foo/../../bar"), None);
        assert_eq!(static_candidate("/."), None);
        assert_eq!(static_candidate("/%2e%2e/secret"), None);
        assert_eq!(static_candidate("/foo%2fbar"), None);
        assert_eq!(static_candidate("/foo%2"), None);
        assert_eq!(static_candidate("/foo%zz"), None);
    }

    #[test]
    fn directory_candidate_accepts_root_and_trailing_slashes() {
        assert_eq!(directory_candidate("/"), Some(PathBuf::new()));
        assert_eq!(directory_candidate("/foo/"), Some(PathBuf::from("foo")));
        assert_eq!(
            directory_candidate("/foo/bar/"),
            Some(PathBuf::from("foo/bar"))
        );
        assert_eq!(directory_candidate("/foo/?x=1"), Some(PathBuf::from("foo")));
    }

    #[test]
    fn directory_candidate_rejects_non_directory_paths() {
        assert_eq!(directory_candidate(""), None);
        assert_eq!(directory_candidate("/foo"), None);
        assert_eq!(directory_candidate("/foo/bar"), None);
    }

    #[test]
    fn directory_candidate_rejects_traversal() {
        assert_eq!(directory_candidate("/../"), None);
        assert_eq!(directory_candidate("/foo/../../bar/"), None);
        assert_eq!(directory_candidate("/%2e%2e/"), None);
        assert_eq!(directory_candidate("/foo%2fbar/"), None);
    }

    #[test]
    fn php_sources_are_flagged() {
        assert!(is_php_source(Path::new("index.php")));
        assert!(is_php_source(Path::new("legacy.PHTML")));
        assert!(!is_php_source(Path::new("favicon.ico")));
        assert!(!is_php_source(Path::new("app.js")));
    }

    #[test]
    fn content_types_cover_common_assets() {
        assert_eq!(
            content_type_for(Path::new("index.html")),
            "text/html; charset=utf-8"
        );
        assert_eq!(
            content_type_for(Path::new("index.htm")),
            "text/html; charset=utf-8"
        );
        assert_eq!(content_type_for(Path::new("favicon.ico")), "image/x-icon");
        assert_eq!(
            content_type_for(Path::new("app.css")),
            "text/css; charset=utf-8"
        );
        assert_eq!(
            content_type_for(Path::new("app.js")),
            "text/javascript; charset=utf-8"
        );
        assert_eq!(content_type_for(Path::new("logo.SVG")), "image/svg+xml");
        assert_eq!(content_type_for(Path::new("font.woff2")), "font/woff2");
        assert_eq!(
            content_type_for(Path::new("data.bin")),
            "application/octet-stream"
        );
        assert_eq!(
            content_type_for(Path::new("noext")),
            "application/octet-stream"
        );
    }
}
