use std::fmt;

use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum TlsError {
    #[error("could not generate certificate material: {reason}")]
    Generate {
        reason: GenerateErrorReason,
    },

    #[error("could not parse certificate material: {reason}")]
    Parse {
        reason: ParseErrorReason,
    },

    #[error("invalid validity window: {reason}")]
    Validity {
        reason: ValidityErrorReason,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum GenerateErrorReason {
    EmptyCommonName,
    CommonNameTooLong {
        max: usize,
    },
    EmptyNameSet,
    InvalidDnsName {
        index: usize,
    },
    KeyGenerationFailed {
        detail: &'static str,
    },
    SelfSignFailed {
        detail: &'static str,
    },
    SignByCaFailed {
        detail: &'static str,
    },
}

impl fmt::Display for GenerateErrorReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyCommonName => f.write_str("common name must not be empty"),
            Self::CommonNameTooLong { max } => write!(f, "common name exceeds {max} bytes"),
            Self::EmptyNameSet => f.write_str("name set must not be empty"),
            Self::InvalidDnsName { index } => {
                write!(f, "name at index {index} is not a valid IA5 DNS name")
            }
            Self::KeyGenerationFailed { detail } => write!(f, "key generation failed: {detail}"),
            Self::SelfSignFailed { detail } => write!(f, "self-signing failed: {detail}"),
            Self::SignByCaFailed { detail } => write!(f, "signing leaf with CA failed: {detail}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ParseErrorReason {
    InvalidCertificatePem,
    InvalidCertificateDer {
        detail: &'static str,
    },
    InvalidPrivateKeyPem,
    KeyDoesNotMatchCertificate,
}

impl fmt::Display for ParseErrorReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidCertificatePem => {
                f.write_str("certificate PEM is malformed or has the wrong tag")
            }
            Self::InvalidCertificateDer { detail } => {
                write!(f, "certificate DER could not be parsed by rcgen: {detail}")
            }
            Self::InvalidPrivateKeyPem => {
                f.write_str("private-key PEM is malformed or has the wrong tag")
            }
            Self::KeyDoesNotMatchCertificate => {
                f.write_str("key pair's public key does not match the certificate's SPKI")
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ValidityErrorReason {
    NotBeforeAfterNotAfter,
    YearAbove9998,
}

impl fmt::Display for ValidityErrorReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotBeforeAfterNotAfter => f.write_str("not_before must not exceed not_after"),
            Self::YearAbove9998 => f.write_str("year must not exceed 9998"),
        }
    }
}

