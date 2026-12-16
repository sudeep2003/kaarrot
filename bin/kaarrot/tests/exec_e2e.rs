#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::match_wildcard_for_single_variants
)]

#[cfg(all(unix, feature = "base-e2e"))]
mod tests {
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use tokio::sync::watch;

    use kaarrot::base::exec_cmd::{select_php, PhpSelection};
    use kaarrot_core::domain::PhpVersion;
    use kaarrot_ipc::base::Request;

    fn make_dirs(tmp: &Path) -> kaarrot_platform::PlatformDirs {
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

    async fn scoped_select(
        dirs: kaarrot_platform::PlatformDirs,
        cwd: Option<PathBuf>,
        site: Option<String>,
    ) -> Result<PhpSelection, kaarrot::base::exec_cmd::SelectError> {
        tokio::task::spawn_blocking(move || select_php(&dirs, cwd.as_deref(), site.as_deref()))
            .await
            .unwrap()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[allow(clippy::too_many_lines)]
    async fn select_php_against_a_real_daemon() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = make_dirs(tmp.path());
        let cfg_path = dirs.config.join("kaarrot.toml");

        let pinned_php = PhpVersion::new(8, 3);
        let config_default = PhpVersion::new(8, 4);
        let missing_php = PhpVersion::new(7, 4);
        assert_ne!(pinned_php, config_default);
        let mut cfg = valid_config();
        cfg.php.default = config_default;
        fake_php_cli(&dirs, pinned_php);
        fake_php_cli(&dirs, config_default);

        let site_dir = tmp.path().join("blog");
        std::fs::create_dir_all(site_dir.join("app")).unwrap();
        let outside_dir = tmp.path().join("elsewhere");
        std::fs::create_dir_all(&outside_dir).unwrap();
        let missing_php_dir = tmp.path().join("legacy");
        std::fs::create_dir_all(&missing_php_dir).unwrap();

        let daemon = kaarrotd::startup::bring_up_with_dirs(dirs.clone(), cfg, cfg_path.clone())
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

        let req = kaarrot::base::resolve_link(Some("blog"), Some(&site_dir)).expect("resolve_link");
        assert!(matches!(
            kaarrot::base::transport::exchange_at(&sock, &req).await.unwrap(),
            kaarrot_ipc::base::Response::Ok
        ));
        assert!(matches!(
            kaarrot::base::transport::exchange_at(
                &sock,
                &Request::SetPhp {
                    name: "blog".into(),
                    version: pinned_php,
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

        let cwd = std::fs::canonicalize(site_dir.join("app")).unwrap();
        match scoped_select(dirs.clone(), Some(cwd), None).await.unwrap() {
            PhpSelection::Site(scope) => {
                assert_eq!(scope.site_name, "blog");
                assert_eq!(scope.php_minor, "8.3");
                assert!(scope.php_bin.ends_with("php-8.3/bin/php"));
            }
            other => panic!("expected Site, got {other:?}"),
        }

        let cwd = std::fs::canonicalize(&outside_dir).unwrap();
        match scoped_select(dirs.clone(), Some(cwd.clone()), Some("blog".to_owned()))
            .await
            .unwrap()
        {
            PhpSelection::Site(scope) => {
                assert_eq!(scope.site_name, "blog");
                assert_eq!(scope.php_minor, "8.3");
            }
            other => panic!("expected Site, got {other:?}"),
        }

        match scoped_select(dirs.clone(), Some(cwd.clone()), Some("BLOG".to_owned()))
            .await
            .unwrap()
        {
            PhpSelection::Site(scope) => assert_eq!(scope.site_name, "blog"),
            other => panic!("expected Site, got {other:?}"),
        }

        match scoped_select(dirs.clone(), Some(cwd), None).await.unwrap() {
            PhpSelection::Default { php_bin, minor } => {
                assert_eq!(minor, config_default.to_string());
                assert!(php_bin.ends_with(format!("php-{config_default}/bin/php")));
            }
            other => panic!("expected Default, got {other:?}"),
        }

        let cwd = std::fs::canonicalize(&missing_php_dir).unwrap();
        let err = scoped_select(dirs.clone(), Some(cwd), None)
            .await
            .unwrap_err();
        assert!(err.message.contains("pinned to PHP 7.4"), "got: {err:?}");
        assert!(err.message.contains("kaarrot install php 7.4"), "got: {err:?}");
        assert_eq!(err.code, 2, "a pinned-but-uninstalled version is exit 2");

        let cwd = std::fs::canonicalize(&outside_dir).unwrap();
        let err = scoped_select(dirs.clone(), Some(cwd.clone()), Some("legacy".to_owned()))
            .await
            .unwrap_err();
        assert!(err.message.contains("pinned to PHP 7.4"), "got: {err:?}");
        assert_eq!(err.code, 2);

        let err = scoped_select(dirs.clone(), Some(cwd), Some("nope".to_owned()))
            .await
            .unwrap_err();
        assert!(err.message.contains("no site named 'nope'"), "got: {err:?}");
        assert_eq!(err.code, 2, "an unknown site name is a usage error");

        shutdown_tx.send_replace(true);
        let _ = tokio::time::timeout(Duration::from_secs(5), ipc_task).await;
        drop(keep_alive);
    }
}
