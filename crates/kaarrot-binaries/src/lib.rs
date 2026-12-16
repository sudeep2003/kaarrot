pub mod archive;
pub mod extensions;
pub mod installer;
pub mod phpredis;
pub mod remove;
mod manifest;
mod registry;

pub use installer::{install, is_install_valid, reinstall};
pub use registry::{available_binaries, BinarySpec};
pub use remove::{blockers as removal_blockers, read_usage, remove, Usage};

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use anyhow::Result;
use sqlx::{Row, SqlitePool};

use kaarrot_platform::ctx::Ctx;

use manifest::ManifestEntry;

pub use kaarrot_core::InstalledBinary;

pub async fn resolve_all(ctx: &Ctx) -> Vec<BinarySpec> {
    let embedded = available_binaries();
    let cache_dir = match ctx.app_data_dir() {
        Ok(dir) => dir.join("binaries"),
        Err(_) => return embedded,
    };
    match manifest::load(&cache_dir).await {
        Some(over) => overlay(embedded, over),
        None => embedded,
    }
}

pub async fn resolve(ctx: &Ctx, name: &str) -> Option<BinarySpec> {
    resolve_all(ctx).await.into_iter().find(|b| b.name == name)
}

fn overlay(mut base: Vec<BinarySpec>, over: Vec<ManifestEntry>) -> Vec<BinarySpec> {
    for entry in over {
        let name = entry.name.clone();
        if let Err(reason) = apply_entry(&mut base, entry) {
            tracing::warn!(
                "hosted binary list: ignoring entry `{name}` — {reason}; the compiled-in \
                 entry stands"
            );
        }
    }
    base
}

fn apply_entry(base: &mut Vec<BinarySpec>, entry: ManifestEntry) -> Result<(), String> {
    let name = entry.name.trim();
    if name.is_empty() {
        return Err("it has no name".to_owned());
    }

    let sha256 = entry
        .sha256
        .as_deref()
        .map(str::trim)
        .filter(|s| registry::is_pinned_sha256(s))
        .ok_or_else(|| {
            format!(
                "its sha256 is {:?}, not the 64 hex digits a pin must be — the hosted list \
                 may never weaken or remove a pin",
                entry.sha256
            )
        })?
        .to_owned();

    if let Some(url) = entry.url.as_deref() {
        if !registry::is_downloadable_url(url) {
            return Err(format!("its url is not https://: {url}"));
        }
    }

    if let Some(existing) = base.iter_mut().find(|b| b.name == name) {
        if let Some(version) = entry.version {
            existing.version = version;
        }
        if let Some(url) = entry.url {
            existing.url = url;
        }
        if let Some(archive) = entry.archive {
            existing.archive = archive;
        }
        existing.sha256 = Some(sha256);
        return Ok(());
    }

    let (Some(version), Some(url), Some(archive)) = (entry.version, entry.url, entry.archive) else {
        return Err(
            "it names a binary this build does not know, so it must supply version, url and \
             archive as well"
                .to_owned(),
        );
    };
    base.push(BinarySpec {
        name: name.to_owned(),
        version,
        url,
        sha256: Some(sha256),
        archive,
    });
    Ok(())
}

pub async fn adopt_orphaned_installs(ctx: &Ctx, db: &SqlitePool) -> Result<Vec<String>> {
    let root = ctx.app_data_dir()?.join("binaries");
    if !root.exists() {
        return Ok(Vec::new());
    }

    let known: HashSet<String> = sqlx::query("SELECT name FROM binaries")
        .fetch_all(db)
        .await?
        .into_iter()
        .map(|r| r.get::<String, _>("name"))
        .collect();

    let mut adopted = Vec::new();
    let mut entries = tokio::fs::read_dir(&root).await?;
    while let Some(entry) = entries.next_entry().await? {
        if !entry.file_type().await.map(|t| t.is_dir()).unwrap_or(false) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('_') || known.contains(&name) {
            continue;
        }
        let Some((version, path)) = newest_valid_version(&entry.path()).await else {
            continue;
        };
        sqlx::query(
            "INSERT OR REPLACE INTO binaries (name, version, install_path, installed_at)
             VALUES (?, ?, ?, ?)",
        )
        .bind(&name)
        .bind(&version)
        .bind(path.to_string_lossy().to_string())
        .bind(chrono::Utc::now().to_rfc3339())
        .execute(db)
        .await?;
        tracing::info!("Adopted on-disk install `{name}` {version} at {}", path.display());
        adopted.push(name);
    }
    Ok(adopted)
}

async fn newest_valid_version(name_dir: &Path) -> Option<(String, PathBuf)> {
    let mut best: Option<(String, PathBuf)> = None;
    let mut entries = tokio::fs::read_dir(name_dir).await.ok()?;
    while let Ok(Some(entry)) = entries.next_entry().await {
        let path = entry.path();
        if !is_install_valid(&path) {
            continue;
        }
        let version = entry.file_name().to_string_lossy().to_string();
        if best.as_ref().is_none_or(|(v, _)| version > *v) {
            best = Some((version, path));
        }
    }
    best
}

