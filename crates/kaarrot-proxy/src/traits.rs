use std::sync::Arc;

use async_trait::async_trait;

use crate::backend::Backend;
use crate::error::ProxyError;

pub trait CertStore: std::fmt::Debug + Send + Sync + 'static {
    fn certified_key(&self, sni_host: &str) -> Option<Arc<rustls::sign::CertifiedKey>>;
}

#[async_trait]
pub trait BackendResolver: Send + Sync + 'static {
    async fn backend_for(&self, site: &kaarrot_core::domain::Site) -> Result<Backend, ProxyError>;

    async fn allows_direct_script_execution(&self, site: &kaarrot_core::domain::Site) -> bool {
        let _ = site;
        false
    }
}

pub trait LoginTokenConsumer: Send + Sync + 'static {
    fn consume(&self, site: &str, token: &str) -> Option<String>;
}
