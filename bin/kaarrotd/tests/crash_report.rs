#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

#[test]
fn a_panic_leaves_a_report_beside_the_logs() {
    let tmp = tempfile::tempdir().unwrap();
    kaarrotd::crash::install(Some(tmp.path().to_path_buf()));

    let joined = std::thread::Builder::new()
        .name("request-handler".into())
        .spawn(|| panic!("boom-from-the-crash-test"))
        .unwrap()
        .join();
    assert!(joined.is_err(), "the thread was meant to panic");

    let reports: Vec<std::path::PathBuf> = std::fs::read_dir(tmp.path())
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().unwrap().to_string_lossy().starts_with("crash-"))
        .collect();
    assert_eq!(reports.len(), 1, "{reports:?}");
    let text = std::fs::read_to_string(&reports[0]).unwrap();
    for expected in [
        "boom-from-the-crash-test",
        "crash_report.rs",
        "request-handler",
        "Backtrace:",
        env!("CARGO_PKG_VERSION"),
    ] {
        assert!(text.contains(expected), "`{expected}` missing from the report:\n{text}");
    }
}
