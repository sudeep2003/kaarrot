use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context, Result};
use kaarrot_client::DaemonClient;
use kaarrot_ipc::rpc::{StagedUpdate, StagedUpdateKind, UpdateChannel, UpdateStatus};
use kaarrot_ipc::Request;

const BACKUP_MARKER: &str = ".kaarrot-old-";

const STAGING_PREFIX: &str = ".kaarrot-staging-";

fn parse_channel(s: &str) -> Result<UpdateChannel> {
    match s {
        "stable" => Ok(UpdateChannel::Stable),
        "edge" => Ok(UpdateChannel::Edge),
        other => Err(anyhow!("unknown channel '{other}' (expected stable or edge)")),
    }
}

pub async fn run(
    client: &DaemonClient,
    json: bool,
    channel: Option<String>,
    set_channel: Option<String>,
    cached: bool,
    stage: bool,
    apply_it: bool,
) -> Result<()> {
    if let Some(new_default) = set_channel {
        let channel = parse_channel(&new_default)?;
        call(client, Request::SetUpdateChannel { channel }).await?;
        println!("Update channel set to {new_default}");
    }

    let channel = channel.as_deref().map(parse_channel).transpose()?;

    if stage || apply_it {
        let value = call(client, Request::StageUpdate { channel }).await?;
        let staged: StagedUpdate = serde_json::from_value(value)?;
        if apply_it {
            return install(&staged, json);
        }
        if json {
            println!("{}", serde_json::to_string_pretty(&staged)?);
        } else {
            println!("Downloaded and verified Kaarrot {}", staged.version);
            println!("  artifact:  {} ({})", staged.path, kind_name(staged.kind));
            println!("  signature: {}", staged.signature_path);
            println!("\nRun `kaarrot update --apply` to install it.");
        }
        return Ok(());
    }

    let request = if cached {
        Request::CachedUpdateStatus
    } else {
        Request::CheckUpdate { channel }
    };
    let value = call(client, request).await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&value)?);
        return Ok(());
    }
    print_status(&serde_json::from_value(value)?);
    Ok(())
}

async fn call(client: &DaemonClient, request: Request) -> Result<serde_json::Value> {
    client.call(request).await.map_err(|e| anyhow!(e))
}

fn install(staged: &StagedUpdate, json: bool) -> Result<()> {
    if staged.kind != StagedUpdateKind::WindowsZip {
        return Err(anyhow!(
            "this build can only install a Windows zip, and the daemon staged a {}",
            kind_name(staged.kind)
        ));
    }
    let install_dir = install_dir()?;
    sweep_backups(&install_dir);

    let applied = apply(
        Path::new(&staged.path),
        &install_dir,
        kaarrot_update::UPDATE_PUBLIC_KEY,
    )
    .map_err(|e| anyhow!(e))?;

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "version": staged.version,
                "replaced": applied.replaced,
                "retained_backups": applied.retained_backups,
            }))?
        );
        return Ok(());
    }
    println!(
        "Installed Kaarrot {} ({} file(s) replaced)",
        staged.version,
        applied.replaced.len()
    );
    println!("Restart Kaarrot to finish — the daemon is still running the previous version.");
    Ok(())
}

