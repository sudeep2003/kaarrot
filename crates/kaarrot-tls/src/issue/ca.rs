use std::fmt;

use rcgen::{CertificateParams, KeyPair, PublicKeyData};
use rustls_pki_types::CertificateDer;
use sha2::{Digest, Sha256};

use super::error::{rcgen_detail, GenerateErrorReason, ParseErrorReason, TlsError};
use super::leaf::LeafCert;
use super::params;
use super::validity::Validity;

fn key_alg() -> &'static rcgen::SignatureAlgorithm {
    &rcgen::PKCS_ECDSA_P256_SHA256
}

#[non_exhaustive]
pub struct CertAuthority {
    cert_pem: String,
    cert_der: Vec<u8>,
    key_pem: String,
    key_pair: KeyPair,
}

impl CertAuthority {
    pub fn generate(common_name: &str, validity: Validity) -> Result<Self, TlsError> {
        let params = params::ca_params(common_name, validity)?;

        let key_pair = KeyPair::generate_for(key_alg()).map_err(|e| TlsError::Generate {
            reason: GenerateErrorReason::KeyGenerationFailed {
                detail: rcgen_detail(&e),
            },
        })?;

        let cert = params
            .self_signed(&key_pair)
            .map_err(|e| TlsError::Generate {
                reason: GenerateErrorReason::SelfSignFailed {
                    detail: rcgen_detail(&e),
                },
            })?;

        let cert_pem = cert.pem();
        let cert_der = cert.der().to_vec();
        let key_pem = key_pair.serialize_pem();

        Ok(Self {
            cert_pem,
            cert_der,
            key_pem,
            key_pair,
        })
    }

    pub fn from_pem(cert_pem: &str, key_pem: &str) -> Result<Self, TlsError> {
        let cert_block = pem::parse(cert_pem).map_err(|_| TlsError::Parse {
            reason: ParseErrorReason::InvalidCertificatePem,
        })?;
        if cert_block.tag() != "CERTIFICATE" {
            return Err(TlsError::Parse {
                reason: ParseErrorReason::InvalidCertificatePem,
            });
        }
        let cert_der = cert_block.contents().to_vec();

        let key_block = pem::parse(key_pem).map_err(|_| TlsError::Parse {
            reason: ParseErrorReason::InvalidPrivateKeyPem,
        })?;
        if key_block.tag() != "PRIVATE KEY" {
            return Err(TlsError::Parse {
                reason: ParseErrorReason::InvalidPrivateKeyPem,
            });
        }

        let key_pair = KeyPair::from_pem(key_pem).map_err(|_| TlsError::Parse {
            reason: ParseErrorReason::InvalidPrivateKeyPem,
        })?;

        let cert_der_typed = CertificateDer::from(cert_der.as_slice());
        let (_, parsed_cert) =
            x509_parser::parse_x509_certificate(&cert_der).map_err(|_| TlsError::Parse {
                reason: ParseErrorReason::InvalidCertificateDer {
                    detail: "x509_parser_parse_failed",
                },
            })?;
        let cert_spki_der = parsed_cert.tbs_certificate.subject_pki.raw;
        let key_spki_der = key_pair.public_key_der();
        if cert_spki_der != key_spki_der.as_slice() {
            return Err(TlsError::Parse {
                reason: ParseErrorReason::KeyDoesNotMatchCertificate,
            });
        }

        CertificateParams::from_ca_cert_der(&cert_der_typed).map_err(|e| TlsError::Parse {
            reason: ParseErrorReason::InvalidCertificateDer {
                detail: rcgen_detail(&e),
            },
        })?;

        Ok(Self {
            cert_pem: cert_pem.to_owned(),
            cert_der,
            key_pem: key_pem.to_owned(),
            key_pair,
        })
    }

    #[must_use]
    pub fn cert_pem(&self) -> &str {
        &self.cert_pem
    }

    #[must_use]
    pub fn key_pem(&self) -> &str {
        &self.key_pem
    }

    #[must_use]
    pub fn cert_der(&self) -> &[u8] {
        &self.cert_der
    }

    #[must_use]
    pub fn fingerprint_sha256(&self) -> [u8; 32] {
        sha256_der(&self.cert_der)
    }

    pub fn issue_leaf(&self, names: &[String], validity: Validity) -> Result<LeafCert, TlsError> {
        let leaf_params = params::leaf_params(names, validity)?;

        let cert_der_typed = CertificateDer::from(self.cert_der.as_slice());
        let issuer_params =
            CertificateParams::from_ca_cert_der(&cert_der_typed).map_err(|e| TlsError::Parse {
                reason: ParseErrorReason::InvalidCertificateDer {
                    detail: rcgen_detail(&e),
                },
            })?;
        let issuer_cert =
            issuer_params
                .self_signed(&self.key_pair)
                .map_err(|e| TlsError::Generate {
                    reason: GenerateErrorReason::SelfSignFailed {
                        detail: rcgen_detail(&e),
                    },
                })?;

        let leaf_key = KeyPair::generate_for(key_alg()).map_err(|e| TlsError::Generate {
            reason: GenerateErrorReason::KeyGenerationFailed {
                detail: rcgen_detail(&e),
            },
        })?;

        let leaf_cert = leaf_params
            .signed_by(&PublicKeyHandle(&leaf_key), &issuer_cert, &self.key_pair)
            .map_err(|e| TlsError::Generate {
                reason: GenerateErrorReason::SignByCaFailed {
                    detail: rcgen_detail(&e),
                },
            })?;

        Ok(LeafCert::new(leaf_cert.pem(), leaf_key.serialize_pem()))
    }
}

