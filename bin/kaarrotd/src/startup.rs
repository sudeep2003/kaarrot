use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result};

use kaarrot_platform::ctx::Ctx;
use kaarrot_services::mailpit::{MailSink, DEFAULT_PORT as MAIL_SMTP_PORT};
use kaarrot_services::Orchestrator;
use kaarrot_tls::CertManager;
use crate::state::AppState;

const CA_BUNDLE_FILE: &str = "cacert.pem";

const MAIL_DIR: &str = "mail";

const MAIL_STOP_BUDGET: Duration = Duration::from_secs(2);

const PEM_CERT_BEGIN: &str = "-----BEGIN CERTIFICATE-----";

pub async fn bootstrap(ctx: &Ctx) -> Result<AppState> {
    let db = kaarrot_db::sqlite::initialize(ctx).await?;

    match kaarrot_binaries::adopt_orphaned_installs(ctx, &db).await {
        Ok(adopted) if !adopted.is_empty() => {
            tracing::info!("Adopted orphaned installs: {adopted:?}");
        }
        Ok(_) => {}
        Err(e) => tracing::warn!("Could not scan for orphaned installs: {e}"),
    }

    match kaarrot_binaries::validate_installs(&db).await {
        Ok(removed) if !removed.is_empty() => {
            tracing::warn!("Dropped stale binary rows: {removed:?}");
        }
        Ok(_) => {}
        Err(e) => tracing::warn!("Could not validate installs: {e}"),
    }

    let orchestrator = Arc::new(Orchestrator::new());
    let certs = Arc::new(CertManager::new());

    if let Err(e) = orchestrator.hydrate_from_db(&db).await {
        tracing::warn!("Orchestrator hydrate skipped: {e}");
    }
    if let Err(e) = hydrate_php_version(&db, &orchestrator).await {
        tracing::warn!("PHP active version hydrate skipped: {e}");
    }
    if let Err(e) = kaarrot_tls::hydrate_certs_from_db(&db, &certs).await {
        tracing::warn!("CertManager hydrate skipped: {e}");
    }
    match certs.load_or_create(ctx).await {
        Ok(_) => {
            reissue_stale_site_certs(ctx, &db, &certs).await;
            ensure_placeholder_cert(ctx, &certs, &orchestrator).await;
        }
        Err(e) => tracing::warn!("the local certificate authority is unavailable: {e:#}"),
    }

    ensure_php_ca_bundle(ctx).await;

    let mail = open_mail_store(ctx)?;
    start_mail_capture(ctx, &orchestrator, &mail).await;
    crate::state::publish_mail_store(&mail);

    let watcher = Arc::new(kaarrot_watcher::Watcher::new());
    let wp_login = start_wordpress_login(ctx);
    let dumps = start_dump_capture(ctx);

    Ok(AppState {
        db,
        orchestrator,
        certs,
        watcher,
        mail,
        wp_login,
        dumps,
        tunnels: Arc::new(kaarrot_tunnel::Tunnels::new()),
        workers: Arc::new(kaarrot_projects::workers::Workers::new()),
        shutdown_requested: tokio::sync::Notify::new(),
    })
}

fn start_dump_capture(ctx: &Ctx) -> Arc<crate::dumps::DumpStore> {
    let store = Arc::new(crate::dumps::DumpStore::new());

    crate::dumps::clear_endpoint(ctx);

    if let Err(e) = crate::dumps::write_script(ctx) {
        tracing::warn!("live request capture unavailable this boot: {e}");
        return store;
    }

    let (ctx, collector_store) = (ctx.clone(), Arc::clone(&store));
    tokio::spawn(async move {
        if let Err(e) = crate::dumps::serve(&ctx, collector_store).await {
            tracing::warn!("dump collector stopped: {e}");
        }
    });
    store
}

fn start_wordpress_login(ctx: &Ctx) -> Arc<crate::wp_login::LoginTokenRegistry> {
    let registry = Arc::new(crate::wp_login::LoginTokenRegistry::new());

    crate::wp_login::clear_endpoint(ctx);

    if let Err(e) = crate::wp_login::write_script(ctx) {
        tracing::warn!("WordPress one-click login unavailable this boot: {e}");
        return registry;
    }

    let (ctx, listener_registry) = (ctx.clone(), Arc::clone(&registry));
    tokio::spawn(async move {
        if let Err(e) = crate::wp_login::serve(&ctx, listener_registry).await {
            tracing::warn!("WordPress login redemption listener stopped: {e}");
        }
    });
    registry
}

