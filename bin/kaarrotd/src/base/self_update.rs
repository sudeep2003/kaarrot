use kaarrot_ipc::base::{Response, StagedArtifact, UpdateSource};
use kaarrot_php::base::Downloader;
use kaarrot_platform::PlatformDirs;
use kaarrot_release_manifest::LatestManifest;
use kaarrot_update::{
    select_asset, select_target, verify_minisign, verify_sha256, ArtifactKind, Asset, Channel,
    PkgFormat, Platform, ReleaseMeta,
};

use crate::base::ipc_server::internal;
use crate::base::state::DaemonState;

const LATEST_MANIFEST_URL: &str = "https://files.kaarrot.app/latest.json";
const LATEST_MANIFEST_SIG_URL: &str = "https://files.kaarrot.app/latest.json.minisig";

fn current_version() -> semver::Version {
    semver::Version::parse(env!("CARGO_PKG_VERSION"))
        .unwrap_or_else(|_| semver::Version::new(0, 0, 0))
}

async fn fetch_releases(dl: &dyn Downloader, public_key: &str) -> Option<Vec<ReleaseMeta>> {
    let body = match dl.download(LATEST_MANIFEST_URL).await {
        Ok(b) => b,
        Err(e) => {
            tracing::debug!(error = %e, "kaarrot self-update: manifest fetch failed");
            return None;
        }
    };
    let sig = match dl.download(LATEST_MANIFEST_SIG_URL).await {
        Ok(b) => b,
        Err(e) => {
            tracing::debug!(error = %e, "kaarrot self-update: manifest signature fetch failed");
            return None;
        }
    };
    let sig = String::from_utf8_lossy(&sig);
    if let Err(e) = verify_minisign(public_key, &sig, &body) {
        tracing::warn!(error = %e, "kaarrot self-update: manifest signature verification failed");
        return None;
    }
    let manifest: LatestManifest = match serde_json::from_slice(&body) {
        Ok(m) => m,
        Err(e) => {
            tracing::debug!(error = %e, "kaarrot self-update: manifest decode failed");
            return None;
        }
    };
    Some(manifest_to_releases(manifest))
}

fn manifest_to_releases(manifest: LatestManifest) -> Vec<ReleaseMeta> {
    [manifest.stable, manifest.rc]
        .into_iter()
        .flatten()
        .filter_map(entry_to_meta)
        .collect()
}

fn entry_to_meta(entry: kaarrot_release_manifest::ReleaseEntry) -> Option<ReleaseMeta> {
    if entry.draft {
        return None;
    }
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
}

async fn configured_channel(state: &DaemonState) -> Channel {
    let s = state.config.lock().await.update_channel.clone();
    Channel::parse(&s).unwrap_or_default()
}

fn from_ipc(c: kaarrot_ipc::base::Channel) -> Channel {
    match c {
        kaarrot_ipc::base::Channel::Edge => Channel::Edge,
        _ => Channel::Stable,
    }
}

fn to_ipc(c: Channel) -> kaarrot_ipc::base::Channel {
    match c {
        Channel::Stable => kaarrot_ipc::base::Channel::Stable,
        Channel::Edge => kaarrot_ipc::base::Channel::Edge,
    }
}

