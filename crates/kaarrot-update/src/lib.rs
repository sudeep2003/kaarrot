use semver::Version;

mod artifact;
pub use artifact::{
    select_asset, sha256_for, sha256_hex, update_key_is_placeholder, verify_minisign,
    verify_sha256, ArtifactKind, ArtifactSelection, AssetError, PkgFormat, Platform, VerifyError,
    PHP_LISTING_PUBLIC_KEY, UPDATE_PUBLIC_KEY,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Channel {
    #[default]
    Stable,
    Edge,
}

impl Channel {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Edge => "edge",
        }
    }

    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "stable" => Some(Self::Stable),
            "edge" => Some(Self::Edge),
            _ => None,
        }
    }
}

impl std::fmt::Display for Channel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseMeta {
    pub version: Version,
    pub tag: String,
    pub prerelease: bool,
    pub assets: Vec<Asset>,
    pub notes: Option<String>,
}

impl ReleaseMeta {
    #[must_use]
    pub fn is_prerelease(&self) -> bool {
        self.prerelease || !self.version.pre.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateDecision {
    pub current: Version,
    pub latest_stable: Option<Version>,
    pub latest_edge: Option<Version>,
    pub channel: Channel,
    pub target: Option<Version>,
    pub available: bool,
    pub ahead_of_stable: bool,
}

pub const CHECK_INTERVAL_SECS: u64 = 4 * 60 * 60;

#[must_use]
pub fn is_check_due(last_checked_epoch: Option<u64>, now_epoch: u64) -> bool {
    last_checked_epoch.is_none_or(|last| {
        now_epoch.saturating_sub(last) >= CHECK_INTERVAL_SECS
    })
}

#[must_use]
pub fn parse_tag(tag: &str) -> Option<Version> {
    let trimmed = tag
        .strip_prefix('v')
        .or_else(|| tag.strip_prefix('V'))
        .unwrap_or(tag);
    Version::parse(trimmed).ok()
}

#[must_use]
pub fn select_target(
    releases: &[ReleaseMeta],
    channel: Channel,
    current: &Version,
) -> UpdateDecision {
    let mut latest_stable: Option<&Version> = None;
    let mut latest_edge: Option<&Version> = None;
    for r in releases {
        let v = &r.version;
        if latest_edge.is_none_or(|e| v > e) {
            latest_edge = Some(v);
        }
        if !r.is_prerelease() && latest_stable.is_none_or(|s| v > s) {
            latest_stable = Some(v);
        }
    }

    let candidate = match channel {
        Channel::Stable => latest_stable,
        Channel::Edge => latest_edge,
    };
    let target = candidate.filter(|c| *c > current).cloned();
    let available = target.is_some();
    let ahead_of_stable = !current.pre.is_empty() && latest_stable.is_none_or(|s| current > s);

    UpdateDecision {
        current: current.clone(),
        latest_stable: latest_stable.cloned(),
        latest_edge: latest_edge.cloned(),
        channel,
        target,
        available,
        ahead_of_stable,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn ver(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    fn rel(tag: &str, prerelease: bool) -> ReleaseMeta {
        ReleaseMeta {
            version: parse_tag(tag).unwrap_or_else(|| panic!("bad tag {tag}")),
            tag: tag.to_string(),
            prerelease,
            assets: Vec::new(),
            notes: None,
        }
    }

    #[test]
    fn channel_string_round_trips() {
        for ch in [Channel::Stable, Channel::Edge] {
            assert_eq!(Channel::parse(ch.as_str()), Some(ch));
            assert_eq!(ch.to_string(), ch.as_str());
        }
        assert_eq!(Channel::parse("nightly"), None);
        assert_eq!(Channel::default(), Channel::Stable);
    }

    #[test]
    fn parse_tag_strips_v_prefix_and_rejects_junk() {
        assert_eq!(parse_tag("v2.0.2"), Some(ver("2.0.2")));
        assert_eq!(parse_tag("V2.0.2-rc.3"), Some(ver("2.0.2-rc.3")));
        assert_eq!(parse_tag("2.0.2"), Some(ver("2.0.2")));
        assert_eq!(parse_tag("not-a-version"), None);
        assert_eq!(parse_tag("v2.0"), None);
    }

    #[test]
    fn prerelease_classification_uses_flag_or_semver() {
        assert!(rel("v2.0.0-rc.1", false).is_prerelease(), "semver pre");
        assert!(rel("v2.0.0", true).is_prerelease(), "source flag");
        assert!(!rel("v2.0.0", false).is_prerelease());
    }

    #[test]
    fn stable_channel_picks_highest_non_prerelease() {
        let releases = [
            rel("v2.0.0", false),
            rel("v2.1.0-rc.1", false),
            rel("v2.0.5", false),
        ];
        let d = select_target(&releases, Channel::Stable, &ver("2.0.0"));
        assert_eq!(d.latest_stable, Some(ver("2.0.5")));
        assert_eq!(d.latest_edge, Some(ver("2.1.0-rc.1")));
        assert_eq!(d.target, Some(ver("2.0.5")));
        assert!(d.available);
        assert!(!d.ahead_of_stable);
    }

    #[test]
    fn edge_channel_picks_highest_including_prerelease() {
        let releases = [rel("v2.0.5", false), rel("v2.1.0-rc.1", true)];
        let d = select_target(&releases, Channel::Edge, &ver("2.0.5"));
        assert_eq!(d.target, Some(ver("2.1.0-rc.1")));
        assert!(d.available);
    }

    #[test]
    fn prerelease_ordering_respects_semver() {
        let releases = [rel("v2.1.0-rc.1", true), rel("v2.1.0-rc.2", true)];
        let d = select_target(&releases, Channel::Edge, &ver("2.1.0-rc.1"));
        assert_eq!(d.latest_edge, Some(ver("2.1.0-rc.2")));
        assert_eq!(d.target, Some(ver("2.1.0-rc.2")));
    }

    #[test]
    fn up_to_date_when_current_equals_latest() {
        let releases = [rel("v2.0.5", false)];
        let d = select_target(&releases, Channel::Stable, &ver("2.0.5"));
        assert_eq!(d.target, None);
        assert!(!d.available);
    }

    #[test]
    fn ahead_of_stable_when_on_newer_prerelease() {
        let releases = [rel("v2.0.5", false), rel("v2.1.0-rc.3", true)];
        let d = select_target(&releases, Channel::Stable, &ver("2.1.0-rc.3"));
        assert_eq!(d.latest_stable, Some(ver("2.0.5")));
        assert_eq!(d.target, None, "no downgrade on stable");
        assert!(!d.available);
        assert!(d.ahead_of_stable);
    }

    #[test]
    fn not_ahead_of_stable_when_on_old_stable() {
        let releases = [rel("v2.0.5", false)];
        let d = select_target(&releases, Channel::Stable, &ver("2.0.0"));
        assert!(!d.ahead_of_stable);
    }

    #[test]
    fn empty_releases_yields_nothing() {
        let d = select_target(&[], Channel::Edge, &ver("2.0.0"));
        assert_eq!(d.latest_stable, None);
        assert_eq!(d.latest_edge, None);
        assert_eq!(d.target, None);
        assert!(!d.available);
        assert!(!d.ahead_of_stable);
    }

    #[test]
    fn no_stable_releases_at_all() {
        let releases = [rel("v2.1.0-rc.1", true)];
        let d = select_target(&releases, Channel::Stable, &ver("2.1.0-rc.1"));
        assert_eq!(d.latest_stable, None);
        assert_eq!(d.latest_edge, Some(ver("2.1.0-rc.1")));
        assert_eq!(d.target, None);
        assert!(d.ahead_of_stable);
    }

    #[test]
    fn build_metadata_is_ignored_in_precedence() {
        let releases = [rel("v2.0.5", false)];
        let d = select_target(&releases, Channel::Stable, &ver("2.0.5+build.7"));
        assert_eq!(d.target, None);
    }

    #[test]
    fn never_checked_is_due() {
        assert!(is_check_due(None, 1_000));
    }

    #[test]
    fn due_at_exact_interval_boundary() {
        assert!(is_check_due(Some(1_000), 1_000 + CHECK_INTERVAL_SECS));
    }

    #[test]
    fn not_due_one_second_under_interval() {
        assert!(!is_check_due(Some(1_000), 1_000 + CHECK_INTERVAL_SECS - 1));
    }

    #[test]
    fn future_last_checked_is_not_due() {
        assert!(!is_check_due(Some(2_000), 1_000));
    }
}
