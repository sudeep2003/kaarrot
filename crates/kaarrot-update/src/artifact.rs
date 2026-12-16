use sha2::{Digest, Sha256};

use crate::{Asset, ReleaseMeta};

const PLACEHOLDER_UPDATE_PUBLIC_KEY: &str =
    "RWRXUQIpU8uZ3B6SV3yFsK3+aAWZX+efytjc8F+8PTuViL8/nNPsQxpi";

pub const UPDATE_PUBLIC_KEY: &str = match option_env!("KAARROT_UPDATE_PUBLIC_KEY") {
    Some(key) => key,
    None => PLACEHOLDER_UPDATE_PUBLIC_KEY,
};

#[must_use]
pub fn update_key_is_placeholder() -> bool {
    UPDATE_PUBLIC_KEY == PLACEHOLDER_UPDATE_PUBLIC_KEY
}

pub const PHP_LISTING_PUBLIC_KEY: &str = "RWRtVdsOqEEQ4/LBPGjnS97agmhMj0k/X18GXFHHOJfIuuzE4SMymlQD";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    WindowsX86_64,
    WindowsAarch64,
    MacOsAarch64,
    MacOsX86_64,
    LinuxX86_64,
    LinuxAarch64,
    Unsupported,
}

impl Platform {
    #[must_use]
    pub fn current() -> Self {
        #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
        {
            Self::WindowsX86_64
        }
        #[cfg(all(target_os = "windows", target_arch = "aarch64"))]
        {
            Self::WindowsAarch64
        }
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        {
            Self::MacOsAarch64
        }
        #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
        {
            Self::MacOsX86_64
        }
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        {
            Self::LinuxX86_64
        }
        #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
        {
            Self::LinuxAarch64
        }
        #[cfg(not(any(
            all(target_os = "windows", target_arch = "x86_64"),
            all(target_os = "windows", target_arch = "aarch64"),
            all(target_os = "macos", target_arch = "aarch64"),
            all(target_os = "macos", target_arch = "x86_64"),
            all(target_os = "linux", target_arch = "x86_64"),
            all(target_os = "linux", target_arch = "aarch64"),
        )))]
        {
            Self::Unsupported
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtifactKind {
    WindowsZip,
    AppTarGz,
    Deb,
    Pacman,
    Rpm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PkgFormat {
    Deb,
    Pacman,
    Rpm,
}

#[cfg(all(feature = "pacman", feature = "rpm"))]
compile_error!("the `pacman` and `rpm` features are mutually exclusive");

impl PkgFormat {
    #[must_use]
    pub fn current() -> Self {
        #[cfg(feature = "pacman")]
        {
            Self::Pacman
        }
        #[cfg(feature = "rpm")]
        {
            Self::Rpm
        }
        #[cfg(not(any(feature = "pacman", feature = "rpm")))]
        {
            Self::Deb
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactSelection<'a> {
    pub artifact: &'a Asset,
    pub signature: &'a Asset,
    pub checksums: &'a Asset,
    pub kind: ArtifactKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssetError {
    NoArtifactForPlatform(Platform),
    MissingSignature(String),
    MissingChecksums,
}

impl std::fmt::Display for AssetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoArtifactForPlatform(p) => {
                write!(f, "no self-update artifact published for {p:?}")
            }
            Self::MissingSignature(name) => write!(f, "missing signature for {name}"),
            Self::MissingChecksums => f.write_str("release has no SHA256SUMS manifest"),
        }
    }
}

impl std::error::Error for AssetError {}

pub fn select_asset(
    release: &ReleaseMeta,
    platform: Platform,
    format: PkgFormat,
) -> Result<ArtifactSelection<'_>, AssetError> {
    let (kind, matches): (ArtifactKind, fn(&str) -> bool) = match (platform, format) {
        (Platform::WindowsX86_64, _) => (ArtifactKind::WindowsZip, is_windows_x86_64_artifact),
        (Platform::WindowsAarch64, _) => (ArtifactKind::WindowsZip, is_windows_aarch64_artifact),
        (Platform::MacOsAarch64, _) => (ArtifactKind::AppTarGz, is_macos_aarch64_artifact),
        (Platform::LinuxX86_64, PkgFormat::Deb) => (ArtifactKind::Deb, is_linux_x86_64_artifact),
        (Platform::LinuxX86_64, PkgFormat::Pacman) => {
            (ArtifactKind::Pacman, is_linux_x86_64_pacman)
        }
        (Platform::LinuxAarch64, PkgFormat::Deb) => (ArtifactKind::Deb, is_linux_aarch64_artifact),
        (Platform::LinuxAarch64, PkgFormat::Pacman) => {
            (ArtifactKind::Pacman, is_linux_aarch64_pacman)
        }
        (Platform::LinuxX86_64, PkgFormat::Rpm) => (ArtifactKind::Rpm, is_linux_x86_64_rpm),
        (Platform::LinuxAarch64, PkgFormat::Rpm) => (ArtifactKind::Rpm, is_linux_aarch64_rpm),
        (p @ (Platform::MacOsX86_64 | Platform::Unsupported), _) => {
            return Err(AssetError::NoArtifactForPlatform(p));
        }
    };

    let artifact = release
        .assets
        .iter()
        .find(|a| matches(&a.name))
        .ok_or(AssetError::NoArtifactForPlatform(platform))?;

    let minisig_name = format!("{}.minisig", artifact.name);
    let sig_name = format!("{}.sig", artifact.name);
    let signature = release
        .assets
        .iter()
        .find(|a| a.name == minisig_name)
        .or_else(|| release.assets.iter().find(|a| a.name == sig_name))
        .ok_or_else(|| AssetError::MissingSignature(artifact.name.clone()))?;

    let checksums = release
        .assets
        .iter()
        .find(|a| a.name == "SHA256SUMS")
        .ok_or(AssetError::MissingChecksums)?;

    Ok(ArtifactSelection {
        artifact,
        signature,
        checksums,
        kind,
    })
}

fn is_windows_x86_64_artifact(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".zip")
        && lower.contains("windows")
        && (lower.contains("x86_64") || lower.contains("amd64") || lower.contains("x64"))
}

