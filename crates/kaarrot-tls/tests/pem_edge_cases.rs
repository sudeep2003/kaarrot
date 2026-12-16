#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use common::standard_validity;
use kaarrot_tls::{CertAuthority, ParseErrorReason, TlsError};

#[test]
fn multi_block_pem_first_block_wins() {
    let ca = CertAuthority::generate("Kaarrot Local CA", standard_validity()).unwrap();
    let leaf = ca
        .issue_leaf(&["foo.test".to_string()], standard_validity())
        .unwrap();
    let chain = leaf.chain_pem(ca.cert_pem());
    let err = CertAuthority::from_pem(&chain, ca.key_pem()).unwrap_err();
    assert!(matches!(
        err,
        TlsError::Parse {
            reason: ParseErrorReason::KeyDoesNotMatchCertificate
        }
    ));
}

#[test]
fn pem_with_encrypted_body_rejected() {
    const ENCRYPTED_PEM: &str = "\
-----BEGIN PRIVATE KEY-----
bm90IGEga2V5OiBhIHNhbXBsZSBibG9jayB0aGUgY2VydGlmaWNhdGUgbG9hZGVy
IG11c3QgcmVmdXNlISE=
-----END PRIVATE KEY-----
";
    let ca = CertAuthority::generate("CA", standard_validity()).unwrap();
    let err = CertAuthority::from_pem(ca.cert_pem(), ENCRYPTED_PEM).unwrap_err();
    assert!(matches!(
        err,
        TlsError::Parse {
            reason: ParseErrorReason::InvalidPrivateKeyPem
        }
    ));
}

#[test]
fn pem_with_whitespace_in_label_rejected() {
    const BAD: &str = "\
-----BEGIN CERTIFICATE -----
MIIBgTCC ...
-----END CERTIFICATE -----
";
    let ca = CertAuthority::generate("CA", standard_validity()).unwrap();
    let err = CertAuthority::from_pem(BAD, ca.key_pem()).unwrap_err();
    assert!(matches!(
        err,
        TlsError::Parse {
            reason: ParseErrorReason::InvalidCertificatePem
        }
    ));
}

#[test]
fn well_formed_certificate_block_with_non_x509_body_rejected() {
    const NON_X509_CERT: &str = "\
-----BEGIN CERTIFICATE-----
AAECAwQFBgcICQ==
-----END CERTIFICATE-----
";
    let ca = CertAuthority::generate("CA", standard_validity()).unwrap();
    let err = CertAuthority::from_pem(NON_X509_CERT, ca.key_pem()).unwrap_err();
    assert!(matches!(
        err,
        TlsError::Parse {
            reason: ParseErrorReason::InvalidCertificateDer {
                detail: "x509_parser_parse_failed"
            }
        }
    ));
}

#[test]
fn trailing_newline_or_not_both_load() {
    let ca = CertAuthority::generate("Kaarrot Local CA", standard_validity()).unwrap();
    let with_nl = ca.cert_pem().to_owned();
    let stripped = with_nl.trim_end_matches('\n').to_owned();
    CertAuthority::from_pem(&with_nl, ca.key_pem()).unwrap();
    CertAuthority::from_pem(&stripped, ca.key_pem()).unwrap();
}
