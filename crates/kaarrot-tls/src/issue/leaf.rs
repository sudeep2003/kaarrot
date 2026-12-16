#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct LeafCert {
    cert_pem: String,
    key_pem: String,
}

impl LeafCert {
    pub(crate) fn new(cert_pem: String, key_pem: String) -> Self {
        Self { cert_pem, key_pem }
    }

    #[cfg(test)]
    fn from_parts(cert_pem: String, key_pem: String) -> Self {
        Self { cert_pem, key_pem }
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
    pub fn chain_pem(&self, ca_cert_pem: &str) -> String {
        format!("{}\n{}", self.cert_pem, ca_cert_pem)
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
    fn accessors_return_inputs() {
        let leaf = LeafCert::from_parts("CERT".to_string(), "KEY".to_string());
        assert_eq!(leaf.cert_pem(), "CERT");
        assert_eq!(leaf.key_pem(), "KEY");
    }

    #[test]
    fn chain_pem_equals_format_leaf_newline_ca() {
        let leaf = LeafCert::from_parts("LEAF".to_string(), "K".to_string());
        let chain = leaf.chain_pem("CA");
        assert_eq!(chain, "LEAF\nCA");
    }

    #[test]
    fn chain_pem_passes_through_arbitrary_ca_string() {
        let leaf = LeafCert::from_parts("LEAF".to_string(), "K".to_string());
        let chain = leaf.chain_pem("not even pem");
        assert_eq!(chain, "LEAF\nnot even pem");
    }
}
