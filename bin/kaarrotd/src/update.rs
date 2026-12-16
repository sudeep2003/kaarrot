use std::path::{Path, PathBuf};

use sqlx::SqlitePool;

use kaarrot_ipc::rpc::{
    StagedUpdate, StagedUpdateKind, UpdateChannel, UpdateSource, UpdateStatus,
};
use kaarrot_platform::ctx::Ctx;
use kaarrot_release_manifest::LatestManifest;
use kaarrot_update::{
    select_asset, select_target, update_key_is_placeholder, verify_minisign, verify_sha256,
    ArtifactKind, Asset, Channel, PkgFormat, Platform, ReleaseMeta, UpdateDecision,
    UPDATE_PUBLIC_KEY,
};

const DEFAULT_MANIFEST_URL: &str = "https://files.kaarrot.com/latest.json";

const MANIFEST_URL_ENV: &str = "KAARROT_UPDATE_MANIFEST_URL";

const CHANNEL_SETTING: &str = "update_channel";

const SNAPSHOT_FILE: &str = "update-check.json";

const STAGING_DIR: &str = "update";

#[derive(Debug, Clone)]
pub struct Feed {
    pub manifest_url: String,
    pub public_key: String,
}

impl Feed {
    #[must_use]
    pub fn production() -> Self {
        let manifest_url = std::env::var(MANIFEST_URL_ENV)
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_MANIFEST_URL.to_owned());
        Self {
            manifest_url,
            public_key: UPDATE_PUBLIC_KEY.to_owned(),
        }
    }

    fn signature_url(&self) -> String {
        format!("{}.minisig", self.manifest_url)
    }

    #[must_use]
    pub fn install_block(&self) -> Option<String> {
        if update_key_is_placeholder() && self.public_key == UPDATE_PUBLIC_KEY {
            return Some(
                "this build carries a placeholder release-signing key, so it cannot verify \
                 who produced an update — installing is refused. Update from kaarrot.com."
                    .to_owned(),
            );
        }
        if Platform::current() == Platform::Unsupported {
            return Some("no self-update artifact is published for this platform".to_owned());
        }
        None
    }
}

fn current_version() -> semver::Version {
    semver::Version::parse(env!("CARGO_PKG_VERSION"))
        .unwrap_or_else(|_| semver::Version::new(0, 0, 0))
}

fn now_epoch() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn transport_is_acceptable(url: &str) -> bool {
    if url.starts_with("https://") {
        return true;
    }
    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    let host = rest
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .rsplit_once(':')
        .map_or(rest.split(['/', '?', '#']).next().unwrap_or(""), |(h, _)| h);
    matches!(host, "127.0.0.1" | "localhost" | "[::1]" | "::1")
}

const FETCH_TIMEOUT_SECS: u64 = 60;

const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;

const MAX_ARTIFACT_BYTES: u64 = 256 * 1024 * 1024;

