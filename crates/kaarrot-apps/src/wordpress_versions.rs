use std::collections::BTreeMap;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use tokio::sync::RwLock;

use kaarrot_binaries::installer::http_client;
use kaarrot_core::{WordPressRelease, WordPressReleaseStatus};

const STABLE_CHECK_URL: &str = "https://api.wordpress.org/core/stable-check/1.0/";

const CACHE_TTL: Duration = Duration::from_secs(12 * 60 * 60);

pub struct ReleaseCache {
    inner: RwLock<Option<(Instant, Vec<WordPressRelease>)>>,
}

impl ReleaseCache {
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: RwLock::new(None),
        }
    }

    pub async fn get<F, Fut>(&self, fetch: F) -> Result<Vec<WordPressRelease>>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Result<Vec<WordPressRelease>>>,
    {
        if let Some((fetched_at, releases)) = self.inner.read().await.as_ref() {
            if fetched_at.elapsed() < CACHE_TTL {
                return Ok(releases.clone());
            }
        }

        match fetch().await {
            Ok(releases) => {
                *self.inner.write().await = Some((Instant::now(), releases.clone()));
                Ok(releases)
            }
            Err(e) => match self.inner.read().await.as_ref() {
                Some((_, releases)) => {
                    tracing::warn!("WordPress version fetch failed, serving stale list: {e}");
                    Ok(releases.clone())
                }
                None => Err(e),
            },
        }
    }
}

impl Default for ReleaseCache {
    fn default() -> Self {
        Self::new()
    }
}

fn cache() -> &'static ReleaseCache {
    static CACHE: OnceLock<ReleaseCache> = OnceLock::new();
    CACHE.get_or_init(ReleaseCache::new)
}

pub async fn available_versions() -> Result<Vec<WordPressRelease>> {
    cache().get(fetch_releases).await
}

async fn fetch_releases() -> Result<Vec<WordPressRelease>> {
    let body = http_client()?
        .get(STABLE_CHECK_URL)
        .send()
        .await
        .context("could not reach the WordPress release index")?
        .error_for_status()
        .context("the WordPress release index returned an error")?
        .text()
        .await
        .context("could not read the WordPress release index")?;
    parse_stable_check(&body)
}

fn parse_stable_check(body: &str) -> Result<Vec<WordPressRelease>> {
    let raw: BTreeMap<String, String> =
        serde_json::from_str(body).map_err(|e| anyhow!("could not read the release index: {e}"))?;

    let mut newest: BTreeMap<Vec<u64>, (Vec<u64>, String, String)> = BTreeMap::new();
    for (version, status) in raw {
        let Some(parts) = parse_version(&version) else {
            continue;
        };
        let branch_key: Vec<u64> = parts.iter().take(2).copied().collect();
        match newest.get(&branch_key) {
            Some((best, _, _)) if *best >= parts => {}
            _ => {
                newest.insert(branch_key, (parts, version, status));
            }
        }
    }

    if newest.is_empty() {
        return Err(anyhow!("the release index listed no usable versions"));
    }

    Ok(newest
        .into_iter()
        .rev()
        .map(|(branch_key, (_, version, status))| WordPressRelease {
            version,
            branch: branch_key
                .iter()
                .map(u64::to_string)
                .collect::<Vec<_>>()
                .join("."),
            status: WordPressReleaseStatus::from_wire(&status),
        })
        .collect())
}

