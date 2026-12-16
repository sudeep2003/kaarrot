use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, Result};

use kaarrot_core::PhpExtension;
use kaarrot_platform::ctx::Ctx;
use kaarrot_vhost::php as ini;

pub fn shipped(php_root: &Path) -> Result<Vec<String>> {
    let ext = php_root.join("ext");
    let entries = std::fs::read_dir(&ext)
        .map_err(|e| anyhow!("could not read {}: {e}", ext.display()))?;
    let mut names: BTreeSet<String> = BTreeSet::new();
    for entry in entries.flatten() {
        let file = entry.file_name().to_string_lossy().to_lowercase();
        if let Some(name) = file.strip_prefix("php_").and_then(|f| f.strip_suffix(".dll")) {
            if !name.is_empty() {
                names.insert(name.to_owned());
            }
        }
    }
    Ok(names.into_iter().collect())
}

#[must_use]
pub fn parse_modules(output: &str) -> BTreeSet<String> {
    output
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('['))
        .map(|l| match l.to_lowercase().as_str() {
            "zend opcache" => "opcache".to_owned(),
            other => other.replace(' ', "_"),
        })
        .collect()
}

fn php_exe(php_root: &Path) -> PathBuf {
    php_root.join(if cfg!(windows) { "php.exe" } else { "php" })
}

