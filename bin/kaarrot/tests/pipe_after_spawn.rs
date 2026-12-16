#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

#[cfg(windows)]
#[test]
fn a_piped_command_that_starts_the_daemon_still_finishes() {
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::time::Duration;

    let cli = std::path::Path::new(env!("CARGO_BIN_EXE_kaarrot"));
    let daemon = cli.with_file_name("kaarrotd.exe");
    assert!(
        daemon.exists(),
        "the daemon is not built beside the CLI (run `cargo test --workspace`): {}",
        daemon.display()
    );

    let home = tempfile::tempdir().unwrap();
    let user = format!("kaarrotpipetest{}", std::process::id());
    let mut child = Command::new(cli)
        .arg("ping")
        .env("KAARROT_HOME", home.path())
        .env("USERNAME", &user)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    let mut stdout = child.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut out = String::new();
        let _ = stdout.read_to_string(&mut out);
        let _ = tx.send(out);
    });
    let output = rx.recv_timeout(Duration::from_secs(30));
    let _ = child.wait();
    stop_daemon_started_for(&user);

    let output = output.expect("stdout never reached end-of-file: the daemon kept the pipe open");
    assert_eq!(output.trim(), "pong");
}

#[cfg(windows)]
fn stop_daemon_started_for(user: &str) {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

    let marker = format!("USERNAME={user}");
    for _ in 0..40 {
        let mut sys = System::new();
        sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing().with_environ(UpdateKind::Always),
        );
        let ours: Vec<_> = sys
            .processes()
            .values()
            .filter(|p| p.name().eq_ignore_ascii_case("kaarrotd.exe"))
            .filter(|p| p.environ().iter().any(|e| e.to_string_lossy().eq_ignore_ascii_case(&marker)))
            .collect();
        if !ours.is_empty() {
            for p in ours {
                p.kill();
            }
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
}
