use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use tokio::sync::{Mutex, RwLock};

use kaarrot_php::base::{io::FastCgiProbe, PhpManager, SystemClock, TokioProcessSpawner};
use kaarrot_proxy::{Backend, BackendResolver, ProxyError};

pub type DaemonPhpManager = PhpManager<TokioProcessSpawner, SystemClock, FastCgiProbe>;

pub struct DaemonBackendResolver {
    pub php_manager: Arc<Mutex<DaemonPhpManager>>,
    pub wordpress_sites: Arc<RwLock<HashMap<String, bool>>>,
}

#[async_trait]
impl BackendResolver for DaemonBackendResolver {
    async fn backend_for(&self, site: &kaarrot_core::domain::Site) -> Result<Backend, ProxyError> {
        let listen = {
            let mut mgr = self.php_manager.lock().await;
            mgr.ensure(site.php())
                .await
                .map_err(|e| ProxyError::BackendResolver {
                    host: site.name().to_owned(),
                    source: Box::new(e),
                })?
        };
        match listen {
            kaarrot_php::base::Listen::UnixSocket(p) => Ok(Backend::PhpFpm { socket: p }),
            kaarrot_php::base::Listen::TcpLoopback(a) => Ok(Backend::PhpFpmTcp { addr: a }),
        }
    }

    async fn allows_direct_script_execution(&self, site: &kaarrot_core::domain::Site) -> bool {
        let is_wordpress = self
            .wordpress_sites
            .read()
            .await
            .get(site.name())
            .copied()
            .unwrap_or(false);
        !site.uses_front_controller(is_wordpress)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use kaarrot_core::domain::{PhpVersion, Site};

    fn resolver(wordpress_sites: HashMap<String, bool>) -> DaemonBackendResolver {
        let tmp = tempfile::tempdir().unwrap();
        let state = crate::base::test_support::state_in(tmp.path());
        DaemonBackendResolver {
            php_manager: state.php_manager.clone(),
            wordpress_sites: Arc::new(RwLock::new(wordpress_sites)),
        }
    }

    fn site(name: &str, subpath: &str, front_controller: Option<bool>) -> Site {
        let mut s = Site::parked(name, "/srv/site", PhpVersion::new(8, 3)).unwrap();
        s.set_web_subpath(subpath);
        s.set_front_controller(front_controller);
        s
    }

    #[tokio::test]
    async fn subdir_framework_funnels_but_root_served_executes_directly() {
        let r = resolver(HashMap::new());
        assert!(
            !r.allows_direct_script_execution(&site("app", "public", None))
                .await
        );
        assert!(
            r.allows_direct_script_execution(&site("plain", "", None))
                .await
        );
    }

    #[tokio::test]
    async fn wordpress_in_subdir_still_executes_directly() {
        let wp = resolver(HashMap::from([("blog".to_owned(), true)]));
        assert!(
            wp.allows_direct_script_execution(&site("blog", "web", None))
                .await
        );
    }

    #[tokio::test]
    async fn explicit_override_beats_the_detected_default() {
        let r = resolver(HashMap::new());
        assert!(
            !r.allows_direct_script_execution(&site("a", "", Some(true)))
                .await
        );
        assert!(
            r.allows_direct_script_execution(&site("b", "public", Some(false)))
                .await
        );
    }
}
