#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

#[cfg(unix)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use interprocess::local_socket::tokio::Stream as IpcStream;
    use interprocess::local_socket::traits::tokio::Stream as _;
    use interprocess::local_socket::{GenericFilePath, ToFsName};
    use tokio::sync::watch;

    use kaarrot_ipc::base::{
        read_message, write_message, FrameDecoder, Request, Response, DEFAULT_MAX_FRAME,
    };

    fn make_dirs(tmp: &std::path::Path) -> kaarrot_platform::PlatformDirs {
        kaarrot_platform::PlatformDirs {
            config: tmp.join("c"),
            data: tmp.join("d"),
            state: tmp.join("s"),
            cache: tmp.join("ca"),
            runtime: tmp.join("r"),
        }
    }

    fn default_config() -> kaarrot_config::Config {
        let mut cfg = kaarrot_config::Config::default();
        cfg.ports.http = 0;
        cfg.ports.https = 0;
        cfg.dns_port = 0;
        cfg
    }

    fn free_ports() -> (u16, u16) {
        let a = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let b = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let pa = a.local_addr().unwrap().port();
        let pb = b.local_addr().unwrap().port();
        drop(a);
        drop(b);
        assert_ne!(pa, pb);
        (pa, pb)
    }

    fn valid_config() -> kaarrot_config::Config {
        let (http, https) = free_ports();
        let mut cfg = kaarrot_config::Config::default();
        cfg.ports.http = http;
        cfg.ports.https = https;
        cfg.dns_port = 0;
        cfg
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn park_round_trip_persists() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = make_dirs(tmp.path());
        let cfg = valid_config();
        let cfg_path = dirs.config.join("kaarrot.toml");

        let sites_root = tmp.path().join("Sites");
        std::fs::create_dir_all(sites_root.join("blog")).unwrap();

        let daemon = kaarrotd::base::startup::bring_up_with_dirs(dirs.clone(), cfg, cfg_path.clone())
            .await
            .expect("bring_up_with_dirs");

        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let daemon_task = tokio::spawn(async move { drive_subsystems(daemon, shutdown_rx).await });

        tokio::time::sleep(Duration::from_millis(100)).await;
        let ipc_sock = dirs.runtime.join("kaarrot.sock");

        let park = Request::Park {
            path: sites_root.clone(),
        };
        let resp = round_trip(&ipc_sock, &park).await;
        assert!(matches!(resp, Response::Ok), "park got {resp:?}");

        let resp = round_trip(&ipc_sock, &Request::ListSites).await;
        match resp {
            Response::Sites { sites } => {
                assert!(
                    sites.iter().any(|s| s.site.name() == "blog"),
                    "expected 'blog' in {sites:?}"
                );
            }
            other => panic!("expected Sites, got {other:?}"),
        }

        let on_disk = std::fs::read_to_string(&cfg_path).expect("config file written");
        let canonical = std::fs::canonicalize(&sites_root).unwrap();
        assert!(
            on_disk.contains(&canonical.to_string_lossy().into_owned()),
            "parked path missing from {on_disk}"
        );

        shutdown_tx.send_replace(true);
        let _ = tokio::time::timeout(Duration::from_secs(10), daemon_task).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn set_secure_round_trip_persists() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = make_dirs(tmp.path());
        let cfg = valid_config();
        let cfg_path = dirs.config.join("kaarrot.toml");

        let sites_root = tmp.path().join("Sites");
        std::fs::create_dir_all(sites_root.join("blog")).unwrap();

        let daemon = kaarrotd::base::startup::bring_up_with_dirs(dirs.clone(), cfg, cfg_path.clone())
            .await
            .expect("bring_up_with_dirs");

        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let daemon_task = tokio::spawn(async move { drive_subsystems(daemon, shutdown_rx).await });

        tokio::time::sleep(Duration::from_millis(100)).await;
        let ipc_sock = dirs.runtime.join("kaarrot.sock");

        let resp = round_trip(
            &ipc_sock,
            &Request::Park {
                path: sites_root.clone(),
            },
        )
        .await;
        assert!(matches!(resp, Response::Ok), "park got {resp:?}");

        let resp = round_trip(
            &ipc_sock,
            &Request::SetSecure {
                name: "blog".into(),
                secure: true,
            },
        )
        .await;
        assert!(matches!(resp, Response::Ok), "set_secure got {resp:?}");

        match round_trip(&ipc_sock, &Request::ListSites).await {
            Response::Sites { sites } => {
                let blog = sites
                    .iter()
                    .find(|s| s.site.name() == "blog")
                    .expect("blog present");
                assert!(blog.site.secure(), "blog should be secure");
                assert_eq!(
                    blog.site.kind(),
                    kaarrot_core::domain::SiteKind::Parked,
                    "blog must stay parked"
                );
            }
            other => panic!("expected Sites, got {other:?}"),
        }

        let on_disk = std::fs::read_to_string(&cfg_path).expect("config file written");
        assert!(
            on_disk.contains("[[overrides]]"),
            "expected an `[[overrides]]` table in {on_disk}"
        );
        assert!(
            on_disk.contains("secure = true"),
            "expected `secure = true` in {on_disk}"
        );
        assert!(
            !on_disk.contains("[[linked]]"),
            "blog must not be promoted to a linked site: {on_disk}"
        );

        shutdown_tx.send_replace(true);
        let _ = tokio::time::timeout(Duration::from_secs(10), daemon_task).await;
    }

    async fn round_trip(sock: &std::path::Path, req: &Request) -> Response {
        let name = sock.to_fs_name::<GenericFilePath>().unwrap();
        let stream = IpcStream::connect(name).await.expect("connect");
        let (reader, writer) = stream.split();
        let mut reader = reader;
        let mut writer = writer;
        write_message(&mut writer, req, DEFAULT_MAX_FRAME)
            .await
            .expect("write");
        let mut decoder = FrameDecoder::new();
        read_message(&mut reader, &mut decoder)
            .await
            .expect("read")
            .expect("response")
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn boot_ping_shutdown_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = make_dirs(tmp.path());
        let cfg = default_config();
        let cfg_path = dirs.config.join("kaarrot.toml");

        let daemon = kaarrotd::base::startup::bring_up_with_dirs(dirs.clone(), cfg, cfg_path.clone())
            .await
            .expect("bring_up_with_dirs");

        let ipc_sock = dirs.runtime.join("kaarrot.sock");
        assert!(ipc_sock.exists(), "IPC socket should be bound");

        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let daemon_for_task = daemon;
        let daemon_task =
            tokio::spawn(async move { drive_subsystems(daemon_for_task, shutdown_rx).await });

        tokio::time::sleep(Duration::from_millis(100)).await;

        let name = ipc_sock.as_path().to_fs_name::<GenericFilePath>().unwrap();
        let stream = IpcStream::connect(name).await.expect("connect IPC socket");
        let (reader, writer) = stream.split();
        let mut reader = reader;
        let mut writer = writer;

        write_message(&mut writer, &Request::Ping, DEFAULT_MAX_FRAME)
            .await
            .expect("write Ping");
        let mut decoder = FrameDecoder::new();
        let resp: Option<Response> = read_message(&mut reader, &mut decoder).await.unwrap();
        assert!(matches!(resp, Some(Response::Pong)));

        shutdown_tx.send_replace(true);
        let exit_result = tokio::time::timeout(Duration::from_secs(10), daemon_task)
            .await
            .expect("daemon should shut down within 10s")
            .expect("daemon task panicked");
        assert!(exit_result.is_ok(), "daemon exit was Err: {exit_result:?}");
    }

    async fn drive_subsystems(
        daemon: kaarrotd::base::startup::Daemon,
        shutdown_rx: watch::Receiver<bool>,
    ) -> Result<(), kaarrotd::base::error::DaemonError> {
        let dns_handle = {
            let bound = daemon.dns_bound.expect("test daemon binds its DNS sockets");
            let responder = kaarrot_dns::Responder::new(daemon.dns_tld.clone());
            let mut rx = shutdown_rx.clone();
            tokio::spawn(async move {
                bound
                    .serve(responder, kaarrot_dns::AnswerAddrs::loopback(), async move {
                        let _ = rx.changed().await;
                    })
                    .await
            })
        };
        let proxy_handle = {
            let resolver = Arc::new(kaarrotd::base::backend_resolver::DaemonBackendResolver {
                php_manager: daemon.php_manager.clone(),
                wordpress_sites: daemon.state.wordpress_sites.clone(),
            });
            let https = kaarrot_proxy::HttpsBinding {
                listener: daemon
                    .https_listener
                    .expect("test daemon binds its https listener"),
                public_port: daemon.state.redirect_https_port.clone(),
                cert_store: daemon.cert_store.clone(),
            };
            let router = daemon.state.router.clone();
            let login_tokens = daemon.state.wordpress_login_tokens.clone();
            let login_prepend_script = daemon.state.wordpress_login_prepend_script.clone();
            let mut rx = shutdown_rx.clone();
            tokio::spawn(kaarrot_proxy::ProxyServer::serve(
                daemon
                    .http_listener
                    .expect("test daemon binds its http listener"),
                Some(https),
                router,
                resolver,
                login_tokens,
                login_prepend_script,
                daemon.state.symlink_protection.clone(),
                std::sync::Arc::new(kaarrot_proxy::ProxyClientTls::new(
                    kaarrot_proxy::ProxyClientTls::no_verify_config().unwrap(),
                    kaarrot_proxy::ProxyClientTls::no_verify_config().unwrap(),
                )),
                false,
                async move {
                    let _ = rx.changed().await;
                },
            ))
        };
        let ipc_handle = tokio::spawn(kaarrotd::base::ipc_server::run(
            daemon.ipc_listener,
            daemon.state.clone(),
            shutdown_rx.clone(),
        ));

        let _ = tokio::time::timeout(Duration::from_secs(10), dns_handle).await;
        let _ = tokio::time::timeout(Duration::from_secs(10), proxy_handle).await;
        let _ = tokio::time::timeout(Duration::from_secs(5), ipc_handle).await;

        {
            let mut mgr = daemon.php_manager.lock().await;
            let _ = mgr.shutdown().await;
        }
        drop(daemon.lock);
        let _ = (
            daemon.config_path,
            daemon.dirs,
            daemon.dns_addr,
            daemon.state,
        );
        Ok(())
    }
}
