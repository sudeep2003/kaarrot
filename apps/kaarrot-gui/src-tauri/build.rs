use std::path::{Path, PathBuf};

fn main() {
    if let Err(e) = refresh_stale_companions() {
        println!("cargo:warning=companion binaries were not refreshed: {e}");
    }
    tauri_build::build()
}

fn refresh_stale_companions() -> Result<(), String> {
    let manifest_dir = PathBuf::from(env("CARGO_MANIFEST_DIR")?);
    let target = env("TARGET")?;
    let out_dir = PathBuf::from(env("OUT_DIR")?);
    let profile_dir = out_dir
        .ancestors()
        .find(|p| p.file_name().is_some_and(|n| n == "build"))
        .and_then(Path::parent)
        .ok_or("OUT_DIR is not inside a profile directory")?
        .to_path_buf();

    let conf_path = manifest_dir.join("tauri.conf.json");
    println!("cargo:rerun-if-changed={}", conf_path.display());
    let conf: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(&conf_path).map_err(|e| format!("reading tauri.conf.json: {e}"))?,
    )
    .map_err(|e| format!("parsing tauri.conf.json: {e}"))?;
    let external = conf
        .pointer("/bundle/externalBin")
        .and_then(serde_json::Value::as_array)
        .cloned()
        .unwrap_or_default();

    let exe = if target.contains("windows") { ".exe" } else { "" };
    for entry in external.iter().filter_map(serde_json::Value::as_str) {
        let staged = manifest_dir.join(format!("{entry}-{target}{exe}"));
        let Some(name) = Path::new(entry).file_name() else {
            continue;
        };
        let built = profile_dir.join(format!("{}{exe}", name.to_string_lossy()));
        if is_newer(&built, &staged) {
            if let Some(parent) = staged.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("creating {}: {e}", parent.display()))?;
            }
            std::fs::copy(&built, &staged)
                .map_err(|e| format!("staging {}: {e}", built.display()))?;
        }
    }
    Ok(())
}

fn is_newer(a: &Path, b: &Path) -> bool {
    let modified = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    match (modified(a), modified(b)) {
        (Some(a), Some(b)) => a > b,
        (Some(_), None) => true,
        _ => false,
    }
}

fn env(name: &str) -> Result<String, String> {
    std::env::var(name).map_err(|_| format!("{name} is not set"))
}
