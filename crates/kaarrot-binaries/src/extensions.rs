use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use sha2::{Digest, Sha256};

pub use kaarrot_ipc::rpc::XdebugInfo;

use super::installer::http_client;

pub const XDEBUG_VERSION: &str = "3.5.3";

const XDEBUG_FILES_BASE: &str = "https://xdebug.org/files";

pub const XDEBUG_DLL: &str = "php_xdebug.dll";

const RESPONSE_TIMEOUT_SECS: u64 = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct XdebugBuild {
    pub php_minor: &'static str,
    pub thread_safe: bool,
    pub toolchain: &'static str,
    pub arch: &'static str,
    pub file: &'static str,
    pub sha256: &'static str,
}

impl XdebugBuild {
    #[must_use]
    pub fn url(&self) -> String {
        format!("{XDEBUG_FILES_BASE}/{}", self.file)
    }
}

pub const XDEBUG_BUILDS: &[XdebugBuild] = &[
    XdebugBuild {
        php_minor: "8.0",
        thread_safe: false,
        toolchain: "vs16",
        arch: "x86_64",
        file: "php_xdebug-3.5.3-8.0-nts-vs16-x86_64.dll",
        sha256: "a3ffd4d5b1f9ca0766b1f3ed321246808a51ce4ba49dc32ae195bfafc4d4d9a2",
    },
    XdebugBuild {
        php_minor: "8.0",
        thread_safe: true,
        toolchain: "vs16",
        arch: "x86_64",
        file: "php_xdebug-3.5.3-8.0-ts-vs16-x86_64.dll",
        sha256: "48398f54d7bf311728eafeb9999a5a55be5b5feb83b9af8f3115fef4b71dd2f7",
    },
    XdebugBuild {
        php_minor: "8.1",
        thread_safe: false,
        toolchain: "vs16",
        arch: "x86_64",
        file: "php_xdebug-3.5.3-8.1-nts-vs16-x86_64.dll",
        sha256: "15bb3abcd0755af8378550793bcf7603636add31dc4a04d24bfd2a1f764399b4",
    },
    XdebugBuild {
        php_minor: "8.1",
        thread_safe: true,
        toolchain: "vs16",
        arch: "x86_64",
        file: "php_xdebug-3.5.3-8.1-ts-vs16-x86_64.dll",
        sha256: "8a90f1fd3e199a07e3039fc857330ca098a71bf9622e88a878efaa1b1b6fe358",
    },
    XdebugBuild {
        php_minor: "8.2",
        thread_safe: false,
        toolchain: "vs16",
        arch: "x86_64",
        file: "php_xdebug-3.5.3-8.2-nts-vs16-x86_64.dll",
        sha256: "b449eda7eeefc80c651fac334582c5f0877cd72cfe55fc1c5f0f98bf6a4edb94",
    },
    XdebugBuild {
        php_minor: "8.2",
        thread_safe: true,
        toolchain: "vs16",
        arch: "x86_64",
        file: "php_xdebug-3.5.3-8.2-ts-vs16-x86_64.dll",
        sha256: "56a62ebd342a143ced245f30de375f5b907ba50efaacf42801a5dd280006e127",
    },
    XdebugBuild {
        php_minor: "8.3",
        thread_safe: false,
        toolchain: "vs16",
        arch: "x86_64",
        file: "php_xdebug-3.5.3-8.3-nts-vs16-x86_64.dll",
        sha256: "4c80487592484c36d21a7006a53738dfc07884fc6867720ddc5c11559371cdce",
    },
    XdebugBuild {
        php_minor: "8.3",
        thread_safe: true,
        toolchain: "vs16",
        arch: "x86_64",
        file: "php_xdebug-3.5.3-8.3-ts-vs16-x86_64.dll",
        sha256: "c178f05068a6f0cef4a37eaca6003a56120004bf4ac20db6ff20f6f1ce0b439e",
    },
    XdebugBuild {
        php_minor: "8.4",
        thread_safe: false,
        toolchain: "vs17",
        arch: "x86_64",
        file: "php_xdebug-3.5.3-8.4-nts-vs17-x86_64.dll",
        sha256: "a94d4fcfe4086a300b2decaf7c04e59f4981aa5e56992d48b55c5e49dfd9b9ee",
    },
    XdebugBuild {
        php_minor: "8.4",
        thread_safe: true,
        toolchain: "vs17",
        arch: "x86_64",
        file: "php_xdebug-3.5.3-8.4-ts-vs17-x86_64.dll",
        sha256: "b9c79caec87f2b289df4b7bfa64b64f01c97956c9ac7ddb936302b79aec65cda",
    },
    XdebugBuild {
        php_minor: "8.5",
        thread_safe: false,
        toolchain: "vs17",
        arch: "x86_64",
        file: "php_xdebug-3.5.3-8.5-nts-vs17-x86_64.dll",
        sha256: "0a0d52bf276dad7e5f90ac30a5110b3119d291b20c118be0cb7f5752064f1811",
    },
    XdebugBuild {
        php_minor: "8.5",
        thread_safe: true,
        toolchain: "vs17",
        arch: "x86_64",
        file: "php_xdebug-3.5.3-8.5-ts-vs17-x86_64.dll",
        sha256: "c75623ba050ddef734ba28a957e92df9ce5b8dfdb1a0569e5071bd6b68a12292",
    },
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhpBuild {
    pub version: String,
    pub minor: String,
    pub thread_safe: bool,
    pub toolchain: String,
    pub arch: String,
}

impl PhpBuild {
    #[must_use]
    pub fn tuple(&self) -> String {
        format!(
            "PHP {} {} {} {}",
            self.minor,
            if self.thread_safe { "TS" } else { "NTS" },
            self.toolchain.to_uppercase(),
            self.arch
        )
    }
}

pub fn parse_php_build(phpinfo: &str) -> Result<PhpBuild> {
    let field = |key: &str| -> Option<String> {
        phpinfo.lines().find_map(|line| {
            let (k, v) = line.split_once("=>")?;
            (k.trim() == key).then(|| v.trim().to_owned())
        })
    };

    let version = field("PHP Version")
        .ok_or_else(|| anyhow!("could not read `PHP Version` from the interpreter's own output"))?;
    let mut parts = version.split('.');
    let minor = match (parts.next(), parts.next()) {
        (Some(major), Some(minor)) if !major.is_empty() && !minor.is_empty() => {
            format!("{major}.{minor}")
        }
        _ => return Err(anyhow!("unexpected PHP version string `{version}`")),
    };

    let zend_build = field("Zend Extension Build").ok_or_else(|| {
        anyhow!("could not read `Zend Extension Build` — cannot determine the extension ABI")
    })?;
    let mut tokens = zend_build.split(',').skip(1);
    let ts_token = tokens
        .next()
        .ok_or_else(|| anyhow!("no thread-safety token in `{zend_build}`"))?
        .trim()
        .to_ascii_uppercase();
    let toolchain = tokens
        .next()
        .ok_or_else(|| anyhow!("no toolchain token in `{zend_build}`"))?
        .trim()
        .to_ascii_lowercase();
    let thread_safe = match ts_token.as_str() {
        "TS" => true,
        "NTS" => false,
        other => return Err(anyhow!("unrecognised thread-safety token `{other}`")),
    };

    if let Some(reported) = field("Thread Safety") {
        let reported_ts = reported.eq_ignore_ascii_case("enabled");
        if reported_ts != thread_safe {
            return Err(anyhow!(
                "PHP reports `Thread Safety => {reported}` but `{zend_build}` says {ts_token} — refusing to guess the extension ABI"
            ));
        }
    }

    let arch = normalise_arch(
        &field("Architecture").ok_or_else(|| anyhow!("could not read `Architecture`"))?,
    );

    Ok(PhpBuild {
        version,
        minor,
        thread_safe,
        toolchain,
        arch,
    })
}

fn normalise_arch(reported: &str) -> String {
    match reported.trim().to_ascii_lowercase().as_str() {
        "x64" | "x86_64" | "amd64" => "x86_64".to_owned(),
        "x86" | "i386" => "x86".to_owned(),
        other => other.to_owned(),
    }
}

#[must_use]
pub fn resolve_xdebug(php: &PhpBuild) -> Option<&'static XdebugBuild> {
    XDEBUG_BUILDS.iter().find(|b| {
        b.php_minor == php.minor
            && b.thread_safe == php.thread_safe
            && b.toolchain == php.toolchain
            && b.arch == php.arch
    })
}

