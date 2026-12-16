use kaarrot_core::domain::PhpVersion;
use serde::Deserialize;

use crate::base::error::PhpError;

pub const MIN_SUPPORTED: PhpVersion = kaarrot_core::domain::FIRST_SUPPORTED_MINOR;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    Stable,
    Legacy,
}

impl Channel {
    #[must_use]
    pub fn of(version: PhpVersion) -> Self {
        if version.is_legacy() {
            Channel::Legacy
        } else {
            Channel::Stable
        }
    }

    const fn manifest_stem(self) -> &'static str {
        match self {
            Channel::Stable => "php",
            Channel::Legacy => "php-legacy",
        }
    }
}

pub const PHP_LISTING_SCHEMA: u32 = 1;

pub const PHP_LISTING_BASE_URL: &str =
    "https://github.com/kaarrot/kaarrot-php-builds/releases/download/php";

#[derive(Debug, Deserialize)]
struct Listing {
    schema: u32,
    #[serde(default)]
    builds: Vec<BuildEntry>,
}

#[derive(Debug, Deserialize)]
struct BuildEntry {
    php: String,
    minor: String,
    os: String,
    arch: String,
    revision: u32,
    cli: FileEntry,
    fpm: FileEntry,
}

#[derive(Debug, Deserialize)]
struct FileEntry {
    file: String,
    sha256: String,
    #[allow(dead_code)]
    #[serde(default)]
    size: u64,
}

fn parse_listing(listing: &str) -> Result<Listing, PhpError> {
    let parsed: Listing = serde_json::from_str(listing).map_err(|e| PhpError::ListingParse {
        detail: e.to_string(),
    })?;
    if parsed.schema != PHP_LISTING_SCHEMA {
        return Err(PhpError::UnsupportedListingSchema {
            found: parsed.schema,
            supported: PHP_LISTING_SCHEMA,
        });
    }
    Ok(parsed)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    Linux,
    Macos,
}

