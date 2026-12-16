use std::ffi::OsString;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context, Result};

use kaarrot_core::{
    LaravelAuthProvider, LaravelDatabase, LaravelJsRuntime, LaravelSetupOptions, LaravelStarterKit,
    LaravelTesting,
};
use kaarrot_platform::ctx::Ctx;
use tokio::process::Command;

#[must_use]
pub fn build_new_args(name: &str, o: &LaravelSetupOptions) -> Vec<String> {
    let mut a = vec![
        "new".to_owned(),
        name.to_owned(),
        "--no-interaction".to_owned(),
        "--no-ansi".to_owned(),
    ];
    match &o.starter_kit {
        LaravelStarterKit::None => {}
        LaravelStarterKit::React => a.push("--react".to_owned()),
        LaravelStarterKit::Vue => a.push("--vue".to_owned()),
        LaravelStarterKit::Livewire => a.push("--livewire".to_owned()),
        LaravelStarterKit::Svelte => a.push("--svelte".to_owned()),
        LaravelStarterKit::Community(pkg) => {
            a.push("--using".to_owned());
            a.push(pkg.clone());
        }
    }
    if matches!(o.auth, LaravelAuthProvider::WorkOs) {
        a.push("--workos".to_owned());
    }
    if o.livewire_class_components {
        a.push("--livewire-class-components".to_owned());
    }
    if o.teams {
        a.push("--teams".to_owned());
    }
    match o.testing {
        LaravelTesting::Pest => a.push("--pest".to_owned()),
        LaravelTesting::PhpUnit => a.push("--phpunit".to_owned()),
    }
    a.push("--database".to_owned());
    a.push(database_flag(o.database).to_owned());
    match o.js {
        LaravelJsRuntime::Npm => a.push("--npm".to_owned()),
        LaravelJsRuntime::Bun => a.push("--bun".to_owned()),
        LaravelJsRuntime::Skip => {}
    }
    if o.git {
        a.push("--git".to_owned());
    }
    a.push(if o.boost { "--boost" } else { "--no-boost" }.to_owned());
    a
}

#[must_use]
pub fn database_flag(d: LaravelDatabase) -> &'static str {
    match d {
        LaravelDatabase::Sqlite => "sqlite",
        LaravelDatabase::Mysql => "mysql",
        LaravelDatabase::Mariadb => "mariadb",
        LaravelDatabase::Pgsql => "pgsql",
        LaravelDatabase::Sqlsrv => "sqlsrv",
    }
}

#[must_use]
pub fn needs_git(o: &LaravelSetupOptions) -> bool {
    o.git || !matches!(o.starter_kit, LaravelStarterKit::None)
}

#[must_use]
pub fn js_runtime_command(js: LaravelJsRuntime) -> Option<&'static str> {
    match js {
        LaravelJsRuntime::Npm => Some("npm"),
        LaravelJsRuntime::Bun => Some("bun"),
        LaravelJsRuntime::Skip => None,
    }
}

#[must_use]
pub fn composer_shim_body(php_exe: &Path, composer_phar: &Path) -> String {
    format!(
        "@echo off\r\n\"{}\" \"{}\" %*\r\n",
        php_exe.display(),
        composer_phar.display()
    )
}

fn composed_path(shim_dir: &Path) -> OsString {
    let mut entries = vec![shim_dir.to_path_buf()];
    if let Some(existing) = std::env::var_os("PATH") {
        entries.extend(std::env::split_paths(&existing));
    }
    std::env::join_paths(entries).unwrap_or_else(|_| OsString::from(shim_dir))
}

fn split_target(root_path: &Path) -> Result<(&Path, String)> {
    let parent = root_path
        .parent()
        .ok_or_else(|| anyhow!("{} has no parent directory", root_path.display()))?;
    let name = root_path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| anyhow!("{} has no usable directory name", root_path.display()))?;
    Ok((parent, name.to_owned()))
}

pub async fn scaffold(
    ctx: &Ctx,
    php_exe: &Path,
    composer_phar: &Path,
    root_path: &Path,
    options: &LaravelSetupOptions,
) -> Result<()> {
    let (parent, name) = split_target(root_path)?;
    ensure_empty_target(root_path).await?;

    if needs_git(options) && !command_available("git").await {
        return Err(anyhow!(
            "git was not found on PATH — install git to use a starter kit or the git option"
        ));
    }
    if let Some(cmd) = js_runtime_command(options.js) {
        if !command_available(cmd).await {
            return Err(anyhow!(
                "{cmd} was not found on PATH — install it, or set the frontend option to \"skip\""
            ));
        }
    }

    let installer = ensure_installer(ctx, php_exe, composer_phar).await?;
    let shim_dir = write_composer_shim(ctx, php_exe, composer_phar).await?;

    let args = build_new_args(&name, options);
    let output = Command::new(php_exe)
        .arg(&installer)
        .args(&args)
        .current_dir(parent)
        .env("PATH", composed_path(&shim_dir))
        .env("COMPOSER_HOME", composer_home(ctx)?)
        .env("NO_COLOR", "1")
        .output()
        .await
        .map_err(|e| anyhow!("Failed to run the Laravel installer: {e}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let detail = if stderr.trim().is_empty() {
            stdout.trim()
        } else {
            stderr.trim()
        };
        let _ = tokio::fs::remove_dir_all(root_path).await;
        return Err(anyhow!(
            "laravel new failed (exit {:?}): {detail}",
            output.status.code()
        ));
    }
    Ok(())
}

