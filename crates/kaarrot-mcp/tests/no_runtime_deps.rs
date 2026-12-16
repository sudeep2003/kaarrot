#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::ffi::OsString;
use std::process::Command;

use serde_json::Value;

fn runtime_dependencies() -> Vec<(String, Vec<String>)> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| OsString::from("cargo"));
    let output = Command::new(cargo)
        .args(["metadata", "--format-version", "1", "--locked", "--no-deps"])
        .output()
        .expect("cargo metadata should be invocable from a cargo-test process");
    assert!(
        output.status.success(),
        "cargo metadata exited non-zero: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let meta: Value = serde_json::from_slice(&output.stdout).expect("valid JSON");
    let packages = meta["packages"].as_array().expect("packages array");
    let package = packages
        .iter()
        .find(|p| p["name"] == "kaarrot-mcp")
        .expect("kaarrot-mcp must appear in cargo metadata");

    package["dependencies"]
        .as_array()
        .expect("dependencies array")
        .iter()
        .filter(|d| d["kind"].is_null())
        .map(|d| {
            let name = d["name"].as_str().expect("dep name").to_owned();
            let features = d["features"]
                .as_array()
                .map(|f| {
                    f.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            (name, features)
        })
        .collect()
}

#[test]
fn declares_no_async_runtime_and_no_stringly_error_crate() {
    let deps = runtime_dependencies();
    for forbidden in ["tokio", "anyhow", "futures", "async-trait"] {
        assert!(
            !deps.iter().any(|(name, _)| name == forbidden),
            "{forbidden} must not be a runtime dependency of kaarrot-mcp"
        );
    }
}

#[test]
fn does_not_enable_ipc_transport() {
    let deps = runtime_dependencies();
    let Some((_, features)) = deps.iter().find(|(name, _)| name == "kaarrot-ipc") else {
        return;
    };
    assert!(
        !features.iter().any(|f| f == "transport"),
        "kaarrot-mcp must use kaarrot-ipc's pure default build; `transport` pulls in tokio"
    );
}
