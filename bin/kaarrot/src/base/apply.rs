use std::path::{Path, PathBuf};
#[cfg(any(target_os = "macos", target_os = "linux"))]
use std::process::Command;
use std::process::ExitCode;

use kaarrot_ipc::base::StagedArtifact;
use kaarrot_update::{verify_minisign, UPDATE_PUBLIC_KEY};

pub const APPLY_ENV: &str = "KAARROT_APPLY_UPDATE";
pub const APPLY_PATH_ENV: &str = "KAARROT_APPLY_PATH";
pub const APPLY_KIND_ENV: &str = "KAARROT_APPLY_KIND";
pub const APPLY_RELAUNCH_GUI_ENV: &str = "KAARROT_APPLY_RELAUNCH_GUI";
pub const APPLY_GUI_OWNS_DAEMON_ENV: &str = "KAARROT_APPLY_GUI_OWNS_DAEMON";
pub const INSTALL_DEB_ARG: &str = "__kaarrot-install-deb";

pub const INSTALL_PACMAN_ARG: &str = "__kaarrot-install-pacman";

pub const INSTALL_RPM_ARG: &str = "__kaarrot-install-rpm";

#[must_use]
pub fn run_install_deb_from_args() -> Option<ExitCode> {
    let mut args = std::env::args_os().skip(1);
    if args.next()?.to_str() != Some(INSTALL_DEB_ARG) {
        return None;
    }
    let Some(path) = args.next() else {
        eprintln!("kaarrot: {INSTALL_DEB_ARG} requires a path");
        return Some(ExitCode::from(2));
    };
    Some(install_deb_entry(Path::new(&path)))
}

#[must_use]
pub fn run_install_pacman_from_args() -> Option<ExitCode> {
    let mut args = std::env::args_os().skip(1);
    if args.next()?.to_str() != Some(INSTALL_PACMAN_ARG) {
        return None;
    }
    let Some(path) = args.next() else {
        eprintln!("kaarrot: {INSTALL_PACMAN_ARG} requires a path");
        return Some(ExitCode::from(2));
    };
    Some(install_pacman_entry(Path::new(&path)))
}

#[must_use]
pub fn run_install_rpm_from_args() -> Option<ExitCode> {
    let mut args = std::env::args_os().skip(1);
    if args.next()?.to_str() != Some(INSTALL_RPM_ARG) {
        return None;
    }
    let Some(path) = args.next() else {
        eprintln!("kaarrot: {INSTALL_RPM_ARG} requires a path");
        return Some(ExitCode::from(2));
    };
    Some(install_rpm_entry(Path::new(&path)))
}

