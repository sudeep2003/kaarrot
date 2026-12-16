#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;
use std::sync::Arc;

use tokio::sync::{Mutex, RwLock};

use kaarrot_core::domain::{RouterConfig, SiteRouter, Tld};
use kaarrot_platform::PlatformDirs;

use crate::base::state::DaemonState;

#[must_use]
pub fn dirs_in(tmp: &Path) -> PlatformDirs {
    PlatformDirs {
        config: tmp.join("c"),
        data: tmp.join("d"),
        state: tmp.join("s"),
        cache: tmp.join("ca"),
        runtime: tmp.join("r"),
    }
}

#[must_use]
pub fn state_in(tmp: &Path) -> DaemonState {
    let dirs = dirs_in(tmp);
    let router = SiteRouter::new(RouterConfig::with_tld(Tld::new("test").unwrap()));
    let ca_path = dirs.data.join("ca.cert.pem");
    let php_manager = Arc::new(Mutex::new(kaarrot_php::base::PhpManager::new(
        kaarrot_php::base::TokioProcessSpawner,
        kaarrot_php::base::SystemClock,
        kaarrot_php::base::io::FastCgiProbe,
        dirs.clone(),
        kaarrot_platform::ActivePortBinder::new(),
        std::process::id(),
        std::collections::BTreeMap::new(),
    )));
    DaemonState {
        config: Mutex::new(kaarrot_config::Config::default()),
        router: Arc::new(RwLock::new(router)),
        config_path: dirs.config.join("kaarrot.toml"),
        dirs: dirs.clone(),
        dns_addr: "127.0.0.1:1053".parse().unwrap(),
        ca_path,
        ca_fingerprint: kaarrot_platform::CaFingerprint::new([0u8; 32]),
        php_ca_bundle: None,
        php_updates: RwLock::new(std::collections::HashMap::new()),
        kaarrot_update: RwLock::new(Vec::new()),
        update_snapshot: RwLock::new(None),
        php_manager,
        service_manager: Arc::new(Mutex::new(crate::base::services::new_manager(dirs))),
        mail_store: Arc::new(kaarrot_mail::Store::open(tmp.join("mail")).unwrap()),
        mail: crate::base::state::MailRuntime { listening: false },
        http: kaarrot_ipc::base::PortStatus {
            requested: 80,
            bound: 8080,
            fell_back: true,
        },
        https: kaarrot_ipc::base::PortStatus {
            requested: 443,
            bound: 8443,
            fell_back: true,
        },
        redirect_https_port: Arc::new(std::sync::atomic::AtomicU16::new(8443)),
        symlink_protection: Arc::new(std::sync::atomic::AtomicBool::new(true)),
        web_unbound: None,
        dns_unbound: None,
        boot_id: 1,
        started_at: std::time::Instant::now(),
        shutdown_tx: tokio::sync::watch::channel(false).0,
        restart_requested: std::sync::atomic::AtomicBool::new(false),
        detect_cache: Arc::new(crate::base::detect_cache::DetectCache::new()),
        watch_dirty: tokio::sync::Notify::new(),
        dumps: Arc::new(crate::base::dump_server::DumpStore::new()),
        shim_reconcile: Mutex::new(()),
        tunnel_manager: Arc::new(Mutex::new(crate::base::tunnel::new_manager())),
        cloudflared_resolution: RwLock::new(None),
        tool_mutate: Mutex::new(()),
        tunnel_mutate: Mutex::new(()),
        php_mutate: Mutex::new(()),
        php_settings_mutate: Mutex::new(()),
        jobs: crate::base::jobs::JobRegistry::default(),
        reserved_names: Mutex::new(std::collections::HashSet::new()),
        wordpress_versions: RwLock::new(None),
        wordpress_login_tokens: Arc::new(crate::base::wordpress_login::LoginTokenRegistry::new()),
        wordpress_login_prepend_script: None,
        wordpress_sites: Arc::new(RwLock::new(std::collections::HashMap::new())),
        laravel_sites: Arc::new(RwLock::new(std::collections::HashMap::new())),
        lan_ip: None,
        lan_setup_bound: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        remote_setup_code: tokio::sync::Mutex::new(None),
        lan_setup_script_sha256: tokio::sync::Mutex::new(None),
    }
}

pub struct SignedManifest {
    pub public_key: String,
    pub manifest: String,
    pub minisig: String,
}

#[must_use]
pub fn sign_manifest(manifest: &str) -> SignedManifest {
    let kp = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
    let sig_box = minisign::sign(
        Some(&kp.pk),
        &kp.sk,
        std::io::Cursor::new(manifest.as_bytes()),
        Some("test manifest"),
        Some("kaarrot test"),
    )
    .unwrap();
    let out = SignedManifest {
        public_key: kp.pk.to_base64(),
        manifest: manifest.to_owned(),
        minisig: sig_box.into_string(),
    };
    kaarrot_update::verify_minisign(&out.public_key, &out.minisig, out.manifest.as_bytes())
        .expect("freshly signed manifest must verify with the production verifier");
    out
}

#[must_use]
pub fn sign_manifest_pair(first: &str, second: &str) -> (SignedManifest, SignedManifest) {
    let kp = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
    let public_key = kp.pk.to_base64();
    let sign_one = |body: &str| {
        let sig_box = minisign::sign(
            Some(&kp.pk),
            &kp.sk,
            std::io::Cursor::new(body.as_bytes()),
            Some("test manifest"),
            Some("kaarrot test"),
        )
        .unwrap();
        let out = SignedManifest {
            public_key: public_key.clone(),
            manifest: body.to_owned(),
            minisig: sig_box.into_string(),
        };
        kaarrot_update::verify_minisign(&out.public_key, &out.minisig, out.manifest.as_bytes())
            .expect("freshly signed manifest must verify with the production verifier");
        out
    };
    (sign_one(first), sign_one(second))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_through_production_verifier() {
        let s = sign_manifest(r#"{"schema":1,"builds":[]}"#);
        assert!(
            kaarrot_update::verify_minisign(&s.public_key, &s.minisig, s.manifest.as_bytes()).is_ok()
        );
        assert!(kaarrot_update::verify_minisign(&s.public_key, &s.minisig, b"tampered").is_err());
    }
}
