use std::sync::OnceLock;

use kaarrot_ipc::build_stamp;

pub fn own() -> Option<&'static str> {
    static OWN: OnceLock<Option<String>> = OnceLock::new();
    OWN.get_or_init(read).as_deref()
}

fn read() -> Option<String> {
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(e) => {
            tracing::warn!("could not locate this daemon's own file, so it reports no build: {e}");
            return None;
        }
    };
    let on_disk = match std::fs::metadata(&exe) {
        Ok(meta) => build_stamp::of(&meta),
        Err(e) => {
            tracing::warn!("could not read {}, so this daemon reports no build: {e}", exe.display());
            None
        }
    };
    let launched = std::env::var(build_stamp::LAUNCHED_ENV)
        .ok()
        .filter(|stamp| !stamp.is_empty());
    let reported = build_stamp::reported(on_disk.clone(), launched.as_deref());
    match (&reported, &on_disk) {
        (Some(stamp), Some(file)) if stamp != file => tracing::warn!(
            "{} was replaced while this daemon was starting (launched as build {}, now build \
             {file}), so it may be running the earlier build; clients will offer to restart it",
            exe.display(),
            launched.as_deref().unwrap_or("?"),
        ),
        (Some(stamp), _) => tracing::info!(
            "build {stamp} ({}){}",
            exe.display(),
            if launched.is_some() { ", as launched" } else { "" },
        ),
        (None, _) => {}
    }
    reported
}
