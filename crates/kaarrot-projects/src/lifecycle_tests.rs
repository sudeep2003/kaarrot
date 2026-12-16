#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use sqlx::{Row, SqlitePool};

use kaarrot_core::{
    CreateProjectInput, DbEngine, LaravelDatabase, LaravelSetupOptions, UpdateProjectInput,
    WorkerKind,
};
use kaarrot_ipc::Event;
use kaarrot_platform::ctx::{Ctx, EventSink};

use super::steps::{
    AppSetupOutcome, AppSetupRequest, CertPaths, DbCreateError, LifecycleSteps, TemplateRequest,
    UrlSyncRequest, VhostRequest,
};
use super::{create_project_with, delete_project_with, update_project_with};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Stage {
    QuickAppPreflight,
    CreateDirectory,
    InstallTemplate,
    CreateDatabase,
    AppSetup,
    IssueCert,
    WriteVhosts,
    WriteHosts,
    RemoveVhosts,
    RemoveCert,
    DropDatabase,
    RemoveDirectory,
}

#[derive(Default)]
struct Ledger {
    calls: Vec<(Stage, String)>,
    engines: Vec<(Stage, DbEngine)>,
    databases: Vec<String>,
    certs: Vec<String>,
    vhosts: Vec<String>,
    hosts: Vec<String>,
    workers_stopped: Vec<String>,
    workers_resumed: Vec<(String, Vec<WorkerKind>)>,
    workers_restarted: Vec<String>,
}

impl Ledger {
    fn stages(&self) -> Vec<Stage> {
        self.calls.iter().map(|(s, _)| *s).collect()
    }

    fn ran(&self, stage: Stage) -> bool {
        self.calls.iter().any(|(s, _)| *s == stage)
    }

    fn engines_at(&self, stage: Stage) -> Vec<DbEngine> {
        self.engines
            .iter()
            .filter(|(s, _)| *s == stage)
            .map(|(_, e)| *e)
            .collect()
    }
}

struct FakeSteps {
    ledger: Arc<Mutex<Ledger>>,
    failures: Vec<(Stage, String)>,
    existing_certs: Vec<String>,
    failing_vhost_writes: Mutex<usize>,
    taken_database_names: Mutex<usize>,
    during_hosts_write: Option<(SqlitePool, &'static str)>,
    missing_engines: Vec<DbEngine>,
    live_workers: Vec<WorkerKind>,
}

impl FakeSteps {
    fn new() -> Self {
        Self {
            ledger: Arc::new(Mutex::new(Ledger::default())),
            failures: Vec::new(),
            existing_certs: Vec::new(),
            failing_vhost_writes: Mutex::new(0),
            taken_database_names: Mutex::new(0),
            during_hosts_write: None,
            missing_engines: Vec::new(),
            live_workers: Vec::new(),
        }
    }

    fn with_live_workers(mut self, kinds: &[WorkerKind]) -> Self {
        self.live_workers = kinds.to_vec();
        self
    }

    fn without_engine(mut self, engine: DbEngine) -> Self {
        self.missing_engines.push(engine);
        self
    }

    fn with_taken_database_names(self, count: usize) -> Self {
        if let Ok(mut taken) = self.taken_database_names.lock() {
            *taken = count;
        }
        self
    }

    fn running_during_hosts_write(mut self, db: &SqlitePool, sql: &'static str) -> Self {
        self.during_hosts_write = Some((db.clone(), sql));
        self
    }

    fn failing_at(stage: Stage, message: &str) -> Self {
        Self::new().and_failing_at(stage, message)
    }

    fn and_failing_at(mut self, stage: Stage, message: &str) -> Self {
        self.failures.push((stage, message.to_owned()));
        self
    }

    fn with_existing_cert(mut self, domain: &str) -> Self {
        self.existing_certs.push(domain.to_owned());
        self.with(|l| l.certs.push(domain.to_owned()));
        self
    }

    fn ledger(&self) -> Arc<Mutex<Ledger>> {
        Arc::clone(&self.ledger)
    }

    fn record(&self, stage: Stage, subject: &str) {
        if let Ok(mut ledger) = self.ledger.lock() {
            ledger.calls.push((stage, subject.to_owned()));
        }
    }

    fn injected(&self, stage: Stage) -> Option<String> {
        self.failures
            .iter()
            .find(|(s, _)| *s == stage)
            .map(|(_, m)| m.clone())
    }

    fn gate(&self, stage: Stage, subject: &str) -> Result<(), String> {
        self.record(stage, subject);
        match self.injected(stage) {
            Some(message) => Err(message),
            None => Ok(()),
        }
    }

    fn with(&self, f: impl FnOnce(&mut Ledger)) {
        if let Ok(mut ledger) = self.ledger.lock() {
            f(&mut ledger);
        }
    }
}

#[async_trait]
impl LifecycleSteps for FakeSteps {
    async fn ensure_services_for_quick_app(
        &self,
        app_type: &str,
        engine: Option<DbEngine>,
    ) -> Result<(), String> {
        if let Some(engine) = engine {
            self.with(|l| l.engines.push((Stage::QuickAppPreflight, engine)));
        }
        self.gate(Stage::QuickAppPreflight, app_type)
    }

    async fn ensure_php_cli(&self, _php_version: &str) -> Result<(), String> {
        Ok(())
    }

    async fn path_exists(&self, path: &Path) -> bool {
        tokio::fs::try_exists(path).await.unwrap_or(true)
    }

    async fn create_dir_all(&self, path: &Path) -> Result<(), String> {
        self.gate(Stage::CreateDirectory, &path.display().to_string())?;
        tokio::fs::create_dir_all(path)
            .await
            .map_err(|e| e.to_string())
    }

