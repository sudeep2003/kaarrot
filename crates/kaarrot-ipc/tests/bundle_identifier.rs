#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use kaarrot_ipc::paths::BUNDLE_IDENTIFIER;

const TAURI_CONF: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../apps/kaarrot-gui/src-tauri/tauri.conf.json"
);

#[test]
fn rust_constant_matches_the_bundler_configuration() {
    let raw = std::fs::read_to_string(TAURI_CONF)
        .unwrap_or_else(|e| panic!("cannot read {TAURI_CONF}: {e}"));
    let conf: serde_json::Value = serde_json::from_str(&raw).expect("tauri.conf.json is JSON");
    let bundled = conf["identifier"]
        .as_str()
        .expect("tauri.conf.json has a string `identifier`");
    assert_eq!(
        bundled, BUNDLE_IDENTIFIER,
        "apps/kaarrot-gui/src-tauri/tauri.conf.json `identifier` and \
         kaarrot_ipc::paths::BUNDLE_IDENTIFIER must be the same string"
    );
}

#[test]
fn identifier_is_not_the_scaffold_placeholder() {
    assert_ne!(BUNDLE_IDENTIFIER, "com.tauri.dev");
    assert!(
        BUNDLE_IDENTIFIER.starts_with("com.kaarrot."),
        "unexpected identifier {BUNDLE_IDENTIFIER:?}"
    );
}

#[test]
fn identifier_is_a_safe_folder_name() {
    assert!(BUNDLE_IDENTIFIER
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-'));
    assert!(!BUNDLE_IDENTIFIER.starts_with('.') && !BUNDLE_IDENTIFIER.ends_with('.'));
}
