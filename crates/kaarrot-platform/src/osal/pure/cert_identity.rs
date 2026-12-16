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

    #[test]
    fn none_for_non_certificate_bytes() {
        assert_eq!(subject_common_name(b"not a der certificate"), None);
    }

    #[test]
    fn none_for_empty_input() {
        assert_eq!(subject_common_name(&[]), None);
    }
}
