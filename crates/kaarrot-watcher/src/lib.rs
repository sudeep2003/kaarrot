use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use anyhow::Result;
use notify::event::{ModifyKind, RenameMode};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher as _};
use sqlx::SqlitePool;
use tokio::sync::Mutex;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use kaarrot_core::{CreateProjectInput, Project, WatcherConfig};
use kaarrot_db::sqlite::settings;

pub type Provisioner = Arc<
    dyn Fn(CreateProjectInput) -> Pin<Box<dyn Future<Output = Result<Project, String>> + Send>>
        + Send
        + Sync,
>;

const WATCHER_CONFIG_KEY: &str = "watcher_config";
const ACTIVE_PHP_KEY: &str = "active_php_version";
const DEFAULT_PHP_VERSION: &str = "8.3";
const EVENT_CHANNEL_CAP: usize = 64;
const DEBOUNCE: Duration = Duration::from_millis(500);

const EMPTY_FOLDER_GRACE: Duration = if cfg!(test) {
    Duration::from_secs(3)
} else {
    Duration::from_secs(60)
};

pub async fn get_config(db: &SqlitePool) -> Result<WatcherConfig> {
    match settings::get(db, WATCHER_CONFIG_KEY).await? {
        Some(raw) => match serde_json::from_str::<WatcherConfig>(&raw) {
            Ok(config) => Ok(config),
            Err(e) => {
                tracing::warn!("watcher: stored config is unparseable ({e}); using defaults");
                Ok(WatcherConfig::default())
            }
        },
        None => Ok(WatcherConfig::default()),
    }
}

pub async fn set_config(db: &SqlitePool, config: &WatcherConfig) -> Result<()> {
    let raw = serde_json::to_string(config)?;
    settings::set(db, WATCHER_CONFIG_KEY, &raw).await?;
    Ok(())
}

struct WatchState {
    _watcher: RecommendedWatcher,
    forward_task: JoinHandle<()>,
    consume_task: JoinHandle<()>,
}

impl WatchState {
    fn shutdown(self) {
        self.forward_task.abort();
        self.consume_task.abort();
    }
}

pub struct Watcher {
    current: Mutex<Option<WatchState>>,
}

impl Default for Watcher {
    fn default() -> Self {
        Self::new()
    }
}

impl Watcher {
    pub fn new() -> Self {
        Self {
            current: Mutex::new(None),
        }
    }

    pub async fn apply(
        &self,
        db: SqlitePool,
        provision: Provisioner,
        config: &WatcherConfig,
    ) {
        let mut guard = self.current.lock().await;

        if let Some(existing) = guard.take() {
            existing.shutdown();
        }

        if !config.enabled {
            tracing::debug!("watcher: disabled");
            return;
        }

        let Some(dir) = config.dir.as_deref().filter(|d| !d.trim().is_empty()) else {
            tracing::debug!("watcher: enabled but no directory configured; not starting");
            return;
        };
        let dir = PathBuf::from(dir);
        if !dir.is_dir() {
            tracing::warn!(
                "watcher: configured directory {} does not exist; not starting",
                dir.display()
            );
            return;
        }

        match start_watch(db, provision, dir.clone(), config.auto_ssl) {
            Ok(watch) => {
                tracing::info!(
                    "watcher: watching {} for new project folders (auto_ssl={})",
                    dir.display(),
                    config.auto_ssl
                );
                *guard = Some(watch);
            }
            Err(e) => {
                tracing::warn!("watcher: failed to start watching {}: {e}", dir.display());
            }
        }
    }

    pub async fn stop(&self) {
        if let Some(existing) = self.current.lock().await.take() {
            existing.shutdown();
            tracing::info!("watcher: stopped");
        }
    }
}

