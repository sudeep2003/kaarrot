use std::io::Read as _;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, Result};

#[must_use]
pub fn is_safe_member(name: &str) -> bool {
    use std::path::Component;
    !name.is_empty()
        && std::path::Path::new(name)
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}

pub fn extract_zip(archive: &Path, target: &Path) -> Result<()> {
    extract_zip_except(archive, target, &[])
}

pub fn extract_zip_except(archive: &Path, target: &Path, skip: &[&str]) -> Result<()> {
    let file = std::fs::File::open(archive)?;
    let mut zip = zip::ZipArchive::new(file)?;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        let rel = entry
            .enclosed_name()
            .ok_or_else(|| unsafe_member(archive, entry.name()))?;
        if !is_safe_member(&rel.to_string_lossy()) {
            return Err(unsafe_member(archive, entry.name()));
        }
        if entry.is_symlink() {
            return Err(anyhow!(
                "{}: refusing to unpack the link member {:?} — no binary Kaarrot \
                 installs contains one",
                archive.display(),
                entry.name()
            ));
        }
        let name = entry.name().replace('\\', "/");
        if skip.iter().any(|prefix| name.starts_with(prefix)) {
            continue;
        }
        let out = target.join(&rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&out)?;
            continue;
        }
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut buf = Vec::with_capacity(usize::try_from(entry.size()).unwrap_or(0));
        entry.read_to_end(&mut buf)?;
        std::fs::write(&out, &buf)?;
    }
    Ok(())
}

pub fn extract_tar_gz(archive: &Path, target: &Path) -> Result<()> {
    let file = std::fs::File::open(archive)?;
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(file));
    tar.set_preserve_permissions(true);
    for entry in tar.entries()? {
        let mut entry = entry?;
        let path = entry.path()?.into_owned();
        let name = path.to_string_lossy().into_owned();
        if !is_safe_member(&name) {
            return Err(unsafe_member(archive, &name));
        }
        let kind = entry.header().entry_type();
        if !(kind.is_file() || kind.is_dir()) {
            return Err(anyhow!(
                "{}: refusing to unpack the non-regular member {name:?} ({kind:?})",
                archive.display()
            ));
        }
        let out = target.join(&path);
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent)?;
        }
        entry.unpack(&out)?;
    }
    Ok(())
}

fn unsafe_member(archive: &Path, name: &str) -> anyhow::Error {
    anyhow!(
        "{}: archive member {name:?} would be written outside the install directory",
        archive.display()
    )
}

#[must_use]
pub fn sha_for_asset(sums_text: &str, exact_filename: &str) -> Option<String> {
    for raw in sums_text.lines() {
        let line = raw.trim_start_matches('\u{feff}').trim();
        let mut parts = line.split_whitespace();
        let hex = parts.next()?;
        let Some(name) = parts.last() else { continue };
        let name = name.strip_prefix('*').unwrap_or(name);
        if name == exact_filename && hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Some(hex.to_ascii_lowercase());
        }
    }
    None
}

