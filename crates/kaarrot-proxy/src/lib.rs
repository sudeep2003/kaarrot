#![forbid(unsafe_code)]
#![allow(clippy::doc_markdown)]

pub mod backend;
pub mod client_tls;
pub mod error;
pub mod forward;
pub mod pure;
pub mod server;
pub mod tls;
pub mod traits;

pub use backend::Backend;
pub use client_tls::ProxyClientTls;
pub use error::ProxyError;
pub use server::{HttpsBinding, ProxyServer, SharedRouter};
pub use traits::{BackendResolver, CertStore, LoginTokenConsumer};

const _: () = {
    const fn assert_send_sync_static<T: Send + Sync + 'static>() {}
    assert_send_sync_static::<ProxyError>();
};
