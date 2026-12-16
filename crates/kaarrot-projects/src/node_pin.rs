use std::path::Path;

use kaarrot_core::{NodeDetection, Project};
use kaarrot_ipc::event::ProjectWarning;
use kaarrot_ipc::Event;
use kaarrot_platform::ctx::Ctx;
use sqlx::SqlitePool;

pub const NODE_VERSION_FILES: &[&str] = &[".nvmrc", ".node-version"];

#[must_use]
pub fn requested_major(raw: &str) -> Option<String> {
    let line = raw
        .lines()
        .map(|l| l.split('#').next().unwrap_or("").trim())
        .find(|l| !l.is_empty())?;
    let line = line.strip_prefix(['v', 'V']).unwrap_or(line);
    let major: String = line.chars().take_while(char::is_ascii_digit).collect();
    let rest = line.get(major.len()..).unwrap_or("");
    let well_formed = rest.is_empty() || rest.starts_with('.');
    (!major.is_empty() && well_formed).then(|| major.trim_start_matches('0').to_owned())
        .filter(|m| !m.is_empty())
}

pub async fn read_request(root: &Path) -> Option<(String, String)> {
    for name in NODE_VERSION_FILES {
        if let Ok(text) = tokio::fs::read_to_string(root.join(name)).await {
            let request = text
                .lines()
                .map(|l| l.split('#').next().unwrap_or("").trim())
                .find(|l| !l.is_empty())
                .unwrap_or("")
                .to_owned();
            return Some(((*name).to_owned(), request));
        }
    }
    None
}

async fn installed(db: &SqlitePool) -> Result<Vec<String>, String> {
    kaarrot_tooling::node::list_versions(db)
        .await
        .map(|all| all.into_iter().map(|v| v.version).collect())
        .map_err(|e| e.to_string())
}

pub async fn validate_pin(db: &SqlitePool, requested: &str) -> Result<Option<String>, String> {
    let requested = requested.trim();
    if requested.is_empty() || requested == "global" {
        return Ok(None);
    }
    let label = requested_major(requested).unwrap_or_else(|| requested.to_owned());
    let versions = installed(db).await?;
    if versions.contains(&label) {
        Ok(Some(label))
    } else if versions.is_empty() {
        Err(format!(
            "Node {label} is not installed, and no Node.js version is — install one from the Node screen first"
        ))
    } else {
        Err(format!(
            "Node {label} is not installed (installed: {}) — install it from the Node screen first",
            versions.join(", ")
        ))
    }
}

pub async fn store_pin(db: &SqlitePool, id: &str, version: Option<&str>) -> Result<(), String> {
    let done = sqlx::query("UPDATE projects SET node_version = ?, updated_at = ? WHERE id = ?")
        .bind(version)
        .bind(chrono::Utc::now().to_rfc3339())
        .bind(id)
        .execute(db)
        .await
        .map_err(|e| e.to_string())?;
    if done.rows_affected() == 0 {
        return Err("Project not found".to_owned());
    }
    Ok(())
}

async fn inspect(db: &SqlitePool, root: &Path) -> Result<NodeDetection, String> {
    let Some((file, requested)) = read_request(root).await else {
        return Ok(NodeDetection { file: None, requested: None, matched: None, node_version: None });
    };
    let versions = installed(db).await?;
    let matched = requested_major(&requested).filter(|m| versions.contains(m));
    Ok(NodeDetection { file: Some(file), requested: Some(requested), matched, node_version: None })
}

pub async fn detect_for_new_project(
    ctx: &Ctx,
    db: &SqlitePool,
    domain: &str,
    root: &Path,
) -> Option<String> {
    let found = match inspect(db, root).await {
        Ok(found) => found,
        Err(e) => {
            tracing::warn!("could not check {domain}'s Node version file: {e}");
            return None;
        }
    };
    if let (Some(file), Some(requested), None) = (&found.file, &found.requested, &found.matched) {
        ctx.emit(Event::ProjectWarning(ProjectWarning {
            domain: domain.to_owned(),
            message: format!(
                "{file} asks for Node {requested}, which isn't installed — the project uses the \
                 global Node version until you install it and pin it in the project settings."
            ),
        }));
    }
    found.matched
}

pub async fn detect(ctx: &Ctx, db: &SqlitePool, project: &Project) -> Result<NodeDetection, String> {
    let mut found = inspect(db, Path::new(&project.root_path)).await?;
    found.node_version = project.node_version.clone();
    if let Some(version) = found.matched.clone() {
        if project.node_version.as_deref() != Some(version.as_str()) {
            store_pin(db, &project.id, Some(&version)).await?;
            let mut updated = project.clone();
            updated.node_version = Some(version.clone());
            ctx.emit(Event::ProjectUpdated(updated));
        }
        found.node_version = Some(version);
    }
    Ok(found)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn a_request_maps_to_its_major_line() {
        for (raw, want) in [
            ("22", Some("22")),
            ("v22.11.0\n", Some("22")),
            ("V24", Some("24")),
            ("22.x", Some("22")),
            ("  20.18.1  # team default\n", Some("20")),
            ("\n# comment only line\n18\n", Some("18")),
            ("lts/*", None),
            ("lts/iron", None),
            ("node", None),
            ("system", None),
            ("22abc", None),
            ("", None),
            ("0", None),
        ] {
            assert_eq!(requested_major(raw).as_deref(), want, "{raw:?}");
        }
    }

    #[tokio::test]
    async fn nvmrc_wins_over_node_version() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join(".node-version"), "20\n").unwrap();
        assert_eq!(
            read_request(tmp.path()).await,
            Some((".node-version".to_owned(), "20".to_owned()))
        );
        std::fs::write(tmp.path().join(".nvmrc"), "# pinned\nv22.11.0\n").unwrap();
        assert_eq!(
            read_request(tmp.path()).await,
            Some((".nvmrc".to_owned(), "v22.11.0".to_owned()))
        );
    }

    #[tokio::test]
    async fn no_file_reads_as_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(read_request(tmp.path()).await, None);
    }
}
