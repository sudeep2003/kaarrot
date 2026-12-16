#[must_use]
pub fn subject_common_name(cert_der: &[u8]) -> Option<String> {
    let (_, cert) = x509_parser::parse_x509_certificate(cert_der).ok()?;
    let cn = cert
        .subject()
        .iter_common_name()
        .next()
        .and_then(|cn| cn.as_str().ok())
        .map(ToOwned::to_owned);
    cn
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn ca_der(cn: &str) -> Vec<u8> {
        let nb = time::OffsetDateTime::UNIX_EPOCH;
        let na = nb + time::Duration::days(365);
        let validity = crate::issue::Validity::new(nb, na).unwrap();
        let ca = crate::issue::CertAuthority::generate(cn, validity).unwrap();
        pem::parse(ca.cert_pem().as_bytes())
            .unwrap()
            .into_contents()
    }

    #[test]
    fn reads_the_ca_common_name() {
        let der = ca_der(kaarrot_core::domain::CA_COMMON_NAME);
        assert_eq!(
            subject_common_name(&der).as_deref(),
            Some(kaarrot_core::domain::CA_COMMON_NAME)
        );
    }

    #[test]
    fn reads_a_different_common_name() {
        let der = ca_der("Some Other CA");
        assert_eq!(subject_common_name(&der).as_deref(), Some("Some Other CA"));
    }

    #[test]
    fn none_for_non_certificate_bytes() {
        assert_eq!(subject_common_name(b"not a der certificate"), None);
    }
}
