use std::time::{Duration, Instant};

use kaarrot_core::domain::PhpVersion;
use kaarrot_ipc::base::{Response, WordPressVersionInfo};
use kaarrot_php::base::Downloader;

use crate::base::state::DaemonState;

const CACHE_TTL: Duration = Duration::from_secs(12 * 60 * 60);

const GITHUB_OWNER: &str = "kaarrot";
const GITHUB_REPO: &str = "kaarrot";
const GITHUB_BRANCH: &str = "main";

fn meta_url() -> String {
    format!(
        "https://raw.githubusercontent.com/{GITHUB_OWNER}/{GITHUB_REPO}/{GITHUB_BRANCH}/meta/wordpress-versions.json"
    )
}

pub async fn available_versions(state: &DaemonState, dl: &dyn Downloader) -> Response {
    {
        let cache = state.wordpress_versions.read().await;
        if let Some((fetched_at, versions)) = cache.as_ref() {
            if fetched_at.elapsed() < CACHE_TTL {
                return Response::WordpressVersions {
                    versions: versions.clone(),
                };
            }
        }
    }

    match fetch_and_parse(dl).await {
        Ok(versions) => {
            *state.wordpress_versions.write().await = Some((Instant::now(), versions.clone()));
            Response::WordpressVersions { versions }
        }
        Err(e) => {
            let cache = state.wordpress_versions.read().await;
            if let Some((_, versions)) = cache.as_ref() {
                tracing::debug!(error = %e, "wordpress meta fetch failed, serving stale cache");
                Response::WordpressVersions {
                    versions: versions.clone(),
                }
            } else {
                tracing::debug!(error = %e, "wordpress meta fetch failed, no cache to fall back to");
                Response::WordpressVersions { versions: vec![] }
            }
        }
    }
}

async fn fetch_and_parse(dl: &dyn Downloader) -> Result<Vec<WordPressVersionInfo>, String> {
    let bytes = dl.download(&meta_url()).await.map_err(|e| e.to_string())?;
    let body = String::from_utf8_lossy(&bytes);
    parse_meta(&body)
}

#[derive(serde::Deserialize)]
struct MetaFile {
    versions: Vec<MetaEntry>,
}

#[derive(serde::Deserialize)]
struct MetaEntry {
    branch: String,
    latest: String,
    min_php: String,
    max_php: String,
}

fn parse_meta(body: &str) -> Result<Vec<WordPressVersionInfo>, String> {
    let meta: MetaFile = serde_json::from_str(body).map_err(|e| e.to_string())?;
    Ok(meta
        .versions
        .into_iter()
        .filter_map(|e| {
            Some(WordPressVersionInfo {
                branch: e.branch,
                latest: e.latest,
                min_php: e.min_php.parse::<PhpVersion>().ok()?,
                max_php: e.max_php.parse::<PhpVersion>().ok()?,
            })
        })
        .collect())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]
mod tests {
    use super::*;

    const SAMPLE_BODY: &str = r#"{
        "source": "https://make.wordpress.org/core/handbook/references/php-compatibility-and-wordpress-versions/",
        "updated": "2026-07-07",
        "versions": [
            { "branch": "7.0", "latest": "7.0", "min_php": "7.4", "max_php": "8.5" },
            { "branch": "6.9", "latest": "6.9.4", "min_php": "7.3", "max_php": "8.5" },
            { "branch": "6.2", "latest": "6.2.9", "min_php": "5.6", "max_php": "8.2" }
        ]
    }"#;

    #[test]
    fn parse_meta_extracts_in_file_order() {
        let versions = parse_meta(SAMPLE_BODY).unwrap();
        assert_eq!(versions.len(), 3);
        assert_eq!(versions[0].branch, "7.0");
        assert_eq!(versions[0].latest, "7.0");
        assert_eq!(versions[0].min_php, PhpVersion::new(7, 4));
        assert_eq!(versions[0].max_php, PhpVersion::new(8, 5));
        assert_eq!(versions[2].branch, "6.2");
        assert_eq!(versions[2].min_php, PhpVersion::new(5, 6));
        assert_eq!(versions[2].max_php, PhpVersion::new(8, 2));
    }

    #[test]
    fn parse_meta_skips_entries_with_unparseable_php_versions() {
        let body = r#"{"versions": [
            { "branch": "6.7", "latest": "6.7.5", "min_php": "not-a-version", "max_php": "8.4" },
            { "branch": "6.2", "latest": "6.2.9", "min_php": "5.6", "max_php": "8.2" }
        ]}"#;
        let versions = parse_meta(body).unwrap();
        assert_eq!(versions.len(), 1);
        assert_eq!(versions[0].branch, "6.2");
    }

    #[test]
    fn parse_meta_rejects_malformed_json() {
        assert!(parse_meta("not json").is_err());
    }

    #[test]
    fn parse_meta_rejects_missing_versions_array() {
        assert!(parse_meta(r#"{"source": "x"}"#).is_err());
    }

    #[test]
    fn parse_meta_empty_versions_is_ok() {
        let versions = parse_meta(r#"{"versions": []}"#).unwrap();
        assert!(versions.is_empty());
    }

    use crate::base::test_support::state_in;

    struct FakeDl(Result<&'static str, &'static str>);

    #[async_trait::async_trait]
    impl Downloader for FakeDl {
        async fn download(&self, url: &str) -> Result<Vec<u8>, kaarrot_php::base::DownloadError> {
            match self.0 {
                Ok(body) => Ok(body.as_bytes().to_vec()),
                Err(reason) => Err(kaarrot_php::base::DownloadError::Transport {
                    url: url.to_owned(),
                    reason: reason.to_owned(),
                }),
            }
        }
    }

    fn sample_versions() -> Vec<WordPressVersionInfo> {
        parse_meta(SAMPLE_BODY).unwrap()
    }

    fn versions_of(r: Response) -> Vec<WordPressVersionInfo> {
        match r {
            Response::WordpressVersions { versions } => versions,
            other => panic!("expected Response::WordpressVersions, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn available_versions_serves_fresh_cache_without_fetching() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        *state.wordpress_versions.write().await = Some((Instant::now(), sample_versions()));

        let dl = FakeDl(Err("must not be called"));
        let versions = versions_of(available_versions(&state, &dl).await);
        assert_eq!(versions, sample_versions());
    }

    #[tokio::test]
    async fn available_versions_fetches_and_populates_empty_cache() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());

        let dl = FakeDl(Ok(SAMPLE_BODY));
        let versions = versions_of(available_versions(&state, &dl).await);
        assert_eq!(versions, sample_versions());

        let cached = state.wordpress_versions.read().await;
        let (fetched_at, cached_versions) = cached.as_ref().unwrap();
        assert!(fetched_at.elapsed() < Duration::from_secs(1));
        assert_eq!(*cached_versions, sample_versions());
    }

    #[tokio::test]
    async fn available_versions_falls_back_to_stale_cache_on_fetch_error() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        let stale_at = Instant::now()
            .checked_sub(CACHE_TTL + Duration::from_secs(1))
            .unwrap();
        *state.wordpress_versions.write().await = Some((stale_at, sample_versions()));

        let dl = FakeDl(Err("network down"));
        let versions = versions_of(available_versions(&state, &dl).await);
        assert_eq!(
            versions,
            sample_versions(),
            "a fetch failure must serve the last-known-good cache, however stale"
        );
    }

    #[tokio::test]
    async fn available_versions_returns_empty_when_fetch_fails_with_no_cache() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());

        let dl = FakeDl(Err("network down"));
        let versions = versions_of(available_versions(&state, &dl).await);
        assert!(versions.is_empty());
    }
}