pub(crate) fn rcgen_detail(err: &rcgen::Error) -> &'static str {
    match err {
        rcgen::Error::CouldNotParseCertificate => "CouldNotParseCertificate",
        rcgen::Error::CouldNotParseCertificationRequest => "CouldNotParseCertificationRequest",
        rcgen::Error::CouldNotParseKeyPair => "CouldNotParseKeyPair",
        rcgen::Error::InvalidNameType => "InvalidNameType",
        rcgen::Error::InvalidAsn1String(_) => "InvalidAsn1String",
        rcgen::Error::InvalidIpAddressOctetLength(_) => "InvalidIpAddressOctetLength",
        rcgen::Error::KeyGenerationUnavailable => "KeyGenerationUnavailable",
        rcgen::Error::UnsupportedExtension => "UnsupportedExtension",
        rcgen::Error::UnsupportedSignatureAlgorithm => "UnsupportedSignatureAlgorithm",
        rcgen::Error::RingUnspecified => "RingUnspecified",
        rcgen::Error::RingKeyRejected(_) => "RingKeyRejected",
        rcgen::Error::Time => "Time",
        rcgen::Error::PemError(_) => "PemError",
        rcgen::Error::RemoteKeyError => "RemoteKeyError",
        rcgen::Error::UnsupportedInCsr => "UnsupportedInCsr",
        rcgen::Error::InvalidCrlNextUpdate => "InvalidCrlNextUpdate",
        rcgen::Error::IssuerNotCrlSigner => "IssuerNotCrlSigner",
        rcgen::Error::X509(_) => "X509",
        _ => "Unknown",
    }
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
    fn display_generate_each_variant_non_empty() {
        for r in [
            GenerateErrorReason::EmptyCommonName,
            GenerateErrorReason::CommonNameTooLong { max: 64 },
            GenerateErrorReason::EmptyNameSet,
            GenerateErrorReason::InvalidDnsName { index: 0 },
            GenerateErrorReason::KeyGenerationFailed { detail: "X" },
            GenerateErrorReason::SelfSignFailed { detail: "X" },
            GenerateErrorReason::SignByCaFailed { detail: "X" },
        ] {
            assert!(!r.to_string().is_empty());
            let _ = format!("{r:?}");
        }
    }

    #[test]
    fn display_parse_each_variant_non_empty() {
        for r in [
            ParseErrorReason::InvalidCertificatePem,
            ParseErrorReason::InvalidCertificateDer { detail: "X" },
            ParseErrorReason::InvalidPrivateKeyPem,
            ParseErrorReason::KeyDoesNotMatchCertificate,
        ] {
            assert!(!r.to_string().is_empty());
            let _ = format!("{r:?}");
        }
    }

    #[test]
    fn display_validity_each_variant_non_empty() {
        for r in [
            ValidityErrorReason::NotBeforeAfterNotAfter,
            ValidityErrorReason::YearAbove9998,
        ] {
            assert!(!r.to_string().is_empty());
            let _ = format!("{r:?}");
        }
    }

    #[test]
    fn display_tls_error_carries_reason() {
        let g = TlsError::Generate {
            reason: GenerateErrorReason::EmptyCommonName,
        };
        let p = TlsError::Parse {
            reason: ParseErrorReason::InvalidCertificatePem,
        };
        let v = TlsError::Validity {
            reason: ValidityErrorReason::NotBeforeAfterNotAfter,
        };
        assert!(g.to_string().contains("common name"));
        assert!(p.to_string().contains("malformed"));
        assert!(v.to_string().contains("not_before"));
    }

    #[test]
    fn tls_error_is_clone_partial_eq_eq() {
        fn assert_traits<T: Clone + PartialEq + Eq + Send + Sync>() {}
        assert_traits::<TlsError>();
    }

    #[test]
    fn reason_enums_are_copy_eq() {
        fn assert_traits<T: Copy + PartialEq + Eq + Send + Sync>() {}
        assert_traits::<GenerateErrorReason>();
        assert_traits::<ParseErrorReason>();
        assert_traits::<ValidityErrorReason>();
    }

    #[test]
    fn construct_every_tls_error_variant() {
        let _ = TlsError::Generate {
            reason: GenerateErrorReason::EmptyCommonName,
        };
        let _ = TlsError::Parse {
            reason: ParseErrorReason::InvalidCertificatePem,
        };
        let _ = TlsError::Validity {
            reason: ValidityErrorReason::NotBeforeAfterNotAfter,
        };

        for _ in [
            GenerateErrorReason::EmptyCommonName,
            GenerateErrorReason::CommonNameTooLong { max: 64 },
            GenerateErrorReason::EmptyNameSet,
            GenerateErrorReason::InvalidDnsName { index: 0 },
            GenerateErrorReason::KeyGenerationFailed { detail: "X" },
            GenerateErrorReason::SelfSignFailed { detail: "X" },
            GenerateErrorReason::SignByCaFailed { detail: "X" },
        ] {}

        for _ in [
            ParseErrorReason::InvalidCertificatePem,
            ParseErrorReason::InvalidCertificateDer { detail: "X" },
            ParseErrorReason::InvalidPrivateKeyPem,
            ParseErrorReason::KeyDoesNotMatchCertificate,
        ] {}

        for _ in [
            ValidityErrorReason::NotBeforeAfterNotAfter,
            ValidityErrorReason::YearAbove9998,
        ] {}
    }

    #[test]
    fn rcgen_error_detail_table_is_current() {
        use rcgen::{Error::*, InvalidAsn1String};

        let cases: &[rcgen::Error] = &[
            CouldNotParseCertificate,
            CouldNotParseCertificationRequest,
            CouldNotParseKeyPair,
            InvalidNameType,
            InvalidAsn1String(InvalidAsn1String::Ia5String(String::new())),
            InvalidIpAddressOctetLength(0),
            KeyGenerationUnavailable,
            UnsupportedExtension,
            UnsupportedSignatureAlgorithm,
            RingUnspecified,
            RingKeyRejected(String::new()),
            Time,
            PemError(String::new()),
            RemoteKeyError,
            UnsupportedInCsr,
            InvalidCrlNextUpdate,
            IssuerNotCrlSigner,
            X509(String::new()),
        ];

        for err in cases {
            let detail = rcgen_detail(err);
            assert_ne!(
                detail, "Unknown",
                "rcgen variant {err:?} fell through to Unknown — update rcgen_detail and this test"
            );
            assert!(!detail.is_empty());
        }
    }
}
