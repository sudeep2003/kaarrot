use std::collections::HashMap;

use kaarrot_core::domain::PhpVersion;
use kaarrot_ipc::base::PhpUpdate;
use kaarrot_php::base::{
    current_os_arch, discover_bundled, display_build, is_newer_build, resolve_from_listing,
    Channel, Downloader,
};

use crate::base::php_install::{fetch_verified_listing, installed_patch, installed_revision};
use crate::base::state::DaemonState;

pub(crate) fn installed_minors(state: &DaemonState) -> Vec<PhpVersion> {
    discover_bundled(&state.dirs)
        .unwrap_or_default()
        .into_iter()
        .map(|(v, _)| v)
        .collect()
}

async fn fetch_channel(dl: &dyn Downloader, public_key: &str, channel: Channel) -> Option<String> {
    match fetch_verified_listing(dl, public_key, channel).await {
        Ok(body) => Some(body),
        Err(e) => {
            tracing::debug!(error = %e, ?channel, "php update poll: listing fetch/verify failed, keeping cached updates for this channel");
            None
        }
    }
}

pub async fn poll_and_refresh(state: &DaemonState, dl: &dyn Downloader, public_key: &str) {
    let minors = installed_minors(state);
    if minors.is_empty() {
        return;
    }
    let (os, arch) = match current_os_arch() {
        Ok(p) => p,
        Err(e) => {
            tracing::debug!(error = %e, "php update poll skipped: unsupported platform");
            return;
        }
    };
    let stable = if minors.iter().any(|v| !v.is_legacy()) {
        fetch_channel(dl, public_key, Channel::Stable).await
    } else {
        None
    };
    let legacy = if minors.iter().any(|v| v.is_legacy()) {
        fetch_channel(dl, public_key, Channel::Legacy).await
    } else {
        None
    };

    let previous = state.php_updates.read().await.clone();
    let mut latest: HashMap<PhpVersion, (String, u32)> = HashMap::new();
    for minor in minors {
        let channel = Channel::of(minor);
        let listing = match channel {
            Channel::Stable => stable.as_deref(),
            Channel::Legacy => legacy.as_deref(),
        };
        let Some(listing) = listing else {
            if let Some(prev) = previous.get(&minor) {
                latest.insert(minor, prev.clone());
            }
            continue;
        };
        let artifact = match resolve_from_listing(listing, minor, os, arch, channel) {
            Ok(a) => a,
            Err(kaarrot_php::base::PhpError::VersionUnavailable { .. }) => continue,
            Err(e) => {
                tracing::debug!(error = %e, "php update poll aborted: manifest unusable, keeping cache");
                return;
            }
        };
        if let Some(installed) = installed_patch(&state.dirs, minor) {
            let installed_rev = installed_revision(&state.dirs, minor);
            if is_newer_build(
                &installed,
                installed_rev,
                &artifact.full_version,
                artifact.revision,
            ) {
                tracing::info!(
                    version = %minor,
                    installed = %display_build(&installed, installed_rev),
                    latest = %display_build(&artifact.full_version, artifact.revision),
                    "a newer PHP build is available (run `kaarrot update php`)"
                );
            }
        }
        latest.insert(minor, (artifact.full_version, artifact.revision));
    }
    *state.php_updates.write().await = latest;
}

pub async fn cached_updates(state: &DaemonState) -> Vec<PhpUpdate> {
    let cache = state.php_updates.read().await;
    let mut out = Vec::new();
    for minor in installed_minors(state) {
        let (Some(installed), Some((latest_patch, latest_rev))) =
            (installed_patch(&state.dirs, minor), cache.get(&minor))
        else {
            continue;
        };
        let installed_rev = installed_revision(&state.dirs, minor);
        if is_newer_build(&installed, installed_rev, latest_patch, *latest_rev) {
            out.push(PhpUpdate {
                version: minor,
                installed: display_build(&installed, installed_rev),
                latest: display_build(latest_patch, *latest_rev),
            });
        }
    }
    out
}