fn print_status(status: &UpdateStatus) {
    println!("current:  {}", status.current);
    println!(
        "channel:  {}",
        match status.channel {
            UpdateChannel::Stable => "stable",
            UpdateChannel::Edge => "edge",
        }
    );
    println!("stable:   {}", status.latest_stable.as_deref().unwrap_or("-"));
    println!("edge:     {}", status.latest_edge.as_deref().unwrap_or("-"));

    match &status.target {
        Some(target) => println!("\nKaarrot {target} is available."),
        None if status.ahead_of_stable => {
            println!("\nYou are running a pre-release newer than the latest stable.");
        }
        None if status.latest_stable.is_none() && status.latest_edge.is_none() => {
            println!("\nNo release information is available yet.");
        }
        None => println!("\nYou are up to date."),
    }

    if let Some(reason) = &status.blocked_reason {
        println!("\nnote: {reason}");
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Applied {
    pub replaced: Vec<PathBuf>,
    pub retained_backups: Vec<PathBuf>,
}

pub fn apply(staged: &Path, install_dir: &Path, public_key: &str) -> Result<Applied, String> {
    if kaarrot_update::update_key_is_placeholder() && public_key == kaarrot_update::UPDATE_PUBLIC_KEY
    {
        return Err(
            "this build carries a placeholder release-signing key, so it cannot verify who \
             produced an update — installing is refused. Update from kaarrot.com."
                .to_owned(),
        );
    }

    let bytes = std::fs::read(staged)
        .map_err(|e| format!("reading the staged artifact {}: {e}", staged.display()))?;
    let signature_path = sibling_minisig(staged);
    let signature = std::fs::read_to_string(&signature_path).map_err(|e| {
        format!(
            "reading the staged signature {}: {e}",
            signature_path.display()
        )
    })?;
    kaarrot_update::verify_minisign(public_key, &signature, &bytes)
        .map_err(|e| format!("the staged update failed verification: {e}"))?;

    let uniq = unique_suffix();
    let staging = install_dir.join(format!("{STAGING_PREFIX}{uniq}"));
    std::fs::create_dir_all(&staging)
        .map_err(|e| format!("creating {}: {e}", staging.display()))?;

    let result = extract(&bytes, &staging).and_then(|files| swap_in(install_dir, &staging, &files, &uniq));
    let _ = std::fs::remove_dir_all(&staging);
    result
}

fn sibling_minisig(staged: &Path) -> PathBuf {
    let mut name = staged.file_name().unwrap_or_default().to_os_string();
    name.push(".minisig");
    staged.with_file_name(name)
}

fn unique_suffix() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!(
        "{}-{nanos}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    )
}

fn extract(bytes: &[u8], dest: &Path) -> Result<Vec<PathBuf>, String> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes))
        .map_err(|e| format!("the update archive could not be opened: {e}"))?;

    let mut files = Vec::new();
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("reading entry {i} of the update archive: {e}"))?;
        if entry.is_dir() {
            continue;
        }
        let relative = entry
            .enclosed_name()
            .ok_or_else(|| format!("the update archive contains an unsafe path: {}", entry.name()))?;
        let out = dest.join(&relative);
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("creating {}: {e}", parent.display()))?;
        }
        let mut file = std::fs::File::create(&out)
            .map_err(|e| format!("writing {}: {e}", out.display()))?;
        std::io::copy(&mut entry, &mut file)
            .map_err(|e| format!("extracting {}: {e}", out.display()))?;
        files.push(relative);
    }

    if files.is_empty() {
        return Err("the update archive contained no files".to_owned());
    }
    files.sort();
    Ok(files)
}

struct Step {
    target: PathBuf,
    backup: Option<PathBuf>,
}