fn is_windows_aarch64_artifact(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".zip")
        && lower.contains("windows")
        && (lower.contains("aarch64") || lower.contains("arm64"))
}

#[allow(clippy::case_sensitive_file_extension_comparisons)]
fn is_macos_aarch64_artifact(name: &str) -> bool {
    name.ends_with(".app.tar.gz")
        && (name.contains("AppleSilicon") || name.contains("aarch64") || name.contains("arm64"))
}

#[allow(clippy::case_sensitive_file_extension_comparisons)]
fn is_linux_x86_64_artifact(name: &str) -> bool {
    name.ends_with(".deb") && (name.contains("x86_64") || name.contains("amd64"))
}

#[allow(clippy::case_sensitive_file_extension_comparisons)]
fn is_linux_aarch64_artifact(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".deb") && (lower.contains("aarch64") || lower.contains("arm64"))
}

#[allow(clippy::case_sensitive_file_extension_comparisons)]
fn is_linux_x86_64_pacman(name: &str) -> bool {
    name.ends_with(".pkg.tar.zst") && (name.contains("x86_64") || name.contains("amd64"))
}

#[allow(clippy::case_sensitive_file_extension_comparisons)]
fn is_linux_aarch64_pacman(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".pkg.tar.zst") && (lower.contains("aarch64") || lower.contains("arm64"))
}

#[allow(clippy::case_sensitive_file_extension_comparisons)]
fn is_linux_x86_64_rpm(name: &str) -> bool {
    name.ends_with(".rpm") && (name.contains("x86_64") || name.contains("amd64"))
}

#[allow(clippy::case_sensitive_file_extension_comparisons)]
fn is_linux_aarch64_rpm(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".rpm") && (lower.contains("aarch64") || lower.contains("arm64"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VerifyError {
    ChecksumMismatch,
    ChecksumMissing,
    BadPublicKey,
    BadSignature,
    SignatureMismatch,
}

impl std::fmt::Display for VerifyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = match self {
            Self::ChecksumMismatch => "artifact SHA-256 does not match SHA256SUMS",
            Self::ChecksumMissing => "artifact not listed in SHA256SUMS",
            Self::BadPublicKey => "embedded update public key is invalid",
            Self::BadSignature => "artifact signature is malformed",
            Self::SignatureMismatch => "artifact signature does not verify",
        };
        f.write_str(s)
    }
}

impl std::error::Error for VerifyError {}

#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    hex::encode(digest)
}

