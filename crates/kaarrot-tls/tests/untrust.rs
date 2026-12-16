#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;

use kaarrot_platform::ctx::{Ctx, NullSink};
use kaarrot_tls::local_ca::{root_ca_path, untrust_root_ca};
use kaarrot_tls::CertManager;

#[tokio::test]
async fn untrusting_a_ca_that_is_not_trusted_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Ctx::with_dirs(dir.path().to_path_buf(), None, Arc::new(NullSink));

    assert!(!untrust_root_ca(&ctx).await.unwrap());

    CertManager::new().load_or_create(&ctx).await.unwrap();
    assert!(!untrust_root_ca(&ctx).await.unwrap());

    std::fs::write(root_ca_path(&ctx).unwrap(), "not a certificate").unwrap();
    let err = untrust_root_ca(&ctx).await.unwrap_err().to_string();
    assert!(err.contains("not a certificate"), "{err}");
}