#[cfg(target_os = "linux")]
fn install_deb_entry(path: &Path) -> ExitCode {
    match elevated_install_deb(path) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("kaarrot: {e}");
            ExitCode::from(1)
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn install_deb_entry(_path: &Path) -> ExitCode {
    eprintln!("kaarrot: elevated deb install is Linux-only");
    ExitCode::from(1)
}

#[cfg(target_os = "linux")]
fn install_pacman_entry(path: &Path) -> ExitCode {
    match elevated_install_pacman(path) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("kaarrot: {e}");
            ExitCode::from(1)
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn install_pacman_entry(_path: &Path) -> ExitCode {
    eprintln!("kaarrot: elevated pacman install is Linux-only");
    ExitCode::from(1)
}

#[cfg(target_os = "linux")]
fn install_rpm_entry(path: &Path) -> ExitCode {
    match elevated_install_rpm(path) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("kaarrot: {e}");
            ExitCode::from(1)
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn install_rpm_entry(_path: &Path) -> ExitCode {
    eprintln!("kaarrot: elevated rpm install is Linux-only");
    ExitCode::from(1)
}

#[must_use]
pub fn run_from_env() -> Option<ExitCode> {
    std::env::var_os(APPLY_ENV)?;
    let Some(path) = std::env::var_os(APPLY_PATH_ENV) else {
        eprintln!("kaarrot: {APPLY_PATH_ENV} is required in apply mode");
        return Some(ExitCode::from(2));
    };
    let kind = match std::env::var(APPLY_KIND_ENV).as_deref() {
        Ok("deb") => StagedArtifact::Deb,
        Ok("pacman") => StagedArtifact::Pacman,
        Ok("rpm") => StagedArtifact::Rpm,
        Ok("app_tar_gz") => StagedArtifact::AppTarGz,
        other => {
            eprintln!(
                "kaarrot: invalid {APPLY_KIND_ENV}={other:?} (expected \"deb\", \"pacman\", \"rpm\" or \"app_tar_gz\")"
            );
            return Some(ExitCode::from(2));
        }
    };
    let relaunch_gui = std::env::var(APPLY_RELAUNCH_GUI_ENV).as_deref() == Ok("1");
    let gui_owns_daemon =
        gui_owns_daemon_flag(std::env::var(APPLY_GUI_OWNS_DAEMON_ENV).ok().as_deref());
    Some(run(Path::new(&path), kind, relaunch_gui, gui_owns_daemon))
}

fn gui_owns_daemon_flag(val: Option<&str>) -> bool {
    val == Some("1")
}

#[must_use]
pub fn run(
    staged: &Path,
    kind: StagedArtifact,
    relaunch_gui: bool,
    gui_owns_daemon: bool,
) -> ExitCode {
    if let Err(e) = reverify(staged) {
        eprintln!("kaarrot: update verification failed: {e}");
        return ExitCode::from(1);
    }
    let result = match kind {
        StagedArtifact::AppTarGz => apply_macos(staged, relaunch_gui, gui_owns_daemon),
        StagedArtifact::Deb => apply_linux(staged, relaunch_gui),
        StagedArtifact::Pacman => apply_linux_pacman(staged, relaunch_gui),
        StagedArtifact::Rpm => apply_linux_rpm(staged, relaunch_gui),
        _ => Err("unknown staged artifact kind from the daemon".to_owned()),
    };
    match result {
        Ok(()) => {
            println!("kaarrot: update applied; Kaarrot is restarting");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("kaarrot: update failed: {e}");
            if relaunch_gui {
                let _ = relaunch_gui_app();
            }
            ExitCode::from(1)
        }
    }
}

fn reverify(staged: &Path) -> Result<(), String> {
    reverify_with_key(staged, UPDATE_PUBLIC_KEY)
}

fn reverify_with_key(staged: &Path, public_key: &str) -> Result<(), String> {
    let bytes = std::fs::read(staged).map_err(|e| format!("reading staged artifact: {e}"))?;
    let sig_path = sibling_minisig(staged);
    let sig = std::fs::read_to_string(&sig_path)
        .map_err(|e| format!("reading signature {}: {e}", sig_path.display()))?;
    verify_minisign(public_key, &sig, &bytes).map_err(|e| e.to_string())
}

fn sibling_minisig(staged: &Path) -> PathBuf {
    let mut name = staged.file_name().unwrap_or_default().to_os_string();
    name.push(".minisig");
    staged.with_file_name(name)
}

#[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]
fn sibling_kaarrotd() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let cand = dir.join(format!("kaarrotd{}", std::env::consts::EXE_SUFFIX));
    cand.exists().then_some(cand)
}

#[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]
fn restart_services(relaunch_gui: bool) {
    restart_daemon();
    if relaunch_gui {
        let _ = relaunch_gui_app();
    }
}

#[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]
fn restart_daemon() {
    if let Some(kaarrotd) = sibling_kaarrotd() {
        let ctl = kaarrot_service_ctl::ServiceCtl::new(kaarrotd);
        if let Err(e) = ctl.restart() {
            eprintln!("kaarrot: daemon restart reported: {e} (it may auto-start)");
        }
    }
}

#[cfg(target_os = "macos")]
fn finish_gui_owned_update() {
    let daemon_up = relaunch_gui_app()
        && daemon_ready_within(GUI_DAEMON_READY_ATTEMPTS, GUI_DAEMON_POLL_INTERVAL);
    if !daemon_up {
        restart_daemon();
    }
}

#[cfg(target_os = "macos")]
const GUI_DAEMON_READY_ATTEMPTS: u32 = 40;

#[cfg(target_os = "macos")]
const GUI_DAEMON_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(500);

#[cfg(target_os = "macos")]
fn daemon_ready_within(attempts: u32, interval: std::time::Duration) -> bool {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return false;
    };
    poll_until(
        || {
            rt.block_on(crate::base::transport::exchange(&kaarrot_ipc::base::Request::Ping))
                .is_ok()
        },
        attempts,
        interval,
    )
}

#[cfg(target_os = "macos")]
fn poll_until<F: FnMut() -> bool>(
    mut probe: F,
    attempts: u32,
    interval: std::time::Duration,
) -> bool {
    for i in 0..attempts {
        if probe() {
            return true;
        }
        if i + 1 < attempts {
            std::thread::sleep(interval);
        }
    }
    false
}

#[cfg(target_os = "macos")]
fn apply_macos(staged: &Path, relaunch_gui: bool, gui_owns_daemon: bool) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let bundle = exe
        .ancestors()
        .nth(3)
        .filter(|p| p.extension().is_some_and(|x| x == "app"))
        .ok_or_else(|| "not running from an .app bundle (dev build?)".to_owned())?
        .to_path_buf();

    if !bundle.starts_with("/Applications/") {
        return Err(format!(
            "Kaarrot must be in /Applications to self-update (it is at {}); move it there first",
            bundle.display()
        ));
    }
    let parent = bundle
        .parent()
        .ok_or_else(|| "bundle has no parent dir".to_owned())?
        .to_path_buf();
    if !dir_is_writable(&parent) {
        return Err(format!(
            "{} is not writable by you; elevated self-update is not yet wired — \
             reinstall from the .dmg",
            parent.display()
        ));
    }

    let uniq = unique_suffix();
    let stage = parent.join(format!(".kaarrot-staging-{uniq}"));
    std::fs::create_dir(&stage)
        .map_err(|e| format!("creating staging dir {}: {e}", stage.display()))?;

    let mut stopped = false;
    let result = (|| -> Result<(), String> {
        same_volume(&parent, &stage)?;
        let status = Command::new("tar")
            .arg("-xpf")
            .arg(staged)
            .arg("-C")
            .arg(&stage)
            .status()
            .map_err(|e| format!("spawning tar: {e}"))?;
        if !status.success() {
            return Err("extracting the update archive failed".to_owned());
        }
        let new_app = find_single_dot_app(&stage)?;

        stop_daemon();
        stopped = true;
        let backup = parent.join(format!(".kaarrot-backup-{uniq}.app"));
        swap_bundle(&bundle, &new_app, &backup).map_err(|e| format!("swapping bundle: {e}"))?;
        let _ = std::fs::remove_dir_all(&backup);
        Ok(())
    })();

    let _ = std::fs::remove_dir_all(&stage);
    match result {
        Ok(()) => {
            if gui_owns_daemon {
                finish_gui_owned_update();
            } else {
                restart_services(relaunch_gui);
            }
            Ok(())
        }
        Err(e) => {
            if stopped {
                restart_services(false);
            }
            Err(e)
        }
    }
}