#[must_use]
pub fn sha256_for<'a>(sums: &'a str, filename: &str) -> Option<&'a str> {
    sums.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        let hex = parts.next()?;
        let name = parts.next()?;
        let name = name.strip_prefix('*').unwrap_or(name);
        let name = name.strip_prefix("./").unwrap_or(name);
        (name == filename).then_some(hex)
    })
}

pub fn verify_sha256(bytes: &[u8], sums: &str, filename: &str) -> Result<(), VerifyError> {
    let expected = sha256_for(sums, filename).ok_or(VerifyError::ChecksumMissing)?;
    if sha256_hex(bytes).eq_ignore_ascii_case(expected) {
        Ok(())
    } else {
        Err(VerifyError::ChecksumMismatch)
    }
}

pub fn verify_minisign(
    public_key_b64: &str,
    signature: &str,
    bytes: &[u8],
) -> Result<(), VerifyError> {
    let pk = minisign_verify::PublicKey::from_base64(public_key_b64)
        .map_err(|_| VerifyError::BadPublicKey)?;
    let sig =
        minisign_verify::Signature::decode(signature).map_err(|_| VerifyError::BadSignature)?;
    pk.verify(bytes, &sig, false)
        .map_err(|_| VerifyError::SignatureMismatch)
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::panic,
    clippy::case_sensitive_file_extension_comparisons
)]
mod tests {
    use super::*;

    fn asset(name: &str) -> Asset {
        Asset {
            name: name.to_string(),
            url: format!("https://example.test/{name}"),
            size: 1,
        }
    }

    fn release_with(names: &[&str]) -> ReleaseMeta {
        ReleaseMeta {
            version: semver::Version::parse("2.0.2").unwrap(),
            tag: "v2.0.2".into(),
            prerelease: false,
            assets: names.iter().map(|n| asset(n)).collect(),
            notes: None,
        }
    }

    const FIXTURE_PUBKEY: &str = "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";
    const FIXTURE_SIG: &str = "untrusted comment: signature from minisign secret key\nRUQf6LRCGA9i559r3g7V1qNyJDApGip8MfqcadIgT9CuhV3EMhHoN1mGTkUidF/z7SrlQgXdy8ofjb7bNJJylDOocrCo8KLzZwo=\ntrusted comment: timestamp:1556193335\tfile:test\ny/rUw2y8/hOUYjZU71eHp/Wo1KZ40fGy2VJEDl34XMJM+TX48Ss/17u3IvIfbVR1FkZZSNCisQbuQY+bHwhEBg==";

    #[test]
    fn selects_windows_x86_64_zip() {
        let r = release_with(&[
            "Kaarrot_Windows_x86_64_v2-0-2.zip",
            "Kaarrot_Windows_x86_64_v2-0-2.zip.minisig",
            "Kaarrot_Windows_x86_64_v2-0-2.msi",
            "SHA256SUMS",
        ]);
        let sel = select_asset(&r, Platform::WindowsX86_64, PkgFormat::Deb).unwrap();
        assert_eq!(sel.kind, ArtifactKind::WindowsZip);
        assert_eq!(sel.artifact.name, "Kaarrot_Windows_x86_64_v2-0-2.zip");
        assert!(sel.signature.name.ends_with(".zip.minisig"));
        assert_eq!(sel.checksums.name, "SHA256SUMS");
    }

    #[test]
    fn selects_windows_aarch64_zip() {
        let r = release_with(&[
            "Kaarrot_Windows_Arm64_v2-0-2.zip",
            "Kaarrot_Windows_Arm64_v2-0-2.zip.minisig",
            "SHA256SUMS",
        ]);
        let sel = select_asset(&r, Platform::WindowsAarch64, PkgFormat::Deb).unwrap();
        assert_eq!(sel.kind, ArtifactKind::WindowsZip);
        assert_eq!(sel.artifact.name, "Kaarrot_Windows_Arm64_v2-0-2.zip");
    }

    #[test]
    fn windows_selection_ignores_pkg_format() {
        let r = release_with(&[
            "Kaarrot_Windows_x86_64_v2-0-2.zip",
            "Kaarrot_Windows_x86_64_v2-0-2.zip.minisig",
            "SHA256SUMS",
        ]);
        for format in [PkgFormat::Deb, PkgFormat::Pacman, PkgFormat::Rpm] {
            let sel = select_asset(&r, Platform::WindowsX86_64, format).unwrap();
            assert_eq!(sel.kind, ArtifactKind::WindowsZip, "format={format:?}");
        }
    }