    async fn remove_dir_all(&self, path: &Path) -> Result<(), String> {
        self.gate(Stage::RemoveDirectory, &path.display().to_string())?;
        match tokio::fs::remove_dir_all(path).await {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }

    async fn install_template(&self, req: TemplateRequest<'_>) -> Result<Option<String>, String> {
        self.gate(Stage::InstallTemplate, req.app_type)?;
        tokio::fs::write(req.root_path.join("index.php"), "<?php // scaffolded\n")
            .await
            .map_err(|e| e.to_string())?;
        Ok(None)
    }

    async fn run_app_setup(&self, req: AppSetupRequest<'_>) -> Result<AppSetupOutcome, String> {
        self.with(|l| l.engines.push((Stage::AppSetup, req.database_engine)));
        self.gate(Stage::AppSetup, req.app_type)?;
        Ok(AppSetupOutcome::default())
    }

    async fn sync_site_urls(&self, _req: UrlSyncRequest<'_>) -> Result<(), String> {
        Ok(())
    }

    async fn engine_installed(&self, engine: DbEngine) -> bool {
        !self.missing_engines.contains(&engine)
    }

    async fn create_database(&self, engine: DbEngine, name: &str) -> Result<(), DbCreateError> {
        self.with(|l| l.engines.push((Stage::CreateDatabase, engine)));
        self.record(Stage::CreateDatabase, name);
        if let Some(message) = self.injected(Stage::CreateDatabase) {
            return Err(if message == "exists" {
                DbCreateError::AlreadyExists
            } else {
                DbCreateError::Other(message)
            });
        }
        if let Ok(mut taken) = self.taken_database_names.lock() {
            if *taken > 0 {
                *taken -= 1;
                return Err(DbCreateError::AlreadyExists);
            }
        }
        let mut exists = false;
        self.with(|l| exists = l.databases.iter().any(|d| d == name));
        if exists {
            return Err(DbCreateError::AlreadyExists);
        }
        self.with(|l| l.databases.push(name.to_owned()));
        Ok(())
    }

    async fn drop_database(&self, engine: DbEngine, name: &str) -> Result<(), String> {
        self.with(|l| l.engines.push((Stage::DropDatabase, engine)));
        self.gate(Stage::DropDatabase, name)?;
        self.with(|l| l.databases.retain(|d| d != name));
        Ok(())
    }

    async fn existing_cert(&self, domain: &str) -> Result<Option<CertPaths>, String> {
        let issued = self
            .ledger
            .lock()
            .map(|l| l.certs.iter().any(|d| d == domain))
            .unwrap_or(false);
        if issued || self.existing_certs.iter().any(|d| d == domain) {
            return Ok(Some(CertPaths {
                cert_path: format!("certs/{domain}/cert.pem"),
                key_path: format!("certs/{domain}/key.pem"),
            }));
        }
        Ok(None)
    }

    async fn issue_cert(&self, domain: &str) -> Result<CertPaths, String> {
        self.gate(Stage::IssueCert, domain)?;
        self.with(|l| {
            if !l.certs.iter().any(|d| d == domain) {
                l.certs.push(domain.to_owned());
            }
        });
        Ok(CertPaths {
            cert_path: format!("certs/{domain}/cert.pem"),
            key_path: format!("certs/{domain}/key.pem"),
        })
    }

    async fn remove_cert(&self, domain: &str) -> Result<(), String> {
        self.gate(Stage::RemoveCert, domain)?;
        self.with(|l| l.certs.retain(|d| d != domain));
        Ok(())
    }

    async fn write_vhosts(&self, req: VhostRequest<'_>) -> Result<(), String> {
        let should_fail = match self.failing_vhost_writes.lock() {
            Ok(mut remaining) if *remaining > 0 => {
                *remaining -= 1;
                true
            }
            _ => false,
        };
        self.record(Stage::WriteVhosts, req.domain);
        if should_fail {
            return Err("Failed to write Apache vhost: disk full".into());
        }
        if let Some(message) = self.injected(Stage::WriteVhosts) {
            return Err(message);
        }
        self.with(|l| {
            if !l.vhosts.iter().any(|d| d == req.domain) {
                l.vhosts.push(req.domain.to_owned());
            }
        });
        Ok(())
    }

    async fn remove_vhosts(&self, domain: &str) -> Result<(), String> {
        self.gate(Stage::RemoveVhosts, domain)?;
        self.with(|l| l.vhosts.retain(|d| d != domain));
        Ok(())
    }

    async fn add_hosts_entries(&self, hostnames: &[String]) -> Result<(), String> {
        self.gate(Stage::WriteHosts, &hostnames.join(","))?;
        if let Some((db, sql)) = &self.during_hosts_write {
            sqlx::query(*sql).execute(db).await.map_err(|e| e.to_string())?;
        }
        self.with(|l| {
            for host in hostnames {
                if !l.hosts.contains(host) {
                    l.hosts.push(host.clone());
                }
            }
        });
        Ok(())
    }

    async fn replace_hosts_entries(&self, old: &[String], new: &[String]) -> Result<(), String> {
        self.gate(Stage::WriteHosts, &new.join(","))?;
        self.with(|l| {
            l.hosts.retain(|h| !old.contains(h));
            for host in new {
                if !l.hosts.contains(host) {
                    l.hosts.push(host.clone());
                }
            }
        });
        Ok(())
    }

    async fn remove_hosts_entries(&self, hostnames: &[String]) -> Result<(), String> {
        self.gate(Stage::WriteHosts, &hostnames.join(","))?;
        self.with(|l| l.hosts.retain(|h| !hostnames.contains(h)));
        Ok(())
    }

    async fn restart_web_servers(&self) -> Result<(), String> {
        Ok(())
    }

    async fn reload_web_servers(&self) {}

    async fn ensure_php_running(&self, _version: &str) -> Result<(), String> {
        Ok(())
    }

    async fn stop_workers(&self, project_id: &str) -> Vec<WorkerKind> {
        self.with(|l| l.workers_stopped.push(project_id.to_owned()));
        self.live_workers.clone()
    }

    async fn resume_workers(&self, project_id: &str, kinds: &[WorkerKind]) {
        self.with(|l| l.workers_resumed.push((project_id.to_owned(), kinds.to_vec())));
    }

    async fn restart_workers(&self, project_id: &str) {
        self.with(|l| l.workers_restarted.push(project_id.to_owned()));
    }

    async fn forget_worker_logs(&self, _project_id: &str) {}
}

async fn memory_db() -> SqlitePool {
    let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
    kaarrot_db::sqlite::MIGRATOR.run(&pool).await.unwrap();
    pool
}

#[derive(Default)]
struct RecordingSink(Mutex<Vec<Event>>);

impl EventSink for RecordingSink {
    fn emit(&self, event: Event) {
        if let Ok(mut events) = self.0.lock() {
            events.push(event);
        }
    }
}

impl RecordingSink {
    fn warnings(&self) -> Vec<String> {
        self.0
            .lock()
            .map(|events| {
                events
                    .iter()
                    .filter_map(|e| match e {
                        Event::ProjectWarning(w) => Some(w.message.clone()),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}

fn ctx_in(root: &Path) -> Ctx {
    ctx_with_sink(root, Arc::new(RecordingSink::default()))
}

fn ctx_with_sink(root: &Path, sink: Arc<RecordingSink>) -> Ctx {
    Ctx::with_dirs(root.join("data"), Some(root.join("home")), sink)
}

fn create_input(name: &str) -> CreateProjectInput {
    CreateProjectInput {
        name: name.to_owned(),
        php_version: "8.3".to_owned(),
        root_path: None,
        ssl_enabled: Some(false),
        app_type: Some("blank".to_owned()),
        wordpress: None,
        laravel: None,
        extra_domains: None,
    }
}

fn rename_to(id: &str, name: &str) -> UpdateProjectInput {
    UpdateProjectInput {
        id: id.to_owned(),
        name: Some(name.to_owned()),
        php_version: None,
        ssl_enabled: None,
        extra_domains: None,
            node_version: None,
    }
}

async fn project_names(db: &SqlitePool) -> Vec<String> {
    sqlx::query("SELECT name FROM projects ORDER BY name")
        .fetch_all(db)
        .await
        .unwrap()
        .into_iter()
        .map(|r| r.get::<String, _>("name"))
        .collect()
}

async fn domain_rows(db: &SqlitePool) -> Vec<String> {
    sqlx::query("SELECT domain FROM project_domains ORDER BY domain")
        .fetch_all(db)
        .await
        .unwrap()
        .into_iter()
        .map(|r| r.get::<String, _>("domain"))
        .collect()
}

fn default_root(root: &Path, slug: &str) -> PathBuf {
    root.join("home").join("Kaarrot").join(slug)
}

async fn seed_project(ctx: &Ctx, db: &SqlitePool, name: &str, ssl: bool) -> String {
    let steps = FakeSteps::new();
    let mut input = create_input(name);
    input.ssl_enabled = Some(ssl);
    create_project_with(ctx, db, &steps, input)
        .await
        .unwrap()
        .id
}

#[tokio::test]
async fn declining_the_elevation_prompt_leaves_nothing_behind() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    let db = memory_db().await;

    let steps = FakeSteps::failing_at(Stage::WriteHosts, "elevation was declined");
    let ledger = steps.ledger();

    let mut input = create_input("Shop");
    input.ssl_enabled = Some(true);
    let err = create_project_with(&ctx, &db, &steps, input)
        .await
        .unwrap_err();

    assert!(
        err.starts_with("Failed to update hosts file: elevation was declined"),
        "the original error must lead: {err}"
    );

    assert!(project_names(&db).await.is_empty(), "a row was written");

    let ledger = ledger.lock().unwrap();
    assert!(ledger.databases.is_empty(), "the database was not dropped");
    assert!(ledger.vhosts.is_empty(), "the vhost was not removed");
    assert!(ledger.certs.is_empty(), "the certificate was not removed");
    assert!(ledger.hosts.is_empty(), "the declined write left an entry");
    assert!(
        !default_root(tmp.path(), "shop").exists(),
        "the directory this call created is still on disk"
    );
}

#[tokio::test]
async fn the_same_name_can_be_created_again_after_a_failure() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    let db = memory_db().await;

    let failing = FakeSteps::failing_at(Stage::WriteHosts, "elevation was declined");
    create_project_with(&ctx, &db, &failing, create_input("Shop"))
        .await
        .unwrap_err();

    let steps = FakeSteps::new();
    let ledger = steps.ledger();
    let project = create_project_with(&ctx, &db, &steps, create_input("Shop"))
        .await
        .expect("the retry must succeed");

    assert_eq!(project.name, "shop");
    assert_eq!(project.domain, "shop.test");
    assert_eq!(project_names(&db).await, vec!["shop".to_owned()]);

    let created = project.created_database.expect("the retry created a database");
    assert_project_db(&created, "shop");
    let ledger = ledger.lock().unwrap();
    assert_eq!(ledger.databases, vec![created]);
    assert_eq!(ledger.vhosts, vec!["shop.test".to_owned()]);
    assert_eq!(ledger.hosts, vec!["shop.test".to_owned()]);
}

fn assert_project_db(name: &str, site: &str) {
    let (prefix, rest) = name.split_once('_').unwrap_or_else(|| panic!("no prefix: {name}"));
    assert_eq!(rest, site, "{name}");
    assert_eq!(prefix.len(), 8, "{name}");
    assert!(prefix.starts_with(|c: char| c.is_ascii_lowercase()), "{name}");
    assert!(
        prefix.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()),
        "{name}"
    );
}

fn database_attempts(ledger: &Ledger) -> Vec<String> {
    ledger
        .calls
        .iter()
        .filter(|(s, _)| *s == Stage::CreateDatabase)
        .map(|(_, name)| name.clone())
        .collect()
}

#[tokio::test]
async fn a_database_named_after_the_site_neither_blocks_it_nor_is_touched() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    let db = memory_db().await;
    let steps = FakeSteps::new();
    steps.with(|l| l.databases.push("shop".to_owned()));
    let ledger = steps.ledger();

    let project = create_project_with(&ctx, &db, &steps, create_input("Shop"))
        .await
        .expect("an unrelated database must not refuse the site");

    let created = project.created_database.expect("the site got a database of its own");
    assert_project_db(&created, "shop");
    let ledger = ledger.lock().unwrap();
    assert_eq!(ledger.databases, vec!["shop".to_owned(), created]);
    assert!(!ledger.ran(Stage::DropDatabase));
}

#[tokio::test]
async fn a_generated_name_that_is_taken_is_redrawn_not_adopted() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    let db = memory_db().await;
    let steps = FakeSteps::new().with_taken_database_names(2);
    let ledger = steps.ledger();