async fn ensure_empty_target(root_path: &Path) -> Result<()> {
    if !root_path.exists() {
        return Ok(());
    }
    let mut entries = tokio::fs::read_dir(root_path)
        .await
        .with_context(|| format!("Cannot read {}", root_path.display()))?;
    if entries.next_entry().await?.is_some() {
        return Err(anyhow!(
            "{} is not empty — the Laravel installer will only scaffold into a new directory",
            root_path.display()
        ));
    }
    tokio::fs::remove_dir(root_path)
        .await
        .with_context(|| format!("Cannot clear {}", root_path.display()))?;
    Ok(())
}

async fn ensure_installer(ctx: &Ctx, php_exe: &Path, composer_phar: &Path) -> Result<PathBuf> {
    let dir = ctx.app_data_dir()?.join("laravel-installer");
    let entry = dir.join("bin").join("laravel");
    if entry.is_file() {
        return Ok(entry);
    }
    let _ = tokio::fs::remove_dir_all(&dir).await;
    if let Some(parent) = dir.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }

    let output = Command::new(php_exe)
        .arg(composer_phar)
        .args([
            "create-project",
            "--no-interaction",
            "--prefer-dist",
            "laravel/installer",
        ])
        .arg(&dir)
        .env("COMPOSER_HOME", composer_home(ctx)?)
        .output()
        .await
        .map_err(|e| anyhow!("Failed to install the Laravel installer: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(anyhow!(
            "Could not install the Laravel installer (exit {:?}): {}",
            output.status.code(),
            stderr.trim()
        ));
    }
    if !entry.is_file() {
        return Err(anyhow!(
            "The Laravel installer was installed but {} is missing",
            entry.display()
        ));
    }
    Ok(entry)
}

async fn write_composer_shim(
    ctx: &Ctx,
    php_exe: &Path,
    composer_phar: &Path,
) -> Result<PathBuf> {
    let dir = ctx.app_data_dir()?.join("composer").join("shim");
    tokio::fs::create_dir_all(&dir).await?;
    let shim = dir.join("composer.cmd");
    tokio::fs::write(&shim, composer_shim_body(php_exe, composer_phar)).await?;
    Ok(dir)
}

fn composer_home(ctx: &Ctx) -> Result<PathBuf> {
    Ok(ctx.app_data_dir()?.join("composer").join("home"))
}