pub async fn loaded_modules(ctx: &Ctx, php_root: &Path, php_ini: &Path) -> Result<BTreeSet<String>> {
    let exe = php_exe(php_root);
    let mut cmd = tokio::process::Command::new(&exe);
    cmd.arg("-c").arg(php_ini).arg("-m").current_dir(php_root);
    cmd.env("PHPRC", php_ini);
    if let Ok(conf_d) = ini::conf_d_dir(ctx) {
        cmd.env("PHP_INI_SCAN_DIR", conf_d);
    }
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = cmd
        .output()
        .await
        .map_err(|e| anyhow!("could not run {}: {e}", exe.display()))?;
    if !out.status.success() {
        return Err(anyhow!(
            "{} -m exited with {}: {}",
            exe.display(),
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(parse_modules(&String::from_utf8_lossy(&out.stdout)))
}

#[must_use]
pub fn locked_reason(name: &str) -> Option<String> {
    if name == "xdebug" {
        return Some("Switched on the Debug screen (or `kaarrot xdebug on|off`)".to_owned());
    }
    ini::REQUIRED_EXTENSIONS
        .contains(&name)
        .then(|| "Always on: phpMyAdmin and Kaarrot's database features need it".to_owned())
}

pub async fn enabled(ctx: &Ctx, version: &str) -> Result<Vec<String>> {
    Ok(ini::read_extension_choices(ctx, version)
        .await?
        .unwrap_or_else(ini::default_extensions))
}

#[must_use]
pub fn rows(
    shipped: &[String],
    enabled: &[String],
    loaded: &BTreeSet<String>,
    xdebug_on: bool,
) -> Vec<PhpExtension> {
    shipped
        .iter()
        .map(|name| {
            let required = ini::REQUIRED_EXTENSIONS.contains(&name.as_str());
            let is_enabled = if name == "xdebug" {
                xdebug_on
            } else {
                required || enabled.iter().any(|e| e == name)
            };
            PhpExtension {
                name: name.clone(),
                zend: ini::ZEND_EXTENSIONS.contains(&name.as_str()),
                enabled: is_enabled,
                loaded: loaded.contains(name),
                locked: locked_reason(name),
            }
        })
        .collect()
}

pub async fn list(ctx: &Ctx, version: &str, install_root: &Path) -> Result<Vec<PhpExtension>> {
    let php_root = ini::find_php_root(install_root)
        .ok_or_else(|| anyhow!("no PHP distribution under {}", install_root.display()))?;
    let php_ini = ini::ensure_php_ini(ctx, install_root).await?;
    let shipped = shipped(&php_root)?;
    let enabled = enabled(ctx, version).await?;
    let loaded = loaded_modules(ctx, &php_root, &php_ini).await?;
    Ok(rows(&shipped, &enabled, &loaded, ini::xdebug_is_enabled(ctx)))
}

pub async fn set(
    ctx: &Ctx,
    version: &str,
    install_root: &Path,
    name: &str,
    on: bool,
) -> Result<()> {
    let name = name.trim().to_lowercase();
    let name = name.strip_prefix("php_").unwrap_or(&name);
    let name = name.strip_suffix(".dll").unwrap_or(name).to_owned();
    let php_root = ini::find_php_root(install_root)
        .ok_or_else(|| anyhow!("no PHP distribution under {}", install_root.display()))?;
    let shipped = shipped(&php_root)?;
    if !shipped.contains(&name) {
        return Err(anyhow!(
            "PHP {version} does not ship an extension called `{name}` (there is no ext/php_{name}.dll)"
        ));
    }
    if let Some(why) = locked_reason(&name) {
        return Err(anyhow!("`{name}` can't be switched here. {why}."));
    }

    let mut chosen = enabled(ctx, version).await?;
    chosen.retain(|n| *n != name);
    if on {
        chosen.push(name.clone());
    }
    ini::write_extension_choices(ctx, version, &chosen).await?;
    tracing::info!("PHP {version}: {name} switched {}", if on { "on" } else { "off" });
    ini::ensure_php_ini(ctx, install_root).await?;
    Ok(())
}

pub async fn forget(ctx: &Ctx, version: &str) -> Result<()> {
    ini::forget_extension_choices(ctx, version).await
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;

    const PHP_M: &str = "[PHP Modules]\nCore\ncurl\ndate\nmysqli\nZend OPcache\n\n[Zend Modules]\nXdebug\nZend OPcache\n";

    #[test]
    fn php_m_output_maps_to_dll_names() {
        let m = parse_modules(PHP_M);
        for name in ["core", "curl", "mysqli", "opcache", "xdebug"] {
            assert!(m.contains(name), "{name}: {m:?}");
        }
        assert!(!m.iter().any(|n| n.starts_with('[')));
    }

    #[test]
    fn rows_join_ships_enabled_and_loaded() {
        let shipped: Vec<String> = ["curl", "intl", "mysqli", "opcache", "xdebug"]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        let enabled = vec!["curl".to_owned(), "intl".to_owned()];
        let loaded = parse_modules(PHP_M);
        let rows = rows(&shipped, &enabled, &loaded, false);
        let get = |n: &str| rows.iter().find(|r| r.name == n).unwrap().clone();

        assert!(get("curl").enabled && get("curl").loaded);
        let intl = get("intl");
        assert!(intl.enabled && !intl.loaded, "enabled but failed to load is visible");
        let mysqli = get("mysqli");
        assert!(mysqli.enabled && mysqli.locked.is_some(), "required is on and locked");
        let opcache = get("opcache");
        assert!(opcache.zend && !opcache.enabled && opcache.loaded);
        let xdebug = get("xdebug");
        assert!(xdebug.locked.is_some() && !xdebug.enabled, "follows the Debug toggle");
    }

    fn ctx_at(dir: &Path) -> Ctx {
        Ctx::with_dirs(
            dir.to_path_buf(),
            None,
            std::sync::Arc::new(kaarrot_platform::ctx::NullSink),
        )
    }

    #[tokio::test]
    async fn the_build_lists_only_its_own_dlls() {
        let tmp = tempfile::tempdir().unwrap();
        let ext = tmp.path().join("ext");
        std::fs::create_dir_all(&ext).unwrap();
        for f in ["php_intl.dll", "php_GD.dll", "readme.txt", "php_.dll"] {
            std::fs::write(ext.join(f), "x").unwrap();
        }
        assert_eq!(shipped(tmp.path()).unwrap(), ["gd", "intl"]);
    }

    #[tokio::test]
    async fn locked_and_unknown_extensions_are_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let ctx = ctx_at(&tmp.path().join("data"));
        let root = tmp.path().join("data").join("binaries").join("php-8.4").join("8.4.1");
        std::fs::create_dir_all(root.join("ext")).unwrap();
        for f in ["php_mysqli.dll", "php_xdebug.dll"] {
            std::fs::write(root.join("ext").join(f), "x").unwrap();
        }
        let err = set(&ctx, "8.4", &root, "mysqli", false).await.unwrap_err().to_string();
        assert!(err.contains("Always on"), "{err}");
        let err = set(&ctx, "8.4", &root, "xdebug", true).await.unwrap_err().to_string();
        assert!(err.contains("Debug screen"), "{err}");
        let err = set(&ctx, "8.4", &root, "imaginary", true).await.unwrap_err().to_string();
        assert!(err.contains("does not ship"), "{err}");
        assert!(ini::read_extension_choices(&ctx, "8.4").await.unwrap().is_none());
    }
}