    let project = create_project_with(&ctx, &db, &steps, create_input("Shop"))
        .await
        .unwrap();

    let ledger = ledger.lock().unwrap();
    let attempts = database_attempts(&ledger);
    assert_eq!(attempts.len(), 3, "{attempts:?}");
    for name in &attempts {
        assert_project_db(name, "shop");
    }
    assert!(attempts[0] != attempts[1] && attempts[1] != attempts[2], "{attempts:?}");
    assert_eq!(project.created_database.as_deref(), Some(attempts[2].as_str()));
    assert_eq!(ledger.databases, vec![attempts[2].clone()]);
}

#[tokio::test]
async fn when_every_generated_name_is_taken_a_plain_site_is_made_without_one() {
    let tmp = tempfile::tempdir().unwrap();
    let sink = Arc::new(RecordingSink::default());
    let ctx = ctx_with_sink(tmp.path(), Arc::clone(&sink));
    let db = memory_db().await;
    let steps = FakeSteps::failing_at(Stage::CreateDatabase, "exists");
    let ledger = steps.ledger();

    let project = create_project_with(&ctx, &db, &steps, create_input("Shop"))
        .await
        .unwrap();

    assert_eq!(project.created_database, None);
    let ledger = ledger.lock().unwrap();
    assert_eq!(database_attempts(&ledger).len(), 5);
    assert!(!ledger.ran(Stage::DropDatabase));
    let warnings = sink.warnings();
    assert!(
        warnings.iter().any(|w| w.contains("Database not created") && w.contains("all taken")),
        "{warnings:?}"
    );
}

#[tokio::test]
async fn when_every_generated_name_is_taken_a_quick_app_stops_and_drops_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    let db = memory_db().await;
    let steps = FakeSteps::failing_at(Stage::CreateDatabase, "exists");
    let ledger = steps.ledger();

    let mut input = create_input("Blog");
    input.app_type = Some("wordpress".to_owned());
    let err = create_project_with(&ctx, &db, &steps, input).await.unwrap_err();

    assert!(err.contains("all taken"), "got {err}");
    let ledger = ledger.lock().unwrap();
    assert!(
        !ledger.ran(Stage::DropDatabase),
        "the rollback dropped a database this call did not create"
    );
    assert!(
        !default_root(tmp.path(), "blog").exists(),
        "our own directory should still have been cleaned up"
    );
}

#[tokio::test]
async fn a_caller_supplied_directory_is_never_deleted() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    let db = memory_db().await;

    let mine = tmp.path().join("my-existing-app");
    tokio::fs::create_dir_all(mine.join("src")).await.unwrap();
    tokio::fs::write(mine.join("src").join("main.php"), "<?php // mine\n")
        .await
        .unwrap();

    let steps = FakeSteps::failing_at(Stage::WriteHosts, "elevation was declined");
    let ledger = steps.ledger();

    let mut input = create_input("Shop");
    input.root_path = Some(mine.display().to_string());
    let err = create_project_with(&ctx, &db, &steps, input)
        .await
        .unwrap_err();

    assert!(
        mine.join("src").join("main.php").exists(),
        "the user's own file was deleted by the rollback"
    );
    assert!(mine.exists(), "the user's own directory was deleted");
    assert!(
        !ledger.lock().unwrap().ran(Stage::RemoveDirectory),
        "the rollback tried to remove a directory it did not create"
    );
    assert!(
        err.contains("existed before this attempt and was left untouched"),
        "the error must say the directory and its contents are still there: {err}"
    );
}

#[tokio::test]
async fn a_failed_template_install_takes_its_directory_with_it() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    let db = memory_db().await;

    let steps = FakeSteps::failing_at(Stage::InstallTemplate, "download failed");
    let ledger = steps.ledger();

    let err = create_project_with(&ctx, &db, &steps, create_input("Shop"))
        .await
        .unwrap_err();
    assert!(
        err.starts_with("Failed to install app template"),
        "got {err}"
    );

    assert!(!default_root(tmp.path(), "shop").exists());
    let ledger = ledger.lock().unwrap();
    assert!(ledger.ran(Stage::RemoveDirectory));
    assert!(!ledger.ran(Stage::CreateDatabase));
    assert!(!ledger.ran(Stage::DropDatabase));
    assert!(!ledger.ran(Stage::RemoveVhosts));
}

#[tokio::test]
async fn a_failed_app_setup_drops_the_database_it_had_created() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    let db = memory_db().await;

    let steps = FakeSteps::failing_at(Stage::AppSetup, "site install exited 1");
    let ledger = steps.ledger();

    let err = create_project_with(&ctx, &db, &steps, create_input("Shop"))
        .await
        .unwrap_err();
    assert!(err.starts_with("App setup failed"), "got {err}");

    let ledger = ledger.lock().unwrap();
    assert!(
        ledger.databases.is_empty(),
        "database survived: {:?}",
        ledger.databases
    );
    assert!(!default_root(tmp.path(), "shop").exists());
}

#[tokio::test]
async fn a_failed_vhost_write_removes_what_it_may_have_written() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    let db = memory_db().await;

    let steps = FakeSteps::failing_at(Stage::WriteVhosts, "vhosts directory is read-only");
    let ledger = steps.ledger();

    create_project_with(&ctx, &db, &steps, create_input("Shop"))
        .await
        .unwrap_err();

    let ledger = ledger.lock().unwrap();
    assert!(
        ledger.ran(Stage::RemoveVhosts),
        "stages were {:?}",
        ledger.stages()
    );
    assert!(ledger.databases.is_empty());
    assert!(!default_root(tmp.path(), "shop").exists());
}

#[tokio::test]
async fn an_existing_certificate_is_reused_and_left_alone() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    let db = memory_db().await;

    let steps = FakeSteps::failing_at(Stage::WriteHosts, "elevation was declined")
        .with_existing_cert("shop.test");
    let ledger = steps.ledger();

    let mut input = create_input("Shop");
    input.ssl_enabled = Some(true);
    create_project_with(&ctx, &db, &steps, input)
        .await
        .unwrap_err();

    let ledger = ledger.lock().unwrap();
    assert!(
        ledger.ran(Stage::IssueCert),
        "TLS was not actually exercised, so the next assertions would pass for free"
    );
    assert!(
        !ledger.ran(Stage::RemoveCert),
        "the rollback removed a certificate it did not issue"
    );
    assert_eq!(
        ledger.certs,
        vec!["shop.test".to_owned()],
        "the pre-existing certificate is gone"
    );
}

