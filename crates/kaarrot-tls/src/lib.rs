pub mod issue;
pub mod local_ca;

pub use issue::{
    compose_ca_bundle, CertAuthority, GenerateErrorReason, LeafCert, ParseErrorReason, TlsError,
    ValidityErrorReason, Validity,
};
pub use local_ca::CertManager;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct CertPair {
    pub domain: String,
    pub cert_path: String,
    pub key_path: String,
}

pub async fn hydrate_certs_from_db(db: &SqlitePool, certs: &CertManager) -> Result<()> {
    certs.hydrate_from_settings(db).await
}