#[must_use]
pub fn php_exe(php_root: &Path) -> PathBuf {
    if cfg!(target_os = "windows") {
        php_root.join("php.exe")
    } else {
        php_root.join("bin").join("php")
    }
}

#[must_use]
pub fn xdebug_dll_path(php_root: &Path) -> PathBuf {
    php_root.join("ext").join(XDEBUG_DLL)
}

pub async fn probe_php_build(php_root: &Path) -> Result<PhpBuild> {
    let exe = php_exe(php_root);
    if !exe.is_file() {
        return Err(anyhow!(
            "no PHP interpreter at {} — the install looks incomplete",
            exe.display()
        ));
    }

    let mut cmd = tokio::process::Command::new(&exe);
    cmd.arg("-n").arg("-i");
    #[cfg(target_os = "windows")]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let out = cmd
        .output()
        .await
        .with_context(|| format!("running {} -n -i", exe.display()))?;
    if !out.status.success() {
        return Err(anyhow!(
            "{} -n -i exited with {}: {}",
            exe.display(),
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    parse_php_build(&String::from_utf8_lossy(&out.stdout))
        .with_context(|| format!("reading the build tuple of {}", exe.display()))
}

pub(crate) fn installed_matches(path: &Path, want_sha: &str) -> bool {
    match std::fs::read(path) {
        Ok(bytes) => sha256_hex(&bytes).eq_ignore_ascii_case(want_sha),
        Err(_) => false,
    }
}

fn verify_download(build: &XdebugBuild, bytes: &[u8]) -> Result<()> {
    let actual = sha256_hex(bytes);
    if !actual.eq_ignore_ascii_case(build.sha256) {
        return Err(anyhow!(
            "{}: checksum mismatch (expected {}, got {actual}) — refusing a tampered or corrupt download",
            build.file,
            build.sha256
        ));
    }
    if bytes.first() != Some(&b'M') || bytes.get(1) != Some(&b'Z') {
        return Err(anyhow!(
            "{} is not a Windows DLL (no `MZ` header)",
            build.file
        ));
    }
    Ok(())
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

pub async fn xdebug_status(php_root: &Path) -> Result<XdebugInfo> {
    let php = probe_php_build(php_root).await?;
    let dll = xdebug_dll_path(php_root);
    let build = resolve_xdebug(&php);
    Ok(XdebugInfo {
        php_version: php.version.clone(),
        php_build: php.tuple(),
        xdebug_version: XDEBUG_VERSION.to_owned(),
        dll_path: dll.display().to_string(),
        installed: build.is_some_and(|b| installed_matches(&dll, b.sha256)),
        source_url: build.map(XdebugBuild::url).unwrap_or_default(),
        sha256: build.map(|b| b.sha256.to_owned()).unwrap_or_default(),
        enabled: false,
        unavailable_for: Vec::new(),
    })
}

pub async fn ensure_xdebug(php_root: &Path) -> Result<XdebugInfo> {
    let php = probe_php_build(php_root).await?;
    let build = resolve_xdebug(&php).ok_or_else(|| {
        anyhow!(
            "no Xdebug {XDEBUG_VERSION} build is published for {} — an extension DLL is specific to the (PHP minor, thread safety, toolchain, architecture) tuple and a mismatched one will not load",
            php.tuple()
        )
    })?;

    let dll = xdebug_dll_path(php_root);
    if installed_matches(&dll, build.sha256) {
        tracing::info!(
            php = %php.tuple(),
            path = %dll.display(),
            "Xdebug {XDEBUG_VERSION} already installed and verified"
        );
        return Ok(info_for(&php, build, &dll, true));
    }

    let url = build.url();
    tracing::info!(php = %php.tuple(), %url, "downloading Xdebug {XDEBUG_VERSION}");

    let resp = tokio::time::timeout(
        Duration::from_secs(RESPONSE_TIMEOUT_SECS),
        http_client()?.get(&url).send(),
    )
    .await
    .map_err(|_| anyhow!("timed out after {RESPONSE_TIMEOUT_SECS}s waiting for {url}"))?
    .with_context(|| format!("GET {url}"))?
    .error_for_status()
    .with_context(|| format!("HTTP error for {url}"))?;

    let bytes = resp
        .bytes()
        .await
        .with_context(|| format!("reading the response body from {url}"))?;

    verify_download(build, &bytes)?;

    write_atomically(&dll, &bytes).await?;

    tracing::info!(
        php = %php.tuple(),
        path = %dll.display(),
        "installed Xdebug {XDEBUG_VERSION} ({} bytes, checksum verified)",
        bytes.len()
    );
    Ok(info_for(&php, build, &dll, true))
}

pub async fn remove_xdebug(php_root: &Path) -> Result<bool> {
    let dll = xdebug_dll_path(php_root);
    match tokio::fs::remove_file(&dll).await {
        Ok(()) => {
            tracing::info!(path = %dll.display(), "removed Xdebug extension");
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(anyhow::Error::new(e)
            .context(format!("removing {}", dll.display()))),
    }
}

pub(crate) async fn write_atomically(dll: &Path, bytes: &[u8]) -> Result<()> {
    let ext_dir = dll
        .parent()
        .ok_or_else(|| anyhow!("{} has no parent directory", dll.display()))?;
    tokio::fs::create_dir_all(ext_dir)
        .await
        .with_context(|| format!("creating {}", ext_dir.display()))?;

    let name = dll
        .file_name()
        .ok_or_else(|| anyhow!("{} has no file name", dll.display()))?
        .to_string_lossy();
    let seq = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = ext_dir.join(format!("{name}.{}.{seq}.tmp", std::process::id()));
    tokio::fs::write(&tmp, bytes)
        .await
        .with_context(|| format!("writing {}", tmp.display()))?;
    if let Err(e) = tokio::fs::rename(&tmp, dll).await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(anyhow::Error::new(e)
            .context(format!("placing the extension at {}", dll.display())));
    }
    Ok(())
}

fn info_for(php: &PhpBuild, build: &XdebugBuild, dll: &Path, installed: bool) -> XdebugInfo {
    XdebugInfo {
        php_version: php.version.clone(),
        php_build: php.tuple(),
        xdebug_version: XDEBUG_VERSION.to_owned(),
        dll_path: dll.display().to_string(),
        installed,
        source_url: build.url(),
        sha256: build.sha256.to_owned(),
        enabled: false,
        unavailable_for: Vec::new(),
    }
}

static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;

    const PHP_84_NTS: &str = "\
PHP Version => 8.4.24

System => Windows NT 10.0
Architecture => x64
Debug Build => no
Thread Safety => disabled
Zend Signal Handling => disabled
Zend Memory Manager => enabled
PHP API => 20240924
PHP Extension => 20240924
Zend Extension => 420240924
Zend Extension Build => API420240924,NTS,VS17
PHP Extension Build => API20240924,NTS,VS17
";

    const PHP_83_TS: &str = "\
PHP Version => 8.3.31

Architecture => x64
Thread Safety => enabled
Zend Extension Build => API420230831,TS,VS16
PHP Extension Build => API20230831,TS,VS16
";

    #[test]
    fn parses_all_four_axes_from_real_output() {
        let b = parse_php_build(PHP_84_NTS).unwrap();
        assert_eq!(b.version, "8.4.24");
        assert_eq!(b.minor, "8.4");
        assert!(!b.thread_safe);
        assert_eq!(b.toolchain, "vs17");
        assert_eq!(b.arch, "x86_64");
        assert_eq!(b.tuple(), "PHP 8.4 NTS VS17 x86_64");
    }

    #[test]
    fn thread_safety_is_part_of_the_key_not_a_detail() {
        let ts = parse_php_build(PHP_83_TS).unwrap();
        assert!(ts.thread_safe);
        assert_eq!(ts.toolchain, "vs16");

        let nts = PhpBuild {
            thread_safe: false,
            ..ts.clone()
        };
        let ts_build = resolve_xdebug(&ts).expect("a TS 8.3 build is published");
        let nts_build = resolve_xdebug(&nts).expect("an NTS 8.3 build is published");
        assert_ne!(ts_build.file, nts_build.file);
        assert_ne!(ts_build.sha256, nts_build.sha256);
        assert!(ts_build.file.contains("-ts-"));
        assert!(nts_build.file.contains("-nts-"));
    }

    #[test]
    fn resolves_the_bundled_php_84_build() {
        let b = parse_php_build(PHP_84_NTS).unwrap();
        let x = resolve_xdebug(&b).expect("8.4 NTS VS17 x86_64 is published");
        assert_eq!(x.file, "php_xdebug-3.5.3-8.4-nts-vs17-x86_64.dll");
        assert_eq!(
            x.url(),
            "https://xdebug.org/files/php_xdebug-3.5.3-8.4-nts-vs17-x86_64.dll"
        );
    }

    #[test]
    fn an_unpublished_tuple_resolves_to_nothing_rather_than_a_near_match() {
        let wrong_toolchain = PhpBuild {
            version: "8.4.24".into(),
            minor: "8.4".into(),
            thread_safe: false,
            toolchain: "vs16".into(),
            arch: "x86_64".into(),
        };
        assert!(resolve_xdebug(&wrong_toolchain).is_none());

        let wrong_arch = PhpBuild {
            arch: "arm64".into(),
            ..wrong_toolchain.clone()
        };
        assert!(resolve_xdebug(&wrong_arch).is_none());

        let unknown_minor = PhpBuild {
            minor: "9.9".into(),
            toolchain: "vs17".into(),
            ..wrong_toolchain
        };
        assert!(resolve_xdebug(&unknown_minor).is_none());
    }

    #[test]
    fn rejects_output_whose_two_thread_safety_fields_disagree() {
        let contradictory = "\
PHP Version => 8.4.24
Architecture => x64
Thread Safety => enabled
Zend Extension Build => API420240924,NTS,VS17
";
        let err = parse_php_build(contradictory).unwrap_err().to_string();
        assert!(err.contains("refusing to guess"), "got: {err}");
    }

    #[test]
    fn missing_fields_are_errors_not_defaults() {
        assert!(parse_php_build("").is_err());
        assert!(parse_php_build("PHP Version => 8.4.24\n").is_err());
        assert!(parse_php_build(
            "PHP Version => 8\nArchitecture => x64\nZend Extension Build => API1,NTS,VS17\n"
        )
        .is_err());
    }

    #[test]
    fn architecture_spellings_map_to_the_vendors() {
        assert_eq!(normalise_arch("x64"), "x86_64");
        assert_eq!(normalise_arch("AMD64"), "x86_64");
        assert_eq!(normalise_arch("x86"), "x86");
        assert_eq!(normalise_arch("ARM64"), "arm64");
    }

    #[test]
    fn the_dll_is_named_the_way_windows_php_resolves_it() {
        assert_eq!(XDEBUG_DLL, "php_xdebug.dll");
        let p = xdebug_dll_path(Path::new(r"C:\php\8.4.24"));
        assert!(p.ends_with(r"ext\php_xdebug.dll") || p.ends_with("ext/php_xdebug.dll"));
        assert_eq!(p.parent().and_then(|d| d.file_name()), Some("ext".as_ref()));
    }

    #[test]
    fn every_pinned_build_is_internally_consistent() {
        for b in XDEBUG_BUILDS {
            assert_eq!(b.sha256.len(), 64, "{}: sha256 must be 64 hex chars", b.file);
            assert!(
                b.sha256.chars().all(|c| c.is_ascii_hexdigit()),
                "{}: sha256 must be hex",
                b.file
            );
            assert!(b.url().starts_with("https://"), "{}: must be HTTPS", b.file);
            assert!(
                b.file.contains(&format!("-{}-", b.php_minor)),
                "{}: filename does not carry minor {}",
                b.file,
                b.php_minor
            );
            let ts = if b.thread_safe { "-ts-" } else { "-nts-" };
            assert!(b.file.contains(ts), "{}: filename does not carry {ts}", b.file);
            assert!(
                b.file.contains(&format!("-{}-", b.toolchain)),
                "{}: filename does not carry toolchain {}",
                b.file,
                b.toolchain
            );
            assert!(
                b.file.contains(b.arch),
                "{}: filename does not carry arch {}",
                b.file,
                b.arch
            );
            assert!(
                b.file.contains(XDEBUG_VERSION),
                "{}: pinned outside the declared release {XDEBUG_VERSION}",
                b.file
            );
        }
    }

    #[test]
    fn no_tuple_is_pinned_twice() {
        let mut seen = std::collections::HashSet::new();
        for b in XDEBUG_BUILDS {
            assert!(
                seen.insert((b.php_minor, b.thread_safe, b.toolchain, b.arch)),
                "{}: duplicate tuple — resolve_xdebug would pick arbitrarily",
                b.file
            );
        }
    }

    #[test]
    fn installed_matches_is_content_addressed() {
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join(XDEBUG_DLL);
        std::fs::write(&f, b"fake dll").unwrap();
        assert!(installed_matches(&f, &sha256_hex(b"fake dll")));
        assert!(!installed_matches(&f, &sha256_hex(b"a different build")));
        assert!(!installed_matches(&tmp.path().join("absent.dll"), &sha256_hex(b"")));
    }

    #[test]
    fn a_mismatched_download_is_refused_outright() {
        let build = XDEBUG_BUILDS.first().expect("the table is not empty");
        for body in [b"MZ tampered".as_slice(), b"".as_slice(), b"MZ".as_slice()] {
            let err = verify_download(build, body).unwrap_err().to_string();
            assert!(
                err.contains("checksum mismatch"),
                "must hard-fail, not warn and continue; got: {err}"
            );
        }
    }

    #[test]
    fn a_correctly_hashed_non_dll_is_still_rejected() {
        let payload = b"<html>build moved</html>";
        let sha = sha256_hex(payload);
        let build = XdebugBuild {
            php_minor: "8.4",
            thread_safe: false,
            toolchain: "vs17",
            arch: "x86_64",
            file: "not-really.dll",
            sha256: Box::leak(sha.into_boxed_str()),
        };
        let err = verify_download(&build, payload).unwrap_err().to_string();
        assert!(err.contains("not a Windows DLL"), "got: {err}");
    }

    #[tokio::test]
    async fn probing_an_install_with_no_interpreter_is_a_clear_error() {
        let tmp = tempfile::tempdir().unwrap();
        let err = probe_php_build(tmp.path()).await.unwrap_err().to_string();
        assert!(err.contains("no PHP interpreter"), "got: {err}");
    }

    #[tokio::test]
    async fn removing_an_absent_extension_is_not_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(!remove_xdebug(tmp.path()).await.unwrap());
    }

    #[tokio::test]
    async fn remove_deletes_only_the_managed_dll() {
        let tmp = tempfile::tempdir().unwrap();
        let ext = tmp.path().join("ext");
        std::fs::create_dir_all(&ext).unwrap();
        std::fs::write(ext.join(XDEBUG_DLL), b"x").unwrap();
        std::fs::write(ext.join("php_mysqli.dll"), b"y").unwrap();
        assert!(remove_xdebug(tmp.path()).await.unwrap());
        assert!(!ext.join(XDEBUG_DLL).exists());
        assert!(ext.join("php_mysqli.dll").exists(), "unrelated extensions survive");
    }
}