#[cfg_attr(
    not(any(target_os = "macos", target_os = "linux")),
    allow(dead_code)
)]
fn unique_suffix() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{}-{nanos}-{seq}", std::process::id())
}

#[cfg(target_os = "macos")]
fn stop_daemon() {
    if let Some(kaarrotd) = sibling_kaarrotd() {
        kaarrot_service_ctl::ServiceCtl::new(kaarrotd).stop();
    }
}

pub fn swap_bundle(target: &Path, new_app: &Path, backup: &Path) -> std::io::Result<()> {
    let aside = target.exists();
    if aside {
        std::fs::rename(target, backup)?;
    }
    match std::fs::rename(new_app, target) {
        Ok(()) => Ok(()),
        Err(e) => {
            if aside {
                if let Err(rollback) = rename_with_retry(backup, target) {
                    return Err(std::io::Error::new(
                        e.kind(),
                        format!(
                            "installing {} failed ({e}) and the previous version could not be \
                             restored ({rollback}); it is still at {} — rename that back to {}",
                            new_app.display(),
                            backup.display(),
                            target.display()
                        ),
                    ));
                }
            }
            Err(e)
        }
    }
}

fn rename_with_retry(from: &Path, to: &Path) -> std::io::Result<()> {
    const ATTEMPTS: u32 = 10;
    let mut last = std::io::Error::other("rename was never attempted");
    for attempt in 0..ATTEMPTS {
        match std::fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e) => last = e,
        }
        std::thread::sleep(std::time::Duration::from_millis(20 * u64::from(attempt + 1)));
    }
    Err(last)
}