    #[test]
    fn windows_matcher_requires_a_windows_token_and_the_right_arch() {
        for name in [
            "Kaarrot_v2-0-2.zip",
            "Kaarrot_Source_v2-0-2.zip",
            "Kaarrot_Linux_x86_64_v2-0-2.zip",
            "Kaarrot_Windows_x86_64_v2-0-2.msi",
        ] {
            let r = release_with(&[name, &format!("{name}.minisig"), "SHA256SUMS"]);
            assert_eq!(
                select_asset(&r, Platform::WindowsX86_64, PkgFormat::Deb),
                Err(AssetError::NoArtifactForPlatform(Platform::WindowsX86_64)),
                "should not have matched {name}"
            );
        }

        let x86 = release_with(&[
            "Kaarrot_Windows_x86_64_v2-0-2.zip",
            "Kaarrot_Windows_x86_64_v2-0-2.zip.minisig",
            "SHA256SUMS",
        ]);
        assert_eq!(
            select_asset(&x86, Platform::WindowsAarch64, PkgFormat::Deb),
            Err(AssetError::NoArtifactForPlatform(Platform::WindowsAarch64))
        );
        let arm = release_with(&[
            "Kaarrot_Windows_Arm64_v2-0-2.zip",
            "Kaarrot_Windows_Arm64_v2-0-2.zip.minisig",
            "SHA256SUMS",
        ]);
        assert_eq!(
            select_asset(&arm, Platform::WindowsX86_64, PkgFormat::Deb),
            Err(AssetError::NoArtifactForPlatform(Platform::WindowsX86_64))
        );
    }

    #[test]
    fn windows_zip_is_disjoint_from_every_other_artifact() {
        let all = release_with(&[
            "Kaarrot_Windows_x86_64_v2-0-2.zip",
            "Kaarrot_Windows_x86_64_v2-0-2.zip.minisig",
            "Kaarrot_MacOS_AppleSilicon_v2-0-2.app.tar.gz",
            "Kaarrot_MacOS_AppleSilicon_v2-0-2.app.tar.gz.minisig",
            "Kaarrot_Linux_x86_64_v2-0-2.deb",
            "Kaarrot_Linux_x86_64_v2-0-2.deb.minisig",
            "SHA256SUMS",
        ]);
        for (platform, expected) in [
            (Platform::WindowsX86_64, "Kaarrot_Windows_x86_64_v2-0-2.zip"),
            (
                Platform::MacOsAarch64,
                "Kaarrot_MacOS_AppleSilicon_v2-0-2.app.tar.gz",
            ),
            (Platform::LinuxX86_64, "Kaarrot_Linux_x86_64_v2-0-2.deb"),
        ] {
            let sel = select_asset(&all, platform, PkgFormat::Deb).unwrap();
            assert_eq!(sel.artifact.name, expected, "platform={platform:?}");
        }

        let win_only = release_with(&[
            "Kaarrot_Windows_x86_64_v2-0-2.zip",
            "Kaarrot_Windows_x86_64_v2-0-2.zip.minisig",
            "SHA256SUMS",
        ]);
        for platform in [
            Platform::MacOsAarch64,
            Platform::LinuxX86_64,
            Platform::LinuxAarch64,
        ] {
            assert_eq!(
                select_asset(&win_only, platform, PkgFormat::Deb),
                Err(AssetError::NoArtifactForPlatform(platform))
            );
        }
    }

    #[test]
    fn selects_macos_aarch64_app_tarball() {
        let r = release_with(&[
            "Kaarrot_MacOS_AppleSilicon_v2-0-2.app.tar.gz",
            "Kaarrot_MacOS_AppleSilicon_v2-0-2.app.tar.gz.minisig",
            "Kaarrot_MacOS_AppleSilicon_v2-0-2.dmg",
            "SHA256SUMS",
        ]);
        let sel = select_asset(&r, Platform::MacOsAarch64, PkgFormat::Deb).unwrap();
        assert_eq!(sel.kind, ArtifactKind::AppTarGz);
        assert!(sel.artifact.name.ends_with(".app.tar.gz"));
        assert!(sel.signature.name.ends_with(".app.tar.gz.minisig"));
        assert_eq!(sel.checksums.name, "SHA256SUMS");
    }

