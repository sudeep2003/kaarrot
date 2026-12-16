#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

#[cfg(all(unix, feature = "base-e2e"))]
mod tests {
    use std::time::Duration;

    use tokio::sync::watch;

    use kaarrot::base::site_scope::{site_scope, ScopeResolution};
    use kaarrot_core::domain::PhpVersion;
    use kaarrot_ipc::base::Request;

    fn make_dirs(tmp: &std::path::Path) -> kaarrot_platform::PlatformDirs {
        kaarrot_platform::PlatformDirs {
            config: tmp.join("c"),
            data: tmp.join("d"),
            state: tmp.join("s"),
            cache: tmp.join("ca"),
            runtime: tmp.join("r"),
        }
    }

    fn valid_config() -> kaarrot_config::Config {
        let a = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let b = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let (pa, pb) = (
            a.local_addr().unwrap().port(),
            b.local_addr().unwrap().port(),
        );
        drop(a);
        drop(b);
        let mut cfg = kaarrot_config::Config::default();
        cfg.ports.http = pa;
        cfg.ports.https = pb;
        cfg.dns_port = 0;
        cfg
    }

    fn fake_php_cli(dirs: &kaarrot_platform::PlatformDirs, version: PhpVersion) {
        let bin = dirs
            .data
            .join("php")
            .join(format!("php-{}.{}", version.major, version.minor))
            .join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("php"), b"#!/bin/sh\n").unwrap();
    }

    async fn scoped_site_scope(
        dirs: kaarrot_platform::PlatformDirs,
        cwd: std::path::PathBuf,
    ) -> ScopeResolution {
        tokio::task::spawn_blocking(move || site_scope(&dirs, &cwd))
            .await
            .unwrap()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[allow(clippy::too_many_lines)]
    async fn site_scope_against_a_real_daemon() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = make_dirs(tmp.path());
        let cfg_path = dirs.config.join("kaarrot.toml");

        let installed_php = PhpVersion::new(8, 3);
        let missing_php = PhpVersion::new(7, 4);
        fake_php_cli(&dirs, installed_php);

        let scoped_dir = tmp.path().join("blog");
        std::fs::create_dir_all(scoped_dir.join("wp-content")).unwrap();
        let unscoped_dir = tmp.path().join("elsewhere");
        std::fs::create_dir_all(&unscoped_dir).unwrap();
        let missing_php_dir = tmp.path().join("legacy");
        std::fs::create_dir_all(&missing_php_dir).unwrap();

        let daemon =
            kaarrotd::startup::bring_up_with_dirs(dirs.clone(), valid_config(), cfg_path.clone())
                .await
                .expect("bring_up_with_dirs");
        let sock = dirs.runtime.join("kaarrot.sock");

        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let state = daemon.state.clone();
        let ipc_task = tokio::spawn(kaarrotd::ipc_server::run(
            daemon.ipc_listener,
            state,
            shutdown_rx,
        ));
        let keep_alive = (
            daemon.lock,
            daemon.dns_bound,
            daemon.http_listener,
            daemon.https_listener,
            daemon.php_manager,
        );
        tokio::time::sleep(Duration::from_millis(100)).await;

        let req = kaarrot::base::resolve_link(Some("blog"), Some(&scoped_dir)).expect("resolve_link");
        assert!(matches!(
            kaarrot::base::transport::exchange_at(&sock, &req).await.unwrap(),
            kaarrot_ipc::base::Response::Ok
        ));
        assert!(matches!(
            kaarrot::base::transport::exchange_at(
                &sock,
                &Request::SetPhp {
                    name: "blog".into(),
                    version: installed_php,
                },
            )
            .await
            .unwrap(),
            kaarrot_ipc::base::Response::Ok
        ));

        let req = kaarrot::base::resolve_link(Some("legacy"), Some(&missing_php_dir)).expect("resolve_link");
        assert!(matches!(
            kaarrot::base::transport::exchange_at(&sock, &req).await.unwrap(),
            kaarrot_ipc::base::Response::Ok
        ));
        assert!(matches!(
            kaarrot::base::transport::exchange_at(
                &sock,
                &Request::SetPhp {
                    name: "legacy".into(),
                    version: missing_php,
                },
            )
            .await
            .unwrap(),
            kaarrot_ipc::base::Response::Ok
        ));

        let cwd = std::fs::canonicalize(scoped_dir.join("wp-content")).unwrap();
        match scoped_site_scope(dirs.clone(), cwd).await {
            ScopeResolution::Scoped(scope) => {
                assert_eq!(
                    scope.served_root,
                    Some(std::fs::canonicalize(&scoped_dir).unwrap())
                );
                assert!(scope.php_bin.ends_with("php-8.3/bin/php"));
            }
            other => panic!("expected Scoped, got {other:?}"),
        }

        let sub_dir = tmp.path().join("sub");
        std::fs::create_dir_all(sub_dir.join("public")).unwrap();
        let req = kaarrot::base::resolve_link(Some("sub"), Some(&sub_dir)).expect("resolve_link");
        assert!(matches!(
            kaarrot::base::transport::exchange_at(&sock, &req).await.unwrap(),
            kaarrot_ipc::base::Response::Ok
        ));
        assert!(matches!(
            kaarrot::base::transport::exchange_at(
                &sock,
                &Request::SetPhp {
                    name: "sub".into(),
                    version: installed_php,
                },
            )
            .await
            .unwrap(),
            kaarrot_ipc::base::Response::Ok
        ));
        assert!(matches!(
            kaarrot::base::transport::exchange_at(
                &sock,
                &Request::SetWebRoot {
                    name: "sub".into(),
                    path: Some("public".into()),
                },
            )
            .await
            .unwrap(),
            kaarrot_ipc::base::Response::Ok
        ));
        let cwd = std::fs::canonicalize(sub_dir.join("public")).unwrap();
        match scoped_site_scope(dirs.clone(), cwd).await {
            ScopeResolution::Scoped(scope) => {
                assert_eq!(
                    scope.served_root,
                    Some(std::fs::canonicalize(sub_dir.join("public")).unwrap())
                );
            }
            other => panic!("expected Scoped, got {other:?}"),
        }

        let unbuilt_dir = tmp.path().join("unbuilt");
        std::fs::create_dir_all(unbuilt_dir.join("public")).unwrap();
        let req = kaarrot::base::resolve_link(Some("unbuilt"), Some(&unbuilt_dir)).expect("resolve_link");
        assert!(matches!(
            kaarrot::base::transport::exchange_at(&sock, &req).await.unwrap(),
            kaarrot_ipc::base::Response::Ok
        ));
        assert!(matches!(
            kaarrot::base::transport::exchange_at(
                &sock,
                &Request::SetPhp {
                    name: "unbuilt".into(),
                    version: installed_php,
                },
            )
            .await
            .unwrap(),
            kaarrot_ipc::base::Response::Ok
        ));
        assert!(matches!(
            kaarrot::base::transport::exchange_at(
                &sock,
                &Request::SetWebRoot {
                    name: "unbuilt".into(),
                    path: Some("public".into()),
                },
            )
            .await
            .unwrap(),
            kaarrot_ipc::base::Response::Ok
        ));
        std::fs::remove_dir(unbuilt_dir.join("public")).unwrap();
        let cwd = std::fs::canonicalize(&unbuilt_dir).unwrap();
        match scoped_site_scope(dirs.clone(), cwd).await {
            ScopeResolution::Scoped(scope) => {
                assert_eq!(
                    scope.served_root, None,
                    "a served root that isn't on disk must not fall back to the document root"
                );
                assert!(scope.php_bin.ends_with("php-8.3/bin/php"));
            }
            other => panic!("expected Scoped, got {other:?}"),
        }

        let cwd = std::fs::canonicalize(&missing_php_dir).unwrap();
        match scoped_site_scope(dirs.clone(), cwd).await {
            ScopeResolution::MatchedPhpMissing { php_version } => {
                assert_eq!(php_version, missing_php);
            }
            other => panic!("expected MatchedPhpMissing, got {other:?}"),
        }

        let cwd = std::fs::canonicalize(&unscoped_dir).unwrap();
        assert!(matches!(
            scoped_site_scope(dirs.clone(), cwd).await,
            ScopeResolution::NoScope {
                daemon_unavailable: false
            }
        ));

        shutdown_tx.send_replace(true);
        let _ = tokio::time::timeout(Duration::from_secs(5), ipc_task).await;
        drop(keep_alive);
    }
}
