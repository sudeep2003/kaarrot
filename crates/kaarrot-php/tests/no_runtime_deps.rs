#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::{HashMap, HashSet, VecDeque};
use std::process::Command;

use serde_json::Value;

fn reachable(meta: &Value, root: &str) -> Vec<(String, String)> {
    let mut name_of: HashMap<&str, &str> = HashMap::new();
    let mut version_of: HashMap<&str, &str> = HashMap::new();
    for p in meta["packages"].as_array().unwrap() {
        let id = p["id"].as_str().unwrap();
        name_of.insert(id, p["name"].as_str().unwrap());
        version_of.insert(id, p["version"].as_str().unwrap());
    }

    let mut node_of: HashMap<&str, &Value> = HashMap::new();
    for n in meta["resolve"]["nodes"].as_array().unwrap() {
        node_of.insert(n["id"].as_str().unwrap(), n);
    }

    let root_id = *name_of
        .iter()
        .find(|(_, n)| **n == root)
        .map(|(id, _)| id)
        .unwrap_or_else(|| panic!("{root} must appear in cargo metadata"));

    let mut seen: HashSet<&str> = HashSet::new();
    let mut queue: VecDeque<&str> = VecDeque::new();
    seen.insert(root_id);
    queue.push_back(root_id);
    while let Some(id) = queue.pop_front() {
        let Some(node) = node_of.get(id) else {
            continue;
        };
        for dep in node["deps"].as_array().unwrap() {
            let normal = dep["dep_kinds"]
                .as_array()
                .unwrap()
                .iter()
                .any(|k| k["kind"].is_null());
            if !normal {
                continue;
            }
            let pkg = dep["pkg"].as_str().unwrap();
            if seen.insert(pkg) {
                queue.push_back(pkg);
            }
        }
    }

    seen.into_iter()
        .map(|id| {
            (
                name_of[id].to_owned(),
                version_of.get(id).copied().unwrap_or("?").to_owned(),
            )
        })
        .collect()
}

fn metadata() -> Value {
    let out = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned()))
        .args(["metadata", "--format-version", "1", "--locked"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .expect("run cargo metadata");
    assert!(
        out.status.success(),
        "cargo metadata failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).expect("parse cargo metadata")
}

#[test]
fn no_forbidden_crates_in_runtime_graph_and_unique_versions() {
    let graph = reachable(&metadata(), "kaarrot-php");

    for forbidden in ["openssl", "openssl-sys", "native-tls"] {
        assert!(
            !graph.iter().any(|(n, _)| n == forbidden),
            "{forbidden} appeared in the runtime graph"
        );
    }

    for name in ["tokio", "time"] {
        let versions: HashSet<&str> = graph
            .iter()
            .filter(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
            .collect();
        assert!(
            versions.len() <= 1,
            "expected at most one {name} version, found {versions:?}"
        );
    }
}