pub fn single_child_dir(dir: &Path) -> Result<PathBuf> {
    let mut found: Option<PathBuf> = None;
    for entry in std::fs::read_dir(dir)?.flatten() {
        if entry.path().is_dir() {
            if found.is_some() {
                return Err(anyhow!(
                    "expected one top-level directory in {}, found several",
                    dir.display()
                ));
            }
            found = Some(entry.path());
        }
    }
    found.ok_or_else(|| anyhow!("no top-level directory in {}", dir.display()))
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;
    use std::io::{Cursor, Write as _};

    #[test]
    fn safe_members_are_relative_and_free_of_traversal() {
        assert!(is_safe_member("bin/node.exe"));
        assert!(is_safe_member("./bin/node.exe"));
        assert!(!is_safe_member(""));
        assert!(!is_safe_member("../escape"));
        assert!(!is_safe_member("a/../../escape"));
        assert!(!is_safe_member("/etc/passwd"));
    }

    #[test]
    fn a_drive_qualified_member_is_rejected() {
        assert!(!is_safe_member(r"C:\Windows\System32\evil.dll"));
        assert!(!is_safe_member(r"\\server\share\evil.dll"));
    }

    fn zip_of(files: &[(&str, &[u8])], symlinks: &[(&str, &str)]) -> Vec<u8> {
        let mut buf = Vec::new();
        {
            let mut w = zip::ZipWriter::new(Cursor::new(&mut buf));
            let opts = zip::write::SimpleFileOptions::default();
            for (name, body) in files {
                w.start_file(*name, opts).unwrap();
                w.write_all(body).unwrap();
            }
            for (name, target) in symlinks {
                w.add_symlink(*name, *target, opts).unwrap();
            }
            w.finish().unwrap();
        }
        buf
    }

    #[test]
    fn extract_zip_writes_a_nested_tree() {
        let tmp = tempfile::tempdir().unwrap();
        let zip_path = tmp.path().join("a.zip");
        std::fs::write(
            &zip_path,
            zip_of(&[("bun-windows-x64/bun.exe", b"MZfake")], &[]),
        )
        .unwrap();
        let out = tmp.path().join("out");
        extract_zip(&zip_path, &out).unwrap();
        assert_eq!(
            std::fs::read(out.join("bun-windows-x64").join("bun.exe")).unwrap(),
            b"MZfake"
        );
    }

    #[test]
    fn extract_zip_except_leaves_out_only_the_named_prefixes() {
        let tmp = tempfile::tempdir().unwrap();
        let zip_path = tmp.path().join("pg.zip");
        std::fs::write(
            &zip_path,
            zip_of(
                &[
                    ("pgsql/bin/postgres.exe", b"MZserver"),
                    ("pgsql/pgAdmin 4/runtime/psql.exe", b"MZother"),
                    ("pgsql/doc/index.html", b"<html>"),
                ],
                &[],
            ),
        )
        .unwrap();
        let out = tmp.path().join("out");
        extract_zip_except(&zip_path, &out, &["pgsql/pgAdmin 4/", "pgsql/doc/"]).unwrap();
        assert!(out.join("pgsql").join("bin").join("postgres.exe").is_file());
        assert!(!out.join("pgsql").join("pgAdmin 4").exists());
        assert!(!out.join("pgsql").join("doc").exists());
    }

    #[test]
    fn extract_zip_refuses_a_link_member() {
        let tmp = tempfile::tempdir().unwrap();
        let zip_path = tmp.path().join("a.zip");
        std::fs::write(&zip_path, zip_of(&[], &[("link", "../../etc/passwd")])).unwrap();

        let err = extract_zip(&zip_path, &tmp.path().join("out")).unwrap_err();
        assert!(err.to_string().contains("link member"), "{err}");
    }

    #[test]
    fn extract_tar_gz_refuses_a_symlink_member() {
        let tmp = tempfile::tempdir().unwrap();
        let mut gz = Vec::new();
        {
            let enc = flate2::write::GzEncoder::new(&mut gz, flate2::Compression::fast());
            let mut builder = tar::Builder::new(enc);
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(tar::EntryType::Symlink);
            header.set_size(0);
            header.set_mode(0o777);
            builder
                .append_link(&mut header, "evil", "/etc/passwd")
                .unwrap();
            builder.into_inner().unwrap().finish().unwrap();
        }
        let path = tmp.path().join("a.tar.gz");
        std::fs::write(&path, &gz).unwrap();

        let err = extract_tar_gz(&path, &tmp.path().join("out")).unwrap_err();
        assert!(err.to_string().contains("non-regular member"), "{err}");
    }

    #[test]
    fn sha_for_asset_matches_the_exact_filename_among_decoys() {
        let decoy = "a".repeat(64);
        let want = "b".repeat(64);
        let body = format!(
            "\u{feff}{decoy}  bun-windows-x64-baseline-profile.zip\r\n\
             {decoy}  bun-windows-x64-baseline.zip\n\
             {decoy}  bun-windows-x64-profile.zip\n\
             {want} *bun-windows-x64.zip\n"
        );
        assert_eq!(
            sha_for_asset(&body, "bun-windows-x64.zip").as_deref(),
            Some(want.as_str())
        );
        assert_eq!(sha_for_asset(&body, "bun-darwin-x64.zip"), None);
    }

    #[test]
    fn sha_for_asset_rejects_a_non_hex_digest() {
        assert_eq!(sha_for_asset("nothex  bun-windows-x64.zip\n", "bun-windows-x64.zip"), None);
    }

    #[test]
    fn single_child_dir_requires_exactly_one() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(single_child_dir(tmp.path()).is_err());
        std::fs::create_dir(tmp.path().join("bun-windows-x64")).unwrap();
        std::fs::write(tmp.path().join(".kaarrot-installed"), b"x").unwrap();
        assert_eq!(
            single_child_dir(tmp.path()).unwrap(),
            tmp.path().join("bun-windows-x64")
        );
        std::fs::create_dir(tmp.path().join("second")).unwrap();
        assert!(single_child_dir(tmp.path()).is_err());
    }
}