fn parse_version(version: &str) -> Option<Vec<u64>> {
    if version.is_empty() {
        return None;
    }
    version
        .split('.')
        .map(|p| p.parse::<u64>().ok())
        .collect::<Option<Vec<_>>>()
        .filter(|parts| !parts.is_empty())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
        "1.0.2": "insecure",
        "6.5.2": "insecure",
        "6.5.10": "outdated",
        "6.6.7": "outdated",
        "7.0.4": "outdated",
        "7.1": "latest"
    }"#;

    #[test]
    fn parse_version_reads_dotted_numbers() {
        assert_eq!(parse_version("6.5.10"), Some(vec![6, 5, 10]));
        assert_eq!(parse_version("7.1"), Some(vec![7, 1]));
        assert_eq!(parse_version("1.5.1.3"), Some(vec![1, 5, 1, 3]));
    }

    #[test]
    fn parse_version_refuses_anything_but_digits_and_dots() {
        for bad in ["", "6.5.2-beta1", "v6.5", "6..5", "latest", "6.5.x"] {
            assert!(parse_version(bad).is_none(), "{bad:?} should be refused");
        }
    }

    #[test]
    fn one_entry_per_branch_newest_first() {
        let releases = parse_stable_check(SAMPLE).unwrap();
        let branches: Vec<&str> = releases.iter().map(|r| r.branch.as_str()).collect();
        assert_eq!(branches, ["7.1", "7.0", "6.6", "6.5", "1.0"]);
    }

    #[test]
    fn the_newest_patch_wins_its_branch_numerically() {
        let releases = parse_stable_check(SAMPLE).unwrap();
        let branch = releases.iter().find(|r| r.branch == "6.5").unwrap();
        assert_eq!(branch.version, "6.5.10");
    }

    #[test]
    fn the_status_is_carried_through() {
        let releases = parse_stable_check(SAMPLE).unwrap();
        assert_eq!(releases[0].version, "7.1");
        assert_eq!(releases[0].status, WordPressReleaseStatus::Latest);
        let old = releases.iter().find(|r| r.branch == "1.0").unwrap();
        assert_eq!(old.status, WordPressReleaseStatus::Insecure);
    }

    #[test]
    fn an_unknown_status_degrades_to_outdated() {
        let releases = parse_stable_check(r#"{"6.5.1": "brand-new-word"}"#).unwrap();
        assert_eq!(releases[0].status, WordPressReleaseStatus::Outdated);
    }

    #[test]
    fn unparseable_versions_are_skipped_not_fatal() {
        let releases =
            parse_stable_check(r#"{"6.5.1": "outdated", "nightly": "latest"}"#).unwrap();
        assert_eq!(releases.len(), 1);
        assert_eq!(releases[0].version, "6.5.1");
    }

    #[test]
    fn a_malformed_or_empty_index_is_an_error_not_an_empty_list() {
        assert!(parse_stable_check("not json").is_err());
        assert!(parse_stable_check("{}").is_err());
        assert!(parse_stable_check(r#"{"nightly": "latest"}"#).is_err());
    }

    #[test]
    fn every_offered_version_is_downloadable() {
        for release in parse_stable_check(SAMPLE).unwrap() {
            assert!(
                crate::installer::wordpress_zip_url(Some(&release.version)).is_ok(),
                "{} is not a downloadable version",
                release.version
            );
        }
    }

    fn sample() -> Vec<WordPressRelease> {
        parse_stable_check(SAMPLE).unwrap()
    }

    #[tokio::test]
    async fn a_fresh_cache_is_served_without_fetching() {
        let cache = ReleaseCache::new();
        *cache.inner.write().await = Some((Instant::now(), sample()));
        let got = cache
            .get(|| async { Err(anyhow!("must not be called")) })
            .await
            .unwrap();
        assert_eq!(got, sample());
    }

    #[tokio::test]
    async fn an_empty_cache_is_fetched_and_populated() {
        let cache = ReleaseCache::new();
        let got = cache.get(|| async { Ok(sample()) }).await.unwrap();
        assert_eq!(got, sample());

        let held = cache.inner.read().await;
        let (fetched_at, cached) = held.as_ref().unwrap();
        assert!(fetched_at.elapsed() < Duration::from_secs(5));
        assert_eq!(*cached, sample());
    }

    #[tokio::test]
    async fn a_stale_cache_is_refetched() {
        let cache = ReleaseCache::new();
        let stale_at = Instant::now()
            .checked_sub(CACHE_TTL + Duration::from_secs(1))
            .unwrap();
        *cache.inner.write().await = Some((stale_at, Vec::new()));
        let got = cache.get(|| async { Ok(sample()) }).await.unwrap();
        assert_eq!(got, sample());
    }

    #[tokio::test]
    async fn a_failed_refetch_falls_back_to_the_stale_list() {
        let cache = ReleaseCache::new();
        let stale_at = Instant::now()
            .checked_sub(CACHE_TTL + Duration::from_secs(1))
            .unwrap();
        *cache.inner.write().await = Some((stale_at, sample()));
        let got = cache
            .get(|| async { Err(anyhow!("network down")) })
            .await
            .unwrap();
        assert_eq!(
            got,
            sample(),
            "a blip must not empty a list that worked a minute ago"
        );
    }

    #[tokio::test]
    async fn a_failure_with_no_cache_is_an_error() {
        let cache = ReleaseCache::new();
        let err = cache
            .get(|| async { Err(anyhow!("network down")) })
            .await
            .unwrap_err();
        assert!(err.to_string().contains("network down"));
    }
}
