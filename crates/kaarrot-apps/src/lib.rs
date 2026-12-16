pub mod installer;
pub mod laravel_new;
pub mod php_requirement;
pub mod registry;
pub mod setup;
pub mod wordpress_detect;
pub mod wordpress_users;
pub mod wordpress_versions;

pub use installer::TemplateOptions;
pub use registry::{list_templates, AppTemplate};
pub use wordpress_detect::is_wordpress;
pub use wordpress_users::admin_users as wordpress_admin_users;
pub use wordpress_versions::available_versions as wordpress_available_versions;

use std::path::Path;

use anyhow::{anyhow, Result};

use kaarrot_platform::ctx::Ctx;

pub fn document_root(root_path: &Path, public_dir: Option<&str>) -> std::path::PathBuf {
    match public_dir {
        Some(dir) if !dir.trim().is_empty() => root_path.join(dir),
        _ => root_path.to_path_buf(),
    }
}

pub async fn install_template(
    ctx: &Ctx,
    db: &sqlx::SqlitePool,
    php_version: &str,
    app_type: &str,
    root_path: &Path,
    project_name: &str,
    options: TemplateOptions<'_>,
) -> Result<Option<String>> {
    let spec = registry::find(app_type)
        .ok_or_else(|| anyhow!("Unknown app template: {app_type}"))?;

    if spec.id == "blank" {
        installer::write_blank_starter(root_path, project_name).await?;
        return Ok(spec.public_dir.map(str::to_string));
    }

    installer::install(ctx, db, php_version, spec, root_path, project_name, options).await?;
    Ok(spec.public_dir.map(str::to_string))
}
