#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::Path;
use std::process::{Command, Output};

const HELPER: &str = env!("CARGO_BIN_EXE_kaarrot-helper");

const EX_USAGE: i32 = 64;
const EX_DATAERR: i32 = 65;

const NEVER_MATCHES: &str = "0000000000000000000000000000000000000000000000000000000000000000";

const STAGED: &[u8] = b"# Kaarrot managed\n127.0.0.1 my-site.test\n";

fn run(args: &[&str]) -> Output {
    Command::new(HELPER)
        .args(args)
        .output()
        .expect("the helper binary should be runnable")
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn stage(dir: &Path, name: &str) -> String {
    let path = dir.join(name);
    std::fs::write(&path, STAGED).unwrap();
    path.to_string_lossy().into_owned()
}

#[test]
fn a_source_that_does_not_match_the_committed_digest_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = stage(dir.path(), "staged.txt");

    let out = run(&["write-hosts", "--from", &path, "--sha256", NEVER_MATCHES, "--expect-current", NEVER_MATCHES]);
    assert_eq!(out.status.code(), Some(EX_DATAERR), "{}", stderr(&out));

    let err = stderr(&out);
    assert!(
        err.contains("does not match the digest the caller committed to"),
        "unexpected error: {err}"
    );
    assert!(
        err.contains("refusing the privileged write"),
        "the refusal must be explicit: {err}"
    );
}

#[test]
fn a_missing_digest_is_a_usage_error_not_a_skipped_check() {
    let dir = tempfile::tempdir().unwrap();
    let path = stage(dir.path(), "staged.txt");

    let out = run(&["write-hosts", "--from", &path]);
    assert_eq!(out.status.code(), Some(EX_USAGE), "{}", stderr(&out));
    assert!(stderr(&out).contains("--sha256"), "{}", stderr(&out));
}

#[test]
fn a_missing_expect_current_is_a_usage_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = stage(dir.path(), "staged.txt");

    let out = run(&["write-hosts", "--from", &path, "--sha256", NEVER_MATCHES]);
    assert_eq!(out.status.code(), Some(EX_USAGE), "{}", stderr(&out));
    assert!(stderr(&out).contains("--expect-current"), "{}", stderr(&out));
}

#[test]
fn a_malformed_digest_is_a_usage_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = stage(dir.path(), "staged.txt");

    for bad in ["", "   ", "not-a-hash", &"a".repeat(63), &"a".repeat(65)] {
        let out = run(&["write-hosts", "--from", &path, "--sha256", bad]);
        assert_eq!(
            out.status.code(),
            Some(EX_USAGE),
            "{bad:?} should be refused: {}",
            stderr(&out)
        );
    }

    let out = run(&["write-hosts", "--from", &path, "--sha256"]);
    assert_eq!(out.status.code(), Some(EX_USAGE), "{}", stderr(&out));
}

#[test]
fn a_source_path_containing_a_space_reaches_the_right_file() {
    let dir = tempfile::tempdir().unwrap();
    let nested = dir.path().join("John Smith");
    std::fs::create_dir(&nested).unwrap();
    let path = stage(&nested, "kaarrot-hosts-x.txt");
    assert!(path.contains("John Smith"));

    let out = run(&["write-hosts", "--from", &path, "--sha256", NEVER_MATCHES, "--expect-current", NEVER_MATCHES]);
    let err = stderr(&out);
    assert_eq!(out.status.code(), Some(EX_DATAERR), "{err}");
    assert!(
        err.contains("does not match the digest the caller committed to"),
        "the helper did not reach the file it was given: {err}"
    );
    assert!(
        !err.contains("cannot stat source"),
        "the path was truncated before it got here: {err}"
    );
}

#[test]
fn an_absent_source_is_refused_even_with_a_well_formed_digest() {
    let dir = tempfile::tempdir().unwrap();
    let absent = dir.path().join("never-staged.txt").to_string_lossy().into_owned();

    let out = run(&["write-hosts", "--from", &absent, "--sha256", NEVER_MATCHES, "--expect-current", NEVER_MATCHES]);
    assert_eq!(out.status.code(), Some(EX_DATAERR), "{}", stderr(&out));
    assert!(stderr(&out).contains("cannot stat source"), "{}", stderr(&out));
}

#[test]
fn a_directory_is_not_a_source() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_string_lossy().into_owned();

    let out = run(&["write-hosts", "--from", &path, "--sha256", NEVER_MATCHES, "--expect-current", NEVER_MATCHES]);
    assert_eq!(out.status.code(), Some(EX_DATAERR), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("not a regular file"),
        "{}",
        stderr(&out)
    );
}