#[tokio::test]
async fn losing_the_race_for_a_name_undoes_the_whole_attempt() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    let db = memory_db().await;

    let steps = FakeSteps::new().running_during_hosts_write(
        &db,
        "INSERT INTO projects (id, name, domain, php_version, root_path, ssl_enabled, created_at, updated_at)
         VALUES ('other', 'shop', 'shop-elsewhere.test', '8.3', '', 0, '', '')",
    );
    let ledger = steps.ledger();

    let err = create_project_with(&ctx, &db, &steps, create_input("Shop"))
        .await
        .unwrap_err();
    assert!(
        err.contains("Could not save the project `shop`"),
        "got {err}"
    );

    assert_eq!(project_names(&db).await, vec!["shop".to_owned()]);
    assert!(!default_root(tmp.path(), "shop").exists());
    let ledger = ledger.lock().unwrap();
    assert!(ledger.databases.is_empty());
    assert!(ledger.vhosts.is_empty());
    assert_eq!(ledger.hosts, vec!["shop.test".to_owned()]);
    assert!(
        err.contains("The hosts file was already updated for `shop.test`"),
        "got {err}"
    );
}

#[tokio::test]
async fn a_rejected_alias_leaves_no_project_row() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    let db = memory_db().await;

    sqlx::query(
        "INSERT INTO project_domains (project_id, domain, position) VALUES ('ghost', 'www.shop', 0)",
    )
    .execute(&db)
    .await
    .unwrap();

    let steps = FakeSteps::new();
    let mut input = create_input("Shop");
    input.extra_domains = Some(vec!["www.shop.test".to_owned()]);

    let err = create_project_with(&ctx, &db, &steps, input)
        .await
        .unwrap_err();
    assert!(err.contains("www.shop.test"), "got {err}");

    assert!(
        project_names(&db).await.is_empty(),
        "the failed create left a project row behind"
    );
    assert!(!default_root(tmp.path(), "shop").exists());
}

#[tokio::test]
async fn a_failed_cleanup_is_appended_not_substituted() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    let db = memory_db().await;

    let steps = FakeSteps::failing_at(Stage::WriteHosts, "elevation was declined")
        .and_failing_at(Stage::DropDatabase, "MySQL is not running");
    let ledger = steps.ledger();

    let err = create_project_with(&ctx, &db, &steps, create_input("Shop"))
        .await
        .unwrap_err();

    assert!(
        err.starts_with("Failed to update hosts file: elevation was declined"),
        "the original error was replaced: {err}"
    );
    let created = database_attempts(&ledger.lock().unwrap())[0].clone();
    assert!(
        err.contains(&format!("`{created}` could not be dropped")),
        "the cleanup failure is missing: {err}"
    );
    assert!(
        !default_root(tmp.path(), "shop").exists(),
        "a failing drop stopped the directory from being removed"
    );
    assert!(ledger.lock().unwrap().ran(Stage::RemoveDirectory));
}

#[tokio::test]
async fn a_failed_preflight_touches_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    let db = memory_db().await;

    let steps = FakeSteps::failing_at(Stage::QuickAppPreflight, "MySQL is not running");
    let ledger = steps.ledger();

    let err = create_project_with(&ctx, &db, &steps, create_input("Shop"))
        .await
        .unwrap_err();
    assert_eq!(err, "MySQL is not running", "no cleanup notes are warranted");

    assert_eq!(
        ledger.lock().unwrap().stages(),
        vec![Stage::QuickAppPreflight]
    );
    assert!(!default_root(tmp.path(), "shop").exists());
}

#[tokio::test]
async fn a_successful_create_runs_its_steps_in_order() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    let db = memory_db().await;

    let steps = FakeSteps::new();
    let ledger = steps.ledger();

    let mut input = create_input("Shop");
    input.ssl_enabled = Some(true);
    input.extra_domains = Some(vec!["www.shop".to_owned()]);
    let project = create_project_with(&ctx, &db, &steps, input).await.unwrap();

    assert_eq!(project.extra_domains, vec!["www.shop.test".to_owned()]);
    assert_eq!(domain_rows(&db).await, vec!["www.shop".to_owned()]);

    assert_eq!(
        ledger.lock().unwrap().stages(),
        vec![
            Stage::QuickAppPreflight,
            Stage::CreateDirectory,
            Stage::InstallTemplate,
            Stage::CreateDatabase,
            Stage::AppSetup,
            Stage::IssueCert,
            Stage::WriteVhosts,
            Stage::WriteHosts,
        ],
        "nothing is undone on the happy path, and the order is the contract"
    );
}

#[tokio::test]
async fn a_rename_that_loses_the_elevation_prompt_changes_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    let db = memory_db().await;
    let id = seed_project(&ctx, &db, "Shop", false).await;

    let steps = FakeSteps::failing_at(Stage::WriteHosts, "elevation was declined");
    let ledger = steps.ledger();

    let err = update_project_with(&ctx, &db, &steps, rename_to(&id, "Bazaar"))
        .await
        .unwrap_err();
    assert!(err.starts_with("Failed to update hosts file"), "got {err}");

    assert_eq!(project_names(&db).await, vec!["shop".to_owned()]);
    let row = sqlx::query("SELECT domain FROM projects").fetch_one(&db).await.unwrap();
    assert_eq!(row.get::<String, _>("domain"), "shop.test");
    let ledger = ledger.lock().unwrap();
    assert!(
        ledger.ran(Stage::RemoveVhosts),
        "the new name's vhost was left behind: {:?}",
        ledger.stages()
    );
    assert!(
        !ledger.vhosts.contains(&"bazaar.test".to_owned()),
        "the new name is still configured"
    );
}

#[tokio::test]
async fn a_rename_whose_save_fails_never_touches_the_hosts_file() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    let db = memory_db().await;
    let id = seed_project(&ctx, &db, "Shop", false).await;
    sqlx::query(
        "CREATE TRIGGER fail_save BEFORE UPDATE ON projects BEGIN SELECT RAISE(ABORT, 'disk full'); END",
    )
    .execute(&db)
    .await
    .unwrap();

    let steps = FakeSteps::new();
    let ledger = steps.ledger();
    let err = update_project_with(&ctx, &db, &steps, rename_to(&id, "Bazaar"))
        .await
        .unwrap_err();
    assert!(err.contains("disk full"), "got {err}");

    assert_eq!(project_names(&db).await, vec!["shop".to_owned()]);
    let ledger = ledger.lock().unwrap();
    assert!(
        !ledger.ran(Stage::WriteHosts),
        "the hosts file was edited before a save that failed: {:?}",
        ledger.stages()
    );
    assert!(!ledger.vhosts.contains(&"bazaar.test".to_owned()), "the new name is still configured");
}

#[tokio::test]
async fn a_rename_writes_the_new_config_before_removing_the_old() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    let db = memory_db().await;
    let id = seed_project(&ctx, &db, "Shop", false).await;

    let steps = FakeSteps::new();
    let ledger = steps.ledger();

    let updated = update_project_with(&ctx, &db, &steps, rename_to(&id, "Bazaar"))
        .await
        .unwrap();
    assert_eq!(updated.domain, "bazaar.test");

    let ledger = ledger.lock().unwrap();
    let stages = ledger.stages();
    let wrote = stages.iter().position(|s| *s == Stage::WriteVhosts).unwrap();
    let removed = stages
        .iter()
        .position(|s| *s == Stage::RemoveVhosts)
        .unwrap();
    assert!(
        wrote < removed,
        "the old vhost went before the new one existed: {stages:?}"
    );
    assert_eq!(ledger.vhosts, vec!["bazaar.test".to_owned()]);
    assert_eq!(ledger.hosts, vec!["bazaar.test".to_owned()]);
}