fn swap_in(
    install_dir: &Path,
    staging: &Path,
    files: &[PathBuf],
    uniq: &str,
) -> Result<Applied, String> {
    let mut done: Vec<Step> = Vec::new();

    for relative in files {
        let target = install_dir.join(relative);
        let source = staging.join(relative);
        if let Some(parent) = target.parent() {
            if let Err(e) = std::fs::create_dir_all(parent) {
                roll_back(&done);
                return Err(format!("creating {}: {e}", parent.display()));
            }
        }

        let backup = if target.exists() {
            let aside = backup_path(&target, uniq);
            if let Err(e) = rename_with_retry(&target, &aside) {
                roll_back(&done);
                return Err(format!(
                    "could not move the existing {} aside: {e}",
                    target.display()
                ));
            }
            Some(aside)
        } else {
            None
        };

        if let Err(e) = rename_with_retry(&source, &target) {
            if let Some(aside) = &backup {
                if let Err(restore) = rename_with_retry(aside, &target) {
                    return Err(format!(
                        "installing {} failed ({e}) and the previous version could not be \
                         restored ({restore}); it is at {} — rename it back to {}",
                        target.display(),
                        aside.display(),
                        target.display()
                    ));
                }
            }
            roll_back(&done);
            return Err(format!("installing {} failed: {e}", target.display()));
        }
        done.push(Step { target, backup });
    }

    let mut replaced = Vec::with_capacity(done.len());
    let mut retained_backups = Vec::new();
    for step in done {
        if let Some(backup) = step.backup {
            if std::fs::remove_file(&backup).is_err() {
                retained_backups.push(backup);
            }
        }
        replaced.push(step.target);
    }
    Ok(Applied {
        replaced,
        retained_backups,
    })
}

fn backup_path(target: &Path, uniq: &str) -> PathBuf {
    let mut name = target.file_name().unwrap_or_default().to_os_string();
    name.push(format!("{BACKUP_MARKER}{uniq}"));
    target.with_file_name(name)
}

fn roll_back(done: &[Step]) {
    for step in done.iter().rev() {
        let _ = std::fs::remove_file(&step.target);
        if let Some(backup) = &step.backup {
            let _ = rename_with_retry(backup, &step.target);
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

pub fn sweep_backups(install_dir: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(install_dir) else {
        return 0;
    };
    entries
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_str()
                .is_some_and(|n| n.contains(BACKUP_MARKER))
        })
        .filter(|e| std::fs::remove_file(e.path()).is_ok())
        .count()
}

pub fn install_dir() -> Result<PathBuf> {
    let exe = std::env::current_exe().context("could not resolve the running executable")?;
    exe.parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| anyhow!("the running executable has no parent directory"))
}