struct PublicKeyHandle<'a>(&'a KeyPair);

impl PublicKeyData for PublicKeyHandle<'_> {
    fn der_bytes(&self) -> &[u8] {
        self.0.der_bytes()
    }
    fn algorithm(&self) -> &'static rcgen::SignatureAlgorithm {
        self.0.algorithm()
    }
}

impl fmt::Debug for CertAuthority {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut hex = String::with_capacity(64);
        for b in self.fingerprint_sha256() {
            use std::fmt::Write as _;
            let _ = write!(&mut hex, "{b:02x}");
        }
        f.debug_struct("CertAuthority")
            .field("fingerprint_sha256", &hex)
            .field("key", &"(elided)")
            .finish()
    }
}

fn sha256_der(der: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(der);
    hasher.finalize().into()
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use time::{Date, Month, Time};

    use super::*;

    fn v() -> Validity {
        let nb = Date::from_calendar_date(2026, Month::January, 1)
            .unwrap()
            .with_time(Time::from_hms(0, 0, 0).unwrap())
            .assume_utc();
        let na = Date::from_calendar_date(2027, Month::January, 1)
            .unwrap()
            .with_time(Time::from_hms(0, 0, 0).unwrap())
            .assume_utc();
        Validity::new(nb, na).unwrap()
    }

    #[test]
    fn generate_then_pem_roundtrip() {
        let ca = CertAuthority::generate("Kaarrot Local CA", v()).unwrap();
        let cert_pem = ca.cert_pem().to_owned();
        let key_pem = ca.key_pem().to_owned();
        let reloaded = CertAuthority::from_pem(&cert_pem, &key_pem).unwrap();
        assert_eq!(reloaded.cert_pem(), cert_pem);
        assert_eq!(reloaded.key_pem(), key_pem);
    }

    #[test]
    fn fingerprint_stable_across_from_pem() {
        let ca = CertAuthority::generate("Kaarrot Local CA", v()).unwrap();
        let fp = ca.fingerprint_sha256();
        let reloaded = CertAuthority::from_pem(ca.cert_pem(), ca.key_pem()).unwrap();
        assert_eq!(reloaded.fingerprint_sha256(), fp);
    }

    #[test]
    fn from_pem_rejects_mismatched_key_and_cert() {
        let a = CertAuthority::generate("CA A", v()).unwrap();
        let b = CertAuthority::generate("CA B", v()).unwrap();
        let err = CertAuthority::from_pem(a.cert_pem(), b.key_pem()).unwrap_err();
        match err {
            TlsError::Parse { reason } => {
                assert_eq!(reason, ParseErrorReason::KeyDoesNotMatchCertificate);
            }
            other => panic!("expected KeyDoesNotMatchCertificate, got {other:?}"),
        }
    }

    #[test]
    fn from_pem_rejects_garbage_cert_pem() {
        let ca = CertAuthority::generate("CA", v()).unwrap();
        let err = CertAuthority::from_pem("not pem at all", ca.key_pem()).unwrap_err();
        match err {
            TlsError::Parse { reason } => {
                assert_eq!(reason, ParseErrorReason::InvalidCertificatePem);
            }
            other => panic!("expected InvalidCertificatePem, got {other:?}"),
        }
    }

    #[test]
    fn from_pem_rejects_garbage_key_pem() {
        let ca = CertAuthority::generate("CA", v()).unwrap();
        let err = CertAuthority::from_pem(ca.cert_pem(), "not pem at all").unwrap_err();
        match err {
            TlsError::Parse { reason } => {
                assert_eq!(reason, ParseErrorReason::InvalidPrivateKeyPem);
            }
            other => panic!("expected InvalidPrivateKeyPem, got {other:?}"),
        }
    }

    #[test]
    fn debug_redacts_key_material() {
        let ca = CertAuthority::generate("CA", v()).unwrap();
        let dbg = format!("{ca:?}");
        assert!(
            !dbg.contains("PRIVATE KEY"),
            "Debug leaks PEM header: {dbg}"
        );
        assert!(!dbg.contains("BEGIN"), "Debug leaks PEM header: {dbg}");
        assert!(
            !dbg.contains(ca.key_pem()),
            "Debug leaks the full key PEM: {dbg}"
        );
        let key_pem = ca.key_pem();
        let body: String = key_pem
            .lines()
            .filter(|l| !l.starts_with("-----"))
            .collect();
        assert!(!body.is_empty());
        assert!(!dbg.contains(&body), "Debug leaks the base64 body: {dbg}");
    }

    #[test]
    fn assert_send_sync_cert_authority() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<CertAuthority>();
    }
}