#[cfg(target_os = "macos")]
fn find_single_dot_app(dir: &Path) -> Result<PathBuf, String> {
    let mut found: Option<PathBuf> = None;
    for entry in std::fs::read_dir(dir)
        .map_err(|e| format!("reading staging dir: {e}"))?
        .flatten()
    {
        let p = entry.path();
        if p.extension().is_some_and(|x| x == "app") {
            if found.is_some() {
                return Err("update archive contained more than one .app bundle".to_owned());
            }
            found = Some(p);
        }
    }
    found.ok_or_else(|| "the update archive contained no .app bundle".to_owned())
}

#[cfg(target_os = "macos")]
fn dir_is_writable(dir: &Path) -> bool {
    let probe = dir.join(".kaarrot-write-probe");
    match std::fs::File::create(&probe) {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

#[cfg(target_os = "macos")]
fn same_volume(a: &Path, b: &Path) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt as _;
    let da = a
        .metadata()
        .map_err(|e| format!("stat {}: {e}", a.display()))?
        .dev();
    let db = b
        .metadata()
        .map_err(|e| format!("stat {}: {e}", b.display()))?
        .dev();
    if da == db {
        Ok(())
    } else {
        Err("staging directory is on a different volume than the app".to_owned())
    }
}

#[cfg(target_os = "macos")]
fn relaunch_gui_app() -> bool {
    Command::new("open")
        .args(["-b", "dev.kaarrot.gui"])
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(target_os = "linux")]
fn apply_linux(staged: &Path, relaunch_gui: bool) -> Result<(), String> {
    if nix::unistd::geteuid().is_root() {
        return elevated_install_deb(staged);
    }
    let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let status = Command::new("pkexec")
        .arg(&exe)
        .arg(INSTALL_DEB_ARG)
        .arg(staged)
        .status()
        .map_err(|e| format!("spawning pkexec: {e}"))?;
    if !status.success() {
        return Err("privileged install (pkexec) failed or was cancelled".to_owned());
    }
    restart_services(relaunch_gui);
    Ok(())
}

#[cfg(target_os = "linux")]
fn elevated_install_deb(staged: &Path) -> Result<(), String> {
    use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};

    if !nix::unistd::geteuid().is_root() {
        return Err("the elevated installer must run as root".to_owned());
    }
    let bytes = std::fs::read(staged).map_err(|e| format!("reading staged .deb: {e}"))?;
    let sig_path = sibling_minisig(staged);
    let sig = std::fs::read_to_string(&sig_path)
        .map_err(|e| format!("reading signature {}: {e}", sig_path.display()))?;
    verify_minisign(UPDATE_PUBLIC_KEY, &sig, &bytes).map_err(|e| e.to_string())?;

    let dir = std::env::temp_dir().join(format!("kaarrot-update-{}", unique_suffix()));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .map_err(|e| format!("creating secure install dir: {e}"))?;
    let pkg = dir.join("update.deb");
    let install = (|| -> Result<(), String> {
        std::fs::write(&pkg, &bytes).map_err(|e| format!("writing verified .deb: {e}"))?;
        let _ = std::fs::set_permissions(&pkg, std::fs::Permissions::from_mode(0o600));
        let status = Command::new("dpkg")
            .arg("-i")
            .arg(&pkg)
            .status()
            .map_err(|e| format!("spawning dpkg: {e}"))?;
        if status.success() {
            Ok(())
        } else {
            Err("dpkg failed to install the new package".to_owned())
        }
    })();
    let _ = std::fs::remove_dir_all(&dir);
    install
}