    #[test]
    fn macos_selection_ignores_pkg_format() {
        let r = release_with(&[
            "Kaarrot_MacOS_AppleSilicon_v2-0-2.app.tar.gz",
            "Kaarrot_MacOS_AppleSilicon_v2-0-2.app.tar.gz.minisig",
            "SHA256SUMS",
        ]);
        let sel = select_asset(&r, Platform::MacOsAarch64, PkgFormat::Pacman).unwrap();
        assert_eq!(sel.kind, ArtifactKind::AppTarGz);
    }

    #[test]
    fn selects_linux_x86_64_deb() {
        let r = release_with(&[
            "Kaarrot_Linux_x86_64_v2-0-2.deb",
            "Kaarrot_Linux_x86_64_v2-0-2.deb.minisig",
            "SHA256SUMS",
        ]);
        let sel = select_asset(&r, Platform::LinuxX86_64, PkgFormat::Deb).unwrap();
        assert_eq!(sel.kind, ArtifactKind::Deb);
        assert!(sel.artifact.name.ends_with(".deb"));
    }

    #[test]
    fn selects_linux_aarch64_deb() {
        let r = release_with(&[
            "Kaarrot_Linux_Arm64_v2-0-2.deb",
            "Kaarrot_Linux_Arm64_v2-0-2.deb.minisig",
            "SHA256SUMS",
        ]);
        let sel = select_asset(&r, Platform::LinuxAarch64, PkgFormat::Deb).unwrap();
        assert_eq!(sel.kind, ArtifactKind::Deb);
        assert_eq!(sel.artifact.name, "Kaarrot_Linux_Arm64_v2-0-2.deb");
    }

    #[test]
    fn selects_linux_x86_64_pacman() {
        let r = release_with(&[
            "Kaarrot_Linux_x86_64_v2-0-2.pkg.tar.zst",
            "Kaarrot_Linux_x86_64_v2-0-2.pkg.tar.zst.minisig",
            "SHA256SUMS",
        ]);
        let sel = select_asset(&r, Platform::LinuxX86_64, PkgFormat::Pacman).unwrap();
        assert_eq!(sel.kind, ArtifactKind::Pacman);
        assert!(sel.artifact.name.ends_with(".pkg.tar.zst"));
        assert!(sel.signature.name.ends_with(".pkg.tar.zst.minisig"));
    }

    #[test]
    fn selects_linux_x86_64_rpm() {
        let r = release_with(&[
            "Kaarrot_Linux_x86_64_v2-0-2.rpm",
            "Kaarrot_Linux_x86_64_v2-0-2.rpm.minisig",
            "SHA256SUMS",
        ]);
        let sel = select_asset(&r, Platform::LinuxX86_64, PkgFormat::Rpm).unwrap();
        assert_eq!(sel.kind, ArtifactKind::Rpm);
        assert!(sel.artifact.name.ends_with(".rpm"));
        assert!(sel.signature.name.ends_with(".rpm.minisig"));
    }

    #[test]
    fn selects_linux_aarch64_rpm() {
        let r = release_with(&[
            "Kaarrot_Linux_Arm64_v2-0-2.rpm",
            "Kaarrot_Linux_Arm64_v2-0-2.rpm.minisig",
            "SHA256SUMS",
        ]);
        let sel = select_asset(&r, Platform::LinuxAarch64, PkgFormat::Rpm).unwrap();
        assert_eq!(sel.kind, ArtifactKind::Rpm);
        assert_eq!(sel.artifact.name, "Kaarrot_Linux_Arm64_v2-0-2.rpm");
    }

    #[test]
    fn both_artifacts_present_resolves_per_format() {
        let r = release_with(&[
            "Kaarrot_Linux_x86_64_v2-0-2.deb",
            "Kaarrot_Linux_x86_64_v2-0-2.deb.minisig",
            "Kaarrot_Linux_x86_64_v2-0-2.pkg.tar.zst",
            "Kaarrot_Linux_x86_64_v2-0-2.pkg.tar.zst.minisig",
            "Kaarrot_Linux_x86_64_v2-0-2.rpm",
            "Kaarrot_Linux_x86_64_v2-0-2.rpm.minisig",
            "SHA256SUMS",
        ]);
        let deb = select_asset(&r, Platform::LinuxX86_64, PkgFormat::Deb).unwrap();
        assert_eq!(deb.kind, ArtifactKind::Deb);
        assert!(deb.artifact.name.ends_with(".deb"));
        let pac = select_asset(&r, Platform::LinuxX86_64, PkgFormat::Pacman).unwrap();
        assert_eq!(pac.kind, ArtifactKind::Pacman);
        assert!(pac.artifact.name.ends_with(".pkg.tar.zst"));
        let rpm = select_asset(&r, Platform::LinuxX86_64, PkgFormat::Rpm).unwrap();
        assert_eq!(rpm.kind, ArtifactKind::Rpm);
        assert!(rpm.artifact.name.ends_with(".rpm"));
    }