fn open_mail_store(ctx: &Ctx) -> Result<Arc<kaarrot_mail::Store>> {
    let dir = ctx.app_data_dir()?.join(MAIL_DIR);
    let store = kaarrot_mail::Store::open(dir.clone())
        .with_context(|| format!("could not open the captured-mail store at {}", dir.display()))?;
    tracing::debug!("captured mail stored under {}", dir.display());
    Ok(Arc::new(store))
}

async fn start_mail_capture(ctx: &Ctx, orchestrator: &Orchestrator, store: &Arc<kaarrot_mail::Store>) {
    let sink = Arc::new(BuiltinMailSink::new(ctx.clone(), Arc::clone(store), MAIL_SMTP_PORT));
    orchestrator.mailpit.attach(sink).await;
    match orchestrator.mailpit.start(ctx).await {
        Ok(_status) => tracing::info!("mail capture listening on 127.0.0.1:{MAIL_SMTP_PORT}"),
        Err(e) => tracing::warn!("mail capture is not running: {e:#}"),
    }
}

struct BuiltinMailSink {
    ctx: Ctx,
    store: Arc<kaarrot_mail::Store>,
    port: u16,
    serving: tokio::sync::Mutex<Option<Serving>>,
}

struct Serving {
    shutdown: tokio::sync::oneshot::Sender<()>,
    task: tokio::task::JoinHandle<()>,
    announcer: tokio::task::JoinHandle<()>,
}

impl BuiltinMailSink {
    fn new(ctx: Ctx, store: Arc<kaarrot_mail::Store>, port: u16) -> Self {
        Self {
            ctx,
            store,
            port,
            serving: tokio::sync::Mutex::new(None),
        }
    }

