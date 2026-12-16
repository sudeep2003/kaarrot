#![forbid(unsafe_code)]

mod bundle;
pub mod cert_identity;
mod ca;
mod error;
mod leaf;
mod params;
mod validity;

pub use bundle::compose_ca_bundle;
pub use cert_identity::subject_common_name;
pub use ca::CertAuthority;
pub use error::{GenerateErrorReason, ParseErrorReason, TlsError, ValidityErrorReason};
pub use leaf::LeafCert;
pub use validity::Validity;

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
    fn re_exports_compile() {
        fn _names_resolve() {
            let _: Option<CertAuthority> = None;
            let _: Option<LeafCert> = None;
            let _: Option<Validity> = None;
            let _: Option<TlsError> = None;
            let _: Option<GenerateErrorReason> = None;
            let _: Option<ParseErrorReason> = None;
            let _: Option<ValidityErrorReason> = None;
        }
    }
}