#[tokio::test]
async fn a_failed_php_switch_restores_the_previous_vhost() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    let db = memory_db().await;
    let id = seed_project(&ctx, &db, "Shop", false).await;

    let steps = FakeSteps::new();
    *steps.failing_vhost_writes.lock().unwrap() = 1;
    let ledger = steps.ledger();

    let err = update_project_with(
        &ctx,
        &db,
        &steps,
        UpdateProjectInput {
            id,
            name: None,
            php_version: Some("8.4".to_owned()),
            ssl_enabled: None,
            extra_domains: None,
            node_version: None,
        },
    )
    .await
    .unwrap_err();
    assert!(err.contains("disk full"), "got {err}");

    let row = sqlx::query("SELECT php_version FROM projects")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(row.get::<String, _>("php_version"), "8.3");

    let ledger = ledger.lock().unwrap();
    assert_eq!(ledger.vhosts, vec!["shop.test".to_owned()]);
    assert!(
        !ledger.ran(Stage::RemoveVhosts),
        "a rollback deleted the site's own vhost: {:?}",
        ledger.stages()
    );
}

#[tokio::test]
async fn restoring_a_tls_vhost_never_issues_a_certificate() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    let db = memory_db().await;
    let id = seed_project(&ctx, &db, "Shop", true).await;

    let steps = FakeSteps::new().with_existing_cert("shop.test");
    *steps.failing_vhost_writes.lock().unwrap() = 1;
    let ledger = steps.ledger();

    update_project_with(
        &ctx,
        &db,
        &steps,
        UpdateProjectInput {
            id,
            name: None,
            php_version: Some("8.4".to_owned()),
            ssl_enabled: None,
            extra_domains: None,
            node_version: None,
        },
    )
    .await
    .unwrap_err();

    let ledger = ledger.lock().unwrap();
    let issued = ledger
        .stages()
        .iter()
        .filter(|s| **s == Stage::IssueCert)
        .count();
    assert_eq!(
        issued, 1,
        "the rollback issued a certificate instead of looking one up: {:?}",
        ledger.stages()
    );
    assert_eq!(
        ledger.vhosts,
        vec!["shop.test".to_owned()],
        "stages {:?}",
        ledger.stages()
    );
    assert_eq!(ledger.certs, vec!["shop.test".to_owned()]);
}

#[tokio::test]
async fn disabling_ssl_removes_the_certificate_only_after_the_commit() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    let db = memory_db().await;
    let id = seed_project(&ctx, &db, "Shop", true).await;

    let steps = FakeSteps::new().with_existing_cert("shop.test");
    let ledger = steps.ledger();

    update_project_with(
        &ctx,
        &db,
        &steps,
        UpdateProjectInput {
            id,
            name: None,
            php_version: None,
            ssl_enabled: Some(false),
            extra_domains: None,
            node_version: None,
        },
    )
    .await
    .unwrap();

    let ledger = ledger.lock().unwrap();
    let stages = ledger.stages();
    let wrote = stages
        .iter()
        .rposition(|s| *s == Stage::WriteVhosts)
        .unwrap();
    let removed = stages.iter().position(|s| *s == Stage::RemoveCert).unwrap();
    assert!(
        wrote < removed,
        "the certificate went before the plain-HTTP vhost was in place: {stages:?}"
    );
    assert!(
        ledger.certs.is_empty(),
        "the certificate a disabled-SSL site no longer needs is still there"
    );
}

#[tokio::test]
async fn a_database_that_cannot_be_dropped_is_reported_with_its_consequence() {
    let tmp = tempfile::tempdir().unwrap();
    let sink = Arc::new(RecordingSink::default());
    let ctx = ctx_with_sink(tmp.path(), Arc::clone(&sink));
    let db = memory_db().await;
    let id = seed_project(&ctx, &db, "Shop", false).await;
    let created: String = sqlx::query_scalar("SELECT created_database FROM projects")
        .fetch_one(&db)
        .await
        .unwrap();

    let steps = FakeSteps::failing_at(Stage::DropDatabase, "MySQL is not running");
    let ledger = steps.ledger();
    delete_project_with(&ctx, &db, &steps, id).await.unwrap();

    assert!(project_names(&db).await.is_empty());
    assert!(domain_rows(&db).await.is_empty());
    assert!(ledger.lock().unwrap().ran(Stage::DropDatabase));

    let warnings = sink.warnings();
    let orphan = warnings
        .iter()
        .find(|m| m.contains("could not be dropped"))
        .unwrap_or_else(|| panic!("no warning about the orphan database in {warnings:?}"));
    assert!(orphan.contains(&format!("`{created}`")), "the database is not named: {orphan}");
    assert!(
        orphan.contains("still on the server")
            && orphan.contains(&format!("drop `{created}` by hand")),
        "what is left, and how to remove it, is not stated: {orphan}"
    );
}

#[tokio::test]
async fn a_delete_that_loses_the_elevation_prompt_keeps_the_project() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    let db = memory_db().await;
    let id = seed_project(&ctx, &db, "Shop", false).await;

    let steps = FakeSteps::failing_at(Stage::WriteHosts, "elevation was declined");
    let ledger = steps.ledger();

    let err = delete_project_with(&ctx, &db, &steps, id)
        .await
        .unwrap_err();
    assert!(err.starts_with("Failed to update hosts file"), "got {err}");

    assert_eq!(project_names(&db).await, vec!["shop".to_owned()]);
    let ledger = ledger.lock().unwrap();
    assert!(!ledger.ran(Stage::RemoveVhosts));
    assert!(!ledger.ran(Stage::DropDatabase));
}

#[tokio::test]
async fn a_delete_stops_the_projects_workers_and_forgets_their_settings() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    let db = memory_db().await;
    let id = seed_project(&ctx, &db, "Shop", false).await;
    sqlx::query("INSERT INTO project_workers (project_id, kind, enabled) VALUES (?, 'queue', 1)")
        .bind(&id)
        .execute(&db)
        .await
        .unwrap();

    let steps = FakeSteps::new().with_live_workers(&[WorkerKind::Queue]);
    let ledger = steps.ledger();
    delete_project_with(&ctx, &db, &steps, id.clone()).await.unwrap();

    {
        let ledger = ledger.lock().unwrap();
        assert_eq!(ledger.workers_stopped, vec![id.clone()]);
        assert!(ledger.workers_resumed.is_empty(), "a delete that went through resumes nothing");
    }
    let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM project_workers")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(rows, 0);
}

#[tokio::test]
async fn a_delete_that_loses_the_elevation_prompt_resumes_the_workers_it_stopped() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    let db = memory_db().await;
    let id = seed_project(&ctx, &db, "Shop", false).await;
    sqlx::query("INSERT INTO project_workers (project_id, kind, enabled) VALUES (?, 'schedule', 1)")
        .bind(&id)
        .execute(&db)
        .await
        .unwrap();

    let steps = FakeSteps::failing_at(Stage::WriteHosts, "elevation was declined")
        .with_live_workers(&[WorkerKind::Queue, WorkerKind::Schedule]);
    let ledger = steps.ledger();
    delete_project_with(&ctx, &db, &steps, id.clone())
        .await
        .unwrap_err();

    {
        let ledger = ledger.lock().unwrap();
        assert_eq!(ledger.workers_stopped, vec![id.clone()]);
        assert_eq!(
            ledger.workers_resumed,
            vec![(id, vec![WorkerKind::Queue, WorkerKind::Schedule])]
        );
    }
    let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM project_workers")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(rows, 1);
}

#[tokio::test]
async fn a_php_change_restarts_the_projects_workers() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    let db = memory_db().await;
    let id = seed_project(&ctx, &db, "Shop", false).await;

    let steps = FakeSteps::new();
    let ledger = steps.ledger();
    update_project_with(&ctx, &db, &steps, rename_to(&id, "Store")).await.unwrap();
    assert!(ledger.lock().unwrap().workers_restarted.is_empty());

    let mut php = rename_to(&id, "Store");
    php.name = None;
    php.php_version = Some("8.4".to_owned());
    update_project_with(&ctx, &db, &steps, php).await.unwrap();
    assert_eq!(ledger.lock().unwrap().workers_restarted, vec![id]);
}