#[cfg(target_os = "linux")]
fn apply_linux_pacman(staged: &Path, relaunch_gui: bool) -> Result<(), String> {
    if nix::unistd::geteuid().is_root() {
        return elevated_install_pacman(staged);
    }
    let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let status = Command::new("pkexec")
        .arg(&exe)
        .arg(INSTALL_PACMAN_ARG)
        .arg(staged)
        .status()
        .map_err(|e| format!("spawning pkexec: {e}"))?;
    if !status.success() {
        return Err("privileged install (pkexec) failed or was cancelled".to_owned());
    }
    restart_services(relaunch_gui);
    Ok(())
}

#[cfg(target_os = "linux")]
fn elevated_install_pacman(staged: &Path) -> Result<(), String> {
    use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};

    if !nix::unistd::geteuid().is_root() {
        return Err("the elevated installer must run as root".to_owned());
    }
    let bytes = std::fs::read(staged).map_err(|e| format!("reading staged .pkg.tar.zst: {e}"))?;
    let sig_path = sibling_minisig(staged);
    let sig = std::fs::read_to_string(&sig_path)
        .map_err(|e| format!("reading signature {}: {e}", sig_path.display()))?;
    verify_minisign(UPDATE_PUBLIC_KEY, &sig, &bytes).map_err(|e| e.to_string())?;

    let dir = std::env::temp_dir().join(format!("kaarrot-update-{}", unique_suffix()));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .map_err(|e| format!("creating secure install dir: {e}"))?;
    let pkg = dir.join("update.pkg.tar.zst");
    let install = (|| -> Result<(), String> {
        std::fs::write(&pkg, &bytes).map_err(|e| format!("writing verified .pkg.tar.zst: {e}"))?;
        let _ = std::fs::set_permissions(&pkg, std::fs::Permissions::from_mode(0o600));
        let out = Command::new("pacman")
            .arg("-U")
            .arg("--noconfirm")
            .arg(&pkg)
            .output()
            .map_err(|e| format!("spawning pacman: {e}"))?;
        if out.status.success() {
            Ok(())
        } else {
            let stderr = String::from_utf8_lossy(&out.stderr);
            let detail = if stderr.trim().is_empty() {
                String::from_utf8_lossy(&out.stdout).trim().to_owned()
            } else {
                stderr.trim().to_owned()
            };
            if detail.is_empty() {
                Err("pacman failed to install the new package".to_owned())
            } else {
                Err(format!(
                    "pacman failed to install the new package: {detail}"
                ))
            }
        }
    })();
    let _ = std::fs::remove_dir_all(&dir);
    install
}

#[cfg(target_os = "linux")]
fn apply_linux_rpm(staged: &Path, relaunch_gui: bool) -> Result<(), String> {
    if nix::unistd::geteuid().is_root() {
        return elevated_install_rpm(staged);
    }
    let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let status = Command::new("pkexec")
        .arg(&exe)
        .arg(INSTALL_RPM_ARG)
        .arg(staged)
        .status()
        .map_err(|e| format!("spawning pkexec: {e}"))?;
    if !status.success() {
        return Err("privileged install (pkexec) failed or was cancelled".to_owned());
    }
    restart_services(relaunch_gui);
    Ok(())
}