pub async fn validate_installs(db: &SqlitePool) -> Result<Vec<String>> {
    let rows = sqlx::query("SELECT name, install_path FROM binaries")
        .fetch_all(db)
        .await?;

    let mut removed = Vec::new();
    for row in rows {
        let name: String = row.get("name");
        let install_path: String = row.get("install_path");
        if !is_install_valid(Path::new(&install_path)) {
            tracing::warn!(
                "Binary `{name}` recorded at {install_path} is missing or partial — removing DB row"
            );
            sqlx::query("DELETE FROM binaries WHERE name = ?")
                .bind(&name)
                .execute(db)
                .await?;
            removed.push(name);
        }
    }
    Ok(removed)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::{overlay, ManifestEntry};
    use kaarrot_core::{ArchiveKind, BinarySpec};

    const EMBEDDED_PIN: &str = "1111111111111111111111111111111111111111111111111111111111111111";
    const HOSTED_PIN: &str = "2222222222222222222222222222222222222222222222222222222222222222";

    fn spec(name: &str, url: &str) -> BinarySpec {
        BinarySpec {
            name: name.into(),
            version: "1".into(),
            url: url.into(),
            sha256: Some(EMBEDDED_PIN.into()),
            archive: ArchiveKind::Zip,
        }
    }

    fn entry(name: &str) -> ManifestEntry {
        ManifestEntry {
            name: name.into(),
            version: None,
            url: None,
            sha256: Some(HOSTED_PIN.into()),
            archive: None,
        }
    }

    fn find<'a>(all: &'a [BinarySpec], name: &str) -> &'a BinarySpec {
        all.iter()
            .find(|b| b.name == name)
            .unwrap_or_else(|| panic!("`{name}` should be present"))
    }

    #[test]
    fn a_hosted_entry_repoints_the_url_and_its_pin() {
        let base = vec![spec("php-8.4", "https://old"), spec("nginx", "https://n")];
        let out = overlay(
            base,
            vec![ManifestEntry {
                url: Some("https://new".into()),
                version: Some("8.4.99".into()),
                ..entry("php-8.4")
            }],
        );

        assert_eq!(out.len(), 2, "amending an entry does not add one");
        let php = find(&out, "php-8.4");
        assert_eq!(php.url, "https://new", "the hosted list overrides the URL");
        assert_eq!(php.version, "8.4.99");
        assert_eq!(php.sha256.as_deref(), Some(HOSTED_PIN), "and its pin with it");
        assert_eq!(
            find(&out, "nginx").url,
            "https://n",
            "an untouched embedded entry survives"
        );
    }

    #[test]
    fn omitted_fields_keep_the_compiled_in_value() {
        let out = overlay(vec![spec("nginx", "https://n")], vec![entry("nginx")]);
        let nginx = find(&out, "nginx");
        assert_eq!(nginx.url, "https://n", "no url supplied, so none replaced");
        assert_eq!(nginx.version, "1", "no version supplied, so none replaced");
        assert_eq!(nginx.archive, ArchiveKind::Zip);
        assert_eq!(nginx.sha256.as_deref(), Some(HOSTED_PIN));
    }

    #[test]
    fn an_entry_without_a_usable_pin_is_refused_and_the_embedded_pin_stands() {
        for bad in [
            None,
            Some(String::new()),
            Some("   ".into()),
            Some("deadbeef".into()),
            Some("z".repeat(64)),
        ] {
            let out = overlay(
                vec![spec("php-8.4", "https://old")],
                vec![ManifestEntry {
                    url: Some("https://attacker".into()),
                    sha256: bad.clone(),
                    ..entry("php-8.4")
                }],
            );
            let php = find(&out, "php-8.4");
            assert_eq!(
                php.sha256.as_deref(),
                Some(EMBEDDED_PIN),
                "{bad:?} must not clear or weaken the compiled-in pin"
            );
            assert_eq!(
                php.url, "https://old",
                "{bad:?} must not repoint the URL either — the entry is refused whole"
            );
        }
    }

    #[test]
    fn a_non_https_url_is_refused_whole() {
        let out = overlay(
            vec![spec("php-8.4", "https://old")],
            vec![ManifestEntry {
                url: Some("http://attacker".into()),
                ..entry("php-8.4")
            }],
        );
        let php = find(&out, "php-8.4");
        assert_eq!(php.url, "https://old");
        assert_eq!(
            php.sha256.as_deref(),
            Some(EMBEDDED_PIN),
            "the refused entry's pin is not applied either"
        );
    }

    #[test]
    fn a_new_name_is_added_only_with_the_whole_tuple() {
        let base = vec![spec("nginx", "https://n")];
        let incomplete = overlay(base.clone(), vec![entry("caddy")]);
        assert_eq!(
            incomplete.len(),
            1,
            "a new name with no url/version/archive is not enough to install anything"
        );

        let out = overlay(
            base,
            vec![ManifestEntry {
                version: Some("2.8.4".into()),
                url: Some("https://caddy".into()),
                archive: Some(ArchiveKind::TarGz),
                ..entry("caddy")
            }],
        );
        assert_eq!(out.len(), 2);
        let caddy = find(&out, "caddy");
        assert_eq!(caddy.version, "2.8.4");
        assert_eq!(caddy.url, "https://caddy");
        assert_eq!(caddy.archive, ArchiveKind::TarGz);
        assert_eq!(caddy.sha256.as_deref(), Some(HOSTED_PIN));
    }

    #[test]
    fn one_refused_entry_does_not_discard_the_rest_of_the_list() {
        let out = overlay(
            vec![spec("php-8.4", "https://old"), spec("nginx", "https://n")],
            vec![
                ManifestEntry {
                    sha256: None,
                    ..entry("php-8.4")
                },
                ManifestEntry {
                    url: Some("https://new-nginx".into()),
                    ..entry("nginx")
                },
            ],
        );
        assert_eq!(find(&out, "php-8.4").url, "https://old", "refused");
        assert_eq!(find(&out, "nginx").url, "https://new-nginx", "still applied");
    }

    #[test]
    fn a_nameless_entry_is_refused() {
        let out = overlay(vec![spec("nginx", "https://n")], vec![entry("   ")]);
        assert_eq!(out.len(), 1, "a nameless entry adds nothing");
        assert_eq!(find(&out, "nginx").sha256.as_deref(), Some(EMBEDDED_PIN));
    }
}