#[tokio::test]
async fn a_taken_name_is_refused_before_anything_is_touched() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    let db = memory_db().await;
    seed_project(&ctx, &db, "Shop", false).await;

    let steps = FakeSteps::new();
    steps.with(|l| {
        l.vhosts.push("shop.test".to_owned());
        l.hosts.push("shop.test".to_owned());
    });
    let ledger = steps.ledger();

    let mut input = create_input("Shop");
    input.root_path = Some(tmp.path().join("elsewhere").join("Shop").display().to_string());
    let err = create_project_with(&ctx, &db, &steps, input).await.unwrap_err();

    assert!(err.contains("already exists"), "got {err}");
    assert_eq!(project_names(&db).await, vec!["shop".to_owned()]);
    let ledger = ledger.lock().unwrap();
    assert!(
        ledger.stages().is_empty(),
        "a create for a taken name touched the machine: {:?}",
        ledger.stages()
    );
    assert_eq!(ledger.vhosts, vec!["shop.test".to_owned()]);
    assert_eq!(ledger.hosts, vec!["shop.test".to_owned()]);
}

#[tokio::test]
async fn a_project_folder_in_kaarrots_data_or_relative_is_refused_before_anything_runs() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    let db = memory_db().await;
    let inside_data = tmp.path().join("data").join("sites").join("shop");

    for (root, expected) in [
        (inside_data.display().to_string(), "data folder"),
        ("shop".to_owned(), "not a full folder path"),
    ] {
        let steps = FakeSteps::new();
        let ledger = steps.ledger();
        let mut input = create_input("Shop");
        input.root_path = Some(root.clone());

        let err = create_project_with(&ctx, &db, &steps, input).await.unwrap_err();
        assert!(err.contains(expected), "{root}: {err}");
        assert!(ledger.lock().unwrap().stages().is_empty(), "{root}: a step ran");
    }
    assert!(!inside_data.exists(), "no folder was made inside the data folder");
    assert!(project_names(&db).await.is_empty());
}

struct ParkedAtHosts {
    inner: FakeSteps,
    reached: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
}

#[async_trait]
impl LifecycleSteps for ParkedAtHosts {
    async fn ensure_services_for_quick_app(&self, a: &str, e: Option<DbEngine>) -> Result<(), String> {
        self.inner.ensure_services_for_quick_app(a, e).await
    }
    async fn ensure_php_cli(&self, v: &str) -> Result<(), String> {
        self.inner.ensure_php_cli(v).await
    }
    async fn path_exists(&self, p: &Path) -> bool {
        self.inner.path_exists(p).await
    }
    async fn create_dir_all(&self, p: &Path) -> Result<(), String> {
        self.inner.create_dir_all(p).await
    }
    async fn remove_dir_all(&self, p: &Path) -> Result<(), String> {
        self.inner.remove_dir_all(p).await
    }
    async fn install_template(&self, r: TemplateRequest<'_>) -> Result<Option<String>, String> {
        self.inner.install_template(r).await
    }
    async fn run_app_setup(&self, r: AppSetupRequest<'_>) -> Result<AppSetupOutcome, String> {
        self.inner.run_app_setup(r).await
    }
    async fn sync_site_urls(&self, r: UrlSyncRequest<'_>) -> Result<(), String> {
        self.inner.sync_site_urls(r).await
    }
    async fn engine_installed(&self, e: DbEngine) -> bool {
        self.inner.engine_installed(e).await
    }
    async fn create_database(&self, e: DbEngine, n: &str) -> Result<(), DbCreateError> {
        self.inner.create_database(e, n).await
    }
    async fn drop_database(&self, e: DbEngine, n: &str) -> Result<(), String> {
        self.inner.drop_database(e, n).await
    }
    async fn existing_cert(&self, d: &str) -> Result<Option<CertPaths>, String> {
        self.inner.existing_cert(d).await
    }
    async fn issue_cert(&self, d: &str) -> Result<CertPaths, String> {
        self.inner.issue_cert(d).await
    }
    async fn remove_cert(&self, d: &str) -> Result<(), String> {
        self.inner.remove_cert(d).await
    }
    async fn write_vhosts(&self, r: VhostRequest<'_>) -> Result<(), String> {
        self.inner.write_vhosts(r).await
    }
    async fn remove_vhosts(&self, d: &str) -> Result<(), String> {
        self.inner.remove_vhosts(d).await
    }
    async fn add_hosts_entries(&self, h: &[String]) -> Result<(), String> {
        self.reached.notify_one();
        self.release.notified().await;
        self.inner.add_hosts_entries(h).await
    }
    async fn replace_hosts_entries(&self, o: &[String], n: &[String]) -> Result<(), String> {
        self.inner.replace_hosts_entries(o, n).await
    }
    async fn remove_hosts_entries(&self, h: &[String]) -> Result<(), String> {
        self.inner.remove_hosts_entries(h).await
    }
    async fn restart_web_servers(&self) -> Result<(), String> {
        self.inner.restart_web_servers().await
    }
    async fn reload_web_servers(&self) {
        self.inner.reload_web_servers().await
    }
    async fn ensure_php_running(&self, v: &str) -> Result<(), String> {
        self.inner.ensure_php_running(v).await
    }
    async fn stop_workers(&self, p: &str) -> Vec<WorkerKind> {
        self.inner.stop_workers(p).await
    }
    async fn resume_workers(&self, p: &str, k: &[WorkerKind]) {
        self.inner.resume_workers(p, k).await
    }
    async fn restart_workers(&self, p: &str) {
        self.inner.restart_workers(p).await
    }
    async fn forget_worker_logs(&self, p: &str) {
        self.inner.forget_worker_logs(p).await
    }
}

#[tokio::test]
async fn a_second_create_waits_for_the_first_and_never_undoes_it() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    let db = memory_db().await;

    let reached = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let slow = ParkedAtHosts {
        inner: FakeSteps::new(),
        reached: Arc::clone(&reached),
        release: Arc::clone(&release),
    };
    let ledger = slow.inner.ledger();

    let (ctx1, db1) = (ctx.clone(), db.clone());
    let first =
        tokio::spawn(async move { create_project_with(&ctx1, &db1, &slow, create_input("Shop")).await });
    reached.notified().await;

    let mut fast = FakeSteps::new();
    fast.ledger = Arc::clone(&ledger);
    let (ctx2, db2) = (ctx.clone(), db.clone());
    let mut second =
        tokio::spawn(async move { create_project_with(&ctx2, &db2, &fast, create_input("Shop")).await });

    let raced = tokio::time::timeout(std::time::Duration::from_millis(300), &mut second).await;
    assert!(
        raced.is_err(),
        "the second create ran to completion while the first was mid-flight: {:?}",
        raced.map(|r| r.map(|p| p.map(|p| p.name)))
    );

    release.notify_one();
    let winner = first.await.unwrap().expect("the first create had nothing in its way");
    let err = second.await.unwrap().unwrap_err();

    assert!(err.contains("already exists"), "got {err}");
    assert_eq!(project_names(&db).await, vec!["shop".to_owned()]);
    assert!(
        Path::new(&winner.root_path).exists(),
        "the committed project's directory is gone"
    );
    assert!(
        ledger.lock().unwrap().vhosts.contains(&"shop.test".to_owned()),
        "the committed project's vhost is gone"
    );
}

#[tokio::test]
async fn a_wordpress_admin_password_is_never_stored() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    let db = memory_db().await;
    let steps = FakeSteps::new();

    let mut input = create_input("Blog");
    input.app_type = Some("wordpress".to_owned());
    input.wordpress = Some(kaarrot_core::WordPressSetupOptions {
        admin_user: Some("admin".to_owned()),
        admin_password: Some("hunter2-kaarrot-secret".to_owned()),
        ..Default::default()
    });
    let project = create_project_with(&ctx, &db, &steps, input).await.unwrap();

    let returned = project.setup_options.unwrap_or_default();
    assert!(!returned.contains("hunter2-kaarrot-secret"), "returned: {returned}");
    assert!(returned.contains("\"admin_user\":\"admin\""), "the rest must be kept: {returned}");
    let stored: Option<String> = sqlx::query_scalar("SELECT setup_options FROM projects")
        .fetch_one(&db)
        .await
        .unwrap();
    assert!(!stored.unwrap_or_default().contains("hunter2-kaarrot-secret"));
}

