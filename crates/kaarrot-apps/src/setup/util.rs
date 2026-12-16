use std::path::Path;

use anyhow::{anyhow, Result};
use tokio::fs;

pub async fn copy_if_missing(from: &Path, to: &Path) -> Result<bool> {
    if to.exists() {
        return Ok(false);
    }
    if !from.exists() {
        return Err(anyhow!("Missing template file: {}", from.display()));
    }
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent).await?;
    }
    fs::copy(from, to).await?;
    Ok(true)
}

pub async fn append_gitignore_entry(project_root: &Path, entry: &str) -> Result<()> {
    let gitignore = project_root.join(".gitignore");
    if !gitignore.exists() {
        return Ok(());
    }
    let content = fs::read_to_string(&gitignore).await?;
    if content.lines().any(|line| line.trim() == entry) {
        return Ok(());
    }
    let mut updated = content;
    if !updated.ends_with('\n') {
        updated.push('\n');
    }
    updated.push_str(entry);
    updated.push('\n');
    fs::write(&gitignore, updated).await?;
    Ok(())
}

pub fn get_env_var(content: &str, key: &str) -> Option<String> {
    let prefix = format!("{key}=");
    content.lines().find_map(|line| {
        let body = line.trim_start();
        if body.starts_with('#') {
            return None;
        }
        body.strip_prefix(&prefix).map(|v| v.trim().to_string())
    })
}

pub fn set_env_var(content: &str, key: &str, value: &str) -> String {
    let prefix = format!("{key}=");
    let matches_key = |line: &str| {
        let body = line.trim_start();
        let body = body.strip_prefix('#').map(str::trim_start).unwrap_or(body);
        body.starts_with(&prefix)
    };
    let mut found = false;
    let mut lines: Vec<String> = content
        .lines()
        .map(|line| {
            if matches_key(line) {
                found = true;
                format!("{prefix}{value}")
            } else {
                line.to_string()
            }
        })
        .collect();
    if !found {
        if !content.is_empty() && !content.ends_with('\n') {
            lines.push(String::new());
        }
        lines.push(format!("{prefix}{value}"));
    }
    let joined = lines.join("\n");
    if content.ends_with('\n') {
        format!("{joined}\n")
    } else {
        joined
    }
}

#[must_use]
pub fn resolve_db_name(created_database: Option<&str>, project_slug: &str) -> String {
    created_database
        .map(str::to_string)
        .unwrap_or_else(|| kaarrot_db::mysql::derive_db_name(project_slug))
}

pub fn restrict_perms(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(path)?.permissions();
        perms.set_mode(0o640);
        std::fs::set_permissions(path, perms)?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

pub async fn write_restricted(path: &Path, content: &str) -> Result<()> {
    fs::write(path, content).await?;
    restrict_perms(path)?;
    Ok(())
}