fn start_watch(
    db: SqlitePool,
    provision: Provisioner,
    dir: PathBuf,
    auto_ssl: bool,
) -> Result<WatchState> {
    let (raw_tx, raw_rx) = std::sync::mpsc::channel::<notify::Event>();

    let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        match res {
            Ok(event) => {
                let _ = raw_tx.send(event);
            }
            Err(e) => tracing::warn!("watcher: notify error: {e}"),
        }
    })?;
    watcher.watch(&dir, RecursiveMode::NonRecursive)?;

    let (async_tx, async_rx) = tokio::sync::mpsc::channel::<notify::Event>(EVENT_CHANNEL_CAP);
    let forward_task = tokio::task::spawn_blocking(move || {
        while let Ok(event) = raw_rx.recv() {
            if async_tx.blocking_send(event).is_err() {
                break;
            }
        }
        tracing::debug!("watcher: forward loop ended");
    });

    let consume_task = tokio::spawn(consume_events(db, provision, async_rx, auto_ssl));

    Ok(WatchState {
        _watcher: watcher,
        forward_task,
        consume_task,
    })
}

struct PendingPath {
    deadline: Instant,
    fingerprint: Option<DirFingerprint>,
    first_seen: Instant,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
struct DirFingerprint {
    entries: u64,
    bytes: u64,
    newest_mtime: Option<SystemTime>,
}

async fn fingerprint_dir(path: &Path) -> DirFingerprint {
    let mut fingerprint = DirFingerprint::default();
    let Ok(mut entries) = tokio::fs::read_dir(path).await else {
        return fingerprint;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        fingerprint.entries = fingerprint.entries.saturating_add(1);
        let Ok(meta) = entry.metadata().await else {
            continue;
        };
        fingerprint.bytes = fingerprint.bytes.saturating_add(meta.len());
        if let Ok(modified) = meta.modified() {
            fingerprint.newest_mtime = Some(match fingerprint.newest_mtime {
                Some(current) if current >= modified => current,
                _ => modified,
            });
        }
    }
    fingerprint
}

async fn wait_until(deadline: Option<Instant>) {
    match deadline {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending::<()>().await,
    }
}

async fn consume_events(
    db: SqlitePool,
    provision: Provisioner,
    mut events: tokio::sync::mpsc::Receiver<notify::Event>,
    auto_ssl: bool,
) {
    let mut pending: HashMap<PathBuf, PendingPath> = HashMap::new();
    let mut claimed: HashSet<PathBuf> = HashSet::new();

    loop {
        let next_deadline = pending.values().map(|p| p.deadline).min();
        tokio::select! {
            received = events.recv() => match received {
                Some(event) => queue_event(&mut pending, &claimed, &event),
                None => break,
            },
            () = wait_until(next_deadline) => {
                provision_settled(&db, &provision, &mut pending, &mut claimed, auto_ssl).await;
            }
        }
    }
    tracing::debug!("watcher: consume loop ended");
}

fn queue_event(
    pending: &mut HashMap<PathBuf, PendingPath>,
    claimed: &HashSet<PathBuf>,
    event: &notify::Event,
) {
    let now = Instant::now();
    let deadline = now + DEBOUNCE;

    let (gone, arriving): (&[PathBuf], &[PathBuf]) = match event.kind {
        EventKind::Modify(ModifyKind::Name(RenameMode::From)) => (&event.paths, &[]),
        EventKind::Modify(ModifyKind::Name(RenameMode::To)) => (&[], &event.paths),
        EventKind::Modify(ModifyKind::Name(RenameMode::Both)) => match event.paths.as_slice() {
            [from, to] => (std::slice::from_ref(from), std::slice::from_ref(to)),
            _ => (&[], &[]),
        },
        EventKind::Create(_) => (&[], &event.paths),
        _ => {
            for path in &event.paths {
                if let Some(entry) = pending.get_mut(path) {
                    entry.deadline = deadline;
                }
            }
            return;
        }
    };

    for path in gone {
        pending.remove(path);
    }
    for path in arriving {
        if let Some(entry) = pending.get_mut(path) {
            entry.deadline = deadline;
            continue;
        }
        if claimed.contains(path) {
            continue;
        }
        pending.insert(
            path.clone(),
            PendingPath {
                deadline,
                fingerprint: None,
                first_seen: now,
            },
        );
    }
}

async fn provision_settled(
    db: &SqlitePool,
    provision: &Provisioner,
    pending: &mut HashMap<PathBuf, PendingPath>,
    claimed: &mut HashSet<PathBuf>,
    auto_ssl: bool,
) {
    let now = Instant::now();
    let due: Vec<PathBuf> = pending
        .iter()
        .filter(|(_, entry)| entry.deadline <= now)
        .map(|(path, _)| path.clone())
        .collect();

    for path in due {
        let sample = fingerprint_dir(&path).await;
        let Some(entry) = pending.get_mut(&path) else {
            continue;
        };
        if entry.fingerprint != Some(sample) {
            entry.fingerprint = Some(sample);
            entry.deadline = Instant::now() + DEBOUNCE;
            continue;
        }
        if sample.entries == 0 && entry.first_seen.elapsed() < EMPTY_FOLDER_GRACE {
            entry.deadline = Instant::now() + DEBOUNCE;
            continue;
        }
        pending.remove(&path);

        if !claimed.insert(path.clone()) {
            continue;
        }
        if !handle_created_path(db, provision, &path, auto_ssl).await {
            claimed.remove(&path);
        }
    }
}

async fn handle_created_path(
    db: &SqlitePool,
    provision: &Provisioner,
    path: &Path,
    auto_ssl: bool,
) -> bool {
    if !path.is_dir() {
        return true;
    }

    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        tracing::warn!("watcher: created path has no usable name: {}", path.display());
        return true;
    };

