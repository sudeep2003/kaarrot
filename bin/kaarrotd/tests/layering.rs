#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::collections::HashMap;
use std::path::PathBuf;

fn ladder() -> HashMap<&'static str, u8> {
    HashMap::from([
        ("core", 0),
        ("depcheck", 0),
        ("update", 0),
        ("ipc", 1),
        ("config", 1),
        ("release-manifest", 1),
        ("platform", 2),
        ("doctor", 2),
        ("mcp", 2),
        ("service-ctl", 2),
        ("client", 3),
        ("db", 3),
        ("binaries", 3),
        ("vhost", 3),
        ("dns", 3),
        ("mail", 3),
        ("proxy", 3),
        ("php", 4),
        ("tooling", 4),
        ("watcher", 4),
        ("services", 5),
        ("tls", 5),
        ("apps", 6),
        ("tunnel", 6),
        ("projects", 7),
    ])
}

fn crates_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("kaarrotd manifest should sit two levels below the repo root")
        .join("crates")
}

fn declared_deps(name: &str) -> Vec<String> {
    let manifest = crates_dir().join(format!("kaarrot-{name}")).join("Cargo.toml");
    let text = std::fs::read_to_string(&manifest)
        .unwrap_or_else(|e| panic!("could not read {}: {e}", manifest.display()));

    let mut in_dev = false;
    let mut deps = Vec::new();
    for raw in text.lines() {
        let line = raw.trim_start();
        if line.starts_with('[') {
            in_dev = line.contains("dev-dependencies");
            continue;
        }
        if in_dev {
            continue;
        }
        if let Some(rest) = line.strip_prefix("kaarrot-") {
            if let Some(dep) = rest.split(['.', ' ', '=']).next() {
                if !dep.is_empty() {
                    deps.push(dep.to_string());
                }
            }
        }
    }
    deps
}

#[test]
fn every_dependency_points_strictly_downward() {
    let ladder = ladder();
    let mut violations = Vec::new();

    for (name, layer) in &ladder {
        for dep in declared_deps(name) {
            let Some(dep_layer) = ladder.get(dep.as_str()) else {
                continue;
            };
            if dep_layer >= layer {
                violations.push(format!(
                    "kaarrot-{name} (L{layer}) depends on kaarrot-{dep} (L{dep_layer})"
                ));
            }
        }
    }

    violations.sort();
    assert!(
        violations.is_empty(),
        "dependency ladder violated:\n  {}",
        violations.join("\n  ")
    );
}

#[test]
fn every_library_crate_is_on_the_ladder() {
    let ladder = ladder();
    let mut unplaced = Vec::new();

    for entry in std::fs::read_dir(crates_dir()).expect("crates/ should exist").flatten() {
        let dir = entry.file_name().to_string_lossy().to_string();
        let Some(suffix) = dir.strip_prefix("kaarrot-") else {
            continue;
        };
        if entry.path().join("Cargo.toml").exists() && !ladder.contains_key(suffix) {
            unplaced.push(dir);
        }
    }

    unplaced.sort();
    assert!(
        unplaced.is_empty(),
        "these crates are not placed in the ladder in tests/layering.rs:\n  {}",
        unplaced.join("\n  ")
    );
}

#[test]
fn each_library_crate_documents_its_boundaries() {
    let mut missing = Vec::new();

    for name in ladder().keys() {
        let readme = crates_dir().join(format!("kaarrot-{name}")).join("README.md");
        if !readme.exists() {
            missing.push(format!("kaarrot-{name}"));
        }
    }

    if missing.len() == ladder().len() {
        return;
    }
    missing.sort();
    assert!(missing.is_empty(), "crates missing a README:\n  {}", missing.join("\n  "));
}