impl Os {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Os::Linux => "linux",
            Os::Macos => "macos",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arch {
    X86_64,
    Aarch64,
}

impl Arch {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Arch::X86_64 => "x86_64",
            Arch::Aarch64 => "aarch64",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryKind {
    Cli,
    Fpm,
}

impl BinaryKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            BinaryKind::Cli => "cli",
            BinaryKind::Fpm => "fpm",
        }
    }

    #[must_use]
    pub const fn install_segments(self) -> &'static [&'static str] {
        match self {
            BinaryKind::Cli => &["bin", "php"],
            BinaryKind::Fpm => &["sbin", "php-fpm"],
        }
    }

    #[must_use]
    pub const fn archive_member(self) -> &'static str {
        match self {
            BinaryKind::Cli => "php",
            BinaryKind::Fpm => "php-fpm",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Artifact {
    pub version: PhpVersion,
    pub full_version: String,
    pub revision: u32,
    pub install_dir_name: String,
    pub cli_url: String,
    pub cli_sha256: String,
    pub fpm_url: String,
    pub fpm_sha256: String,
}

#[must_use]
pub fn listing_url(channel: Channel) -> String {
    format!("{PHP_LISTING_BASE_URL}/{}.json", channel.manifest_stem())
}

#[must_use]
pub fn listing_sig_url(channel: Channel) -> String {
    format!(
        "{PHP_LISTING_BASE_URL}/{}.json.minisig",
        channel.manifest_stem()
    )
}

pub fn resolve_from_listing(
    listing: &str,
    version: PhpVersion,
    os: Os,
    arch: Arch,
    channel: Channel,
) -> Result<Artifact, PhpError> {
    if Channel::of(version) != channel {
        return Err(PhpError::VersionUnavailable { version });
    }
    let parsed = parse_listing(listing)?;
    let want_minor = format!("{}.{}", version.major, version.minor);

    let entry = parsed
        .builds
        .into_iter()
        .find(|b| b.os == os.as_str() && b.arch == arch.as_str() && b.minor == want_minor)
        .ok_or(PhpError::VersionUnavailable { version })?;

    if entry.revision == 0 {
        return Err(PhpError::ListingParse {
            detail: format!(
                "build {} ({}-{}) has revision 0, but published builds must be >= 1",
                entry.php,
                os.as_str(),
                arch.as_str()
            ),
        });
    }

    Ok(Artifact {
        install_dir_name: format!("php-{}.{}", version.major, version.minor),
        revision: entry.revision,
        cli_url: format!("{PHP_LISTING_BASE_URL}/{}", entry.cli.file),
        cli_sha256: entry.cli.sha256,
        fpm_url: format!("{PHP_LISTING_BASE_URL}/{}", entry.fpm.file),
        fpm_sha256: entry.fpm.sha256,
        full_version: entry.php,
        version,
    })
}

#[must_use]
pub fn available_minors(listing: &str, os: Os, arch: Arch, channel: Channel) -> Vec<PhpVersion> {
    let Ok(parsed) = parse_listing(listing) else {
        return Vec::new();
    };
    let mut out: Vec<PhpVersion> = parsed
        .builds
        .iter()
        .filter(|b| b.os == os.as_str() && b.arch == arch.as_str())
        .filter_map(|b| parse_minor(&b.minor))
        .filter(|v| Channel::of(*v) == channel)
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

fn parse_minor(s: &str) -> Option<PhpVersion> {
    let (major, minor) = s.split_once('.')?;
    Some(PhpVersion::new(major.parse().ok()?, minor.parse().ok()?))
}

pub fn current_os_arch() -> Result<(Os, Arch), PhpError> {
    let os = match std::env::consts::OS {
        "linux" => Os::Linux,
        "macos" => Os::Macos,
        other => {
            return Err(PhpError::UnsupportedPlatform {
                detail: format!("no prebuilt PHP for OS {other:?}"),
            })
        }
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => Arch::X86_64,
        "aarch64" => Arch::Aarch64,
        other => {
            return Err(PhpError::UnsupportedPlatform {
                detail: format!("no prebuilt PHP for architecture {other:?}"),
            })
        }
    };
    Ok((os, arch))
}

#[must_use]
pub fn is_safe_member(name: &str) -> bool {
    use std::path::Component;
    !name.is_empty()
        && std::path::Path::new(name)
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}

#[must_use]
pub fn patch_of(full_version: &str) -> Option<u32> {
    full_version.split('.').nth(2)?.parse().ok()
}

#[must_use]
pub fn is_newer_build(
    installed_patch: &str,
    installed_rev: u32,
    candidate_patch: &str,
    candidate_rev: u32,
) -> bool {
    match (patch_of(installed_patch), patch_of(candidate_patch)) {
        (Some(installed), Some(candidate)) => {
            candidate > installed || (candidate == installed && candidate_rev > installed_rev)
        }
        _ => false,
    }
}

#[must_use]
pub fn display_build(patch: &str, revision: u32) -> String {
    if revision >= 1 {
        format!("{patch}-{revision}")
    } else {
        patch.to_owned()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;

    const LISTING: &str = r#"{
        "schema": 1,
        "generated_at": "2026-07-01T00:00:00Z",
        "builds": [
            { "php": "8.1.31", "minor": "8.1", "os": "linux", "arch": "x86_64", "revision": 1,
              "cli": { "file": "php-8.1.31-1-cli-linux-x86_64.tar.gz", "sha256": "aa", "size": 1 },
              "fpm": { "file": "php-8.1.31-1-fpm-linux-x86_64.tar.gz", "sha256": "bb", "size": 1 } },
            { "php": "8.4.21", "minor": "8.4", "os": "linux", "arch": "x86_64", "revision": 3,
              "cli": { "file": "php-8.4.21-3-cli-linux-x86_64.tar.gz", "sha256": "cc", "size": 1 },
              "fpm": { "file": "php-8.4.21-3-fpm-linux-x86_64.tar.gz", "sha256": "dd", "size": 1 } },
            { "php": "8.5.7", "minor": "8.5", "os": "linux", "arch": "x86_64", "revision": 2,
              "cli": { "file": "php-8.5.7-2-cli-linux-x86_64.tar.gz", "sha256": "ee", "size": 1 },
              "fpm": { "file": "php-8.5.7-2-fpm-linux-x86_64.tar.gz", "sha256": "ff", "size": 1 } },
            { "php": "8.5.7", "minor": "8.5", "os": "linux", "arch": "aarch64", "revision": 2,
              "cli": { "file": "php-8.5.7-2-cli-linux-aarch64.tar.gz", "sha256": "11", "size": 1 },
              "fpm": { "file": "php-8.5.7-2-fpm-linux-aarch64.tar.gz", "sha256": "22", "size": 1 } },
            { "php": "8.5.7", "minor": "8.5", "os": "macos", "arch": "aarch64", "revision": 2,
              "cli": { "file": "php-8.5.7-2-cli-macos-aarch64.tar.gz", "sha256": "33", "size": 1 },
              "fpm": { "file": "php-8.5.7-2-fpm-macos-aarch64.tar.gz", "sha256": "44", "size": 1 } }
        ]
    }"#;

    const LEGACY_LISTING: &str = r#"{
        "schema": 1,
        "generated_at": "2026-07-01T00:00:00Z",
        "builds": [
            { "php": "7.4.33", "minor": "7.4", "os": "linux", "arch": "x86_64", "revision": 1,
              "cli": { "file": "php-7.4.33-1-cli-linux-x86_64.tar.gz", "sha256": "aa", "size": 1 },
              "fpm": { "file": "php-7.4.33-1-fpm-linux-x86_64.tar.gz", "sha256": "bb", "size": 1 } },
            { "php": "8.0.30", "minor": "8.0", "os": "linux", "arch": "x86_64", "revision": 1,
              "cli": { "file": "php-8.0.30-1-cli-linux-x86_64.tar.gz", "sha256": "cc", "size": 1 },
              "fpm": { "file": "php-8.0.30-1-fpm-linux-x86_64.tar.gz", "sha256": "dd", "size": 1 } },
            { "php": "8.1.33", "minor": "8.1", "os": "linux", "arch": "x86_64", "revision": 1,
              "cli": { "file": "php-8.1.33-1-cli-linux-x86_64.tar.gz", "sha256": "ee", "size": 1 },
              "fpm": { "file": "php-8.1.33-1-fpm-linux-x86_64.tar.gz", "sha256": "ff", "size": 1 } },
            { "php": "8.1.33", "minor": "8.1", "os": "macos", "arch": "aarch64", "revision": 1,
              "cli": { "file": "php-8.1.33-1-cli-macos-aarch64.tar.gz", "sha256": "11", "size": 1 },
              "fpm": { "file": "php-8.1.33-1-fpm-macos-aarch64.tar.gz", "sha256": "22", "size": 1 } }
        ]
    }"#;

    #[test]
    fn resolve_from_listing_selects_entry_and_builds_urls() {
        let a = resolve_from_listing(
            LISTING,
            PhpVersion::new(8, 5),
            Os::Linux,
            Arch::X86_64,
            Channel::Stable,
        )
        .unwrap();
        assert_eq!(a.full_version, "8.5.7");
        assert_eq!(a.revision, 2);
        assert_eq!(a.install_dir_name, "php-8.5");
        assert_eq!(
            a.cli_url,
            "https://github.com/kaarrot/kaarrot-php-builds/releases/download/php/php-8.5.7-2-cli-linux-x86_64.tar.gz"
        );
        assert_eq!(a.cli_sha256, "ee");
        assert_eq!(
            a.fpm_url,
            "https://github.com/kaarrot/kaarrot-php-builds/releases/download/php/php-8.5.7-2-fpm-linux-x86_64.tar.gz"
        );
        assert_eq!(a.fpm_sha256, "ff");
    }

    #[test]
    fn listing_urls_point_at_the_signed_manifest() {
        assert_eq!(
            listing_url(Channel::Stable),
            "https://github.com/kaarrot/kaarrot-php-builds/releases/download/php/php.json"
        );
        assert_eq!(
            listing_sig_url(Channel::Stable),
            "https://github.com/kaarrot/kaarrot-php-builds/releases/download/php/php.json.minisig"
        );
        assert_eq!(
            listing_url(Channel::Legacy),
            "https://github.com/kaarrot/kaarrot-php-builds/releases/download/php/php-legacy.json"
        );
        assert_eq!(
            listing_sig_url(Channel::Legacy),
            "https://github.com/kaarrot/kaarrot-php-builds/releases/download/php/php-legacy.json.minisig"
        );
    }

    #[test]
    fn channel_of_splits_at_the_floor() {
        for (m, n) in [(7, 4), (8, 0), (8, 1)] {
            assert_eq!(Channel::of(PhpVersion::new(m, n)), Channel::Legacy);
        }
        for (m, n) in [(8, 2), (8, 3), (8, 4), (8, 5)] {
            assert_eq!(Channel::of(PhpVersion::new(m, n)), Channel::Stable);
        }
    }

    #[test]
    fn resolve_from_listing_anchors_arch() {
        let a = resolve_from_listing(
            LISTING,
            PhpVersion::new(8, 5),
            Os::Linux,
            Arch::Aarch64,
            Channel::Stable,
        )
        .unwrap();
        assert!(a.cli_url.contains("linux-aarch64"));
        assert_eq!(a.cli_sha256, "11");
    }

    #[test]
    fn resolve_from_listing_unknown_minor_errors() {
        match resolve_from_listing(
            LISTING,
            PhpVersion::new(8, 3),
            Os::Linux,
            Arch::X86_64,
            Channel::Stable,
        ) {
            Err(PhpError::VersionUnavailable { version }) => {
                assert_eq!(version, PhpVersion::new(8, 3));
            }
            other => panic!("expected VersionUnavailable, got {other:?}"),
        }
    }

    #[test]
    fn resolve_rejects_unknown_schema() {
        let bad = r#"{ "schema": 99, "builds": [] }"#;
        match resolve_from_listing(
            bad,
            PhpVersion::new(8, 5),
            Os::Linux,
            Arch::X86_64,
            Channel::Stable,
        ) {
            Err(PhpError::UnsupportedListingSchema { found, supported }) => {
                assert_eq!(found, 99);
                assert_eq!(supported, PHP_LISTING_SCHEMA);
            }
            other => panic!("expected UnsupportedListingSchema, got {other:?}"),
        }
    }

    #[test]
    fn resolve_reports_parse_error_on_garbage() {
        match resolve_from_listing(
            "not json",
            PhpVersion::new(8, 5),
            Os::Linux,
            Arch::X86_64,
            Channel::Stable,
        ) {
            Err(PhpError::ListingParse { .. }) => {}
            other => panic!("expected ListingParse, got {other:?}"),
        }
    }

    #[test]
    fn resolve_rejects_revision_zero() {
        let bad = r#"{ "schema": 1, "builds": [
            { "php": "8.5.7", "minor": "8.5", "os": "linux", "arch": "x86_64", "revision": 0,
              "cli": { "file": "c.tar.gz", "sha256": "aa", "size": 1 },
              "fpm": { "file": "f.tar.gz", "sha256": "bb", "size": 1 } }
        ] }"#;
        match resolve_from_listing(
            bad,
            PhpVersion::new(8, 5),
            Os::Linux,
            Arch::X86_64,
            Channel::Stable,
        ) {
            Err(PhpError::ListingParse { .. }) => {}
            other => panic!("expected ListingParse for revision 0, got {other:?}"),
        }
    }

    #[test]
    fn min_supported_floor_drops_below_8_2() {
        let got = available_minors(LISTING, Os::Linux, Arch::X86_64, Channel::Stable);
        assert_eq!(got, vec![PhpVersion::new(8, 4), PhpVersion::new(8, 5)]);
        match resolve_from_listing(
            LISTING,
            PhpVersion::new(8, 1),
            Os::Linux,
            Arch::X86_64,
            Channel::Stable,
        ) {
            Err(PhpError::VersionUnavailable { version }) => {
                assert_eq!(version, PhpVersion::new(8, 1));
            }
            other => panic!("expected VersionUnavailable for 8.1, got {other:?}"),
        }
    }

    #[test]
    fn legacy_channel_resolves_legacy_minors_and_rejects_cross_channel() {
        let a = resolve_from_listing(
            LEGACY_LISTING,
            PhpVersion::new(7, 4),
            Os::Linux,
            Arch::X86_64,
            Channel::Legacy,
        )
        .unwrap();
        assert_eq!(a.full_version, "7.4.33");
        assert_eq!(a.install_dir_name, "php-7.4");
        assert_eq!(
            a.cli_url,
            "https://github.com/kaarrot/kaarrot-php-builds/releases/download/php/php-7.4.33-1-cli-linux-x86_64.tar.gz"
        );

        assert!(matches!(
            resolve_from_listing(
                LEGACY_LISTING,
                PhpVersion::new(8, 5),
                Os::Linux,
                Arch::X86_64,
                Channel::Legacy,
            ),
            Err(PhpError::VersionUnavailable { .. })
        ));
        assert!(matches!(
            resolve_from_listing(
                LISTING,
                PhpVersion::new(8, 5),
                Os::Linux,
                Arch::X86_64,
                Channel::Legacy,
            ),
            Err(PhpError::VersionUnavailable { .. })
        ));
    }

    #[test]
    fn available_minors_partitions_by_channel() {
        assert_eq!(
            available_minors(LEGACY_LISTING, Os::Linux, Arch::X86_64, Channel::Legacy),
            vec![
                PhpVersion::new(7, 4),
                PhpVersion::new(8, 0),
                PhpVersion::new(8, 1)
            ]
        );
        assert!(
            available_minors(LEGACY_LISTING, Os::Linux, Arch::X86_64, Channel::Stable).is_empty()
        );
    }

    #[test]
    fn available_minors_anchors_platform() {
        assert_eq!(
            available_minors(LISTING, Os::Macos, Arch::Aarch64, Channel::Stable),
            vec![PhpVersion::new(8, 5)]
        );
        assert_eq!(
            available_minors(LISTING, Os::Linux, Arch::Aarch64, Channel::Stable),
            vec![PhpVersion::new(8, 5)]
        );
    }

    #[test]
    fn available_minors_malformed_listing_is_empty() {
        assert!(available_minors("", Os::Linux, Arch::X86_64, Channel::Stable).is_empty());
        assert!(available_minors("not json", Os::Linux, Arch::X86_64, Channel::Stable).is_empty());
        let unknown_schema = r#"{ "schema": 2, "builds": [] }"#;
        assert!(
            available_minors(unknown_schema, Os::Linux, Arch::X86_64, Channel::Stable).is_empty()
        );
    }

    #[test]
    fn is_newer_build_covers_patch_revision_and_autoheal() {
        assert!(is_newer_build("8.5.6", 1, "8.5.7", 1));
        assert!(is_newer_build("8.5.7", 1, "8.5.7", 2));
        assert!(is_newer_build("8.5.7", 0, "8.5.7", 1));
        assert!(!is_newer_build("8.5.7", 1, "8.5.7", 1));
        assert!(!is_newer_build("8.5.7", 2, "8.5.7", 1));
        assert!(!is_newer_build("8.5.9", 1, "8.5.7", 1));
        assert!(!is_newer_build("8.5", 0, "8.5.7", 1));
        assert_eq!(patch_of("8.5.7"), Some(7));
        assert_eq!(patch_of("8.5"), None);
    }

    #[test]
    fn display_build_omits_zero_revision() {
        assert_eq!(display_build("8.5.7", 1), "8.5.7-1");
        assert_eq!(display_build("8.5.7", 2), "8.5.7-2");
        assert_eq!(display_build("8.5.7", 0), "8.5.7");
    }

    #[test]
    fn install_segments_match_layout() {
        assert_eq!(BinaryKind::Cli.install_segments(), &["bin", "php"]);
        assert_eq!(BinaryKind::Fpm.install_segments(), &["sbin", "php-fpm"]);
        assert_eq!(BinaryKind::Cli.archive_member(), "php");
        assert_eq!(BinaryKind::Fpm.archive_member(), "php-fpm");
    }

    #[test]
    fn is_safe_member_rejects_traversal_and_absolute() {
        assert!(is_safe_member("php"));
        assert!(is_safe_member("./php"));
        assert!(!is_safe_member("../php"));
        assert!(!is_safe_member("/etc/php"));
        assert!(!is_safe_member("a/../../b"));
        assert!(!is_safe_member(""));
    }
}