#[must_use]
pub fn kind_name(kind: StagedUpdateKind) -> &'static str {
    match kind {
        StagedUpdateKind::WindowsZip => "Windows zip",
        StagedUpdateKind::AppTarGz => "macOS app bundle",
        StagedUpdateKind::Deb => "Debian package",
        StagedUpdateKind::Pacman => "Arch package",
        StagedUpdateKind::Rpm => "RPM package",
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::io::Write as _;

    fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut buf = Vec::new();
        {
            let mut writer = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            let options: zip::write::FileOptions<'_, ()> = zip::write::FileOptions::default();
            for (name, contents) in entries {
                writer.start_file(*name, options).unwrap();
                writer.write_all(contents).unwrap();
            }
            writer.finish().unwrap();
        }
        buf
    }

    struct Signer(minisign::KeyPair);

    impl Signer {
        fn new() -> Self {
            Self(minisign::KeyPair::generate_unencrypted_keypair().unwrap())
        }
        fn key(&self) -> String {
            self.0.pk.to_base64()
        }
        fn sign(&self, bytes: &[u8]) -> String {
            minisign::sign(
                Some(&self.0.pk),
                &self.0.sk,
                std::io::Cursor::new(bytes),
                Some("kaarrot update"),
                Some("kaarrot test"),
            )
            .unwrap()
            .into_string()
        }
    }

    fn stage(dir: &Path, signer: &Signer, zip: &[u8]) -> PathBuf {
        let path = dir.join("Kaarrot_Windows_x86_64_v99-0-1.zip");
        std::fs::write(&path, zip).unwrap();
        std::fs::write(sibling_minisig(&path), signer.sign(zip)).unwrap();
        path
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap()
    }

    #[test]
    fn an_update_replaces_the_install_and_keeps_the_old_files_recoverable() {
        let tmp = tempfile::tempdir().unwrap();
        let install = tmp.path().join("install");
        std::fs::create_dir_all(&install).unwrap();
        std::fs::write(install.join("kaarrot.exe"), "OLD cli").unwrap();
        std::fs::write(install.join("kaarrotd.exe"), "OLD daemon").unwrap();

        let signer = Signer::new();
        let zip = zip_of(&[
            ("kaarrot.exe", b"NEW cli"),
            ("kaarrotd.exe", b"NEW daemon"),
            ("resources/manifest.json", b"NEW resource"),
        ]);
        let staged = stage(tmp.path(), &signer, &zip);

        let applied = apply(&staged, &install, &signer.key()).unwrap();

        assert_eq!(read(&install.join("kaarrot.exe")), "NEW cli");
        assert_eq!(read(&install.join("kaarrotd.exe")), "NEW daemon");
        assert_eq!(
            read(&install.join("resources").join("manifest.json")),
            "NEW resource",
            "nested entries must be created, not skipped"
        );
        assert_eq!(applied.replaced.len(), 3);
        assert!(applied.retained_backups.is_empty());
        assert_eq!(sweep_backups(&install), 0);

        let leftovers: Vec<_> = std::fs::read_dir(&install)
            .unwrap()
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_str()
                    .is_some_and(|n| n.starts_with(STAGING_PREFIX))
            })
            .collect();
        assert!(leftovers.is_empty(), "staging dir left behind: {leftovers:?}");
    }

    #[test]
    fn a_failure_part_way_through_leaves_the_old_version_intact() {
        let tmp = tempfile::tempdir().unwrap();
        let install = tmp.path().join("install");
        std::fs::create_dir_all(&install).unwrap();
        std::fs::write(install.join("a.exe"), "OLD a").unwrap();
        std::fs::write(install.join("b.exe"), "OLD b").unwrap();

        let signer = Signer::new();
        let zip = zip_of(&[("a.exe", b"NEW a"), ("b.exe", b"NEW b")]);
        let staged = stage(tmp.path(), &signer, &zip);

        let bytes = std::fs::read(&staged).unwrap();
        let uniq = unique_suffix();
        let staging = install.join(format!("{STAGING_PREFIX}{uniq}"));
        std::fs::create_dir_all(&staging).unwrap();
        let files = extract(&bytes, &staging).unwrap();
        std::fs::remove_file(staging.join("b.exe")).unwrap();

        let err = swap_in(&install, &staging, &files, &uniq).unwrap_err();
        assert!(err.contains("b.exe"), "{err}");

        assert_eq!(
            read(&install.join("a.exe")),
            "OLD a",
            "the successful replacement must have been undone"
        );
        assert_eq!(read(&install.join("b.exe")), "OLD b");
        assert_eq!(
            sweep_backups(&install),
            0,
            "a rollback must not leave displaced files behind"
        );
    }

    #[test]
    fn a_tampered_artifact_is_refused_and_changes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let install = tmp.path().join("install");
        std::fs::create_dir_all(&install).unwrap();
        std::fs::write(install.join("kaarrot.exe"), "OLD").unwrap();

        let signer = Signer::new();
        let staged = stage(tmp.path(), &signer, &zip_of(&[("kaarrot.exe", b"NEW")]));
        std::fs::write(&staged, zip_of(&[("kaarrot.exe", b"EVIL")])).unwrap();

        let err = apply(&staged, &install, &signer.key()).unwrap_err();
        assert!(err.contains("verification"), "{err}");
        assert_eq!(read(&install.join("kaarrot.exe")), "OLD");
    }

    #[test]
    fn an_artifact_signed_by_the_wrong_key_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let install = tmp.path().join("install");
        std::fs::create_dir_all(&install).unwrap();
        std::fs::write(install.join("kaarrot.exe"), "OLD").unwrap();

        let theirs = Signer::new();
        let ours = Signer::new();
        let staged = stage(tmp.path(), &theirs, &zip_of(&[("kaarrot.exe", b"NEW")]));

        let err = apply(&staged, &install, &ours.key()).unwrap_err();
        assert!(err.contains("verification"), "{err}");
        assert_eq!(read(&install.join("kaarrot.exe")), "OLD");
    }

    #[test]
    fn a_missing_signature_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let install = tmp.path().join("install");
        std::fs::create_dir_all(&install).unwrap();

        let signer = Signer::new();
        let staged = stage(tmp.path(), &signer, &zip_of(&[("kaarrot.exe", b"NEW")]));
        std::fs::remove_file(sibling_minisig(&staged)).unwrap();

        let err = apply(&staged, &install, &signer.key()).unwrap_err();
        assert!(err.contains("signature"), "{err}");
        assert!(!install.join("kaarrot.exe").exists());
    }

    #[test]
    fn an_archive_that_escapes_the_destination_is_rejected() {
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("dest");
        std::fs::create_dir_all(&dest).unwrap();

        for name in ["../escaped.exe", "../../escaped.exe", "a/../../escaped.exe"] {
            let err = extract(&zip_of(&[(name, b"EVIL")]), &dest).unwrap_err();
            assert!(err.contains("unsafe path"), "{name}: {err}");
        }
        assert!(!tmp.path().join("escaped.exe").exists());
    }

    #[test]
    fn an_empty_archive_is_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("dest");
        std::fs::create_dir_all(&dest).unwrap();
        let err = extract(&zip_of(&[]), &dest).unwrap_err();
        assert!(err.contains("no files"), "{err}");
    }

    #[test]
    fn a_new_file_is_installed_without_a_backup() {
        let tmp = tempfile::tempdir().unwrap();
        let install = tmp.path().join("install");
        std::fs::create_dir_all(&install).unwrap();

        let signer = Signer::new();
        let staged = stage(tmp.path(), &signer, &zip_of(&[("brand-new.exe", b"NEW")]));
        let applied = apply(&staged, &install, &signer.key()).unwrap();

        assert_eq!(read(&install.join("brand-new.exe")), "NEW");
        assert!(applied.retained_backups.is_empty());
    }

    #[test]
    fn the_placeholder_key_refuses_to_install() {
        let tmp = tempfile::tempdir().unwrap();
        let err = apply(
            &tmp.path().join("does-not-exist.zip"),
            tmp.path(),
            kaarrot_update::UPDATE_PUBLIC_KEY,
        )
        .unwrap_err();
        assert!(err.contains("placeholder"), "{err}");
    }

    #[test]
    fn the_signature_sibling_is_the_artifact_plus_minisig() {
        assert_eq!(
            sibling_minisig(Path::new(r"C:\cache\update\Kaarrot_Windows_x86_64_v2.zip")),
            Path::new(r"C:\cache\update\Kaarrot_Windows_x86_64_v2.zip.minisig")
        );
        assert_eq!(
            sibling_minisig(Path::new("update.zip")),
            Path::new("update.zip.minisig")
        );
    }

    #[test]
    fn backup_paths_sit_beside_the_original_so_the_rename_stays_on_one_volume() {
        let target = Path::new(r"C:\Program Files\Kaarrot\kaarrotd.exe");
        let backup = backup_path(target, "1-2-3");
        assert_eq!(backup.parent(), target.parent());
        assert!(backup
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("kaarrotd.exe") && n.contains(BACKUP_MARKER)));
    }

    #[test]
    fn unique_suffixes_do_not_repeat_within_a_process() {
        let a = unique_suffix();
        let b = unique_suffix();
        assert_ne!(a, b);
        assert!(a.starts_with(&format!("{}-", std::process::id())));
    }

    #[test]
    fn channel_words_parse_and_reject() {
        assert_eq!(parse_channel("stable").unwrap(), UpdateChannel::Stable);
        assert_eq!(parse_channel("edge").unwrap(), UpdateChannel::Edge);
        assert!(parse_channel("nightly").is_err());
    }
}