#[cfg(target_os = "linux")]
fn elevated_install_rpm(staged: &Path) -> Result<(), String> {
    use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};

    if !nix::unistd::geteuid().is_root() {
        return Err("the elevated installer must run as root".to_owned());
    }
    let bytes = std::fs::read(staged).map_err(|e| format!("reading staged .rpm: {e}"))?;
    let sig_path = sibling_minisig(staged);
    let sig = std::fs::read_to_string(&sig_path)
        .map_err(|e| format!("reading signature {}: {e}", sig_path.display()))?;
    verify_minisign(UPDATE_PUBLIC_KEY, &sig, &bytes).map_err(|e| e.to_string())?;

    let dir = std::env::temp_dir().join(format!("kaarrot-update-{}", unique_suffix()));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .map_err(|e| format!("creating secure install dir: {e}"))?;
    let pkg = dir.join("update.rpm");
    let install = (|| -> Result<(), String> {
        std::fs::write(&pkg, &bytes).map_err(|e| format!("writing verified .rpm: {e}"))?;
        let _ = std::fs::set_permissions(&pkg, std::fs::Permissions::from_mode(0o600));
        let out = Command::new("rpm")
            .arg("-U")
            .arg("--oldpackage")
            .arg("--replacepkgs")
            .arg(&pkg)
            .output()
            .map_err(|e| format!("spawning rpm: {e}"))?;
        if out.status.success() {
            Ok(())
        } else {
            let stderr = String::from_utf8_lossy(&out.stderr);
            let detail = if stderr.trim().is_empty() {
                String::from_utf8_lossy(&out.stdout).trim().to_owned()
            } else {
                stderr.trim().to_owned()
            };
            if detail.is_empty() {
                Err("rpm failed to install the new package".to_owned())
            } else {
                Err(format!("rpm failed to install the new package: {detail}"))
            }
        }
    })();
    let _ = std::fs::remove_dir_all(&dir);
    install
}

#[cfg(target_os = "linux")]
fn relaunch_gui_app() -> bool {
    use std::os::unix::process::CommandExt as _;
    sibling_gui().is_some_and(|gui| Command::new(gui).process_group(0).spawn().is_ok())
}

#[cfg(target_os = "linux")]
fn sibling_gui() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    ["kaarrot-gui", "Kaarrot"]
        .into_iter()
        .map(|name| dir.join(name))
        .find(|c| c.exists())
}

#[cfg(not(target_os = "macos"))]
fn apply_macos(_staged: &Path, _relaunch_gui: bool, _gui_owns_daemon: bool) -> Result<(), String> {
    Err("a macOS .app bundle cannot be installed on this platform".to_owned())
}

#[cfg(not(target_os = "linux"))]
fn apply_linux(_staged: &Path, _relaunch_gui: bool) -> Result<(), String> {
    Err("a .deb package cannot be installed on this platform".to_owned())
}

#[cfg(not(target_os = "linux"))]
fn apply_linux_pacman(_staged: &Path, _relaunch_gui: bool) -> Result<(), String> {
    Err("an Arch .pkg.tar.zst cannot be installed on this platform".to_owned())
}

