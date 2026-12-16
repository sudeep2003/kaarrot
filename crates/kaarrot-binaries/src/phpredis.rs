use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{anyhow, Context, Result};

use super::extensions::{
    installed_matches, probe_php_build, sha256_hex, write_atomically, PhpBuild,
};
use super::installer::http_client;

pub const PHPREDIS_VERSION: &str = "6.3.0";

const PHPREDIS_FILES_BASE: &str = "https://downloads.php.net/~windows/pecl/releases/redis/6.3.0";

pub const PHPREDIS_DLL: &str = "php_redis.dll";

const RESPONSE_TIMEOUT_SECS: u64 = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhpRedisBuild {
    pub php_minor: &'static str,
    pub thread_safe: bool,
    pub toolchain: &'static str,
    pub arch: &'static str,
    pub file: &'static str,
    pub zip_sha256: &'static str,
    pub dll_sha256: &'static str,
}

impl PhpRedisBuild {
    #[must_use]
    pub fn url(&self) -> String {
        format!("{PHPREDIS_FILES_BASE}/{}", self.file)
    }
}

pub const PHPREDIS_BUILDS: &[PhpRedisBuild] = &[
    PhpRedisBuild {
        php_minor: "8.2",
        thread_safe: false,
        toolchain: "vs16",
        arch: "x86_64",
        file: "php_redis-6.3.0-8.2-nts-vs16-x64.zip",
        zip_sha256: "b2b730b99b97352212b338c01f7dde577857e31c5f8e1d011ec2871e63f8f87c",
        dll_sha256: "7f4eef62bb1ffb7cf371948c5b254d3e86d79255919e28a011b34bb86d21e4a5",
    },
    PhpRedisBuild {
        php_minor: "8.2",
        thread_safe: true,
        toolchain: "vs16",
        arch: "x86_64",
        file: "php_redis-6.3.0-8.2-ts-vs16-x64.zip",
        zip_sha256: "92ddf1e09011ada452c481e0c0e3551c6979d5ea865e2042651cd88216e5c4bf",
        dll_sha256: "6e742e83c0947f12fb161aa1503c31d249d30c957dd5d65d8725d8e87b626ff3",
    },
    PhpRedisBuild {
        php_minor: "8.3",
        thread_safe: false,
        toolchain: "vs16",
        arch: "x86_64",
        file: "php_redis-6.3.0-8.3-nts-vs16-x64.zip",
        zip_sha256: "519fc1bdf54323d3ab08443c66f77e783d314c13b532e27cc8b390def7f81b60",
        dll_sha256: "4e5c80fedf3723099bc93640fa2899d8d23200e0082d2953fcf48b4e93933c9b",
    },
    PhpRedisBuild {
        php_minor: "8.3",
        thread_safe: true,
        toolchain: "vs16",
        arch: "x86_64",
        file: "php_redis-6.3.0-8.3-ts-vs16-x64.zip",
        zip_sha256: "6d04d2b5db80c7c88e504c6fc8b969d42e4f9866eefccb08e949944107a501d3",
        dll_sha256: "776a77ecb7ae095f0a87e222783c24c0a30b5c30d65d686caa8617c85c4404f9",
    },
    PhpRedisBuild {
        php_minor: "8.4",
        thread_safe: false,
        toolchain: "vs17",
        arch: "x86_64",
        file: "php_redis-6.3.0-8.4-nts-vs17-x64.zip",
        zip_sha256: "6db881ed172703962002d7e02dacc8ddb3f789904c648fee3e6ceec1319679cd",
        dll_sha256: "dde4f1d21618b01488c9fdce0db65698937aef5cd4c893b750b488251d7d3570",
    },
    PhpRedisBuild {
        php_minor: "8.4",
        thread_safe: true,
        toolchain: "vs17",
        arch: "x86_64",
        file: "php_redis-6.3.0-8.4-ts-vs17-x64.zip",
        zip_sha256: "ab63ee174ce18766179af7b9fcb540207817fb4187b8178795468cfbf0e277b5",
        dll_sha256: "812d7c0b7e183535e500d7c5308486b1e75bc6623f046f42888e60d64501f45f",
    },
    PhpRedisBuild {
        php_minor: "8.5",
        thread_safe: false,
        toolchain: "vs17",
        arch: "x86_64",
        file: "php_redis-6.3.0-8.5-nts-vs17-x64.zip",
        zip_sha256: "481d6d1af45060ab41af6abe250faa270276fc47a493badc2e178024cdf6e255",
        dll_sha256: "44cfc45c6974ce795972af9a62c0bb2c3c27dd7349ca17e3c7837874f8ec65f9",
    },
    PhpRedisBuild {
        php_minor: "8.5",
        thread_safe: true,
        toolchain: "vs17",
        arch: "x86_64",
        file: "php_redis-6.3.0-8.5-ts-vs17-x64.zip",
        zip_sha256: "1a1e9c721dd64939dbeac1c855eb5bb93a45e5a825ad0e13b42f46731c8223d2",
        dll_sha256: "29aeeadf4cb5df4a1ab4b45f1cb87d184c71e39b723f4434a44586b0e8a7a859",
    },
];

