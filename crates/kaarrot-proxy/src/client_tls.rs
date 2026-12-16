use std::sync::Arc;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::ring::default_provider;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, Error as TlsError, SignatureScheme};
use kaarrot_core::domain::UpstreamTarget;

#[derive(Debug, Clone)]
pub struct ProxyClientTls {
    local: Arc<ClientConfig>,
    public: Arc<ClientConfig>,
}

impl ProxyClientTls {
    #[must_use]
    pub fn new(local: Arc<ClientConfig>, public: Arc<ClientConfig>) -> Self {
        Self { local, public }
    }

    #[must_use]
    pub fn config_for(&self, target: &UpstreamTarget, tld: &str) -> Arc<ClientConfig> {
        if target.is_local(tld) {
            self.local.clone()
        } else {
            self.public.clone()
        }
    }

    pub fn no_verify_config() -> Result<Arc<ClientConfig>, TlsError> {
        let cfg = ClientConfig::builder_with_provider(Arc::new(default_provider()))
            .with_safe_default_protocol_versions()?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(NoVerify))
            .with_no_client_auth();
        Ok(Arc::new(cfg))
    }
}

#[derive(Debug)]
struct NoVerify;

impl ServerCertVerifier for NoVerify {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        default_provider()
            .signature_verification_algorithms
            .supported_schemes()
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
    fn no_verify_config_builds() {
        assert!(ProxyClientTls::no_verify_config().is_ok());
    }

    #[test]
    fn config_for_picks_local_vs_public() {
        let local = ProxyClientTls::no_verify_config().unwrap();
        let public = ProxyClientTls::no_verify_config().unwrap();
        let tls = ProxyClientTls::new(local.clone(), public.clone());
        let local_target = UpstreamTarget::from_url_str("https://127.0.0.1:8443").unwrap();
        let public_target = UpstreamTarget::from_url_str("https://api.example.com").unwrap();
        assert!(Arc::ptr_eq(&tls.config_for(&local_target, "test"), &local));
        assert!(Arc::ptr_eq(
            &tls.config_for(&public_target, "test"),
            &public
        ));
    }
}
