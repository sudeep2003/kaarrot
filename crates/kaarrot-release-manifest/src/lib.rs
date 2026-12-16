use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

pub const LATEST_SCHEMA: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseEntry {
    pub tag_name: String,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub assets: Vec<AssetEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetEntry {
    pub name: String,
    pub browser_download_url: String,
    #[serde(default)]
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LatestManifest {
    pub schema: u32,
    pub stable: Option<ReleaseEntry>,
    pub rc: Option<ReleaseEntry>,
}

impl ReleaseEntry {
    fn version(&self) -> Option<semver::Version> {
        kaarrot_update::parse_tag(&self.tag_name)
    }

    fn is_prerelease(&self, version: &semver::Version) -> bool {
        self.prerelease || !version.pre.is_empty()
    }
}

fn rewrite_urls(
    entry: &ReleaseEntry,
    cdn_base: &str,
    mirrored_assets: &BTreeSet<(String, String)>,
) -> ReleaseEntry {
    let base = cdn_base.trim_end_matches('/');
    let assets = entry
        .assets
        .iter()
        .map(|a| {
            let key = (entry.tag_name.clone(), a.name.clone());
            let url = if mirrored_assets.contains(&key) {
                format!("{base}/releases/{}/{}", entry.tag_name, a.name)
            } else {
                a.browser_download_url.clone()
            };
            AssetEntry {
                name: a.name.clone(),
                browser_download_url: url,
                size: a.size,
            }
        })
        .collect();
    ReleaseEntry {
        tag_name: entry.tag_name.clone(),
        prerelease: entry.prerelease,
        draft: entry.draft,
        body: entry.body.clone(),
        assets,
    }
}

#[must_use]
pub fn build_manifests(
    releases: Vec<ReleaseEntry>,
    cdn_base: &str,
    mirrored_assets: &BTreeSet<(String, String)>,
) -> (Vec<ReleaseEntry>, LatestManifest) {
    let mut kept: Vec<(semver::Version, ReleaseEntry)> = releases
        .into_iter()
        .filter(|r| !r.draft)
        .filter_map(|r| {
            let v = r.version()?;
            let rewritten = rewrite_urls(&r, cdn_base, mirrored_assets);
            Some((v, rewritten))
        })
        .collect();

    kept.sort_by(|a, b| b.0.cmp(&a.0));

    let mut stable: Option<&(semver::Version, ReleaseEntry)> = None;
    let mut highest_pre: Option<&(semver::Version, ReleaseEntry)> = None;
    for item in &kept {
        let (v, entry) = item;
        if entry.is_prerelease(v) {
            if highest_pre.is_none_or(|h| v > &h.0) {
                highest_pre = Some(item);
            }
        } else if stable.is_none_or(|s| v > &s.0) {
            stable = Some(item);
        }
    }

    let rc = highest_pre.filter(|pre| stable.is_none_or(|s| pre.0 > s.0));

    let latest = LatestManifest {
        schema: LATEST_SCHEMA,
        stable: stable.map(|s| s.1.clone()),
        rc: rc.map(|r| r.1.clone()),
    };
    (kept.into_iter().map(|(_, e)| e).collect(), latest)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpectedAsset {
    pub tag: String,
    pub name: String,
    pub size: u64,
    pub sha256: Option<String>,
}

impl ExpectedAsset {
    #[must_use]
    pub fn cdn_path(&self) -> String {
        format!("releases/{}/{}", self.tag, self.name)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CdnObject {
    pub path: String,
    pub size: u64,
    pub checksum: Option<String>,
}

impl CdnObject {
    fn tag(&self) -> Option<&str> {
        let mut parts = self.path.split('/');
        match (parts.next(), parts.next(), parts.next(), parts.next()) {
            (Some("releases"), Some(tag), Some(name), None)
                if !tag.is_empty() && !name.is_empty() =>
            {
                Some(tag)
            }
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReconcilePlan {
    pub to_upload: Vec<ExpectedAsset>,
    pub to_update: Vec<ExpectedAsset>,
    pub to_delete: Vec<String>,
}

fn checksum_mismatch(expected: Option<&str>, cdn: Option<&str>) -> bool {
    match (expected, cdn) {
        (Some(e), Some(c)) => !e.eq_ignore_ascii_case(c),
        _ => false,
    }
}

#[must_use]
pub fn reconcile(
    expected: &[ExpectedAsset],
    cdn: &[CdnObject],
    known_tags: &BTreeSet<String>,
    public_tags: &BTreeSet<String>,
) -> ReconcilePlan {
    let mut plan = ReconcilePlan::default();

    let cdn_by_path: std::collections::BTreeMap<&str, &CdnObject> =
        cdn.iter().map(|o| (o.path.as_str(), o)).collect();

    for exp in expected {
        let path = exp.cdn_path();
        match cdn_by_path.get(path.as_str()) {
            None => plan.to_upload.push(exp.clone()),
            Some(obj) => {
                let differs = obj.size != exp.size
                    || checksum_mismatch(exp.sha256.as_deref(), obj.checksum.as_deref());
                if differs {
                    plan.to_update.push(exp.clone());
                }
            }
        }
    }

    if expected.is_empty() {
        return plan;
    }

    let expected_paths: BTreeSet<String> = expected.iter().map(ExpectedAsset::cdn_path).collect();

    for obj in cdn {
        if expected_paths.contains(&obj.path) {
            continue;
        }
        let Some(tag) = obj.tag() else {
            continue;
        };
        let orphan = !known_tags.contains(tag);
        let published = public_tags.contains(tag);
        if orphan || published {
            plan.to_delete.push(obj.path.clone());
        }
    }

    plan
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn entry(tag: &str, prerelease: bool, draft: bool, assets: &[&str]) -> ReleaseEntry {
        ReleaseEntry {
            tag_name: tag.to_string(),
            prerelease,
            draft,
            body: Some(format!("notes for {tag}")),
            assets: assets
                .iter()
                .map(|n| AssetEntry {
                    name: (*n).to_string(),
                    browser_download_url: format!("https://github.test/{tag}/{n}"),
                    size: 4,
                })
                .collect(),
        }
    }

    fn mirrored(pairs: &[(&str, &str)]) -> BTreeSet<(String, String)> {
        pairs
            .iter()
            .map(|(t, n)| ((*t).to_string(), (*n).to_string()))
            .collect()
    }

    #[test]
    fn drops_drafts_and_unparseable_and_sorts_newest_first() {
        let releases = vec![
            entry("v2.0.0", false, false, &["a.deb"]),
            entry("v2.1.0", false, false, &["a.deb"]),
            entry("draft", false, true, &["a.deb"]),
            entry("not-semver", false, false, &["a.deb"]),
        ];
        let (list, _) = build_manifests(releases, "https://cdn.test", &BTreeSet::new());
        let tags: Vec<_> = list.iter().map(|r| r.tag_name.as_str()).collect();
        assert_eq!(tags, vec!["v2.1.0", "v2.0.0"]);
    }

    #[test]
    fn per_asset_url_rewrite_gating() {
        let releases = vec![entry("v2.0.4", false, false, &["a.deb", "b.dmg"])];
        let (list, _) = build_manifests(
            releases,
            "https://cdn.test/",
            &mirrored(&[("v2.0.4", "a.deb")]),
        );
        let assets = &list.first().unwrap().assets;
        let a = assets.iter().find(|x| x.name == "a.deb").unwrap();
        let b = assets.iter().find(|x| x.name == "b.dmg").unwrap();
        assert_eq!(
            a.browser_download_url,
            "https://cdn.test/releases/v2.0.4/a.deb"
        );
        assert_eq!(b.browser_download_url, "https://github.test/v2.0.4/b.dmg");
    }

    #[test]
    fn latest_stable_and_rc_selection() {
        let releases = vec![
            entry("v2.0.5", false, false, &["a.deb"]),
            entry("v2.1.0-rc.1", true, false, &["a.deb"]),
            entry("v2.1.0-rc.2", false, false, &["a.deb"]),
        ];
        let (_, latest) = build_manifests(releases, "https://cdn.test", &BTreeSet::new());
        assert_eq!(latest.schema, LATEST_SCHEMA);
        assert_eq!(latest.stable.as_ref().unwrap().tag_name, "v2.0.5");
        assert_eq!(latest.rc.as_ref().unwrap().tag_name, "v2.1.0-rc.2");
    }

    #[test]
    fn rc_hidden_when_not_newer_than_stable() {
        let releases = vec![
            entry("v2.1.0", false, false, &["a.deb"]),
            entry("v2.1.0-rc.1", true, false, &["a.deb"]),
        ];
        let (_, latest) = build_manifests(releases, "https://cdn.test", &BTreeSet::new());
        assert_eq!(latest.stable.as_ref().unwrap().tag_name, "v2.1.0");
        assert!(latest.rc.is_none(), "old rc must not surface");
    }

    #[test]
    fn selection_agrees_with_select_target() {
        fn stable_agrees(releases: Vec<ReleaseEntry>) {
            let metas: Vec<kaarrot_update::ReleaseMeta> = releases
                .iter()
                .map(|r| kaarrot_update::ReleaseMeta {
                    version: kaarrot_update::parse_tag(&r.tag_name).unwrap(),
                    tag: r.tag_name.clone(),
                    prerelease: r.prerelease,
                    assets: Vec::new(),
                    notes: None,
                })
                .collect();
            let decision = kaarrot_update::select_target(
                &metas,
                kaarrot_update::Channel::Stable,
                &semver::Version::new(0, 0, 1),
            );
            let (_, latest) = build_manifests(releases, "https://cdn.test", &BTreeSet::new());
            assert_eq!(
                latest
                    .stable
                    .as_ref()
                    .and_then(|s| kaarrot_update::parse_tag(&s.tag_name)),
                decision.latest_stable
            );
        }

        stable_agrees(vec![
            entry("v2.0.5", false, false, &["a.deb"]),
            entry("v2.1.0-rc.1", true, false, &["a.deb"]),
            entry("v2.1.0-rc.3", true, false, &["a.deb"]),
        ]);
        let releases = vec![
            entry("v2.1.0", false, false, &["a.deb"]),
            entry("v2.0.0-rc.1", true, false, &["a.deb"]),
        ];
        stable_agrees(releases.clone());
        let (_, latest) = build_manifests(releases, "https://cdn.test", &BTreeSet::new());
        assert!(
            latest.rc.is_none(),
            "rc is pre-release-only, not latest_edge (which would be the stable v2.1.0 here)"
        );
    }

    #[test]
    fn wire_compatible_with_daemon_ghrelease() {
        #[derive(Deserialize, PartialEq, Debug)]
        struct GhRelease {
            tag_name: String,
            #[serde(default)]
            prerelease: bool,
            #[serde(default)]
            draft: bool,
            #[serde(default)]
            body: Option<String>,
            #[serde(default)]
            assets: Vec<GhAsset>,
        }
        #[derive(Deserialize, PartialEq, Debug)]
        struct GhAsset {
            name: String,
            browser_download_url: String,
            #[serde(default)]
            size: u64,
        }

        let list = vec![entry(
            "v2.0.4",
            false,
            false,
            &["Kaarrot_Linux_x86_64_v2-0-4.deb"],
        )];
        let json = serde_json::to_string(&list).unwrap();
        let parsed: Vec<GhRelease> = serde_json::from_str(&json).unwrap();
        let r = parsed.first().unwrap();
        assert_eq!(r.tag_name, "v2.0.4");
        assert_eq!(
            r.assets.first().unwrap().name,
            "Kaarrot_Linux_x86_64_v2-0-4.deb"
        );
        assert_eq!(r.assets.first().unwrap().size, 4);
    }

    fn exp(tag: &str, name: &str, size: u64, sha: Option<&str>) -> ExpectedAsset {
        ExpectedAsset {
            tag: tag.to_string(),
            name: name.to_string(),
            size,
            sha256: sha.map(str::to_string),
        }
    }

    fn cdn(path: &str, size: u64, checksum: Option<&str>) -> CdnObject {
        CdnObject {
            path: path.to_string(),
            size,
            checksum: checksum.map(str::to_string),
        }
    }

    fn tags(list: &[&str]) -> BTreeSet<String> {
        list.iter().map(|t| (*t).to_string()).collect()
    }

    #[test]
    fn reconcile_uploads_missing() {
        let expected = vec![exp("v2.0.4", "a.deb", 4, None)];
        let plan = reconcile(&expected, &[], &tags(&["v2.0.4"]), &tags(&["v2.0.4"]));
        assert_eq!(plan.to_upload, expected);
        assert!(plan.to_update.is_empty());
        assert!(plan.to_delete.is_empty());
    }

    #[test]
    fn reconcile_updates_on_size_diff() {
        let expected = vec![exp("v2.0.4", "a.deb", 8, None)];
        let cdn_objs = vec![cdn("releases/v2.0.4/a.deb", 4, None)];
        let plan = reconcile(&expected, &cdn_objs, &tags(&["v2.0.4"]), &tags(&["v2.0.4"]));
        assert_eq!(plan.to_update, expected);
        assert!(plan.to_upload.is_empty());
    }

    #[test]
    fn reconcile_updates_on_checksum_diff_but_not_when_unknown() {
        let cdn_objs = vec![cdn("releases/v2.0.4/a.deb", 4, Some("AABB"))];
        let mismatch = vec![exp("v2.0.4", "a.deb", 4, Some("ccdd"))];
        assert_eq!(
            reconcile(&mismatch, &cdn_objs, &tags(&["v2.0.4"]), &tags(&["v2.0.4"])).to_update,
            mismatch
        );
        let matching = vec![exp("v2.0.4", "a.deb", 4, Some("aabb"))];
        assert!(
            reconcile(&matching, &cdn_objs, &tags(&["v2.0.4"]), &tags(&["v2.0.4"]))
                .to_update
                .is_empty()
        );
        let unknown = vec![exp("v2.0.4", "a.deb", 4, None)];
        assert!(
            reconcile(&unknown, &cdn_objs, &tags(&["v2.0.4"]), &tags(&["v2.0.4"]))
                .to_update
                .is_empty()
        );
    }

    #[test]
    fn reconcile_deletes_orphan_tag() {
        let expected = vec![exp("v2.0.4", "a.deb", 4, None)];
        let cdn_objs = vec![
            cdn("releases/v2.0.4/a.deb", 4, None),
            cdn("releases/v1.9.9/old.deb", 4, None),
        ];
        let plan = reconcile(&expected, &cdn_objs, &tags(&["v2.0.4"]), &tags(&["v2.0.4"]));
        assert_eq!(plan.to_delete, vec!["releases/v1.9.9/old.deb".to_string()]);
    }

    #[test]
    fn reconcile_deletes_stale_asset_in_public_tag() {
        let expected = vec![exp("v2.0.4", "a.deb", 4, None)];
        let cdn_objs = vec![
            cdn("releases/v2.0.4/a.deb", 4, None),
            cdn("releases/v2.0.4/removed.dmg", 4, None),
        ];
        let plan = reconcile(&expected, &cdn_objs, &tags(&["v2.0.4"]), &tags(&["v2.0.4"]));
        assert_eq!(
            plan.to_delete,
            vec!["releases/v2.0.4/removed.dmg".to_string()]
        );
    }

    #[test]
    fn reconcile_protects_draft_reverted_folder() {
        let expected = vec![exp("v2.0.4", "a.deb", 4, None)];
        let cdn_objs = vec![
            cdn("releases/v2.0.4/a.deb", 4, None),
            cdn("releases/v2.1.0-rc.1/a.deb", 4, None),
        ];
        let plan = reconcile(
            &expected,
            &cdn_objs,
            &tags(&["v2.0.4", "v2.1.0-rc.1"]),
            &tags(&["v2.0.4"]),
        );
        assert!(
            plan.to_delete.is_empty(),
            "known draft folder must not be pruned, got {:?}",
            plan.to_delete
        );
    }

    #[test]
    fn reconcile_empty_expected_deletes_nothing() {
        let cdn_objs = vec![cdn("releases/v2.0.4/a.deb", 4, None)];
        let plan = reconcile(&[], &cdn_objs, &BTreeSet::new(), &BTreeSet::new());
        assert!(plan.to_delete.is_empty());
        assert!(plan.to_upload.is_empty());
    }

    #[test]
    fn reconcile_prunes_assetless_published_release() {
        let cdn_objs = vec![cdn("releases/v2.0.4/leftover.deb", 4, None)];
        let plan = reconcile(&[], &cdn_objs, &tags(&["v2.0.4"]), &tags(&["v2.0.4"]));
        assert!(plan.to_delete.is_empty(), "empty-expected guard holds");

        let expected = vec![exp("v2.0.5", "a.deb", 4, None)];
        let cdn_objs = vec![
            cdn("releases/v2.0.5/a.deb", 4, None),
            cdn("releases/v2.0.4/leftover.deb", 4, None),
        ];
        let plan = reconcile(
            &expected,
            &cdn_objs,
            &tags(&["v2.0.4", "v2.0.5"]),
            &tags(&["v2.0.4", "v2.0.5"]),
        );
        assert_eq!(
            plan.to_delete,
            vec!["releases/v2.0.4/leftover.deb".to_string()]
        );
    }

    #[test]
    fn reconcile_ignores_malformed_paths() {
        let expected = vec![exp("v2.0.4", "a.deb", 4, None)];
        let cdn_objs = vec![
            cdn("releases/v2.0.4/a.deb", 4, None),
            cdn("releases/stray.txt", 4, None),
            cdn("builds/2024/x.deb", 4, None),
        ];
        let plan = reconcile(&expected, &cdn_objs, &tags(&["v2.0.4"]), &tags(&["v2.0.4"]));
        assert!(
            plan.to_delete.is_empty(),
            "malformed/other-prefix paths kept"
        );
    }
}
