use std::path::Path;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::path::PathBuf;

use kaarrot_platform::pure::cert_identity;
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
use kaarrot_platform::pure::pem_match;
use kaarrot_platform::CaFingerprint;

#[cfg(target_os = "macos")]
use crate::base::error::CommandReason;
use crate::base::error::HelperError;
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
use crate::base::error::ValidationReason;
#[cfg(target_os = "linux")]
use crate::base::ops::atomic_write;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use crate::base::ops::run_command;
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
use crate::base::validate;

#[cfg_attr(
    not(any(target_os = "linux", target_os = "macos", windows)),
    allow(dead_code, reason = "only the trust-store paths call this")
)]
fn cert_is_kaarrot_owned(cert_der: &[u8]) -> bool {
    cert_identity::subject_common_name(cert_der).as_deref()
        == Some(kaarrot_core::domain::CA_COMMON_NAME)
}

#[cfg(target_os = "linux")]
const ANCHOR_DIRS: &[&str] = &[
    "/usr/local/share/ca-certificates",
    "/etc/pki/ca-trust/source/anchors",
    "/etc/ca-certificates/trust-source/anchors",
];

#[cfg(target_os = "linux")]
#[must_use]
pub fn linux_post_install_cmd(anchor_dir: &Path) -> Option<(&'static str, Vec<&'static str>)> {
    let s = anchor_dir.to_str()?;
    Some(match s {
        "/usr/local/share/ca-certificates" => ("update-ca-certificates", vec![]),
        "/etc/pki/ca-trust/source/anchors" => ("update-ca-trust", vec!["extract"]),
        "/etc/ca-certificates/trust-source/anchors" => ("trust", vec!["extract-compat"]),
        _ => return None,
    })
}

#[cfg(target_os = "linux")]
fn pick_anchor_dir() -> Result<PathBuf, HelperError> {
    for dir in ANCHOR_DIRS {
        if Path::new(dir).is_dir() {
            return Ok(PathBuf::from(dir));
        }
    }
    Err(HelperError::Validation {
        reason: ValidationReason::NoAnchorDir,
    })
}

#[cfg(target_os = "linux")]
fn anchor_filename(fp: &CaFingerprint) -> String {
    let full = hex::encode(fp.as_bytes());
    let short: String = full.chars().take(16).collect();
    format!("kaarrot-{short}.crt")
}

#[cfg(target_os = "linux")]
pub fn install_ca(pem_path: &Path, fp: &CaFingerprint) -> Result<(), HelperError> {
    validate::require_existing_file(pem_path)?;
    let der = validate::require_pem_matches_fingerprint(pem_path, fp)?;
    let anchor_dir = pick_anchor_dir()?;
    let dest = anchor_dir.join(anchor_filename(fp));
    let pem_text = pem_match::der_to_pem(&der);
    atomic_write(&dest, pem_text.as_bytes(), true)?;
    let (tool, args) = linux_post_install_cmd(&anchor_dir).ok_or(HelperError::Validation {
        reason: ValidationReason::NoAnchorDir,
    })?;
    run_command(tool, tool, args).map(|_| ())
}

#[cfg(target_os = "macos")]
pub fn install_ca(pem_path: &Path, fp: &CaFingerprint) -> Result<(), HelperError> {
    validate::require_existing_file(pem_path)?;
    let _der = validate::require_pem_matches_fingerprint(pem_path, fp)?;
    if macos_system_keychain_contains(fp)? {
        let fp_upper = hex::encode_upper(fp.as_bytes());
        run_command(
            "security",
            "/usr/bin/security",
            [
                "delete-certificate",
                "-Z",
                &fp_upper,
                "/Library/Keychains/System.keychain",
            ],
        )?;
    }
    run_command(
        "security",
        "/usr/bin/security",
        [
            "add-trusted-cert",
            "-d",
            "-r",
            "trustRoot",
            "-k",
            "/Library/Keychains/System.keychain",
            pem_path.to_string_lossy().as_ref(),
        ],
    )
    .map(|_| ())
}

#[cfg(target_os = "linux")]
pub fn uninstall_ca(fp: &CaFingerprint) -> Result<(), HelperError> {
    let anchor_dir = pick_anchor_dir()?;
    let entries = std::fs::read_dir(&anchor_dir).map_err(|source| HelperError::Io {
        path: anchor_dir.clone(),
        source,
    })?;

    let mut blobs: Vec<(PathBuf, Vec<u8>)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("crt") {
            continue;
        }
        let bytes = std::fs::read(&path).map_err(|source| HelperError::Io {
            path: path.clone(),
            source,
        })?;
        blobs.push((path, bytes));
    }

    let matched = pem_match::find_by_fingerprint(&blobs, fp.as_bytes()).map_err(|_bad_path| {
        HelperError::Validation {
            reason: ValidationReason::PemParseFailed,
        }
    })?;

    let Some(m) = matched else {
        return Ok(());
    };

    let der = pem_match::cert_der_for_fingerprint(&blobs, fp.as_bytes());
    if !der.as_deref().is_some_and(cert_is_kaarrot_owned) {
        return Err(HelperError::Validation {
            reason: ValidationReason::CertNotKaarrotOwned {
                found_cn: der.as_deref().and_then(cert_identity::subject_common_name),
            },
        });
    }

    std::fs::remove_file(&m.path).map_err(|source| HelperError::Io {
        path: m.path.clone(),
        source,
    })?;

    let (tool, args) = linux_post_install_cmd(&anchor_dir).ok_or(HelperError::Validation {
        reason: ValidationReason::NoAnchorDir,
    })?;
    run_command(tool, tool, args).map(|_| ())
}

