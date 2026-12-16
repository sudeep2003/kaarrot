#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn start_daemon(user: &str, home: &Path) -> Child {
    Command::new(env!("CARGO_BIN_EXE_kaarrotd"))
        .env_remove("USER")
        .env("USERNAME", user)
        .env("KAARROT_HOME", home)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

fn came_up(daemon: &mut Child, home: &Path) -> bool {
    let db = home.join("data").join("kaarrot.db");
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        if daemon.try_wait().unwrap().is_some() {
            return false;
        }
        if db.exists() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

#[test]
fn users_whose_names_differ_outside_plain_ascii_get_their_own_daemons() {
    let run = std::process::id();
    for (first_user, second_user) in [
        (format!("张三{run}"), format!("李四{run}")),
        (format!("josé{run}"), format!("josè{run}")),
        (format!("john.smith{run}"), format!("johnsmith{run}")),
    ] {
        let first_home = tempfile::tempdir().unwrap();
        let second_home = tempfile::tempdir().unwrap();

        let mut first = start_daemon(&first_user, first_home.path());
        let first_up = came_up(&mut first, first_home.path());
        let mut second = start_daemon(&second_user, second_home.path());
        let second_up = came_up(&mut second, second_home.path());

        for daemon in [&mut first, &mut second] {
            let _ = daemon.kill();
            let _ = daemon.wait();
        }
        assert!(first_up, "{first_user}'s daemon never came up");
        assert!(
            second_up,
            "{second_user}'s daemon could not run while {first_user}'s did — they share a pipe"
        );
    }
}