    #[test]
    fn linux_arch_matchers_are_disjoint() {
        let only_x86 = release_with(&[
            "Kaarrot_Linux_x86_64_v2-0-2.deb",
            "Kaarrot_Linux_x86_64_v2-0-2.deb.minisig",
            "SHA256SUMS",
        ]);
        assert_eq!(
            select_asset(&only_x86, Platform::LinuxAarch64, PkgFormat::Deb),
            Err(AssetError::NoArtifactForPlatform(Platform::LinuxAarch64))
        );
        let only_arm = release_with(&[
            "Kaarrot_Linux_Arm64_v2-0-2.deb",
            "Kaarrot_Linux_Arm64_v2-0-2.deb.minisig",
            "SHA256SUMS",
        ]);
        assert_eq!(
            select_asset(&only_arm, Platform::LinuxX86_64, PkgFormat::Deb),
            Err(AssetError::NoArtifactForPlatform(Platform::LinuxX86_64))
        );
    }

    #[test]
    fn pacman_matchers_are_disjoint_from_deb_and_across_arch() {
        let only_deb = release_with(&[
            "Kaarrot_Linux_x86_64_v2-0-2.deb",
            "Kaarrot_Linux_x86_64_v2-0-2.deb.minisig",
            "SHA256SUMS",
        ]);
        assert_eq!(
            select_asset(&only_deb, Platform::LinuxX86_64, PkgFormat::Pacman),
            Err(AssetError::NoArtifactForPlatform(Platform::LinuxX86_64))
        );
        let only_pac = release_with(&[
            "Kaarrot_Linux_x86_64_v2-0-2.pkg.tar.zst",
            "Kaarrot_Linux_x86_64_v2-0-2.pkg.tar.zst.minisig",
            "SHA256SUMS",
        ]);
        assert_eq!(
            select_asset(&only_pac, Platform::LinuxX86_64, PkgFormat::Deb),
            Err(AssetError::NoArtifactForPlatform(Platform::LinuxX86_64))
        );
        let only_arm_pac = release_with(&[
            "Kaarrot_Linux_Arm64_v2-0-2.pkg.tar.zst",
            "Kaarrot_Linux_Arm64_v2-0-2.pkg.tar.zst.minisig",
            "SHA256SUMS",
        ]);
        assert_eq!(
            select_asset(&only_arm_pac, Platform::LinuxX86_64, PkgFormat::Pacman),
            Err(AssetError::NoArtifactForPlatform(Platform::LinuxX86_64))
        );
    }

    #[test]
    fn rpm_matchers_are_disjoint_from_deb_pacman_and_across_arch() {
        let only_rpm = release_with(&[
            "Kaarrot_Linux_x86_64_v2-0-2.rpm",
            "Kaarrot_Linux_x86_64_v2-0-2.rpm.minisig",
            "SHA256SUMS",
        ]);
        assert_eq!(
            select_asset(&only_rpm, Platform::LinuxX86_64, PkgFormat::Deb),
            Err(AssetError::NoArtifactForPlatform(Platform::LinuxX86_64))
        );
        assert_eq!(
            select_asset(&only_rpm, Platform::LinuxX86_64, PkgFormat::Pacman),
            Err(AssetError::NoArtifactForPlatform(Platform::LinuxX86_64))
        );
        let only_deb = release_with(&[
            "Kaarrot_Linux_x86_64_v2-0-2.deb",
            "Kaarrot_Linux_x86_64_v2-0-2.deb.minisig",
            "SHA256SUMS",
        ]);
        assert_eq!(
            select_asset(&only_deb, Platform::LinuxX86_64, PkgFormat::Rpm),
            Err(AssetError::NoArtifactForPlatform(Platform::LinuxX86_64))
        );
        assert_eq!(
            select_asset(&only_rpm, Platform::LinuxAarch64, PkgFormat::Rpm),
            Err(AssetError::NoArtifactForPlatform(Platform::LinuxAarch64))
        );
    }

