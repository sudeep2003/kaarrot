use std::path::{Path, PathBuf};

use crate::osal::PlatformError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CaFingerprint([u8; 32]);

impl CaFingerprint {
    #[must_use]
    pub const fn new(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    #[must_use]
    pub fn to_hex(&self) -> String {
        hex::encode(self.0)
    }

    #[must_use]
    pub fn from_der(der: &[u8]) -> Self {
        Self(crate::osal::pure::pem_match::sha256(der))
    }

    #[must_use]
    pub fn from_pem(pem_text: &str) -> Option<Self> {
        crate::osal::pure::pem_match::fingerprint_of_first_cert_in_pem(pem_text).map(Self)
    }

    pub fn from_hex(s: &str) -> Result<Self, FingerprintParseError> {
        if s.len() != 64
            || s.chars()
                .any(|c| !c.is_ascii_hexdigit() || c.is_ascii_uppercase())
        {
            return Err(FingerprintParseError);
        }
        let bytes = hex::decode(s).map_err(|_| FingerprintParseError)?;
        let arr: [u8; 32] = bytes.try_into().map_err(|_| FingerprintParseError)?;
        Ok(Self(arr))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("invalid CA fingerprint: expected 64 lowercase hex characters")]
pub struct FingerprintParseError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NssOutcome {
    pub profiles_attempted: usize,
    pub profiles_succeeded: usize,
    pub failures: Vec<(PathBuf, NssFailure)>,
    pub certutil_missing: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NssFailure {
    CertutilMissing,
    CertutilExit(i32),
    DbMissing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserCaTrust {
    Trusted,
    Untrusted,
    ToolMissing,
}

pub trait TrustStore {
    fn install_system(&self, ca_pem: &str, fp: &CaFingerprint) -> Result<(), PlatformError>;

    fn uninstall_system(&self, fp: &CaFingerprint) -> Result<(), PlatformError>;

    fn is_present_system(&self, fp: &CaFingerprint) -> Result<bool, PlatformError>;

    fn is_trusted(&self, ca_path: &Path, fp: &CaFingerprint) -> Result<bool, PlatformError> {
        let _ = (ca_path, fp);
        Err(PlatformError::Unsupported {
            operation: crate::osal::error::ops::IS_TRUSTED,
        })
    }

    fn install_firefox_nss(&self, ca_path: &Path) -> Result<NssOutcome, PlatformError>;

    fn uninstall_firefox_nss(&self) -> Result<NssOutcome, PlatformError>;

    fn browser_ca_trust(&self, fp: &CaFingerprint) -> Result<BrowserCaTrust, PlatformError> {
        let _ = fp;
        Err(PlatformError::Unsupported {
            operation: crate::osal::error::ops::BROWSER_CA_TRUST,
        })
    }

    fn system_root_bundle(&self) -> Result<Option<String>, PlatformError>;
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

    #[test]
    fn fingerprint_hex_is_64_lowercase_chars() {
        let fp = CaFingerprint::new([0xAB; 32]);
        let hex = fp.to_hex();
        assert_eq!(hex.len(), 64);
        assert!(hex.chars().all(|c| c.is_ascii_hexdigit()));
        assert!(hex.chars().all(|c| !c.is_ascii_uppercase()));
        assert_eq!(hex, "ab".repeat(32));
    }

    #[test]
    fn fingerprint_as_bytes_borrow_matches_input() {
        let bytes = [7u8; 32];
        let fp = CaFingerprint::new(bytes);
        assert_eq!(fp.as_bytes(), &bytes);
    }

    #[test]
    fn fingerprint_from_hex_round_trips_to_hex() {
        let fp = CaFingerprint::new([0xAB; 32]);
        assert_eq!(CaFingerprint::from_hex(&fp.to_hex()).unwrap(), fp);
    }

    #[test]
    fn from_der_matches_sha256_and_from_pem_round_trips() {
        let der = b"\x30\x82\x01\x0a fake-der-body for fingerprint test";
        let direct = CaFingerprint::from_der(der);
        assert_eq!(direct.as_bytes(), &crate::osal::pure::pem_match::sha256(der));
        let pem = crate::osal::pure::pem_match::der_to_pem(der);
        assert_eq!(CaFingerprint::from_pem(&pem), Some(direct));
    }

    #[test]
    fn from_pem_returns_none_without_certificate_block() {
        assert_eq!(CaFingerprint::from_pem("not a pem"), None);
    }

    #[test]
    fn fingerprint_from_hex_rejects_malformed() {
        assert!(CaFingerprint::from_hex("ab").is_err());
        assert!(CaFingerprint::from_hex(&"ab".repeat(33)).is_err());
        assert!(CaFingerprint::from_hex(&"AB".repeat(32)).is_err());
        assert!(CaFingerprint::from_hex(&"zz".repeat(32)).is_err());
    }

    #[test]
    fn nss_outcome_default_construction() {
        let o = NssOutcome {
            profiles_attempted: 0,
            profiles_succeeded: 0,
            failures: vec![],
            certutil_missing: false,
        };
        assert_eq!(o.profiles_attempted, 0);
    }

    #[test]
    fn nss_failure_variants() {
        let _ = NssFailure::CertutilMissing;
        let _ = NssFailure::CertutilExit(2);
        let _ = NssFailure::DbMissing;
    }
}