    fn announce_captures(ctx: Ctx, store: &kaarrot_mail::Store) -> tokio::task::JoinHandle<()> {
        let mut captured = store.subscribe();
        tokio::spawn(async move {
            loop {
                match captured.recv().await {
                    Ok(summary) => ctx.emit(kaarrot_ipc::Event::MailReceived(
                        kaarrot_ipc::event::MailReceived {
                            id: summary.id,
                            subject: summary.subject,
                            from: summary.from,
                            to: summary.to,
                            date_epoch: summary.date_epoch,
                        },
                    )),
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                        tracing::debug!("mail capture announcements fell behind by {n}");
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        })
    }
}

#[async_trait::async_trait]
impl MailSink for BuiltinMailSink {
    async fn start(&self) -> Result<()> {
        let mut serving = self.serving.lock().await;
        if serving.as_ref().is_some_and(|s| !s.task.is_finished()) {
            return Ok(());
        }
        *serving = None;

        kaarrot_services::ports::ensure_port_available("127.0.0.1", self.port, "Mail capture")?;
        let listener = kaarrot_mail::bind(self.port).await?;
        let (shutdown, signal) = tokio::sync::oneshot::channel::<()>();
        let announcer = Self::announce_captures(self.ctx.clone(), &self.store);
        let store = Arc::clone(&self.store);
        let task = tokio::spawn(async move {
            let stopped = async move {
                let _ = signal.await;
            };
            if let Err(e) = kaarrot_mail::serve(listener, store, stopped).await {
                tracing::warn!("mail capture server ended with an error: {e}");
            }
        });
        *serving = Some(Serving {
            shutdown,
            task,
            announcer,
        });
        Ok(())
    }

    async fn stop(&self) -> Result<()> {
        let Some(serving) = self.serving.lock().await.take() else {
            return Ok(());
        };
        serving.announcer.abort();
        let _ = serving.shutdown.send(());
        if tokio::time::timeout(MAIL_STOP_BUDGET, serving.task)
            .await
            .is_err()
        {
            tracing::warn!(
                "mail capture did not stop within {}s; port {} may still be held",
                MAIL_STOP_BUDGET.as_secs(),
                self.port
            );
        }
        Ok(())
    }

    async fn is_listening(&self) -> bool {
        self.serving
            .lock()
            .await
            .as_ref()
            .is_some_and(|s| !s.task.is_finished())
    }
}

async fn ensure_php_ca_bundle(ctx: &Ctx) {
    let Ok(data_dir) = ctx.app_data_dir() else {
        return;
    };
    let ca_path = kaarrot_tls::local_ca::root_ca_path(ctx).ok();
    let outcome = tokio::task::spawn_blocking(move || {
        let ca_pem = read_ca_pem_at(&ca_path?)?;
        let roots = host_root_bundle();
        build_php_ca_bundle(&data_dir, &ca_pem, roots.as_deref())
    })
    .await;
    match outcome {
        Ok(Some(path)) => tracing::debug!(
            "PHP CA bundle is current at {} — HTTPS to local sites will verify",
            path.display()
        ),
        Ok(None) => {}
        Err(e) => tracing::warn!("PHP CA bundle task failed: {e}"),
    }
}

fn host_root_bundle() -> Option<String> {
    use kaarrot_platform::{ActiveTrustStore, TrustStore as _};

    match ActiveTrustStore.system_root_bundle() {
        Ok(roots) => roots,
        Err(e) => {
            tracing::warn!("reading host CA roots failed ({e}); PHP keeps its default trust store");
            None
        }
    }
}

async fn reissue_stale_site_certs(ctx: &Ctx, db: &sqlx::SqlitePool, certs: &CertManager) {
    let domains: Vec<String> =
        match sqlx::query_scalar("SELECT domain FROM projects WHERE ssl_enabled = 1")
            .fetch_all(db)
            .await
        {
            Ok(domains) => domains,
            Err(e) => {
                tracing::warn!("could not list sites with HTTPS to check their certificates: {e}");
                return;
            }
        };
    for domain in domains {
        if let Err(e) = kaarrot_tls::local_ca::ensure_cert(ctx, certs, &domain).await {
            tracing::warn!("could not issue a current certificate for {domain}: {e:#}");
        }
    }
}

async fn ensure_placeholder_cert(ctx: &Ctx, certs: &CertManager, orchestrator: &Orchestrator) {
    let host = kaarrot_vhost::PLACEHOLDER_SSL_HOST;
    match kaarrot_tls::local_ca::ensure_cert(ctx, certs, host).await {
        Ok(pair) => {
            orchestrator
                .apache
                .set_default_tls(pair.cert_path.clone(), pair.key_path.clone())
                .await;
            orchestrator
                .nginx
                .set_default_tls(pair.cert_path, pair.key_path)
                .await;
        }
        Err(e) => tracing::warn!(
            "could not issue the certificate for the default HTTPS site ({host}): {e:#}"
        ),
    }
}

fn read_ca_pem_at(path: &Path) -> Option<String> {
    match std::fs::read_to_string(path) {
        Ok(pem) if pem.contains(PEM_CERT_BEGIN) => Some(pem),
        Ok(_) => {
            tracing::warn!("{} is not a PEM certificate; ignoring", path.display());
            None
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            tracing::debug!(
                "no local CA at {} yet — issue a certificate first",
                path.display()
            );
            None
        }
        Err(e) => {
            tracing::warn!("could not read {}: {e}", path.display());
            None
        }
    }
}

fn build_php_ca_bundle(data_dir: &Path, ca_cert_pem: &str, roots: Option<&str>) -> Option<PathBuf> {
    let path = data_dir.join(CA_BUNDLE_FILE);
    let Some(roots_pem) = roots.filter(|r| r.contains(PEM_CERT_BEGIN)) else {
        return reuse_existing_php_ca_bundle(&path, ca_cert_pem);
    };
    let bundle = kaarrot_tls::compose_ca_bundle(roots_pem, ca_cert_pem);

    if let Err(e) = std::fs::create_dir_all(data_dir) {
        tracing::warn!("could not create {} for the PHP CA bundle: {e}", data_dir.display());
        return None;
    }
    if let Err(e) = kaarrot_platform::atomic_write(&path, bundle.as_bytes()) {
        tracing::warn!("could not write the PHP CA bundle {}: {e}", path.display());
        return None;
    }
    tracing::info!(
        "wrote the PHP CA bundle (host roots + local CA) to {}",
        path.display()
    );
    Some(path)
}

fn reuse_existing_php_ca_bundle(path: &Path, ca_cert_pem: &str) -> Option<PathBuf> {
    let ca = ca_cert_pem.trim();
    let existing = std::fs::read_to_string(path).ok()?;
    let cert_blocks = existing.matches(PEM_CERT_BEGIN).count();
    if !ca.is_empty() && existing.contains(ca) && cert_blocks >= 2 {
        tracing::debug!(
            "host CA roots unavailable; keeping the existing PHP CA bundle at {}",
            path.display()
        );
        return Some(path.to_path_buf());
    }
    tracing::debug!(
        "no host CA roots and no reusable bundle; leaving PHP's default trust store in place"
    );
    None
}

async fn hydrate_php_version(db: &sqlx::SqlitePool, orchestrator: &Orchestrator) -> Result<()> {
    if let Some(root) = kaarrot_php::active_install_root(db).await? {
        orchestrator.php.set_install_root(root).await;
    }
    Ok(())
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    const CA: &str = "-----BEGIN CERTIFICATE-----\nLOCALCA\n-----END CERTIFICATE-----\n";
    const ROOTS: &str = "-----BEGIN CERTIFICATE-----\nPUBLICROOT\n-----END CERTIFICATE-----\n";

    #[test]
    fn bundle_path_matches_the_reader_in_kaarrot_vhost() {
        let tmp = tempfile::tempdir().unwrap();
        let ctx = kaarrot_platform::ctx::Ctx::with_dirs(
            tmp.path().to_path_buf(),
            None,
            Arc::new(kaarrot_platform::ctx::NullSink),
        );
        let reader = kaarrot_vhost::php::ca_bundle_path(&ctx).unwrap();
        assert_eq!(reader, tmp.path().join(CA_BUNDLE_FILE));
    }

    #[test]
    fn with_roots_it_writes_a_bundle_holding_both_certificates() {
        let tmp = tempfile::tempdir().unwrap();
        let out = build_php_ca_bundle(tmp.path(), CA, Some(ROOTS)).expect("bundle should be written");

        assert_eq!(out, tmp.path().join(CA_BUNDLE_FILE));
        let body = std::fs::read_to_string(&out).unwrap();
        assert!(body.contains("PUBLICROOT"), "{body}");
        assert!(body.contains("LOCALCA"), "{body}");
        assert_eq!(body.matches(PEM_CERT_BEGIN).count(), 2);
    }

    #[test]
    fn it_creates_the_data_dir_when_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("not-yet");
        let out = build_php_ca_bundle(&data, CA, Some(ROOTS)).expect("bundle should be written");
        assert!(out.is_file());
    }

    #[test]
    fn without_roots_it_writes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(build_php_ca_bundle(tmp.path(), CA, None).is_none());
        assert!(!tmp.path().join(CA_BUNDLE_FILE).exists());
    }