    let root_path = path.display().to_string();

    match project_exists_for_root(db, &root_path).await {
        Ok(true) => {
            tracing::debug!("watcher: project already exists for {root_path}; skipping");
            return true;
        }
        Ok(false) => {}
        Err(e) => {
            tracing::warn!("watcher: could not check existing projects for {root_path}: {e}");
            return false;
        }
    }

    let php_version = active_php_version(db).await;

    tracing::info!("watcher: auto-creating project `{name}` from {root_path}");

    let input = CreateProjectInput {
        name: name.to_string(),
        php_version,
        root_path: Some(root_path.clone()),
        ssl_enabled: Some(auto_ssl),
        app_type: None,
        wordpress: None,
        laravel: None,
        extra_domains: None,
    };

    match provision(input).await {
        Ok(project) => {
            tracing::info!("watcher: created project `{}` ({})", project.name, project.domain);
            true
        }
        Err(e) => {
            tracing::warn!("watcher: failed to auto-create project from {root_path}: {e}");
            false
        }
    }
}

async fn project_exists_for_root(db: &SqlitePool, root_path: &str) -> Result<bool> {
    let row = sqlx::query("SELECT 1 FROM projects WHERE root_path = ? LIMIT 1")
        .bind(root_path)
        .fetch_optional(db)
        .await?;
    Ok(row.is_some())
}

