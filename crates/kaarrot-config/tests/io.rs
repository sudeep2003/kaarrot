#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::fs;

use tempfile::tempdir;
use kaarrot_config::{Config, ConfigError, PhpSection, ServiceInstance};
use kaarrot_core::domain::PhpVersion;

#[test]
fn save_then_load_round_trip() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("config.toml");

    let mut original = Config::default();
    original.php = PhpSection {
        default: PhpVersion::new(8, 2),
        settings: std::collections::BTreeMap::new(),
        extensions: std::collections::BTreeMap::new(),
        version_settings: std::collections::BTreeMap::new(),
        directives: std::collections::BTreeMap::new(),
        pool: std::collections::BTreeMap::new(),
    };
    original.parked.paths.insert("/srv/sites".to_string());
    original
        .services
        .instances
        .insert("mysql".to_string(), ServiceInstance::default());
    original.save(&path).unwrap();

    let loaded = Config::load(&path).unwrap();
    assert_eq!(loaded, original);
}

#[test]
fn save_creates_parent_dirs() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("nested").join("dir").join("config.toml");

    Config::default().save(&path).unwrap();
    assert!(path.exists(), "save should have created the file");
}

#[test]
fn load_missing_file_returns_io_error_with_requested_path() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("does-not-exist.toml");

    match Config::load(&path) {
        Err(ConfigError::Io { path: p, .. }) => {
            assert_eq!(p, path, "Io error must carry the caller-supplied path");
        }
        other => panic!("expected Io error, got {other:?}"),
    }
}

#[test]
fn save_overwrites_existing_with_new_content() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("config.toml");

    fs::write(&path, "sentinel = 0\n").unwrap();

    let mut new = Config::default();
    new.parked.paths.insert("/srv/replaced".to_string());
    new.save(&path).unwrap();

    let loaded = Config::load(&path).unwrap();
    assert_eq!(loaded, new);
    let raw = fs::read_to_string(&path).unwrap();
    assert!(!raw.contains("sentinel"));
}

#[test]
fn load_invalid_toml_returns_parse_error() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("bad.toml");
    fs::write(&path, "&^%$").unwrap();

    assert!(matches!(Config::load(&path), Err(ConfigError::Parse(_))));
}

#[test]
fn save_create_dir_all_failure_returns_io_error_with_requested_path() {
    let dir = tempdir().unwrap();
    let blocker = dir.path().join("not-a-dir");
    fs::write(&blocker, b"i am a file, not a directory").unwrap();
    let path = blocker.join("sub").join("config.toml");

    match Config::default().save(&path) {
        Err(ConfigError::Io { path: p, .. }) => {
            assert_eq!(p, path, "Io error must carry the caller-supplied path");
        }
        other => panic!("expected Io error from create_dir_all, got {other:?}"),
    }
}

#[cfg(windows)]
#[test]
fn save_waits_out_a_brief_hold_on_the_destination() {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 0x1;

    let dir = tempdir().unwrap();
    let path = dir.path().join("config.toml");
    Config::default().save(&path).unwrap();

    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(&path)
        .unwrap();
    let releaser = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(60));
        drop(held);
    });

    let mut cfg = Config::default();
    cfg.dns_port = 5454;
    cfg.save(&path).expect("the save outlasts a brief hold");
    releaser.join().unwrap();
    assert_eq!(Config::load(&path).unwrap().dns_port, 5454);
}

#[test]
fn save_persist_onto_directory_returns_io_error_with_requested_path() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("config.toml");
    fs::create_dir(&path).unwrap();

    match Config::default().save(&path) {
        Err(ConfigError::Io { path: p, .. }) => {
            assert_eq!(p, path, "Io error must carry the caller-supplied path");
        }
        other => panic!("expected Io error from persist, got {other:?}"),
    }
    assert!(
        path.is_dir(),
        "destination directory must survive a failed save"
    );
}

#[cfg(unix)]
#[test]
fn save_into_readonly_parent_returns_io_error() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempdir().unwrap();
    let ro = dir.path().join("readonly");
    fs::create_dir(&ro).unwrap();
    fs::set_permissions(&ro, fs::Permissions::from_mode(0o500)).unwrap();

    let writable = fs::File::create(ro.join(".probe")).is_ok();
    let _ = fs::remove_file(ro.join(".probe"));
    if writable {
        fs::set_permissions(&ro, fs::Permissions::from_mode(0o700)).unwrap();
        return;
    }

    let path = ro.join("config.toml");
    let result = Config::default().save(&path);

    fs::set_permissions(&ro, fs::Permissions::from_mode(0o700)).unwrap();

    match result {
        Err(ConfigError::Io { path: p, .. }) => {
            assert_eq!(p, path, "Io error must carry the caller-supplied path");
        }
        other => panic!("expected Io error from temp-file creation, got {other:?}"),
    }
}