async fn command_available(cmd: &str) -> bool {
    Command::new(cmd)
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .await
        .is_ok_and(|s| s.success())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn opts() -> LaravelSetupOptions {
        LaravelSetupOptions {
            starter_kit: LaravelStarterKit::None,
            auth: LaravelAuthProvider::Laravel,
            livewire_class_components: false,
            teams: false,
            testing: LaravelTesting::Pest,
            database: LaravelDatabase::Sqlite,
            js: LaravelJsRuntime::Skip,
            git: false,
            boost: false,
        }
    }

    #[test]
    fn minimal_args() {
        let a = build_new_args("blog", &opts());
        assert_eq!(
            a,
            vec![
                "new",
                "blog",
                "--no-interaction",
                "--no-ansi",
                "--pest",
                "--database",
                "sqlite",
                "--no-boost",
            ]
        );
    }

    #[test]
    fn react_pest_sqlite_npm_git_args() {
        let mut o = opts();
        o.starter_kit = LaravelStarterKit::React;
        o.js = LaravelJsRuntime::Npm;
        o.git = true;
        let a = build_new_args("shop", &o);
        assert_eq!(
            a,
            vec![
                "new",
                "shop",
                "--no-interaction",
                "--no-ansi",
                "--react",
                "--pest",
                "--database",
                "sqlite",
                "--npm",
                "--git",
                "--no-boost",
            ]
        );
    }

    #[test]
    fn livewire_workos_teams_phpunit_pgsql_bun_boost_args() {
        let o = LaravelSetupOptions {
            starter_kit: LaravelStarterKit::Livewire,
            auth: LaravelAuthProvider::WorkOs,
            livewire_class_components: true,
            teams: true,
            testing: LaravelTesting::PhpUnit,
            database: LaravelDatabase::Pgsql,
            js: LaravelJsRuntime::Bun,
            git: false,
            boost: true,
        };
        let a = build_new_args("crm", &o);
        assert_eq!(
            a,
            vec![
                "new",
                "crm",
                "--no-interaction",
                "--no-ansi",
                "--livewire",
                "--workos",
                "--livewire-class-components",
                "--teams",
                "--phpunit",
                "--database",
                "pgsql",
                "--bun",
                "--boost",
            ]
        );
    }

    #[test]
    fn community_kit_uses_using_with_package() {
        let mut o = opts();
        o.starter_kit = LaravelStarterKit::Community("acme/kit".to_owned());
        let a = build_new_args("x", &o);
        assert!(a.windows(2).any(|w| w == ["--using", "acme/kit"]));
    }

    #[test]
    fn needs_git_for_kits_and_explicit_flag() {
        let mut o = opts();
        assert!(!needs_git(&o));
        o.git = true;
        assert!(needs_git(&o));
        o.git = false;
        o.starter_kit = LaravelStarterKit::Vue;
        assert!(needs_git(&o));
    }

    #[test]
    fn needs_git_true_for_community_kit() {
        let mut o = opts();
        o.starter_kit = LaravelStarterKit::Community("acme/kit".to_owned());
        assert!(needs_git(&o));
    }

    #[test]
    fn database_flag_covers_every_engine() {
        for (db, flag) in [
            (LaravelDatabase::Sqlite, "sqlite"),
            (LaravelDatabase::Mysql, "mysql"),
            (LaravelDatabase::Mariadb, "mariadb"),
            (LaravelDatabase::Pgsql, "pgsql"),
            (LaravelDatabase::Sqlsrv, "sqlsrv"),
        ] {
            let mut o = opts();
            o.database = db;
            let a = build_new_args("app", &o);
            let idx = a.iter().position(|s| s == "--database").unwrap();
            assert_eq!(a[idx + 1], flag, "wrong flag for {db:?}");
        }
    }

    #[test]
    fn svelte_kit_and_skip_js_emit_expected_flags() {
        let mut o = opts();
        o.starter_kit = LaravelStarterKit::Svelte;
        let a = build_new_args("app", &o);
        assert!(a.iter().any(|s| s == "--svelte"));
        assert!(!a.iter().any(|s| s == "--npm" || s == "--bun"));
    }

    #[test]
    fn npm_runtime_emits_npm_flag() {
        let mut o = opts();
        o.js = LaravelJsRuntime::Npm;
        let a = build_new_args("app", &o);
        assert!(a.iter().any(|s| s == "--npm"));
    }

    #[test]
    fn default_options_scaffold_a_plain_mysql_app() {
        let a = build_new_args("app", &LaravelSetupOptions::default());
        assert_eq!(
            a,
            vec![
                "new",
                "app",
                "--no-interaction",
                "--no-ansi",
                "--pest",
                "--database",
                "mysql",
                "--no-boost",
            ]
        );
    }

    #[test]
    fn js_runtime_command_maps_each_runtime() {
        assert_eq!(js_runtime_command(LaravelJsRuntime::Npm), Some("npm"));
        assert_eq!(js_runtime_command(LaravelJsRuntime::Bun), Some("bun"));
        assert_eq!(js_runtime_command(LaravelJsRuntime::Skip), None);
    }

    #[test]
    fn composer_shim_quotes_both_paths() {
        let body = composer_shim_body(
            Path::new(r"C:\Program Files\php\php.exe"),
            Path::new(r"C:\Users\A B\AppData\composer\composer.phar"),
        );
        assert!(body.starts_with("@echo off\r\n"));
        assert!(body.contains(r#""C:\Program Files\php\php.exe""#), "{body}");
        assert!(
            body.contains(r#""C:\Users\A B\AppData\composer\composer.phar""#),
            "{body}"
        );
        assert!(body.trim_end().ends_with("%*"), "{body}");
    }

    #[test]
    fn composed_path_puts_the_shim_dir_first() {
        let shim = Path::new(r"C:\data\composer\shim");
        let composed = composed_path(shim);
        let entries: Vec<PathBuf> = std::env::split_paths(&composed).collect();
        assert_eq!(entries.first().unwrap(), shim);
    }

    #[test]
    fn split_target_separates_parent_and_name() {
        let (parent, name) = split_target(Path::new(r"C:\Users\a\Kaarrot\shop")).unwrap();
        assert_eq!(parent, Path::new(r"C:\Users\a\Kaarrot"));
        assert_eq!(name, "shop");
    }

    #[tokio::test]
    async fn ensure_empty_target_accepts_an_absent_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("missing");
        assert!(ensure_empty_target(&target).await.is_ok());
    }

    #[tokio::test]
    async fn ensure_empty_target_clears_an_empty_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("empty");
        std::fs::create_dir(&target).unwrap();
        ensure_empty_target(&target).await.unwrap();
        assert!(!target.exists(), "an empty target should be cleared away");
    }

    #[tokio::test]
    async fn ensure_empty_target_refuses_a_directory_with_content() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("mine");
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("notes.txt"), b"important").unwrap();
        let err = ensure_empty_target(&target).await.unwrap_err().to_string();
        assert!(err.contains("not empty"), "{err}");
        assert!(target.join("notes.txt").exists(), "user files must survive");
    }
}
