#![cfg(target_os = "windows")]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::similar_names
)]

use std::net::{Ipv4Addr, SocketAddr, TcpListener};

mod common;

use kaarrot_platform::{
    ActiveIdeLauncher, ActivePaths, ActivePortBinder, ActivePortRedirector,
    ActiveResolverInstaller, ActiveSystemMetrics, ActiveTrustStore, CaFingerprint, IdeLauncher, Paths,
    PlatformError, PortBinder, PortRedirector, ResolverInstaller, SystemMetrics, TrustStore,
};

use common::random_fingerprint;

fn loopback(port: u16) -> SocketAddr {
    SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::LOCALHOST), port)
}

fn take_a_port() -> (TcpListener, u16) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind ephemeral");
    let port = listener.local_addr().expect("local addr").port();
    (listener, port)
}

#[test]
fn paths_resolve_to_absolute_directories_under_one_root() {
    let dirs = ActivePaths::new().resolve().expect("resolve dirs");
    for dir in [
        &dirs.config,
        &dirs.data,
        &dirs.state,
        &dirs.cache,
        &dirs.runtime,
    ] {
        assert!(dir.is_absolute(), "{} is not absolute", dir.display());
    }
    assert_ne!(dirs.cache, dirs.data, "cache must not be the data root");
    assert_ne!(dirs.runtime, dirs.data, "runtime must not be the data root");
    if std::env::var_os("KAARROT_HOME").is_some() {
        let root = dirs.data.parent().expect("an explicit data dir sits under its root");
        assert!(dirs.cache.starts_with(root));
        assert!(dirs.runtime.starts_with(root));
    } else {
        assert!(dirs.cache.starts_with(&dirs.data));
        assert!(dirs.runtime.starts_with(&dirs.data));
    }
}

#[test]
fn os_default_arm_matches_the_shared_contract_path() {
    if std::env::var_os("KAARROT_HOME").is_some() {
        return;
    }
    let Some(contract) = kaarrot_ipc::paths::app_data_dir() else {
        return;
    };
    let resolved = ActivePaths::new().resolve().expect("resolve dirs");
    if resolved.data.starts_with(&contract) || resolved.data == contract {
        assert_eq!(
            resolved.data, contract,
            "the OSAL data dir and kaarrot_ipc::paths::app_data_dir have drifted apart"
        );
    }
    if let Some(base) = directories::BaseDirs::new() {
        assert!(
            contract.starts_with(base.data_local_dir()),
            "data dir {} is not under the local app-data folder",
            contract.display()
        );
    }
}

#[test]
fn binding_needs_no_elevation() {
    let bound = ActivePortBinder::new().bind(0).expect("bind ephemeral");
    assert!(bound.port().expect("resolved port") > 0);
}

#[test]
fn bind_pair_falls_back_when_the_desired_pair_is_taken() {
    let (held_http, http_port) = take_a_port();
    let (held_https, https_port) = take_a_port();
    let (fallback_http, fallback_https) = {
        let (a, pa) = take_a_port();
        let (b, pb) = take_a_port();
        drop(a);
        drop(b);
        (pa, pb)
    };

    let pair = ActivePortBinder::new()
        .bind_pair(false, (http_port, https_port), (fallback_http, fallback_https))
        .expect("fallback pair binds");

    assert_eq!(pair.http.port().expect("http port"), fallback_http);
    assert_eq!(pair.https.port().expect("https port"), fallback_https);

    drop(held_http);
    drop(held_https);
}

#[test]
fn port_redirect_is_not_applicable() {
    assert_eq!(ActivePortRedirector::new().is_active(), None);
}

#[test]
fn resolver_is_unsupported_by_design() {
    let resolver = ActiveResolverInstaller::new();
    assert!(matches!(
        resolver.install("test", loopback(53)),
        Err(PlatformError::Unsupported { .. })
    ));
    assert!(matches!(
        resolver.uninstall("test"),
        Err(PlatformError::Unsupported { .. })
    ));
    assert!(matches!(
        resolver.is_installed("test", loopback(1053)),
        Err(PlatformError::Unsupported { .. })
    ));
}

#[test]
fn trust_store_probe_reports_absent_for_an_unknown_fingerprint() {
    let present = ActiveTrustStore::new()
        .is_present_system(&random_fingerprint(0xAB))
        .expect("the store probe runs");
    assert!(!present, "a random fingerprint cannot be installed");
}

#[test]
fn trust_store_probe_finds_a_root_that_is_in_the_store() {
    let store = ActiveTrustStore::new();
    let bundle = store
        .system_root_bundle()
        .expect("the root store can be read")
        .expect("the host has public roots");
    let first = bundle
        .split_inclusive("-----END CERTIFICATE-----")
        .next()
        .expect("at least one certificate");
    let fp = CaFingerprint::from_pem(first).expect("a certificate block");
    assert!(
        store.is_present_system(&fp).expect("the store probe runs"),
        "a root read out of the store was reported absent"
    );
}

#[test]
fn system_root_bundle_exports_the_hosts_public_roots_as_pem() {
    let bundle = ActiveTrustStore::new()
        .system_root_bundle()
        .expect("reading the host root store must not error")
        .expect("a Windows host always has public roots");

    let blocks = bundle.matches("-----BEGIN CERTIFICATE-----").count();
    assert!(blocks > 10, "expected a real root store, got {blocks}");
    assert!(bundle.ends_with("-----END CERTIFICATE-----\r\n"));
}

#[test]
fn ide_detection_is_consistent_and_harmless() {
    for ide in ActiveIdeLauncher::new().detect() {
        assert!(!ide.id.is_empty());
        assert!(!ide.display_name.is_empty());
    }
}

#[test]
fn metrics_read_this_process_and_reject_a_bogus_pid() {
    let metrics = ActiveSystemMetrics::new();
    let own = metrics.rss_bytes(std::process::id());
    if let Some(bytes) = own {
        assert!(bytes > 0, "a running process uses memory");
    }
    assert_eq!(
        metrics.rss_bytes(u32::MAX),
        None,
        "an impossible PID has no metrics"
    );
    assert_eq!(
        metrics.load_average(),
        None,
        "Windows has no load average counter"
    );
}