#[tokio::test]
async fn stored_passwords_from_before_the_fix_are_scrubbed() {
    let db = memory_db().await;
    sqlx::query(
        "INSERT INTO projects (id, name, domain, php_version, root_path, ssl_enabled, created_at, updated_at, setup_options)
         VALUES ('a', 'blog', 'blog.test', '8.3', '', 0, '', '', '{\"install_mode\":\"wpcli\",\"admin_user\":\"admin\",\"admin_password\":\"old-secret\"}'),
                ('b', 'shop', 'shop.test', '8.3', '', 0, '', '', NULL),
                ('c', 'odd', 'odd.test', '8.3', '', 0, '', '', 'not json')",
    )
    .execute(&db)
    .await
    .unwrap();

    sqlx::raw_sql(sqlx::AssertSqlSafe(include_str!(
        "../../kaarrot-db/migrations/007_scrub_wordpress_admin_password.sql"
    )))
    .execute(&db)
    .await
    .unwrap();

    let rows: Vec<(String, Option<String>)> =
        sqlx::query_as("SELECT id, setup_options FROM projects ORDER BY id")
            .fetch_all(&db)
            .await
            .unwrap();
    let a = rows[0].1.clone().unwrap();
    assert!(!a.contains("old-secret"), "{a}");
    assert!(a.contains("\"admin_user\":\"admin\"") && a.contains("\"install_mode\":\"wpcli\""), "{a}");
    assert_eq!(rows[1].1, None);
    assert_eq!(rows[2].1.as_deref(), Some("not json"));
}

async fn seed_node(db: &SqlitePool, root: &Path, major: &str) {
    let install = root.join("binaries").join(format!("node-{major}"));
    let bin = install.join("node-v");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join(if cfg!(windows) { "node.exe" } else { "node" }), "x").unwrap();
    sqlx::query("INSERT INTO binaries (name, version, install_path, installed_at) VALUES (?, ?, ?, 't')")
        .bind(format!("node-{major}"))
        .bind(format!("{major}.0.0"))
        .bind(install.display().to_string())
        .execute(db)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_new_project_takes_its_node_version_from_nvmrc() {
    let tmp = tempfile::tempdir().unwrap();
    let sink = Arc::new(RecordingSink::default());
    let ctx = ctx_with_sink(tmp.path(), sink.clone());
    let db = memory_db().await;
    seed_node(&db, tmp.path(), "22").await;

    let app = tmp.path().join("node-app");
    std::fs::create_dir_all(&app).unwrap();
    std::fs::write(app.join(".nvmrc"), "v22.11.0\n").unwrap();
    let mut input = create_input("Shop");
    input.root_path = Some(app.display().to_string());
    let project = create_project_with(&ctx, &db, &FakeSteps::new(), input).await.unwrap();
    assert_eq!(project.node_version.as_deref(), Some("22"));

    let other = tmp.path().join("old-app");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join(".node-version"), "18\n").unwrap();
    let mut input = create_input("Legacy");
    input.root_path = Some(other.display().to_string());
    let project = create_project_with(&ctx, &db, &FakeSteps::new(), input).await.unwrap();
    assert_eq!(project.node_version, None);
    assert!(
        sink.warnings().iter().any(|w| w.contains(".node-version asks for Node 18")),
        "{:?}",
        sink.warnings()
    );
}

#[tokio::test]
async fn the_node_pin_is_set_refused_and_cleared_through_update() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    let db = memory_db().await;
    seed_node(&db, tmp.path(), "24").await;
    let id = seed_project(&ctx, &db, "Shop", false).await;

    let pin = |v: &str| UpdateProjectInput {
        id: id.clone(),
        name: None,
        php_version: None,
        ssl_enabled: None,
        extra_domains: None,
        node_version: Some(v.to_owned()),
    };

    let steps = FakeSteps::new();
    let project = update_project_with(&ctx, &db, &steps, pin("24")).await.unwrap();
    assert_eq!(project.node_version.as_deref(), Some("24"));
    assert!(
        !steps.ledger().lock().unwrap().ran(Stage::WriteVhosts),
        "a Node pin rewrites no vhost"
    );

    let err = update_project_with(&ctx, &db, &FakeSteps::new(), pin("18")).await.unwrap_err();
    assert!(err.contains("Node 18 is not installed"), "{err}");

    let project = update_project_with(&ctx, &db, &FakeSteps::new(), pin("")).await.unwrap();
    assert_eq!(project.node_version, None);
}

fn laravel_input(name: &str, database: LaravelDatabase) -> CreateProjectInput {
    CreateProjectInput {
        app_type: Some("laravel".to_owned()),
        laravel: Some(LaravelSetupOptions {
            database,
            ..LaravelSetupOptions::default()
        }),
        ..create_input(name)
    }
}

fn database_events(sink: &RecordingSink) -> Vec<(&'static str, DbEngine)> {
    sink.0
        .lock()
        .unwrap()
        .iter()
        .filter_map(|e| match e {
            Event::DatabaseCreated(d) => Some(("created", d.engine)),
            Event::DatabaseDropped(d) => Some(("dropped", d.engine)),
            _ => None,
        })
        .collect()
}

#[test]
fn the_engine_follows_the_laravel_driver_and_falls_back_only_when_missing() {
    use super::{choose_engine, wanted_engine, EngineChoice};

    let laravel = |database| LaravelSetupOptions { database, ..LaravelSetupOptions::default() };
    let cases = [
        (LaravelDatabase::Mariadb, Some(DbEngine::Mariadb)),
        (LaravelDatabase::Pgsql, Some(DbEngine::Postgres)),
        (LaravelDatabase::Mysql, Some(DbEngine::Mysql)),
        (LaravelDatabase::Sqlite, None),
        (LaravelDatabase::Sqlsrv, Some(DbEngine::Mysql)),
    ];
    for (driver, engine) in cases {
        assert_eq!(wanted_engine("laravel", Some(&laravel(driver))), engine, "{driver:?}");
        assert_eq!(wanted_engine("wordpress", Some(&laravel(driver))), Some(DbEngine::Mysql));
    }
    assert_eq!(wanted_engine("laravel", None), Some(DbEngine::Mysql));
    assert_eq!(wanted_engine("blank", None), Some(DbEngine::Mysql));

    for engine in DbEngine::ALL {
        assert_eq!(
            choose_engine(engine, true),
            EngineChoice { engine, fallback_from: None },
            "an installed server is honoured"
        );
    }
    for engine in [DbEngine::Mariadb, DbEngine::Postgres] {
        assert_eq!(
            choose_engine(engine, false),
            EngineChoice { engine: DbEngine::Mysql, fallback_from: Some(engine) },
            "a missing server falls back, and says which"
        );
    }
    assert_eq!(
        choose_engine(DbEngine::Mysql, false),
        EngineChoice { engine: DbEngine::Mysql, fallback_from: None }
    );
}

#[tokio::test]
async fn a_chosen_server_gets_the_database_and_gives_it_back_on_delete() {
    for (driver, engine) in [
        (LaravelDatabase::Mariadb, DbEngine::Mariadb),
        (LaravelDatabase::Pgsql, DbEngine::Postgres),
        (LaravelDatabase::Mysql, DbEngine::Mysql),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let sink = Arc::new(RecordingSink::default());
        let ctx = ctx_with_sink(tmp.path(), Arc::clone(&sink));
        let db = memory_db().await;
        let steps = FakeSteps::new();
        let ledger = steps.ledger();

        let project = create_project_with(&ctx, &db, &steps, laravel_input("Shop", driver))
            .await
            .unwrap_or_else(|e| panic!("{driver:?}: {e}"));

        assert!(project.created_database.is_some(), "{driver:?}");
        assert_eq!(project.created_database_engine, Some(engine), "{driver:?}");
        {
            let ledger = ledger.lock().unwrap();
            assert_eq!(ledger.engines_at(Stage::QuickAppPreflight), vec![engine]);
            assert_eq!(ledger.engines_at(Stage::CreateDatabase), vec![engine]);
            assert_eq!(ledger.engines_at(Stage::AppSetup), vec![engine]);
        }
        let stored: Option<String> =
            sqlx::query_scalar("SELECT created_database_engine FROM projects")
                .fetch_one(&db)
                .await
                .unwrap();
        assert_eq!(stored.as_deref(), Some(engine.as_str()), "{driver:?}");
        let listed = super::project_row_by_id(&db, &project.id).await.unwrap();
        assert_eq!(listed.created_database_engine, Some(engine));
        assert!(sink.warnings().is_empty(), "{driver:?}: {:?}", sink.warnings());

        let steps = FakeSteps::new();
        let ledger = steps.ledger();
        delete_project_with(&ctx, &db, &steps, project.id).await.unwrap();
        assert_eq!(ledger.lock().unwrap().engines_at(Stage::DropDatabase), vec![engine]);
        assert_eq!(
            database_events(&sink),
            vec![("created", engine), ("dropped", engine)],
            "{driver:?}"
        );
    }
}