#[must_use]
pub fn resolve_phpredis(php: &PhpBuild) -> Option<&'static PhpRedisBuild> {
    PHPREDIS_BUILDS.iter().find(|b| {
        b.php_minor == php.minor
            && b.thread_safe == php.thread_safe
            && b.toolchain == php.toolchain
            && b.arch == php.arch
    })
}

#[must_use]
pub fn phpredis_dll_path(php_root: &Path) -> PathBuf {
    php_root.join("ext").join(PHPREDIS_DLL)
}

fn dll_from_archive(build: &PhpRedisBuild, archive: &[u8]) -> Result<Vec<u8>> {
    let actual = sha256_hex(archive);
    if !actual.eq_ignore_ascii_case(build.zip_sha256) {
        return Err(anyhow!(
            "{}: checksum mismatch (expected {}, got {actual}) — refusing a tampered or corrupt download",
            build.file,
            build.zip_sha256
        ));
    }

    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(archive))
        .with_context(|| format!("{} is not a readable zip archive", build.file))?;
    let mut member = zip
        .by_name(PHPREDIS_DLL)
        .with_context(|| format!("{} does not contain {PHPREDIS_DLL}", build.file))?;
    if !member.is_file() {
        return Err(anyhow!("{}: {PHPREDIS_DLL} is not a regular file", build.file));
    }
    let mut dll = Vec::with_capacity(usize::try_from(member.size()).unwrap_or(0));
    member
        .read_to_end(&mut dll)
        .with_context(|| format!("unpacking {PHPREDIS_DLL} from {}", build.file))?;

    let actual = sha256_hex(&dll);
    if !actual.eq_ignore_ascii_case(build.dll_sha256) {
        return Err(anyhow!(
            "{PHPREDIS_DLL} from {}: checksum mismatch (expected {}, got {actual})",
            build.file,
            build.dll_sha256
        ));
    }
    if dll.first() != Some(&b'M') || dll.get(1) != Some(&b'Z') {
        return Err(anyhow!(
            "{PHPREDIS_DLL} from {} is not a Windows DLL (no `MZ` header)",
            build.file
        ));
    }
    Ok(dll)
}