#[cfg(target_os = "macos")]
pub fn uninstall_ca(fp: &CaFingerprint) -> Result<(), HelperError> {
    let dump = run_command(
        "security",
        "/usr/bin/security",
        [
            "find-certificate",
            "-a",
            "-p",
            "/Library/Keychains/System.keychain",
        ],
    );
    let pem_bytes = match dump {
        Ok(out) => out.stdout,
        Err(HelperError::Command {
            reason: CommandReason::NonZero(_),
            ..
        }) => return Ok(()),
        Err(e) => return Err(e),
    };

    let blobs = vec![(
        PathBuf::from("/Library/Keychains/System.keychain"),
        pem_bytes,
    )];
    let Some(der) = pem_match::cert_der_for_fingerprint(&blobs, fp.as_bytes()) else {
        return Ok(());
    };
    if !cert_is_kaarrot_owned(&der) {
        return Err(HelperError::Validation {
            reason: ValidationReason::CertNotKaarrotOwned {
                found_cn: cert_identity::subject_common_name(&der),
            },
        });
    }

    let fp_upper = hex::encode_upper(fp.as_bytes());
    run_command(
        "security",
        "/usr/bin/security",
        [
            "delete-certificate",
            "-Z",
            &fp_upper,
            "/Library/Keychains/System.keychain",
        ],
    )
    .map(|_| ())
}

#[cfg(target_os = "macos")]
fn macos_system_keychain_contains(fp: &CaFingerprint) -> Result<bool, HelperError> {
    let probe = run_command(
        "security",
        "/usr/bin/security",
        [
            "find-certificate",
            "-Z",
            "-a",
            "/Library/Keychains/System.keychain",
        ],
    );
    let fp_upper = hex::encode_upper(fp.as_bytes());
    match probe {
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            Ok(macos_find_certificate_contains(&stdout, &fp_upper))
        }
        Err(HelperError::Command {
            reason: CommandReason::NonZero(_),
            ..
        }) => Ok(false),
        Err(e) => Err(e),
    }
}

#[cfg(target_os = "macos")]
#[must_use]
pub fn macos_find_certificate_contains(stdout: &str, fp_upper: &str) -> bool {
    stdout.lines().any(|line| {
        line.trim()
            .strip_prefix("SHA-256 hash:")
            .is_some_and(|rest| rest.trim().eq_ignore_ascii_case(fp_upper))
    })
}

#[cfg(windows)]
const WINDOWS_ROOT_STORE: &str = "Root";

#[cfg(windows)]
fn windows_store_error(source: std::io::Error) -> HelperError {
    HelperError::Io {
        path: std::path::PathBuf::from(r"Cert:\LocalMachine\Root"),
        source,
    }
}

#[cfg(windows)]
pub fn install_ca(pem_path: &Path, fp: &CaFingerprint) -> Result<(), HelperError> {
    use schannel::cert_context::CertContext;
    use schannel::cert_store::{CertAdd, CertStore};

    validate::require_existing_file(pem_path)?;
    let der = validate::require_pem_matches_fingerprint(pem_path, fp)?;
    if !cert_is_kaarrot_owned(&der) {
        return Err(HelperError::Validation {
            reason: ValidationReason::CertNotKaarrotOwned {
                found_cn: cert_identity::subject_common_name(&der),
            },
        });
    }
    let cert = CertContext::new(&der).map_err(windows_store_error)?;
    let mut store =
        CertStore::open_local_machine(WINDOWS_ROOT_STORE).map_err(windows_store_error)?;
    store
        .add_cert(&cert, CertAdd::ReplaceExisting)
        .map(|_| ())
        .map_err(windows_store_error)
}