#[tokio::test]
async fn a_chosen_server_that_is_not_installed_falls_back_to_mysql_and_says_so() {
    for (driver, engine) in [
        (LaravelDatabase::Mariadb, DbEngine::Mariadb),
        (LaravelDatabase::Pgsql, DbEngine::Postgres),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let sink = Arc::new(RecordingSink::default());
        let ctx = ctx_with_sink(tmp.path(), Arc::clone(&sink));
        let db = memory_db().await;
        let steps = FakeSteps::new().without_engine(engine);
        let ledger = steps.ledger();

        let project = create_project_with(&ctx, &db, &steps, laravel_input("Shop", driver))
            .await
            .unwrap();

        assert_eq!(project.created_database_engine, Some(DbEngine::Mysql));
        let ledger = ledger.lock().unwrap();
        assert_eq!(ledger.engines_at(Stage::QuickAppPreflight), vec![DbEngine::Mysql]);
        assert_eq!(ledger.engines_at(Stage::CreateDatabase), vec![DbEngine::Mysql]);
        assert_eq!(ledger.engines_at(Stage::AppSetup), vec![DbEngine::Mysql]);
        let warnings = sink.warnings();
        let label = engine.label();
        assert!(
            warnings.iter().any(|w| w.contains(&format!("{label} is not installed"))
                && w.contains("using MySQL instead")),
            "{driver:?}: {warnings:?}"
        );
        assert_eq!(database_events(&sink), vec![("created", DbEngine::Mysql)]);
    }
}

#[tokio::test]
async fn no_fallback_warning_when_no_database_is_made() {
    let tmp = tempfile::tempdir().unwrap();
    let sink = Arc::new(RecordingSink::default());
    let ctx = ctx_with_sink(tmp.path(), Arc::clone(&sink));
    let db = memory_db().await;
    kaarrot_db::sqlite::settings::set(&db, "auto_create_database", "false")
        .await
        .unwrap();
    let input = CreateProjectInput {
        app_type: Some("blank".to_owned()),
        ..laravel_input("Shop", LaravelDatabase::Pgsql)
    };
    let steps = FakeSteps::new().without_engine(DbEngine::Postgres);

    let project = create_project_with(&ctx, &db, &steps, input).await.unwrap();

    assert_eq!(project.created_database, None);
    assert_eq!(project.created_database_engine, None);
    assert!(sink.warnings().is_empty(), "{:?}", sink.warnings());
}

#[tokio::test]
async fn a_rollback_drops_the_database_from_the_server_it_was_made_on() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    let db = memory_db().await;
    let steps = FakeSteps::failing_at(Stage::WriteHosts, "elevation was declined");
    let ledger = steps.ledger();

    create_project_with(&ctx, &db, &steps, laravel_input("Shop", LaravelDatabase::Pgsql))
        .await
        .unwrap_err();

    let ledger = ledger.lock().unwrap();
    assert_eq!(ledger.engines_at(Stage::CreateDatabase), vec![DbEngine::Postgres]);
    assert_eq!(ledger.engines_at(Stage::DropDatabase), vec![DbEngine::Postgres]);
    assert!(ledger.databases.is_empty());
}

#[tokio::test]
async fn an_unrecorded_engine_reads_as_mysql_and_an_unreadable_one_is_left_alone() {
    let tmp = tempfile::tempdir().unwrap();
    let sink = Arc::new(RecordingSink::default());
    let ctx = ctx_with_sink(tmp.path(), Arc::clone(&sink));
    let db = memory_db().await;

    let id = seed_project(&ctx, &db, "Shop", false).await;
    sqlx::query("UPDATE projects SET created_database_engine = NULL")
        .execute(&db)
        .await
        .unwrap();
    let steps = FakeSteps::new();
    let ledger = steps.ledger();
    delete_project_with(&ctx, &db, &steps, id).await.unwrap();
    assert_eq!(ledger.lock().unwrap().engines_at(Stage::DropDatabase), vec![DbEngine::Mysql]);

    let id = seed_project(&ctx, &db, "Blog", false).await;
    sqlx::query("UPDATE projects SET created_database_engine = 'oracle'")
        .execute(&db)
        .await
        .unwrap();
    let steps = FakeSteps::new();
    let ledger = steps.ledger();
    delete_project_with(&ctx, &db, &steps, id).await.unwrap();
    assert!(!ledger.lock().unwrap().ran(Stage::DropDatabase));
    assert!(project_names(&db).await.is_empty(), "the delete itself still happens");
    let warnings = sink.warnings();
    assert!(
        warnings.iter().any(|w| w.contains("was not dropped") && w.contains("could not be read")),
        "{warnings:?}"
    );
}

#[tokio::test]
async fn the_engine_migration_backfills_existing_databases_as_mysql() {
    use sqlx::migrate::Migrator;

    let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
    let before: Vec<_> = kaarrot_db::sqlite::MIGRATOR
        .iter()
        .filter(|m| m.version < 9)
        .cloned()
        .collect();
    let mut older = Migrator::DEFAULT;
    older.migrations = before.into();
    older.run(&pool).await.unwrap();

    for (name, database) in [("shop", Some("ab_shop")), ("blog", None)] {
        sqlx::query(
            "INSERT INTO projects (id, name, domain, php_version, root_path, ssl_enabled, app_type, created_database, install_status, created_at, updated_at)
             VALUES (?, ?, ?, '8.3', 'C:/x', 0, 'blank', ?, 'scaffolded', 'now', 'now')",
        )
        .bind(name)
        .bind(name)
        .bind(format!("{name}.test"))
        .bind(database)
        .execute(&pool)
        .await
        .unwrap();
    }

    kaarrot_db::sqlite::MIGRATOR.run(&pool).await.unwrap();

    let engines: Vec<(String, Option<String>)> =
        sqlx::query_as("SELECT name, created_database_engine FROM projects ORDER BY name")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        engines,
        vec![("blog".to_owned(), None), ("shop".to_owned(), Some("mysql".to_owned()))]
    );
}

#[tokio::test]
async fn a_sqlite_project_gets_no_server_database() {
    for auto_create in ["true", "false"] {
        let tmp = tempfile::tempdir().unwrap();
        let sink = Arc::new(RecordingSink::default());
        let ctx = ctx_with_sink(tmp.path(), Arc::clone(&sink));
        let db = memory_db().await;
        kaarrot_db::sqlite::settings::set(&db, "auto_create_database", auto_create)
            .await
            .unwrap();
        let steps = FakeSteps::new();
        let ledger = steps.ledger();

        let project =
            create_project_with(&ctx, &db, &steps, laravel_input("Shop", LaravelDatabase::Sqlite))
                .await
                .unwrap_or_else(|e| panic!("auto_create={auto_create}: {e}"));

        assert_eq!(project.created_database, None);
        assert_eq!(project.created_database_engine, None);
        let ledger = ledger.lock().unwrap();
        assert!(ledger.ran(Stage::QuickAppPreflight), "Apache is still checked");
        assert!(ledger.engines_at(Stage::QuickAppPreflight).is_empty(), "no database server is");
        assert!(!ledger.ran(Stage::CreateDatabase));
        assert!(ledger.ran(Stage::AppSetup));
        assert!(sink.warnings().is_empty(), "{:?}", sink.warnings());
        assert!(database_events(&sink).is_empty());
    }
}