pub async fn ensure_phpredis(php_root: &Path) -> Result<bool> {
    let php = probe_php_build(php_root).await?;
    let build = resolve_phpredis(&php).ok_or_else(|| {
        anyhow!(
            "no Redis client extension {PHPREDIS_VERSION} build is published for {} — an \
             extension DLL is specific to the (PHP minor, thread safety, toolchain, \
             architecture) tuple and a mismatched one will not load",
            php.tuple()
        )
    })?;

    let dll = phpredis_dll_path(php_root);
    if installed_matches(&dll, build.dll_sha256) {
        tracing::debug!(
            php = %php.tuple(),
            path = %dll.display(),
            "Redis client extension {PHPREDIS_VERSION} already installed and verified"
        );
        return Ok(false);
    }

    let url = build.url();
    tracing::info!(php = %php.tuple(), %url, "downloading the Redis client extension {PHPREDIS_VERSION}");

    let resp = tokio::time::timeout(
        Duration::from_secs(RESPONSE_TIMEOUT_SECS),
        http_client()?.get(&url).send(),
    )
    .await
    .map_err(|_| anyhow!("timed out after {RESPONSE_TIMEOUT_SECS}s waiting for {url}"))?
    .with_context(|| format!("GET {url}"))?
    .error_for_status()
    .with_context(|| format!("HTTP error for {url}"))?;

    let archive = resp
        .bytes()
        .await
        .with_context(|| format!("reading the response body from {url}"))?;

    let bytes = tokio::task::spawn_blocking(move || dll_from_archive(build, &archive))
        .await
        .context("the unpack task did not finish")??;

    write_atomically(&dll, &bytes).await?;

    tracing::info!(
        php = %php.tuple(),
        path = %dll.display(),
        "installed the Redis client extension {PHPREDIS_VERSION} ({} bytes, checksums verified)",
        bytes.len()
    );
    Ok(true)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use std::io::Write as _;

    use super::*;

    fn php(minor: &str, thread_safe: bool, toolchain: &str) -> PhpBuild {
        PhpBuild {
            version: format!("{minor}.0"),
            minor: minor.into(),
            thread_safe,
            toolchain: toolchain.into(),
            arch: "x86_64".into(),
        }
    }

    fn zip_of(members: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        {
            let mut w = zip::ZipWriter::new(&mut out);
            for (name, body) in members {
                w.start_file(*name, zip::write::SimpleFileOptions::default())
                    .unwrap();
                w.write_all(body).unwrap();
            }
            w.finish().unwrap();
        }
        out.into_inner()
    }

    fn pinned(archive: &[u8], dll: &[u8]) -> PhpRedisBuild {
        PhpRedisBuild {
            php_minor: "8.4",
            thread_safe: false,
            toolchain: "vs17",
            arch: "x86_64",
            file: "php_redis-test.zip",
            zip_sha256: Box::leak(sha256_hex(archive).into_boxed_str()),
            dll_sha256: Box::leak(sha256_hex(dll).into_boxed_str()),
        }
    }

    #[test]
    fn every_php_version_kaarrot_offers_has_a_build() {
        for (minor, toolchain) in [("8.2", "vs16"), ("8.3", "vs16"), ("8.4", "vs17"), ("8.5", "vs17")] {
            let b = resolve_phpredis(&php(minor, false, toolchain))
                .unwrap_or_else(|| panic!("no NTS build pinned for PHP {minor}"));
            assert!(b.file.contains("-nts-"));
        }
    }

    #[test]
    fn the_tuple_must_match_on_every_axis() {
        let nts = resolve_phpredis(&php("8.4", false, "vs17")).unwrap();
        let ts = resolve_phpredis(&php("8.4", true, "vs17")).unwrap();
        assert_ne!(nts.file, ts.file, "thread safety is part of the key");
        assert!(resolve_phpredis(&php("8.4", false, "vs16")).is_none(), "wrong toolchain");
        assert!(resolve_phpredis(&php("9.9", false, "vs17")).is_none(), "unknown minor");
        let arm = PhpBuild {
            arch: "arm64".into(),
            ..php("8.4", false, "vs17")
        };
        assert!(resolve_phpredis(&arm).is_none(), "wrong architecture");
    }

    #[test]
    fn every_pinned_build_is_internally_consistent() {
        let mut seen = std::collections::HashSet::new();
        for b in PHPREDIS_BUILDS {
            for sha in [b.zip_sha256, b.dll_sha256] {
                assert_eq!(sha.len(), 64, "{}: a pin is 64 hex digits", b.file);
                assert!(sha.chars().all(|c| c.is_ascii_hexdigit()), "{}: hex", b.file);
            }
            assert_ne!(b.zip_sha256, b.dll_sha256, "{}: archive and DLL pins swapped?", b.file);
            assert!(b.url().starts_with("https://"), "{}: must be HTTPS", b.file);
            assert!(b.file.contains(PHPREDIS_VERSION), "{}: outside the declared release", b.file);
            assert!(
                PHPREDIS_FILES_BASE.ends_with(PHPREDIS_VERSION),
                "the download folder is per release"
            );
            assert!(b.file.contains(&format!("-{}-", b.php_minor)), "{}: minor", b.file);
            let ts = if b.thread_safe { "-ts-" } else { "-nts-" };
            assert!(b.file.contains(ts), "{}: thread safety", b.file);
            assert!(b.file.contains(&format!("-{}-", b.toolchain)), "{}: toolchain", b.file);
            assert_eq!(b.arch, "x86_64");
            assert!(b.file.ends_with("-x64.zip"), "{}: architecture", b.file);
            assert!(
                seen.insert((b.php_minor, b.thread_safe, b.toolchain, b.arch)),
                "{}: duplicate tuple",
                b.file
            );
        }
    }

    #[test]
    fn a_verified_archive_yields_the_dll() {
        let dll: &[u8] = b"MZ pretend extension";
        let archive = zip_of(&[("LICENSE", b"text"), (PHPREDIS_DLL, dll)]);
        let build = pinned(&archive, dll);
        assert_eq!(dll_from_archive(&build, &archive).unwrap(), dll);
    }

    #[test]
    fn an_archive_that_differs_from_its_pin_is_refused_before_unpacking() {
        let dll: &[u8] = b"MZ pretend extension";
        let archive = zip_of(&[(PHPREDIS_DLL, dll)]);
        let build = pinned(&archive, dll);
        let mut tampered = archive.clone();
        if let Some(last) = tampered.last_mut() {
            *last ^= 1;
        }
        for body in [tampered.as_slice(), b"".as_slice(), b"<html>moved</html>".as_slice()] {
            let err = dll_from_archive(&build, body).unwrap_err().to_string();
            assert!(err.contains("checksum mismatch"), "got: {err}");
        }
    }

    #[test]
    fn a_pinned_archive_without_the_dll_is_refused() {
        let archive = zip_of(&[("README.md", b"no dll here")]);
        let build = pinned(&archive, b"MZ");
        let err = dll_from_archive(&build, &archive).unwrap_err().to_string();
        assert!(err.contains("does not contain php_redis.dll"), "got: {err}");
    }

    #[test]
    fn a_dll_that_differs_from_its_own_pin_is_refused() {
        let archive = zip_of(&[(PHPREDIS_DLL, b"MZ the real bytes")]);
        let build = pinned(&archive, b"MZ some other bytes");
        let err = dll_from_archive(&build, &archive).unwrap_err().to_string();
        assert!(err.contains("checksum mismatch"), "got: {err}");
    }

    #[test]
    fn a_correctly_pinned_non_dll_is_still_refused() {
        let body: &[u8] = b"<html>not a dll</html>";
        let archive = zip_of(&[(PHPREDIS_DLL, body)]);
        let build = pinned(&archive, body);
        let err = dll_from_archive(&build, &archive).unwrap_err().to_string();
        assert!(err.contains("not a Windows DLL"), "got: {err}");
    }

    #[test]
    fn the_dll_goes_where_the_managed_php_ini_loads_it_from() {
        let p = phpredis_dll_path(Path::new(r"C:\php\8.4.26"));
        assert_eq!(p.file_name(), Some(PHPREDIS_DLL.as_ref()));
        assert_eq!(p.parent().and_then(|d| d.file_name()), Some("ext".as_ref()));
    }

    #[tokio::test]
    async fn an_install_with_no_interpreter_is_a_clear_error() {
        let tmp = tempfile::tempdir().unwrap();
        let err = ensure_phpredis(tmp.path()).await.unwrap_err().to_string();
        assert!(err.contains("no PHP interpreter"), "got: {err}");
    }
}
