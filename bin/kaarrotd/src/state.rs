use std::sync::{Arc, Mutex};

use sqlx::SqlitePool;

use kaarrot_projects::ProjectCtx;
use kaarrot_services::Orchestrator;
use kaarrot_tls::CertManager;
use kaarrot_watcher::Watcher;

pub struct AppState {
    pub db: SqlitePool,
    pub orchestrator: Arc<Orchestrator>,
    pub certs: Arc<CertManager>,
    pub watcher: Arc<Watcher>,
    pub mail: Arc<kaarrot_mail::Store>,
    pub wp_login: Arc<crate::wp_login::LoginTokenRegistry>,
    pub dumps: Arc<crate::dumps::DumpStore>,
    pub tunnels: Arc<kaarrot_tunnel::Tunnels>,
    pub workers: Arc<kaarrot_projects::workers::Workers>,
    pub shutdown_requested: tokio::sync::Notify,
}

impl AppState {
    pub fn projects(&self) -> ProjectCtx {
        ProjectCtx {
            db: self.db.clone(),
            orchestrator: self.orchestrator.clone(),
            certs: self.certs.clone(),
            workers: self.workers.clone(),
        }
    }
}

static MAIL_STORE: Mutex<Option<Arc<kaarrot_mail::Store>>> = Mutex::new(None);

pub fn publish_mail_store(store: &Arc<kaarrot_mail::Store>) {
    if let Ok(mut slot) = MAIL_STORE.lock() {
        *slot = Some(Arc::clone(store));
    }
}

#[must_use]
pub fn mail_store() -> Option<Arc<kaarrot_mail::Store>> {
    MAIL_STORE.lock().ok().and_then(|slot| slot.clone())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn publishing_replaces_rather_than_ignores() {
        let tmp = tempfile::tempdir().unwrap();
        let first = Arc::new(kaarrot_mail::Store::open(tmp.path().join("a")).unwrap());
        let second = Arc::new(kaarrot_mail::Store::open(tmp.path().join("b")).unwrap());

        publish_mail_store(&first);
        assert!(Arc::ptr_eq(&mail_store().unwrap(), &first));

        publish_mail_store(&second);
        assert!(Arc::ptr_eq(&mail_store().unwrap(), &second));
    }
}