fn status_response(
    decision: &kaarrot_update::UpdateDecision,
    source: UpdateSource,
    checked_at_epoch: Option<u64>,
) -> Response {
    Response::UpdateStatus {
        current: decision.current.to_string(),
        latest_stable: decision.latest_stable.as_ref().map(ToString::to_string),
        latest_edge: decision.latest_edge.as_ref().map(ToString::to_string),
        channel: to_ipc(decision.channel),
        available: decision.available,
        target: decision.target.as_ref().map(ToString::to_string),
        ahead_of_stable: decision.ahead_of_stable,
        source,
        checked_at_epoch,
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct UpdateSnapshot {
    pub checked_at: u64,
    pub current: String,
    pub latest_stable: Option<String>,
    pub latest_edge: Option<String>,
    pub channel: kaarrot_ipc::base::Channel,
    pub available: bool,
    pub target: Option<String>,
    pub ahead_of_stable: bool,
}

fn now_epoch() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn snapshot_path(dirs: &PlatformDirs) -> std::path::PathBuf {
    dirs.state.join("update-check.json")
}

pub fn load_snapshot(dirs: &PlatformDirs) -> Option<UpdateSnapshot> {
    let bytes = std::fs::read(snapshot_path(dirs)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn persist_snapshot(dirs: &PlatformDirs, snap: &UpdateSnapshot) {
    let path = snapshot_path(dirs);
    let write = || -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_vec_pretty(snap).map_err(std::io::Error::other)?;
        std::fs::write(&path, json)
    };
    if let Err(e) = write() {
        tracing::debug!(error = %e, path = %path.display(), "could not persist update-check cache");
    }
}

fn snapshot_from(decision: &kaarrot_update::UpdateDecision, checked_at: u64) -> UpdateSnapshot {
    UpdateSnapshot {
        checked_at,
        current: decision.current.to_string(),
        latest_stable: decision.latest_stable.as_ref().map(ToString::to_string),
        latest_edge: decision.latest_edge.as_ref().map(ToString::to_string),
        channel: to_ipc(decision.channel),
        available: decision.available,
        target: decision.target.as_ref().map(ToString::to_string),
        ahead_of_stable: decision.ahead_of_stable,
    }
}

fn response_from_snapshot(
    snap: &UpdateSnapshot,
    effective: kaarrot_ipc::base::Channel,
    source: UpdateSource,
) -> Response {
    let running = current_version().to_string();
    let drifted = snap.current != running || snap.channel != effective;
    Response::UpdateStatus {
        current: running,
        latest_stable: snap.latest_stable.clone(),
        latest_edge: snap.latest_edge.clone(),
        channel: effective,
        available: !drifted && snap.available,
        target: if drifted { None } else { snap.target.clone() },
        ahead_of_stable: !drifted && snap.ahead_of_stable,
        source,
        checked_at_epoch: Some(snap.checked_at),
    }
}

async fn store_snapshot(state: &DaemonState, snap: UpdateSnapshot) {
    persist_snapshot(&state.dirs, &snap);
    *state.update_snapshot.write().await = Some(snap);
}

pub async fn cached_update_status(state: &DaemonState) -> Response {
    if let Some(snap) = state.update_snapshot.read().await.clone() {
        let effective = to_ipc(configured_channel(state).await);
        return response_from_snapshot(&snap, effective, UpdateSource::Cached);
    }
    Response::UpdateStatus {
        current: current_version().to_string(),
        latest_stable: None,
        latest_edge: None,
        channel: to_ipc(configured_channel(state).await),
        available: false,
        target: None,
        ahead_of_stable: false,
        source: UpdateSource::Cached,
        checked_at_epoch: None,
    }
}

pub async fn poll_if_due(state: &DaemonState, dl: &dyn Downloader, public_key: &str) {
    let last_checked = state
        .update_snapshot
        .read()
        .await
        .as_ref()
        .map(|s| s.checked_at);
    if kaarrot_update::is_check_due(last_checked, now_epoch()) {
        poll_and_refresh(state, dl, public_key).await;
    }
}

pub async fn poll_and_refresh(state: &DaemonState, dl: &dyn Downloader, public_key: &str) {
    let Some(releases) = fetch_releases(dl, public_key).await else {
        return;
    };
    let channel = configured_channel(state).await;
    let decision = select_target(&releases, channel, &current_version());
    if let Some(target) = &decision.target {
        tracing::info!(
            current = %decision.current,
            latest = %target,
            channel = %channel,
            "a newer Kaarrot version is available (run `kaarrot update`)"
        );
    }
    store_snapshot(state, snapshot_from(&decision, now_epoch())).await;
    *state.kaarrot_update.write().await = releases;
}

pub async fn check_update(
    channel_override: Option<kaarrot_ipc::base::Channel>,
    state: &DaemonState,
    dl: &dyn Downloader,
    public_key: &str,
) -> Response {
    let current = current_version();
    let channel = match channel_override {
        Some(c) => from_ipc(c),
        None => configured_channel(state).await,
    };
    if let Some(releases) = fetch_releases(dl, public_key).await {
        let decision = select_target(&releases, channel, &current);
        *state.kaarrot_update.write().await = releases;
        let snap = snapshot_from(&decision, now_epoch());
        store_snapshot(state, snap.clone()).await;
        response_from_snapshot(&snap, to_ipc(channel), UpdateSource::Live)
    } else if let Some(snap) = state.update_snapshot.read().await.clone() {
        response_from_snapshot(&snap, to_ipc(channel), UpdateSource::Cached)
    } else {
        let cache = state.kaarrot_update.read().await;
        let decision = select_target(&cache, channel, &current);
        status_response(&decision, UpdateSource::Cached, None)
    }
}

pub async fn stage_update(
    channel_override: Option<kaarrot_ipc::base::Channel>,
    state: &DaemonState,
    dl: &dyn Downloader,
    public_key: &str,
) -> Response {
    let current = current_version();
    let channel = match channel_override {
        Some(c) => from_ipc(c),
        None => configured_channel(state).await,
    };

    let Some(releases) = fetch_releases(dl, public_key).await else {
        return internal("could not fetch releases (offline or rate-limited)".to_owned());
    };
    let decision = select_target(&releases, channel, &current);
    let Some(target_ver) = decision.target.clone() else {
        return internal("already up to date — nothing to stage".to_owned());
    };
    let Some(target_rel) = releases.iter().find(|r| r.version == target_ver) else {
        return internal("internal: resolved target release vanished".to_owned());
    };
    let sel = match select_asset(target_rel, Platform::current(), PkgFormat::current()) {
        Ok(s) => s,
        Err(e) => return internal(format!("no installable artifact: {e}")),
    };

    let artifact = match dl.download(&sel.artifact.url).await {
        Ok(b) => b,
        Err(e) => return internal(format!("artifact download failed: {e}")),
    };
    let sig = match dl.download(&sel.signature.url).await {
        Ok(b) => String::from_utf8_lossy(&b).into_owned(),
        Err(e) => return internal(format!("signature download failed: {e}")),
    };
    let sums = match dl.download(&sel.checksums.url).await {
        Ok(b) => String::from_utf8_lossy(&b).into_owned(),
        Err(e) => return internal(format!("checksums download failed: {e}")),
    };

    if let Err(e) = verify_sha256(&artifact, &sums, &sel.artifact.name) {
        return internal(format!("checksum verification failed: {e}"));
    }
    if let Err(e) = verify_minisign(public_key, &sig, &artifact) {
        return internal(format!("signature verification failed: {e}"));
    }

    if !is_safe_filename(&sel.artifact.name) {
        return internal(format!("unsafe asset filename: {:?}", sel.artifact.name));
    }

    let dir = state.dirs.cache.join("update");
    if let Err(e) = tokio::fs::create_dir_all(&dir).await {
        return internal(format!("could not create staging dir: {e}"));
    }
    let path = dir.join(&sel.artifact.name);
    if let Err(e) = tokio::fs::write(&path, &artifact).await {
        return internal(format!("could not write staged artifact: {e}"));
    }
    let sig_path = dir.join(format!("{}.minisig", sel.artifact.name));
    if let Err(e) = tokio::fs::write(&sig_path, sig.as_bytes()).await {
        return internal(format!("could not write staged signature: {e}"));
    }

    let kind = match sel.kind {
        ArtifactKind::WindowsZip => StagedArtifact::WindowsZip,
        ArtifactKind::AppTarGz => StagedArtifact::AppTarGz,
        ArtifactKind::Deb => StagedArtifact::Deb,
        ArtifactKind::Pacman => StagedArtifact::Pacman,
        ArtifactKind::Rpm => StagedArtifact::Rpm,
    };
    tracing::info!(version = %target_ver, path = %path.display(), "staged verified update artifact");
    Response::Staged {
        path: path.to_string_lossy().into_owned(),
        version: target_ver.to_string(),
        kind,
    }
}

pub async fn set_update_channel(channel: kaarrot_ipc::base::Channel, state: &DaemonState) -> Response {
    let value = from_ipc(channel).as_str().to_owned();
    let mut cfg_guard = state.config.lock().await;
    let mut new = cfg_guard.clone();
    new.update_channel.clone_from(&value);
    if let Err(e) = new.validate() {
        return internal(format!("config validation failed: {e}"));
    }
    if let Err(e) = new.save(&state.config_path) {
        return internal(format!("config save failed: {e}"));
    }
    *cfg_guard = new;
    tracing::info!(channel = %value, "set update channel");
    Response::Ok
}

fn is_safe_filename(name: &str) -> bool {
    use std::path::Component;
    let mut comps = std::path::Path::new(name).components();
    matches!(
        (comps.next(), comps.next()),
        (Some(Component::Normal(_)), None)
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn channel_wire_mapping_round_trips() {
        assert_eq!(from_ipc(kaarrot_ipc::base::Channel::Stable), Channel::Stable);
        assert_eq!(from_ipc(kaarrot_ipc::base::Channel::Edge), Channel::Edge);
        assert_eq!(to_ipc(Channel::Stable), kaarrot_ipc::base::Channel::Stable);
        assert_eq!(to_ipc(Channel::Edge), kaarrot_ipc::base::Channel::Edge);
    }

    #[test]
    fn current_version_parses() {
        assert_ne!(current_version(), semver::Version::new(0, 0, 0));
    }

    #[test]
    fn manifest_to_releases_maps_and_drops_bad_entries() {
        use kaarrot_release_manifest::{AssetEntry, ReleaseEntry};
        let entry = |tag: &str, prerelease: bool, draft: bool| ReleaseEntry {
            tag_name: tag.to_owned(),
            prerelease,
            draft,
            body: Some("notes".to_owned()),
            assets: vec![AssetEntry {
                name: "a.deb".to_owned(),
                browser_download_url: "https://cdn.test/a.deb".to_owned(),
                size: 4,
            }],
        };

        let out = manifest_to_releases(LatestManifest {
            schema: 1,
            stable: Some(entry("v2.0.5", false, false)),
            rc: Some(entry("not-semver", true, false)),
        });
        assert_eq!(out.len(), 1);
        let kept = out.first().unwrap();
        assert_eq!(kept.tag, "v2.0.5");
        assert_eq!(kept.version, semver::Version::parse("2.0.5").unwrap());
        assert!(!kept.prerelease);
        assert_eq!(kept.assets.len(), 1);
        assert_eq!(kept.notes.as_deref(), Some("notes"));

        let out = manifest_to_releases(LatestManifest {
            schema: 1,
            stable: Some(entry("v2.0.5", false, true)),
            rc: None,
        });
        assert!(out.is_empty());
    }

    #[test]
    fn safe_filename_accepts_plain_names_rejects_traversal() {
        assert!(is_safe_filename("Kaarrot_Linux_x86_64_v2-0-2.deb"));
        assert!(is_safe_filename("SHA256SUMS"));
        assert!(!is_safe_filename(""));
        assert!(!is_safe_filename("../evil"));
        assert!(!is_safe_filename("a/b"));
        assert!(!is_safe_filename("/etc/passwd"));
        assert!(!is_safe_filename(".."));
    }

    #[test]
    fn status_response_maps_decision_fields() {
        let decision = kaarrot_update::UpdateDecision {
            current: semver::Version::parse("2.0.0").unwrap(),
            latest_stable: Some(semver::Version::parse("2.0.5").unwrap()),
            latest_edge: Some(semver::Version::parse("2.1.0-rc.1").unwrap()),
            channel: Channel::Stable,
            target: Some(semver::Version::parse("2.0.5").unwrap()),
            available: true,
            ahead_of_stable: false,
        };
        match status_response(&decision, UpdateSource::Live, Some(1_719_445_200)) {
            Response::UpdateStatus {
                current,
                latest_stable,
                latest_edge,
                channel,
                available,
                target,
                ahead_of_stable,
                source,
                checked_at_epoch,
            } => {
                assert_eq!(current, "2.0.0");
                assert_eq!(latest_stable.as_deref(), Some("2.0.5"));
                assert_eq!(latest_edge.as_deref(), Some("2.1.0-rc.1"));
                assert_eq!(channel, kaarrot_ipc::base::Channel::Stable);
                assert!(available);
                assert_eq!(target.as_deref(), Some("2.0.5"));
                assert!(!ahead_of_stable);
                assert_eq!(source, UpdateSource::Live);
                assert_eq!(checked_at_epoch, Some(1_719_445_200));
            }
            other => panic!("expected UpdateStatus, got {other:?}"),
        }
    }

    #[test]
    fn snapshot_response_suppresses_stale_decision_after_version_drift() {
        let snap = UpdateSnapshot {
            checked_at: 1_719_445_200,
            current: "0.0.1".into(),
            latest_stable: Some("2.0.5".into()),
            latest_edge: Some("2.1.0-rc.1".into()),
            channel: kaarrot_ipc::base::Channel::Stable,
            available: true,
            target: Some("9.9.9".into()),
            ahead_of_stable: true,
        };
        match response_from_snapshot(&snap, kaarrot_ipc::base::Channel::Stable, UpdateSource::Cached) {
            Response::UpdateStatus {
                current,
                available,
                target,
                ahead_of_stable,
                latest_stable,
                checked_at_epoch,
                ..
            } => {
                assert_eq!(current, current_version().to_string());
                assert!(!available);
                assert_eq!(target, None);
                assert!(!ahead_of_stable);
                assert_eq!(latest_stable.as_deref(), Some("2.0.5"));
                assert_eq!(checked_at_epoch, Some(1_719_445_200));
            }
            other => panic!("expected UpdateStatus, got {other:?}"),
        }
    }

    #[test]
    fn snapshot_response_preserves_decision_when_version_matches() {
        let snap = UpdateSnapshot {
            checked_at: 1_719_445_200,
            current: current_version().to_string(),
            latest_stable: Some("99.0.0".into()),
            latest_edge: Some("99.0.0".into()),
            channel: kaarrot_ipc::base::Channel::Stable,
            available: true,
            target: Some("99.0.0".into()),
            ahead_of_stable: false,
        };
        match response_from_snapshot(&snap, kaarrot_ipc::base::Channel::Stable, UpdateSource::Cached) {
            Response::UpdateStatus {
                available, target, ..
            } => {
                assert!(available);
                assert_eq!(target.as_deref(), Some("99.0.0"));
            }
            other => panic!("expected UpdateStatus, got {other:?}"),
        }
    }

    #[test]
    fn snapshot_response_suppresses_stale_decision_after_channel_switch() {
        let snap = UpdateSnapshot {
            checked_at: 1_719_445_200,
            current: current_version().to_string(),
            latest_stable: Some("2.0.5".into()),
            latest_edge: Some("2.1.0-rc.1".into()),
            channel: kaarrot_ipc::base::Channel::Stable,
            available: true,
            target: Some("2.1.0-rc.1".into()),
            ahead_of_stable: true,
        };
        match response_from_snapshot(&snap, kaarrot_ipc::base::Channel::Edge, UpdateSource::Cached) {
            Response::UpdateStatus {
                channel,
                available,
                target,
                ahead_of_stable,
                latest_edge,
                checked_at_epoch,
                ..
            } => {
                assert_eq!(channel, kaarrot_ipc::base::Channel::Edge);
                assert!(!available);
                assert_eq!(target, None);
                assert!(!ahead_of_stable);
                assert_eq!(latest_edge.as_deref(), Some("2.1.0-rc.1"));
                assert_eq!(checked_at_epoch, Some(1_719_445_200));
            }
            other => panic!("expected UpdateStatus, got {other:?}"),
        }
    }
}
