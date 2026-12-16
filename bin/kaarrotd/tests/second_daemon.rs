#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[test]
fn a_second_daemon_for_the_same_user_touches_nothing() {
    let daemon = env!("CARGO_BIN_EXE_kaarrotd");
    let user = format!("kaarrotsecondtest{}", std::process::id());
    let first_home = tempfile::tempdir().unwrap();
    let second_home = tempfile::tempdir().unwrap();

    let mut first = Command::new(daemon)
        .env("USERNAME", &user)
        .env("KAARROT_HOME", first_home.path())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let db = first_home.path().join("data").join("kaarrot.db");
    let deadline = Instant::now() + Duration::from_secs(30);
    while !db.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }

    let second = Command::new(daemon)
        .env("USERNAME", &user)
        .env("KAARROT_HOME", second_home.path())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();

    let _ = first.kill();
    let _ = first.wait();

    assert!(db.exists(), "the first daemon never came up");
    assert!(!second.unwrap().success(), "the second daemon should refuse to run");
    assert!(
        !second_home.path().join("data").join("kaarrot.db").exists(),
        "the second daemon created a database before failing on the pipe"
    );
}