    #[test]
    fn intel_macos_has_no_artifact() {
        let r = release_with(&["Kaarrot_MacOS_AppleSilicon_v2-0-2.app.tar.gz", "SHA256SUMS"]);
        assert_eq!(
            select_asset(&r, Platform::MacOsX86_64, PkgFormat::Deb),
            Err(AssetError::NoArtifactForPlatform(Platform::MacOsX86_64))
        );
    }

    #[test]
    fn missing_signature_is_an_error() {
        let r = release_with(&["Kaarrot_Linux_x86_64_v2-0-2.deb", "SHA256SUMS"]);
        assert!(matches!(
            select_asset(&r, Platform::LinuxX86_64, PkgFormat::Deb),
            Err(AssetError::MissingSignature(_))
        ));
    }

    #[test]
    fn signature_extension_selection() {
        struct Case {
            artifact: &'static str,
            platform: Platform,
            format: PkgFormat,
        }
        let cases = [
            Case {
                artifact: "Kaarrot_Windows_x86_64_v2-0-2.zip",
                platform: Platform::WindowsX86_64,
                format: PkgFormat::Deb,
            },
            Case {
                artifact: "Kaarrot_MacOS_AppleSilicon_v2-0-2.app.tar.gz",
                platform: Platform::MacOsAarch64,
                format: PkgFormat::Deb,
            },
            Case {
                artifact: "Kaarrot_Linux_x86_64_v2-0-2.deb",
                platform: Platform::LinuxX86_64,
                format: PkgFormat::Deb,
            },
            Case {
                artifact: "Kaarrot_Linux_x86_64_v2-0-2.pkg.tar.zst",
                platform: Platform::LinuxX86_64,
                format: PkgFormat::Pacman,
            },
            Case {
                artifact: "Kaarrot_Linux_x86_64_v2-0-2.rpm",
                platform: Platform::LinuxX86_64,
                format: PkgFormat::Rpm,
            },
        ];
        for c in cases {
            let minisig = format!("{}.minisig", c.artifact);
            let sig = format!("{}.sig", c.artifact);

            let minisig_only = release_with(&[c.artifact, &minisig, "SHA256SUMS"]);
            let sel = select_asset(&minisig_only, c.platform, c.format).unwrap();
            assert_eq!(sel.signature.name, minisig, "minisig-only: {}", c.artifact);

            let sig_only = release_with(&[c.artifact, &sig, "SHA256SUMS"]);
            let sel = select_asset(&sig_only, c.platform, c.format).unwrap();
            assert_eq!(
                sel.signature.name, sig,
                "legacy sig fallback: {}",
                c.artifact
            );

            let both = release_with(&[c.artifact, &sig, &minisig, "SHA256SUMS"]);
            let sel = select_asset(&both, c.platform, c.format).unwrap();
            assert_eq!(
                sel.signature.name, minisig,
                "both prefers minisig: {}",
                c.artifact
            );

            let neither = release_with(&[c.artifact, "SHA256SUMS"]);
            assert_eq!(
                select_asset(&neither, c.platform, c.format),
                Err(AssetError::MissingSignature(c.artifact.to_string())),
                "neither present: {}",
                c.artifact
            );
        }
    }

    #[test]
    fn foreign_minisig_does_not_satisfy() {
        let r = release_with(&[
            "Kaarrot_Linux_x86_64_v2-0-2.deb",
            "Kaarrot_Linux_Arm64_v2-0-2.deb.minisig",
            "SHA256SUMS",
        ]);
        assert_eq!(
            select_asset(&r, Platform::LinuxX86_64, PkgFormat::Deb),
            Err(AssetError::MissingSignature(
                "Kaarrot_Linux_x86_64_v2-0-2.deb".to_string()
            ))
        );
    }

    #[test]
    fn missing_checksums_is_an_error() {
        let r = release_with(&[
            "Kaarrot_Linux_x86_64_v2-0-2.deb",
            "Kaarrot_Linux_x86_64_v2-0-2.deb.minisig",
        ]);
        assert_eq!(
            select_asset(&r, Platform::LinuxX86_64, PkgFormat::Deb),
            Err(AssetError::MissingChecksums)
        );
    }

