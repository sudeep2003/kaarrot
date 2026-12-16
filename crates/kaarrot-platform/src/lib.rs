pub mod atomic_write;
pub mod ctx;
pub mod data_privacy;
pub mod dns;
pub mod external_clients;
pub mod fs;
pub mod launch;
pub mod osal;
pub mod process_tree;
pub mod proxy;
pub mod shims;
pub mod sysmetrics;
pub mod system_tools;
pub mod vc_runtime;

pub use osal::*;

pub use ctx::{Ctx, EventSink, NullSink};
pub use atomic_write::write as atomic_write;
pub use fs::find_in_tree;

pub fn ensure_ring_provider() {
    use std::sync::Once;
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}