async fn fetch(url: &str, max_bytes: u64) -> Result<Vec<u8>, String> {
    use futures_util::StreamExt as _;

    if !transport_is_acceptable(url) {
        return Err(format!("refusing to fetch update metadata over {url}"));
    }
    let client = kaarrot_binaries::installer::http_client().map_err(|e| e.to_string())?;
    let response = client
        .get(url)
        .timeout(std::time::Duration::from_secs(FETCH_TIMEOUT_SECS))
        .send()
        .await
        .map_err(|e| format!("fetching {url}: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("fetching {url}: HTTP {}", response.status()));
    }
    if response.content_length().is_some_and(|n| n > max_bytes) {
        return Err(format!("{url} is larger than the {max_bytes}-byte limit"));
    }

    let mut body = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| format!("reading {url}: {e}"))?;
        if body.len() as u64 + chunk.len() as u64 > max_bytes {
            return Err(format!("{url} is larger than the {max_bytes}-byte limit"));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

async fn fetch_releases(feed: &Feed) -> Result<Vec<ReleaseMeta>, String> {
    let body = fetch(&feed.manifest_url, MAX_MANIFEST_BYTES).await?;
    let signature = fetch(&feed.signature_url(), MAX_MANIFEST_BYTES).await?;
    let signature = String::from_utf8(signature)
        .map_err(|_| "the manifest signature is not valid UTF-8".to_owned())?;

    verify_minisign(&feed.public_key, &signature, &body)
        .map_err(|e| format!("release manifest signature verification failed: {e}"))?;

    let manifest: LatestManifest = serde_json::from_slice(&body)
        .map_err(|e| format!("could not decode the release manifest: {e}"))?;
    Ok(manifest_to_releases(manifest))
}

fn manifest_to_releases(manifest: LatestManifest) -> Vec<ReleaseMeta> {
    [manifest.stable, manifest.rc]
        .into_iter()
        .flatten()
        .filter(|entry| !entry.draft)
        .filter_map(|entry| {
            let version = kaarrot_update::parse_tag(&entry.tag_name)?;
            Some(ReleaseMeta {
                version,
                tag: entry.tag_name,
                prerelease: entry.prerelease,
                assets: entry
                    .assets
                    .into_iter()
                    .map(|a| Asset {
                        name: a.name,
                        url: a.browser_download_url,
                        size: a.size,
                    })
                    .collect(),
                notes: entry.body,
            })
        })
        .collect()
}

fn to_wire(channel: Channel) -> UpdateChannel {
    match channel {
        Channel::Stable => UpdateChannel::Stable,
        Channel::Edge => UpdateChannel::Edge,
    }
}

fn from_wire(channel: UpdateChannel) -> Channel {
    match channel {
        UpdateChannel::Stable => Channel::Stable,
        UpdateChannel::Edge => Channel::Edge,
    }
}

async fn configured_channel(db: &SqlitePool) -> Channel {
    kaarrot_db::sqlite::settings::get(db, CHANNEL_SETTING)
        .await
        .ok()
        .flatten()
        .and_then(|s| Channel::parse(&s))
        .unwrap_or_default()
}

fn cache_dir(ctx: &Ctx) -> Result<PathBuf, String> {
    ctx.app_data_dir()
        .map(|d| d.join("cache"))
        .map_err(|e| e.to_string())
}

fn snapshot_path(ctx: &Ctx) -> Result<PathBuf, String> {
    cache_dir(ctx).map(|d| d.join(SNAPSHOT_FILE))
}

async fn load_snapshot(ctx: &Ctx) -> Option<UpdateStatus> {
    let path = snapshot_path(ctx).ok()?;
    let bytes = tokio::fs::read(&path).await.ok()?;
    serde_json::from_slice(&bytes).ok()
}

async fn store_snapshot(ctx: &Ctx, status: &UpdateStatus) {
    let Ok(path) = snapshot_path(ctx) else {
        return;
    };
    let write = async {
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let json = serde_json::to_vec_pretty(status).map_err(std::io::Error::other)?;
        tokio::fs::write(&path, json).await
    };
    if let Err(e) = write.await {
        tracing::debug!(error = %e, path = %path.display(), "could not persist the update check");
    }
}

fn status_from(
    decision: &UpdateDecision,
    source: UpdateSource,
    checked_at_epoch: Option<u64>,
    feed: &Feed,
) -> UpdateStatus {
    UpdateStatus {
        current: decision.current.to_string(),
        latest_stable: decision.latest_stable.as_ref().map(ToString::to_string),
        latest_edge: decision.latest_edge.as_ref().map(ToString::to_string),
        channel: to_wire(decision.channel),
        available: decision.available,
        target: decision.target.as_ref().map(ToString::to_string),
        ahead_of_stable: decision.ahead_of_stable,
        source,
        checked_at_epoch,
        blocked_reason: feed.install_block(),
    }
}

fn never_checked(channel: Channel, feed: &Feed) -> UpdateStatus {
    UpdateStatus {
        current: current_version().to_string(),
        latest_stable: None,
        latest_edge: None,
        channel: to_wire(channel),
        available: false,
        target: None,
        ahead_of_stable: false,
        source: UpdateSource::Cached,
        checked_at_epoch: None,
        blocked_reason: feed.install_block(),
    }
}

fn reconcile(snapshot: &UpdateStatus, channel: Channel, feed: &Feed) -> UpdateStatus {
    let running = current_version().to_string();
    let drifted = snapshot.current != running || snapshot.channel != to_wire(channel);
    UpdateStatus {
        current: running,
        latest_stable: snapshot.latest_stable.clone(),
        latest_edge: snapshot.latest_edge.clone(),
        channel: to_wire(channel),
        available: !drifted && snapshot.available,
        target: if drifted {
            None
        } else {
            snapshot.target.clone()
        },
        ahead_of_stable: !drifted && snapshot.ahead_of_stable,
        source: UpdateSource::Cached,
        checked_at_epoch: snapshot.checked_at_epoch,
        blocked_reason: feed.install_block(),
    }
}

pub async fn cached_status(ctx: &Ctx, db: &SqlitePool) -> Result<UpdateStatus, String> {
    let feed = Feed::production();
    let channel = configured_channel(db).await;
    let snapshot = load_snapshot(ctx).await;
    let last_checked = snapshot.as_ref().and_then(|s| s.checked_at_epoch);

    if kaarrot_update::is_check_due(last_checked, now_epoch()) {
        spawn_background_refresh(ctx, db);
    }

    Ok(match snapshot {
        Some(snap) => reconcile(&snap, channel, &feed),
        None => never_checked(channel, &feed),
    })
}

fn spawn_background_refresh(ctx: &Ctx, db: &SqlitePool) {
    let ctx = ctx.clone();
    let db = db.clone();
    tokio::spawn(async move {
        match check(&ctx, &db, None, &Feed::production()).await {
            Ok(status) if status.available => {
                tracing::info!(
                    current = %status.current,
                    target = status.target.as_deref().unwrap_or("?"),
                    "a newer Kaarrot version is available (run `kaarrot update`)"
                );
            }
            Ok(_) => {}
            Err(e) => tracing::debug!(error = %e, "background update check failed"),
        }
    });
}

pub async fn check(
    ctx: &Ctx,
    db: &SqlitePool,
    channel_override: Option<UpdateChannel>,
    feed: &Feed,
) -> Result<UpdateStatus, String> {
    let channel = match channel_override {
        Some(c) => from_wire(c),
        None => configured_channel(db).await,
    };

    match fetch_releases(feed).await {
        Ok(releases) => {
            let decision = select_target(&releases, channel, &current_version());
            let status = status_from(&decision, UpdateSource::Live, Some(now_epoch()), feed);
            store_snapshot(ctx, &status).await;
            Ok(status)
        }
        Err(e) => {
            tracing::debug!(error = %e, "update check could not reach the release manifest");
            Ok(match load_snapshot(ctx).await {
                Some(snap) => reconcile(&snap, channel, feed),
                None => never_checked(channel, feed),
            })
        }
    }
}

pub async fn set_channel(db: &SqlitePool, channel: UpdateChannel) -> Result<(), String> {
    let value = from_wire(channel).as_str();
    kaarrot_db::sqlite::settings::set(db, CHANNEL_SETTING, value)
        .await
        .map_err(|e| e.to_string())?;
    tracing::info!(channel = value, "update channel set");
    Ok(())
}

pub async fn stage(
    ctx: &Ctx,
    db: &SqlitePool,
    channel_override: Option<UpdateChannel>,
    feed: &Feed,
) -> Result<StagedUpdate, String> {
    if let Some(reason) = feed.install_block() {
        return Err(reason);
    }

    let channel = match channel_override {
        Some(c) => from_wire(c),
        None => configured_channel(db).await,
    };
    let current = current_version();
    let releases = fetch_releases(feed).await?;
    let decision = select_target(&releases, channel, &current);
    let target_version = decision
        .target
        .clone()
        .ok_or_else(|| "already up to date — nothing to stage".to_owned())?;
    let release = releases
        .iter()
        .find(|r| r.version == target_version)
        .ok_or_else(|| "the resolved target release is not in the manifest".to_owned())?;

    let selection = select_asset(release, Platform::current(), PkgFormat::current())
        .map_err(|e| format!("no installable artifact: {e}"))?;

    if !is_single_path_component(&selection.artifact.name) {
        return Err(format!(
            "refusing to stage an artifact named {:?}",
            selection.artifact.name
        ));
    }

    let artifact = fetch(&selection.artifact.url, MAX_ARTIFACT_BYTES).await?;
    let signature = fetch(&selection.signature.url, MAX_MANIFEST_BYTES).await?;
    let signature = String::from_utf8(signature)
        .map_err(|_| "the artifact signature is not valid UTF-8".to_owned())?;
    let checksums = fetch(&selection.checksums.url, MAX_MANIFEST_BYTES).await?;
    let checksums = String::from_utf8(checksums)
        .map_err(|_| "SHA256SUMS is not valid UTF-8".to_owned())?;

    verify_sha256(&artifact, &checksums, &selection.artifact.name)
        .map_err(|e| format!("artifact checksum verification failed: {e}"))?;
    verify_minisign(&feed.public_key, &signature, &artifact)
        .map_err(|e| format!("artifact signature verification failed: {e}"))?;

    let dir = cache_dir(ctx)?.join(STAGING_DIR);
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| format!("could not create the staging directory: {e}"))?;
    let path = dir.join(&selection.artifact.name);
    tokio::fs::write(&path, &artifact)
        .await
        .map_err(|e| format!("could not write the staged artifact: {e}"))?;
    let signature_path = dir.join(format!("{}.minisig", selection.artifact.name));
    tokio::fs::write(&signature_path, signature.as_bytes())
        .await
        .map_err(|e| format!("could not write the staged signature: {e}"))?;

    tracing::info!(
        version = %target_version,
        path = %path.display(),
        "staged a verified update artifact"
    );
    Ok(StagedUpdate {
        path: path.to_string_lossy().into_owned(),
        signature_path: signature_path.to_string_lossy().into_owned(),
        version: target_version.to_string(),
        kind: match selection.kind {
            ArtifactKind::WindowsZip => StagedUpdateKind::WindowsZip,
            ArtifactKind::AppTarGz => StagedUpdateKind::AppTarGz,
            ArtifactKind::Deb => StagedUpdateKind::Deb,
            ArtifactKind::Pacman => StagedUpdateKind::Pacman,
            ArtifactKind::Rpm => StagedUpdateKind::Rpm,
        },
    })
}

fn is_single_path_component(name: &str) -> bool {
    use std::path::Component;
    let mut components = Path::new(name).components();
    matches!(
        (components.next(), components.next()),
        (Some(Component::Normal(_)), None)
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use kaarrot_release_manifest::{AssetEntry, ReleaseEntry};

    fn entry(tag: &str, prerelease: bool, draft: bool) -> ReleaseEntry {
        ReleaseEntry {
            tag_name: tag.to_owned(),
            prerelease,
            draft,
            body: Some("notes".to_owned()),
            assets: vec![AssetEntry {
                name: "Kaarrot_Windows_x86_64_v9-0-0.zip".to_owned(),
                browser_download_url: "https://cdn.test/a.zip".to_owned(),
                size: 4,
            }],
        }
    }

    #[test]
    fn manifest_entries_map_and_bad_ones_drop() {
        let out = manifest_to_releases(LatestManifest {
            schema: 1,
            stable: Some(entry("v2.0.5", false, false)),
            rc: Some(entry("not-semver", true, false)),
        });
        assert_eq!(out.len(), 1, "the unparseable tag should be dropped");
        let kept = out.first().unwrap();
        assert_eq!(kept.tag, "v2.0.5");
        assert_eq!(kept.version, semver::Version::parse("2.0.5").unwrap());
        assert_eq!(kept.assets.len(), 1);

        let drafts = manifest_to_releases(LatestManifest {
            schema: 1,
            stable: Some(entry("v2.0.5", false, true)),
            rc: None,
        });
        assert!(drafts.is_empty(), "a draft should never be surfaced");
    }

    #[test]
    fn https_is_required_off_loopback() {
        assert!(transport_is_acceptable("https://files.kaarrot.com/latest.json"));
        assert!(transport_is_acceptable("http://127.0.0.1:8080/latest.json"));
        assert!(transport_is_acceptable("http://localhost:1234/latest.json"));
        assert!(!transport_is_acceptable("http://files.kaarrot.com/latest.json"));
        assert!(!transport_is_acceptable("http://evil.test/latest.json"));
        assert!(!transport_is_acceptable("http://127.0.0.1.evil.test/x.json"));
        assert!(!transport_is_acceptable("ftp://files.kaarrot.com/latest.json"));
        assert!(!transport_is_acceptable("latest.json"));
    }

    #[test]
    fn signature_url_is_derived_from_the_manifest_url() {
        let feed = Feed {
            manifest_url: "https://h/latest.json".to_owned(),
            public_key: "k".to_owned(),
        };
        assert_eq!(feed.signature_url(), "https://h/latest.json.minisig");
    }

    #[test]
    fn artifact_names_that_are_paths_are_rejected() {
        assert!(is_single_path_component("Kaarrot_Windows_x86_64_v2-0-2.zip"));
        assert!(is_single_path_component("SHA256SUMS"));
        assert!(!is_single_path_component(""));
        assert!(!is_single_path_component(".."));
        assert!(!is_single_path_component("../evil.zip"));
        assert!(!is_single_path_component("a/b.zip"));
        assert!(!is_single_path_component(r"a\b.zip"));
        assert!(!is_single_path_component(r"C:\Windows\evil.zip"));
        assert!(!is_single_path_component("/etc/passwd"));
    }

    #[test]
    fn the_shipping_feed_is_blocked_by_its_placeholder_key() {
        let reason = Feed::production()
            .install_block()
            .expect("the placeholder key must block installs");
        assert!(reason.contains("placeholder"), "{reason}");

        let own_key = Feed {
            manifest_url: "https://h/latest.json".to_owned(),
            public_key: "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3".to_owned(),
        };
        assert_eq!(
            own_key.install_block().is_some(),
            Platform::current() == Platform::Unsupported
        );
    }

    #[test]
    fn a_cached_decision_is_suppressed_once_it_no_longer_applies() {
        let stale = UpdateStatus {
            current: "0.0.1".to_owned(),
            latest_stable: Some("2.0.5".to_owned()),
            latest_edge: Some("2.1.0-rc.1".to_owned()),
            channel: UpdateChannel::Stable,
            available: true,
            target: Some("2.0.5".to_owned()),
            ahead_of_stable: true,
            source: UpdateSource::Live,
            checked_at_epoch: Some(1_719_445_200),
            blocked_reason: None,
        };

        let feed = Feed::production();
        let out = reconcile(&stale, Channel::Stable, &feed);
        assert_eq!(out.current, current_version().to_string());
        assert!(!out.available, "the verdict was for another version");
        assert_eq!(out.target, None);
        assert!(!out.ahead_of_stable);
        assert_eq!(
            out.latest_stable.as_deref(),
            Some("2.0.5"),
            "the figures are still worth showing"
        );
        assert_eq!(out.checked_at_epoch, Some(1_719_445_200));
        assert_eq!(out.source, UpdateSource::Cached);

        let current_but_other_channel = UpdateStatus {
            current: current_version().to_string(),
            ..stale.clone()
        };
        let out = reconcile(&current_but_other_channel, Channel::Edge, &feed);
        assert_eq!(out.channel, UpdateChannel::Edge);
        assert!(!out.available);
        assert_eq!(out.target, None);

        let out = reconcile(&current_but_other_channel, Channel::Stable, &feed);
        assert!(out.available);
        assert_eq!(out.target.as_deref(), Some("2.0.5"));
    }

    #[test]
    fn the_install_gate_is_recomputed_not_replayed() {
        let unblocked_cache = UpdateStatus {
            current: current_version().to_string(),
            latest_stable: Some("9.9.9".to_owned()),
            latest_edge: Some("9.9.9".to_owned()),
            channel: UpdateChannel::Stable,
            available: true,
            target: Some("9.9.9".to_owned()),
            ahead_of_stable: false,
            source: UpdateSource::Live,
            checked_at_epoch: Some(1),
            blocked_reason: None,
        };
        let feed = Feed::production();
        assert_eq!(
            reconcile(&unblocked_cache, Channel::Stable, &feed).blocked_reason,
            feed.install_block()
        );
        assert!(
            reconcile(&unblocked_cache, Channel::Stable, &feed)
                .blocked_reason
                .is_some(),
            "the shipping feed's gate must survive a cache that says otherwise"
        );
    }
}