#[cfg(windows)]
pub fn uninstall_ca(fp: &CaFingerprint) -> Result<(), HelperError> {
    use schannel::cert_store::CertStore;

    let opens: [fn(&str) -> std::io::Result<CertStore>; 2] =
        [CertStore::open_local_machine, CertStore::open_current_user];
    for open in opens {
        let store = open(WINDOWS_ROOT_STORE).map_err(windows_store_error)?;
        let found = store
            .certs()
            .find(|cert| pem_match::sha256(cert.to_der()) == *fp.as_bytes());
        let Some(cert) = found else { continue };
        if !cert_is_kaarrot_owned(cert.to_der()) {
            return Err(HelperError::Validation {
                reason: ValidationReason::CertNotKaarrotOwned {
                    found_cn: cert_identity::subject_common_name(cert.to_der()),
                },
            });
        }
        cert.delete().map_err(windows_store_error)?;
    }
    Ok(())
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub fn install_ca(_pem_path: &Path, _fp: &CaFingerprint) -> Result<(), HelperError> {
    Err(HelperError::Unsupported {
        operation: kaarrot_platform::error::ops::INSTALL_CA,
    })
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub fn uninstall_ca(_fp: &CaFingerprint) -> Result<(), HelperError> {
    Err(HelperError::Unsupported {
        operation: kaarrot_platform::error::ops::UNINSTALL_CA,
    })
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

    fn ca_der(cn: &str) -> Vec<u8> {
        let nb = time::OffsetDateTime::UNIX_EPOCH;
        let na = nb + time::Duration::days(365);
        let validity = kaarrot_tls::Validity::new(nb, na).unwrap();
        let ca = kaarrot_tls::CertAuthority::generate(cn, validity).unwrap();
        pem::parse(ca.cert_pem().as_bytes())
            .unwrap()
            .into_contents()
    }

    #[test]
    fn cert_is_kaarrot_owned_true_for_kaarrot_ca() {
        assert!(cert_is_kaarrot_owned(&ca_der(kaarrot_core::domain::CA_COMMON_NAME)));
    }

    #[test]
    fn cert_is_kaarrot_owned_false_for_other_ca() {
        assert!(!cert_is_kaarrot_owned(&ca_der("DigiCert Global Root")));
    }

    #[test]
    fn cert_is_kaarrot_owned_false_for_unparseable() {
        assert!(!cert_is_kaarrot_owned(b"not a certificate"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn anchor_filename_uses_first_16_hex() {
        let fp = CaFingerprint::new([0xAB; 32]);
        let name = anchor_filename(&fp);
        assert_eq!(name, "kaarrot-abababababababab.crt");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_post_install_cmd_debian() {
        let (tool, args) =
            linux_post_install_cmd(Path::new("/usr/local/share/ca-certificates")).unwrap();
        assert_eq!(tool, "update-ca-certificates");
        assert!(args.is_empty());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_post_install_cmd_rhel() {
        let (tool, args) =
            linux_post_install_cmd(Path::new("/etc/pki/ca-trust/source/anchors")).unwrap();
        assert_eq!(tool, "update-ca-trust");
        assert_eq!(args, vec!["extract"]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_post_install_cmd_arch() {
        let (tool, args) =
            linux_post_install_cmd(Path::new("/etc/ca-certificates/trust-source/anchors")).unwrap();
        assert_eq!(tool, "trust");
        assert_eq!(args, vec!["extract-compat"]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_post_install_cmd_unknown_returns_none() {
        assert!(linux_post_install_cmd(Path::new("/etc/bogus")).is_none());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn find_certificate_contains_matches_when_present() {
        let stdout = "keychain: \"/Library/Keychains/System.keychain\"\n\
                      SHA-256 hash: ABABABABABABABABABABABABABABABABABABABABABABABABABABABABABABABAB\n\
                      ...\n";
        assert!(macos_find_certificate_contains(stdout, &"AB".repeat(32)));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn find_certificate_contains_false_when_absent() {
        let stdout = "keychain: \"/Library/Keychains/System.keychain\"\n\
                      SHA-256 hash: CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC\n";
        assert!(!macos_find_certificate_contains(stdout, &"AB".repeat(32)));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn find_certificate_contains_case_insensitive() {
        let stdout =
            "SHA-256 hash: abababababababababababababababababababababababababababababababab\n";
        assert!(macos_find_certificate_contains(stdout, &"AB".repeat(32)));
    }

    #[cfg(windows)]
    fn staged_ca(dir: &Path, cn: &str) -> (std::path::PathBuf, CaFingerprint) {
        let der = ca_der(cn);
        let path = dir.join("ca.pem");
        std::fs::write(&path, pem_match::der_to_pem(&der)).unwrap();
        (path, CaFingerprint::new(pem_match::sha256(&der)))
    }

    #[cfg(windows)]
    #[test]
    fn windows_install_refuses_a_ca_that_is_not_kaarrots() {
        let dir = tempfile::tempdir().unwrap();
        let (path, fp) = staged_ca(dir.path(), "DigiCert Global Root");
        assert!(matches!(
            install_ca(&path, &fp),
            Err(HelperError::Validation {
                reason: ValidationReason::CertNotKaarrotOwned { .. }
            })
        ));
    }

    #[cfg(windows)]
    #[test]
    fn windows_install_refuses_a_file_that_is_not_the_committed_one() {
        let dir = tempfile::tempdir().unwrap();
        let (path, _) = staged_ca(dir.path(), kaarrot_core::domain::CA_COMMON_NAME);
        let other = CaFingerprint::new([7u8; 32]);
        assert!(matches!(
            install_ca(&path, &other),
            Err(HelperError::FingerprintMismatch { .. })
        ));
    }
}