#[cfg(not(target_os = "linux"))]
fn apply_linux_rpm(_staged: &Path, _relaunch_gui: bool) -> Result<(), String> {
    Err("a Fedora .rpm cannot be installed on this platform".to_owned())
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn relaunch_gui_app() -> bool {
    false
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn write_bundle(dir: &Path, marker: &str) {
        std::fs::create_dir_all(dir.join("Contents/MacOS")).unwrap();
        std::fs::write(dir.join("Contents/Info.plist"), marker).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn poll_until_returns_true_on_first_success() {
        assert!(poll_until(|| true, 3, std::time::Duration::ZERO));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn poll_until_succeeds_before_exhausting_attempts() {
        let mut calls = 0;
        let ready = poll_until(
            || {
                calls += 1;
                calls == 2
            },
            5,
            std::time::Duration::ZERO,
        );
        assert!(ready);
        assert_eq!(calls, 2);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn poll_until_gives_up_after_all_attempts() {
        let mut calls = 0;
        let ready = poll_until(
            || {
                calls += 1;
                false
            },
            3,
            std::time::Duration::ZERO,
        );
        assert!(!ready);
        assert_eq!(calls, 3);
    }

    #[test]
    fn swap_bundle_replaces_target_and_preserves_via_backup() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("Kaarrot.app");
        let staged = tmp.path().join(".stage/Kaarrot.app");
        let backup = tmp.path().join(".backup.app");
        write_bundle(&target, "OLD");
        write_bundle(&staged, "NEW");

        swap_bundle(&target, &staged, &backup).unwrap();

        assert_eq!(
            std::fs::read_to_string(target.join("Contents/Info.plist")).unwrap(),
            "NEW"
        );
        assert!(!staged.exists());
        assert_eq!(
            std::fs::read_to_string(backup.join("Contents/Info.plist")).unwrap(),
            "OLD"
        );
    }

    #[test]
    fn swap_bundle_into_empty_target_works() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("Kaarrot.app");
        let staged = tmp.path().join("Kaarrot.app.new");
        let backup = tmp.path().join(".backup.app");
        write_bundle(&staged, "NEW");
        swap_bundle(&target, &staged, &backup).unwrap();
        assert!(target.join("Contents/Info.plist").exists());
    }

    #[test]
    fn swap_bundle_rolls_back_when_rename_in_fails() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("Kaarrot.app");
        let missing = tmp.path().join("does-not-exist.app");
        let backup = tmp.path().join(".backup.app");
        write_bundle(&target, "OLD");

        let err = swap_bundle(&target, &missing, &backup);
        assert!(err.is_err(), "swap should report the rename-in failure");
        assert_eq!(
            std::fs::read_to_string(target.join("Contents/Info.plist")).unwrap(),
            "OLD"
        );
        assert!(
            !backup.exists(),
            "backup should have been renamed back to target"
        );
    }

    #[test]
    fn sibling_minisig_appends_minisig_extension() {
        let p = Path::new("/cache/update/Kaarrot_MacOS_AppleSilicon_v2.app.tar.gz");
        assert_eq!(
            sibling_minisig(p),
            Path::new("/cache/update/Kaarrot_MacOS_AppleSilicon_v2.app.tar.gz.minisig")
        );
    }

    #[test]
    fn sibling_minisig_handles_bare_filename() {
        assert_eq!(
            sibling_minisig(Path::new("update.deb")),
            Path::new("update.deb.minisig")
        );
    }

    #[test]
    fn unique_suffix_is_per_call_distinct() {
        let a = unique_suffix();
        let b = unique_suffix();
        assert_ne!(a, b);
        assert!(a.starts_with(&format!("{}-", std::process::id())));
    }

    #[test]
    fn gui_owns_daemon_flag_only_true_for_one() {
        for (val, expected) in [
            (None, false),
            (Some(""), false),
            (Some("0"), false),
            (Some("true"), false),
            (Some("1"), true),
        ] {
            assert_eq!(gui_owns_daemon_flag(val), expected, "val={val:?}");
        }
    }

    #[test]
    fn reverify_errors_when_artifact_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let missing = tmp.path().join("nope.tar.gz");
        let err = reverify(&missing).unwrap_err();
        assert!(err.contains("reading staged artifact"), "{err}");
    }

    #[test]
    fn reverify_errors_when_signature_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let staged = tmp.path().join("Kaarrot.app.tar.gz");
        std::fs::write(&staged, b"payload").unwrap();
        let err = reverify(&staged).unwrap_err();
        assert!(err.contains("reading signature"), "{err}");
    }

    #[test]
    fn reverify_succeeds_with_valid_minisig_sibling() {
        let tmp = tempfile::tempdir().unwrap();
        let staged = tmp.path().join("Kaarrot_Linux_x86_64_v9.pkg.tar.zst");
        let bytes: &[u8] = b"verified artifact bytes";
        std::fs::write(&staged, bytes).unwrap();

        let kp = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
        let sig = minisign::sign(
            Some(&kp.pk),
            &kp.sk,
            std::io::Cursor::new(bytes),
            Some("test artifact"),
            Some("kaarrot test"),
        )
        .unwrap()
        .into_string();

        let name = staged.file_name().unwrap().to_string_lossy().into_owned();
        let sibling = staged.with_file_name(format!("{name}.minisig"));
        std::fs::write(&sibling, sig.as_bytes()).unwrap();

        reverify_with_key(&staged, &kp.pk.to_base64()).unwrap();
    }
}