async fn active_php_version(db: &SqlitePool) -> String {
    match settings::get(db, ACTIVE_PHP_KEY).await {
        Ok(Some(v)) if !v.trim().is_empty() => v,
        Ok(_) => DEFAULT_PHP_VERSION.to_string(),
        Err(e) => {
            tracing::warn!("watcher: could not read active PHP version ({e}); using default");
            DEFAULT_PHP_VERSION.to_string()
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;

    use std::sync::Mutex as StdMutex;

    use kaarrot_core::Project;
    use notify::event::CreateKind;
    use sqlx::sqlite::SqlitePoolOptions;

    async fn memory_pool() -> Result<SqlitePool> {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await?;
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS settings (
                key         TEXT PRIMARY KEY,
                value       TEXT NOT NULL,
                updated_at  TEXT NOT NULL
            )",
        )
        .execute(&pool)
        .await?;
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS projects (
                id           TEXT PRIMARY KEY,
                name         TEXT NOT NULL UNIQUE,
                domain       TEXT NOT NULL,
                php_version  TEXT NOT NULL,
                root_path    TEXT NOT NULL,
                ssl_enabled  INTEGER NOT NULL DEFAULT 1,
                created_at   TEXT NOT NULL,
                updated_at   TEXT NOT NULL
            )",
        )
        .execute(&pool)
        .await?;
        Ok(pool)
    }

    #[derive(Default)]
    struct Recorder {
        roots: StdMutex<Vec<String>>,
    }

    impl Recorder {
        fn roots(&self) -> Vec<String> {
            self.roots.lock().unwrap().clone()
        }
    }

    fn recording_provisioner(recorder: Arc<Recorder>) -> Provisioner {
        Arc::new(move |input: CreateProjectInput| {
            let recorder = Arc::clone(&recorder);
            Box::pin(async move {
                let root = input.root_path.clone().unwrap_or_default();
                recorder.roots.lock().unwrap().push(root.clone());
                Ok(Project {
                    id: format!("id-{}", input.name),
                    name: input.name.clone(),
                    domain: format!("{}.test", input.name),
                    php_version: input.php_version,
                    root_path: root,
                    ssl_enabled: input.ssl_enabled.unwrap_or(false),
                    public_dir: None,
                    app_type: "plain".to_string(),
                    created_database: None,
                    created_database_engine: None,
                    setup_options: None,
                    install_status: "ready".to_string(),
                    extra_domains: Vec::new(),
                    node_version: None,
                    created_at: String::new(),
                    updated_at: String::new(),
                })
            })
        })
    }

    fn folder_created(path: &Path) -> notify::Event {
        notify::Event::new(EventKind::Create(CreateKind::Folder)).add_path(path.to_path_buf())
    }

    async fn tick(
        db: &SqlitePool,
        provision: &Provisioner,
        pending: &mut HashMap<PathBuf, PendingPath>,
        claimed: &mut HashSet<PathBuf>,
    ) {
        tokio::time::sleep(DEBOUNCE + Duration::from_millis(60)).await;
        provision_settled(db, provision, pending, claimed, false).await;
    }

    #[tokio::test]
    async fn get_config_defaults_when_absent() -> Result<()> {
        let pool = memory_pool().await?;
        let config = get_config(&pool).await?;
        assert!(!config.enabled);
        assert!(config.dir.is_none());
        assert!(!config.auto_ssl);
        Ok(())
    }

    #[tokio::test]
    async fn set_then_get_config_round_trips() -> Result<()> {
        let pool = memory_pool().await?;
        let saved = WatcherConfig {
            enabled: true,
            dir: Some("C:/dev/sites".to_string()),
            auto_ssl: true,
        };
        set_config(&pool, &saved).await?;

        let loaded = get_config(&pool).await?;
        assert_eq!(loaded.enabled, saved.enabled);
        assert_eq!(loaded.dir, saved.dir);
        assert_eq!(loaded.auto_ssl, saved.auto_ssl);
        Ok(())
    }

    #[tokio::test]
    async fn get_config_falls_back_on_malformed_json() -> Result<()> {
        let pool = memory_pool().await?;
        settings::set(&pool, WATCHER_CONFIG_KEY, "{ not valid json").await?;
        let config = get_config(&pool).await?;
        assert!(!config.enabled);
        assert!(config.dir.is_none());
        Ok(())
    }

    #[tokio::test]
    async fn active_php_version_defaults_when_unset() -> Result<()> {
        let pool = memory_pool().await?;
        assert_eq!(active_php_version(&pool).await, DEFAULT_PHP_VERSION);
        settings::set(&pool, ACTIVE_PHP_KEY, "8.2").await?;
        assert_eq!(active_php_version(&pool).await, "8.2");
        Ok(())
    }

    #[tokio::test]
    async fn a_burst_of_events_for_one_folder_creates_exactly_one_project() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let site = tmp.path().join("racy-site");
        std::fs::create_dir(&site)?;
        std::fs::write(site.join("index.php"), b"<?php")?;

        let pool = memory_pool().await?;
        let recorder = Arc::new(Recorder::default());
        let provision = recording_provisioner(Arc::clone(&recorder));

        let mut pending: HashMap<PathBuf, PendingPath> = HashMap::new();
        let mut claimed: HashSet<PathBuf> = HashSet::new();

        for _ in 0..8 {
            queue_event(&mut pending, &claimed, &folder_created(&site));
        }
        assert_eq!(pending.len(), 1, "one folder must occupy one queue slot");

        provision_settled(&pool, &provision, &mut pending, &mut claimed, false).await;
        assert!(recorder.roots().is_empty(), "provisioned before the debounce elapsed");

        tick(&pool, &provision, &mut pending, &mut claimed).await;
        tick(&pool, &provision, &mut pending, &mut claimed).await;

        assert_eq!(recorder.roots(), vec![site.display().to_string()]);
        assert!(pending.is_empty());

        for _ in 0..8 {
            queue_event(&mut pending, &claimed, &folder_created(&site));
        }
        assert!(pending.is_empty(), "a claimed folder was queued a second time");
        tick(&pool, &provision, &mut pending, &mut claimed).await;
        assert_eq!(recorder.roots().len(), 1, "provisioned twice");
        Ok(())
    }

    #[tokio::test]
    async fn a_folder_still_being_written_is_not_provisioned_until_it_settles() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let site = tmp.path().join("copy-in-progress");

        let pool = memory_pool().await?;
        let recorder = Arc::new(Recorder::default());
        let provision = recording_provisioner(Arc::clone(&recorder));

        let mut pending: HashMap<PathBuf, PendingPath> = HashMap::new();
        let mut claimed: HashSet<PathBuf> = HashSet::new();

        std::fs::create_dir(&site)?;
        queue_event(&mut pending, &claimed, &folder_created(&site));

        for i in 0..6u32 {
            tokio::fs::write(site.join(format!("file-{i}.txt")), b"payload").await?;
            tick(&pool, &provision, &mut pending, &mut claimed).await;
            assert!(
                recorder.roots().is_empty(),
                "provisioned mid-copy after {} files",
                i + 1
            );
        }

        tick(&pool, &provision, &mut pending, &mut claimed).await;
        tick(&pool, &provision, &mut pending, &mut claimed).await;
        assert_eq!(recorder.roots(), vec![site.display().to_string()]);
        Ok(())
    }

    fn renamed(from: &Path, to: &Path) -> [notify::Event; 2] {
        [
            notify::Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::From)))
                .add_path(from.to_path_buf()),
            notify::Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::To)))
                .add_path(to.to_path_buf()),
        ]
    }

    #[tokio::test]
    async fn a_new_folder_is_adopted_under_the_name_it_is_given() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let placeholder = tmp.path().join("New folder");
        let named = tmp.path().join("shop");
        let pool = memory_pool().await?;
        let recorder = Arc::new(Recorder::default());
        let provision = recording_provisioner(Arc::clone(&recorder));
        let mut pending: HashMap<PathBuf, PendingPath> = HashMap::new();
        let mut claimed: HashSet<PathBuf> = HashSet::new();

        std::fs::create_dir(&placeholder)?;
        queue_event(&mut pending, &claimed, &folder_created(&placeholder));
        for _ in 0..3 {
            tick(&pool, &provision, &mut pending, &mut claimed).await;
        }
        assert!(recorder.roots().is_empty(), "adopted the placeholder name");

        std::fs::rename(&placeholder, &named)?;
        for event in renamed(&placeholder, &named) {
            queue_event(&mut pending, &claimed, &event);
        }
        std::fs::write(named.join("index.php"), b"<?php")?;
        for _ in 0..3 {
            tick(&pool, &provision, &mut pending, &mut claimed).await;
        }
        assert_eq!(recorder.roots(), vec![named.display().to_string()]);
        Ok(())
    }

    #[tokio::test]
    async fn an_empty_folder_is_adopted_once_its_grace_has_passed() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let site = tmp.path().join("blank-site");
        let pool = memory_pool().await?;
        let recorder = Arc::new(Recorder::default());
        let provision = recording_provisioner(Arc::clone(&recorder));
        let mut pending: HashMap<PathBuf, PendingPath> = HashMap::new();
        let mut claimed: HashSet<PathBuf> = HashSet::new();

        std::fs::create_dir(&site)?;
        queue_event(&mut pending, &claimed, &folder_created(&site));
        tick(&pool, &provision, &mut pending, &mut claimed).await;
        tick(&pool, &provision, &mut pending, &mut claimed).await;
        assert!(recorder.roots().is_empty(), "adopted inside the grace");

        tokio::time::sleep(EMPTY_FOLDER_GRACE).await;
        tick(&pool, &provision, &mut pending, &mut claimed).await;
        assert_eq!(recorder.roots(), vec![site.display().to_string()]);
        Ok(())
    }

    #[tokio::test]
    async fn a_failed_adoption_is_retried_after_the_folder_is_renamed() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let first = tmp.path().join("shop");
        let second = tmp.path().join("shop2");
        let pool = memory_pool().await?;
        let attempts = Arc::new(StdMutex::new(Vec::<String>::new()));
        let recorded = Arc::clone(&attempts);
        let succeed = recording_provisioner(Arc::new(Recorder::default()));
        let provision: Provisioner = Arc::new(move |input: CreateProjectInput| {
            let root = input.root_path.clone().unwrap_or_default();
            let n = {
                let mut all = recorded.lock().unwrap();
                all.push(root);
                all.len()
            };
            if n == 1 {
                Box::pin(async { Err("elevation was declined".to_owned()) })
            } else {
                succeed(input)
            }
        });
        let mut pending: HashMap<PathBuf, PendingPath> = HashMap::new();
        let mut claimed: HashSet<PathBuf> = HashSet::new();

        std::fs::create_dir(&first)?;
        std::fs::write(first.join("index.php"), b"<?php")?;
        queue_event(&mut pending, &claimed, &folder_created(&first));
        tick(&pool, &provision, &mut pending, &mut claimed).await;
        tick(&pool, &provision, &mut pending, &mut claimed).await;
        assert_eq!(attempts.lock().unwrap().len(), 1);
        assert!(claimed.is_empty(), "a failed folder stayed claimed");

        std::fs::rename(&first, &second)?;
        for event in renamed(&first, &second) {
            queue_event(&mut pending, &claimed, &event);
        }
        tick(&pool, &provision, &mut pending, &mut claimed).await;
        tick(&pool, &provision, &mut pending, &mut claimed).await;
        assert_eq!(
            attempts.lock().unwrap().clone(),
            vec![first.display().to_string(), second.display().to_string()]
        );
        assert!(claimed.contains(&second));
        Ok(())
    }

    #[tokio::test]
    async fn a_created_file_is_never_provisioned() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let file = tmp.path().join("notes.txt");
        std::fs::write(&file, b"hello")?;

        let pool = memory_pool().await?;
        let recorder = Arc::new(Recorder::default());
        let provision = recording_provisioner(Arc::clone(&recorder));

        let mut pending: HashMap<PathBuf, PendingPath> = HashMap::new();
        let mut claimed: HashSet<PathBuf> = HashSet::new();
        queue_event(&mut pending, &claimed, &folder_created(&file));
        tick(&pool, &provision, &mut pending, &mut claimed).await;
        tick(&pool, &provision, &mut pending, &mut claimed).await;
        assert!(recorder.roots().is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn a_folder_with_an_existing_project_row_is_skipped() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let site = tmp.path().join("already-adopted");
        std::fs::create_dir(&site)?;
        let root = site.display().to_string();

        let pool = memory_pool().await?;
        sqlx::query(
            "INSERT INTO projects (id, name, domain, php_version, root_path, ssl_enabled, created_at, updated_at)
             VALUES ('p1', 'already-adopted', 'already-adopted.test', '8.3', ?, 0, '', '')",
        )
        .bind(&root)
        .execute(&pool)
        .await?;

        let recorder = Arc::new(Recorder::default());
        let provision = recording_provisioner(Arc::clone(&recorder));

        let mut pending: HashMap<PathBuf, PendingPath> = HashMap::new();
        let mut claimed: HashSet<PathBuf> = HashSet::new();
        queue_event(&mut pending, &claimed, &folder_created(&site));
        tick(&pool, &provision, &mut pending, &mut claimed).await;
        tick(&pool, &provision, &mut pending, &mut claimed).await;
        assert!(recorder.roots().is_empty());
        Ok(())
    }

    #[test]
    fn non_create_events_extend_a_window_but_never_open_one() {
        let path = PathBuf::from("C:/dev/sites/thing");
        let modified = notify::Event::new(EventKind::Modify(
            notify::event::ModifyKind::Data(notify::event::DataChange::Any),
        ))
        .add_path(path.clone());

        let claimed: HashSet<PathBuf> = HashSet::new();
        let mut pending: HashMap<PathBuf, PendingPath> = HashMap::new();

        queue_event(&mut pending, &claimed, &modified);
        assert!(pending.is_empty(), "a modify opened a window on its own");

        queue_event(&mut pending, &claimed, &folder_created(&path));
        let first = pending.get(&path).map(|entry| entry.deadline);
        assert!(first.is_some());

        queue_event(&mut pending, &claimed, &modified);
        let second = pending.get(&path).map(|entry| entry.deadline);
        assert!(second >= first, "a later event must not pull the deadline in");
        assert_eq!(pending.len(), 1);
    }

    #[tokio::test]
    async fn live_watch_adopts_a_new_folder_once() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let pool = memory_pool().await?;
        let recorder = Arc::new(Recorder::default());

        let watcher = Watcher::new();
        watcher
            .apply(
                pool.clone(),
                recording_provisioner(Arc::clone(&recorder)),
                &WatcherConfig {
                    enabled: true,
                    dir: Some(tmp.path().display().to_string()),
                    auto_ssl: false,
                },
            )
            .await;
        tokio::time::sleep(Duration::from_millis(300)).await;

        let site = tmp.path().join("live-site");
        std::fs::create_dir(&site)?;
        for i in 0..8u32 {
            std::fs::write(site.join(format!("f{i}.txt")), b"payload")?;
            tokio::time::sleep(Duration::from_millis(120)).await;
        }
        assert!(recorder.roots().is_empty(), "adopted the folder mid-copy");

        tokio::time::sleep(Duration::from_secs(3)).await;
        watcher.stop().await;

        assert_eq!(recorder.roots(), vec![site.display().to_string()]);
        Ok(())
    }

    #[test]
    fn watcher_config_serialization_is_stable() -> Result<()> {
        let config = WatcherConfig {
            enabled: true,
            dir: Some("/srv/www".to_string()),
            auto_ssl: false,
        };
        let json = serde_json::to_string(&config)?;
        let back: WatcherConfig = serde_json::from_str(&json)?;
        assert_eq!(back.enabled, config.enabled);
        assert_eq!(back.dir, config.dir);
        assert_eq!(back.auto_ssl, config.auto_ssl);
        Ok(())
    }
}