    #[test]
    fn sha256_round_trip_and_manifest_lookup() {
        let data = b"hello kaarrot";
        let hexsum = sha256_hex(data);
        let sums = format!("{hexsum}  Kaarrot_Linux_x86_64_v2-0-2.deb\nffff  other\n");
        verify_sha256(data, &sums, "Kaarrot_Linux_x86_64_v2-0-2.deb").unwrap();
        assert_eq!(
            verify_sha256(b"tampered", &sums, "Kaarrot_Linux_x86_64_v2-0-2.deb"),
            Err(VerifyError::ChecksumMismatch)
        );
        assert_eq!(
            verify_sha256(data, &sums, "absent.deb"),
            Err(VerifyError::ChecksumMissing)
        );
    }

    #[test]
    fn sha256_manifest_tolerates_star_and_dot_slash() {
        let data = b"x";
        let h = sha256_hex(data);
        assert_eq!(
            sha256_for(&format!("{h} *./name"), "name"),
            Some(h.as_str())
        );
    }

    #[test]
    fn minisign_verifies_good_signature() {
        verify_minisign(FIXTURE_PUBKEY, FIXTURE_SIG, b"test").unwrap();
    }

    #[test]
    fn minisign_rejects_tampered_data() {
        assert_eq!(
            verify_minisign(FIXTURE_PUBKEY, FIXTURE_SIG, b"tampered"),
            Err(VerifyError::SignatureMismatch)
        );
    }

    #[test]
    fn minisign_rejects_wrong_key() {
        let other = "RWSd1IZw0v2bQ0i4i6kTQ7jHj1xFkfHb9G0Vn8u0kHkP9wXxJ8qXJ0kZ";
        let err = verify_minisign(other, FIXTURE_SIG, b"test").unwrap_err();
        assert!(matches!(
            err,
            VerifyError::BadPublicKey | VerifyError::SignatureMismatch
        ));
    }

    #[test]
    fn minisign_rejects_malformed_signature() {
        assert_eq!(
            verify_minisign(FIXTURE_PUBKEY, "not a signature", b"test"),
            Err(VerifyError::BadSignature)
        );
    }

    #[test]
    fn current_platform_is_known_on_dev_hosts() {
        let p = Platform::current();
        #[cfg(any(
            all(target_os = "windows", target_arch = "x86_64"),
            all(target_os = "windows", target_arch = "aarch64"),
            all(target_os = "macos", target_arch = "aarch64"),
            all(target_os = "linux", target_arch = "x86_64"),
            all(target_os = "linux", target_arch = "aarch64"),
        ))]
        assert_ne!(p, Platform::Unsupported);
        let _ = p;
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_resolves_to_a_platform_with_an_artifact() {
        let p = Platform::current();
        assert!(
            matches!(p, Platform::WindowsX86_64 | Platform::WindowsAarch64),
            "got {p:?}"
        );
        let r = release_with(&[
            "Kaarrot_Windows_x86_64_v2-0-2.zip",
            "Kaarrot_Windows_x86_64_v2-0-2.zip.minisig",
            "Kaarrot_Windows_Arm64_v2-0-2.zip",
            "Kaarrot_Windows_Arm64_v2-0-2.zip.minisig",
            "SHA256SUMS",
        ]);
        let sel = select_asset(&r, p, PkgFormat::current()).unwrap();
        assert_eq!(sel.kind, ArtifactKind::WindowsZip);
    }

    #[test]
    fn update_key_is_still_the_inherited_placeholder() {
        assert!(
            update_key_is_placeholder(),
            "UPDATE_PUBLIC_KEY changed — if that is Kaarrot's own key, delete this \
             test and re-read the applier's refusal gate; if it is someone else's, \
             revert it"
        );
    }
}

#[cfg(test)]
mod release_key_tests {
    use super::{update_key_is_placeholder, UPDATE_PUBLIC_KEY};

    #[test]
    fn the_key_comes_from_the_release_build_when_it_sets_one() {
        match option_env!("KAARROT_UPDATE_PUBLIC_KEY") {
            Some(key) => {
                assert_eq!(UPDATE_PUBLIC_KEY, key);
                assert!(!update_key_is_placeholder());
                assert!(
                    minisign_verify::PublicKey::from_base64(key).is_ok(),
                    "KAARROT_UPDATE_PUBLIC_KEY is not a minisign public key — set it to \
                     the key line of the .pub file, without the comment line"
                );
            }
            None => assert!(update_key_is_placeholder()),
        }
    }
}