    #[test]
    fn roots_without_a_certificate_block_are_treated_as_absent() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(build_php_ca_bundle(tmp.path(), CA, Some("garbage, no cert block")).is_none());
        assert!(!tmp.path().join(CA_BUNDLE_FILE).exists());
    }

    #[test]
    fn a_good_existing_bundle_is_reused_unchanged_when_roots_go_away() {
        let tmp = tempfile::tempdir().unwrap();
        let good = build_php_ca_bundle(tmp.path(), CA, Some(ROOTS)).unwrap();
        let before = std::fs::read_to_string(&good).unwrap();

        let reused = build_php_ca_bundle(tmp.path(), CA, None);

        assert_eq!(reused.as_deref(), Some(good.as_path()));
        assert_eq!(std::fs::read_to_string(&good).unwrap(), before, "must not rewrite");
    }

    #[test]
    fn a_ca_only_or_stale_bundle_is_not_reused() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(CA_BUNDLE_FILE);

        std::fs::write(&path, CA).unwrap();
        assert!(build_php_ca_bundle(tmp.path(), CA, None).is_none());

        std::fs::write(
            &path,
            format!("{ROOTS}-----BEGIN CERTIFICATE-----\nOLDCA\n-----END CERTIFICATE-----\n"),
        )
        .unwrap();
        assert!(build_php_ca_bundle(tmp.path(), CA, None).is_none());
    }

    #[derive(Default)]
    struct RecordingSink(std::sync::Mutex<Vec<kaarrot_ipc::Event>>);

    impl kaarrot_platform::ctx::EventSink for RecordingSink {
        fn emit(&self, event: kaarrot_ipc::Event) {
            if let Ok(mut events) = self.0.lock() {
                events.push(event);
            }
        }
    }

    impl RecordingSink {
        fn received_subjects(&self) -> Vec<String> {
            self.0
                .lock()
                .map(|events| {
                    events
                        .iter()
                        .filter_map(|e| match e {
                            kaarrot_ipc::Event::MailReceived(m) => Some(m.subject.clone()),
                            _ => None,
                        })
                        .collect()
                })
                .unwrap_or_default()
        }
    }

    fn recording_ctx(dir: &Path) -> (Ctx, Arc<RecordingSink>) {
        let sink = Arc::new(RecordingSink::default());
        let ctx = Ctx::with_dirs(dir.to_path_buf(), None, Arc::clone(&sink) as Arc<dyn kaarrot_platform::ctx::EventSink>);
        (ctx, sink)
    }

    fn null_ctx(dir: &Path) -> Ctx {
        Ctx::with_dirs(dir.to_path_buf(), None, Arc::new(kaarrot_platform::ctx::NullSink))
    }

    #[tokio::test]
    async fn the_mail_sink_binds_captures_and_then_releases_its_port() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let tmp = tempfile::tempdir().unwrap();
        let store = Arc::new(kaarrot_mail::Store::open(tmp.path().to_path_buf()).unwrap());
        let (ctx, events) = recording_ctx(tmp.path());

        let probe = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = probe.local_addr().unwrap().port();
        drop(probe);

        let sink = BuiltinMailSink::new(ctx, Arc::clone(&store), port);
        sink.start().await.unwrap();
        assert!(sink.is_listening().await);
        sink.start().await.unwrap();

        let mut client = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        let mut buf = [0u8; 512];
        let n = client.read(&mut buf).await.unwrap();
        assert!(buf[..n].starts_with(b"220 "), "expected an SMTP greeting");
        for line in [
            "EHLO kaarrot\r\n",
            "MAIL FROM:<a@b.c>\r\n",
            "RCPT TO:<d@e.f>\r\n",
            "DATA\r\n",
        ] {
            client.write_all(line.as_bytes()).await.unwrap();
            let _ = client.read(&mut buf).await.unwrap();
        }
        client
            .write_all(b"Subject: Hello\r\n\r\nWorld\r\n.\r\n")
            .await
            .unwrap();
        let n = client.read(&mut buf).await.unwrap();
        assert!(buf[..n].starts_with(b"250 "), "message should be accepted");
        client.write_all(b"QUIT\r\n").await.unwrap();

        assert_eq!(store.count().await, 1);
        assert_eq!(store.list().await[0].subject, "Hello");

        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while events.received_subjects().is_empty() && std::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(events.received_subjects(), vec!["Hello".to_string()]);

        sink.stop().await.unwrap();
        assert!(!sink.is_listening().await);
        tokio::net::TcpListener::bind(("127.0.0.1", port))
            .await
            .expect("stop must release the port");
    }

    #[tokio::test]
    async fn stopping_a_mail_sink_that_never_started_is_a_no_op() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Arc::new(kaarrot_mail::Store::open(tmp.path().to_path_buf()).unwrap());
        let sink = BuiltinMailSink::new(null_ctx(tmp.path()), store, 1);
        assert!(!sink.is_listening().await);
        sink.stop().await.unwrap();
    }

    #[test]
    fn a_missing_ca_file_reads_as_none_rather_than_erroring() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(read_ca_pem_at(&tmp.path().join("root-ca.pem")).is_none());
    }

    #[test]
    fn a_present_ca_file_reads_back_and_a_non_pem_one_does_not() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("root-ca.pem");

        std::fs::write(&path, CA).unwrap();
        assert_eq!(read_ca_pem_at(&path).as_deref(), Some(CA));

        std::fs::write(&path, "not a certificate").unwrap();
        assert!(read_ca_pem_at(&path).is_none());
    }
}
