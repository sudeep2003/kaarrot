use std::collections::VecDeque;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use serde::Deserialize;
use tokio::io::AsyncReadExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex;

use kaarrot_ipc::rpc::{DumpsInfo, DumpsPage};
use kaarrot_ipc::base::{DumpCategory, DumpCounts, DumpEvent};
use kaarrot_platform::ctx::Ctx;

use crate::state::AppState;

const RING_CAP: usize = 2000;

const REMOVED_LOG_CAP: usize = 4096;

const RETAINED_REQUESTS: usize = 25;

const MAX_LINE_BYTES: usize = 256 * 1024;

const SCRIPT: &str = include_str!("../assets/kaarrot_dump.php");

const INI_FILE: &str = "kaarrot-dump.ini";

pub struct DumpStore {
    ring: Mutex<DumpRing>,
    endpoint: std::sync::Mutex<String>,
}

impl DumpStore {
    #[must_use]
    pub fn new() -> Self {
        Self {
            ring: Mutex::new(DumpRing::new()),
            endpoint: std::sync::Mutex::new(String::new()),
        }
    }

    #[must_use]
    pub fn endpoint(&self) -> String {
        self.endpoint
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn set_endpoint(&self, value: &str) {
        let mut guard = self
            .endpoint
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        value.clone_into(&mut guard);
    }
}

impl Default for DumpStore {
    fn default() -> Self {
        Self::new()
    }
}

struct DumpRing {
    events: VecDeque<DumpEvent>,
    removed: VecDeque<u64>,
    next_id: u64,
    recent_requests: VecDeque<String>,
}

impl DumpRing {
    const fn new() -> Self {
        Self {
            events: VecDeque::new(),
            removed: VecDeque::new(),
            next_id: 0,
            recent_requests: VecDeque::new(),
        }
    }

    fn push(&mut self, frame: IncomingFrame, now_ms: u64) {
        if !self.recent_requests.iter().any(|r| r == &frame.request_id) {
            self.recent_requests.push_back(frame.request_id.clone());
            while self.recent_requests.len() > RETAINED_REQUESTS {
                if let Some(old) = self.recent_requests.pop_front() {
                    self.evict_request(&old);
                }
            }
        }
        self.next_id = self.next_id.saturating_add(1);
        let ts_ms = if frame.ts == 0 { now_ms } else { frame.ts };
        self.events.push_back(DumpEvent {
            id: self.next_id,
            category: frame.category,
            ts_ms,
            site: frame.site,
            request_id: frame.request_id,
            payload: frame.payload,
        });
        while self.events.len() > RING_CAP {
            if let Some(ev) = self.events.pop_front() {
                self.note_removed(ev.id);
            }
        }
    }

    fn note_removed(&mut self, id: u64) {
        self.removed.push_back(id);
        self.trim_removed();
    }

    fn trim_removed(&mut self) {
        while self.removed.len() > REMOVED_LOG_CAP {
            self.removed.pop_front();
        }
    }

    fn evict_request(&mut self, req: &str) {
        let mut kept = VecDeque::with_capacity(self.events.len());
        for ev in self.events.drain(..) {
            if ev.request_id == req {
                self.removed.push_back(ev.id);
            } else {
                kept.push_back(ev);
            }
        }
        self.events = kept;
        self.trim_removed();
    }

    fn clear(&mut self) {
        for ev in self.events.drain(..) {
            self.removed.push_back(ev.id);
        }
        self.recent_requests.clear();
        self.trim_removed();
    }

    fn counts(&self) -> DumpCounts {
        let mut c = DumpCounts::default();
        for e in &self.events {
            c.increment(e.category);
        }
        c
    }

    fn list(&self, since_id: u64) -> DumpsPage {
        let events = self
            .events
            .iter()
            .filter(|e| e.id > since_id)
            .cloned()
            .collect();
        let removed_ids = self
            .removed
            .iter()
            .copied()
            .filter(|&id| id <= since_id)
            .collect();
        let min_live_id = self
            .events
            .front()
            .map_or(self.next_id.saturating_add(1), |e| e.id);
        DumpsPage {
            events,
            removed_ids,
            counts: self.counts(),
            latest_id: self.next_id,
            min_live_id,
        }
    }
}

#[derive(Deserialize)]
struct IncomingFrame {
    category: DumpCategory,
    #[serde(default)]
    ts: u64,
    #[serde(default)]
    site: String,
    #[serde(default)]
    request_id: String,
    payload: serde_json::Value,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

pub fn dumps_dir(ctx: &Ctx) -> Result<PathBuf> {
    Ok(ctx.app_data_dir()?.join("dumps"))
}

pub fn script_path(ctx: &Ctx) -> Result<PathBuf> {
    Ok(dumps_dir(ctx)?.join("kaarrot_dump.php"))
}

fn endpoint_file(ctx: &Ctx) -> Result<PathBuf> {
    Ok(dumps_dir(ctx)?.join("endpoint"))
}

fn ini_path(ctx: &Ctx) -> Result<PathBuf> {
    Ok(kaarrot_vhost::php::conf_d_dir(ctx)?.join(INI_FILE))
}

pub fn write_script(ctx: &Ctx) -> Result<PathBuf> {
    let dir = dumps_dir(ctx)?;
    std::fs::create_dir_all(&dir).with_context(|| format!("could not create {}", dir.display()))?;
    let script = script_path(ctx)?;
    kaarrot_platform::atomic_write::write(&script, SCRIPT.as_bytes())
        .with_context(|| format!("could not write {}", script.display()))?;
    Ok(script)
}

fn write_endpoint(ctx: &Ctx, addr: SocketAddr) -> Result<()> {
    let file = endpoint_file(ctx)?;
    kaarrot_platform::atomic_write::write(&file, addr.to_string().as_bytes())
        .with_context(|| format!("could not write {}", file.display()))
}

pub fn clear_endpoint(ctx: &Ctx) {
    if let Ok(file) = endpoint_file(ctx) {
        let _ = std::fs::remove_file(file);
    }
}

fn render_ini(script: &Path) -> Option<String> {
    let path = script.display().to_string().replace('\\', "/");
    if path.is_empty()
        || path
            .chars()
            .any(|c| c.is_control() || matches!(c, '"' | ';' | '#'))
    {
        return None;
    }
    Some(format!(
        "; Kaarrot-managed — toggle from the Debug screen. Do not edit by hand.\n\
         ; Prepends the capture helper to every PHP request: it defines\n\
         ; kaarrot_dump() and forwards captured values to the daemon's loopback\n\
         ; collector. With the daemon down it does nothing at all.\n\
         auto_prepend_file = \"{path}\"\n"
    ))
}

#[must_use]
pub fn capture_is_enabled(ctx: &Ctx) -> bool {
    ini_path(ctx).is_ok_and(|p| p.is_file())
}

async fn write_capture_ini(ctx: &Ctx, enabled: bool) -> Result<()> {
    let path = ini_path(ctx)?;
    if !enabled {
        if tokio::fs::try_exists(&path).await.unwrap_or(false) {
            tokio::fs::remove_file(&path).await?;
        }
        return Ok(());
    }

    let script = write_script(ctx)?;
    let body = render_ini(&script).with_context(|| {
        format!(
            "cannot prepend {} — the path is not expressible in a php.ini value",
            script.display()
        )
    })?;
    if let Some(dir) = path.parent() {
        tokio::fs::create_dir_all(dir).await?;
    }
    tokio::fs::write(&path, body).await?;
    Ok(())
}

pub async fn serve(ctx: &Ctx, store: Arc<DumpStore>) -> Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .context("could not bind the dump collector")?;
    let addr = listener.local_addr()?;
    store.set_endpoint(&addr.to_string());
    write_endpoint(ctx, addr)?;
    tracing::info!(%addr, "dump collector ready");

    loop {
        match listener.accept().await {
            Ok((stream, _peer)) => {
                let store = Arc::clone(&store);
                tokio::spawn(read_frames(stream, store));
            }
            Err(e) => tracing::debug!("dump collector accept failed: {e}"),
        }
    }
}

async fn read_frames(mut stream: TcpStream, store: Arc<DumpStore>) {
    let mut pending: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let n = match stream.read(&mut chunk).await {
            Ok(0) | Err(_) => return,
            Ok(n) => n,
        };
        let Some(slice) = chunk.get(..n) else {
            return;
        };
        if pending.len().saturating_add(slice.len()) > MAX_LINE_BYTES {
            return;
        }
        pending.extend_from_slice(slice);
        while let Some(pos) = pending.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = pending.drain(..pos).collect();
            pending.drain(..1);
            if line.is_empty() {
                continue;
            }
            if let Ok(frame) = serde_json::from_slice::<IncomingFrame>(&line) {
                store.ring.lock().await.push(frame, now_ms());
            }
        }
    }
}

pub async fn list(state: &AppState, since_id: u64) -> Result<DumpsPage, String> {
    Ok(state.dumps.ring.lock().await.list(since_id))
}

pub async fn clear(state: &AppState) -> Result<(), String> {
    state.dumps.ring.lock().await.clear();
    Ok(())
}

pub async fn status(ctx: &Ctx, state: &AppState) -> Result<DumpsInfo, String> {
    let endpoint = state.dumps.endpoint();
    let script = script_path(ctx).map_or_else(|_| String::new(), |p| p.display().to_string());
    let php_running = state
        .orchestrator
        .php
        .status()
        .await
        .map(|s| s.running)
        .unwrap_or(false);
    Ok(DumpsInfo {
        enabled: capture_is_enabled(ctx),
        listening: !endpoint.is_empty(),
        endpoint,
        script_path: script,
        php_running,
    })
}

pub async fn set_capture(ctx: &Ctx, state: &AppState, enabled: bool) -> Result<DumpsInfo, String> {
    write_capture_ini(ctx, enabled)
        .await
        .map_err(|e| format!("could not {} capture: {e:#}", if enabled { "enable" } else { "disable" }))?;
    crate::handlers::php::restart_php_if_running(ctx, state).await?;
    status(ctx, state).await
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

    fn frame_req(category: DumpCategory, req: &str) -> IncomingFrame {
        IncomingFrame {
            category,
            ts: 0,
            site: "demo-test.test".into(),
            request_id: req.to_string(),
            payload: serde_json::json!({ "x": 1 }),
        }
    }

    fn frame(category: DumpCategory) -> IncomingFrame {
        frame_req(category, "req")
    }

    #[test]
    fn push_assigns_monotonic_ids_and_counts() {
        let mut ring = DumpRing::new();
        ring.push(frame(DumpCategory::Dump), 100);
        ring.push(frame(DumpCategory::Dump), 100);
        ring.push(frame(DumpCategory::Log), 100);
        let page = ring.list(0);
        assert_eq!(page.events.len(), 3);
        assert!(page.removed_ids.is_empty());
        assert_eq!(page.counts.dumps, 2);
        assert_eq!(page.counts.logs, 1);
        assert_eq!(page.latest_id, 3);
        assert_eq!(page.min_live_id, 1);
        assert_eq!(page.events.first().map(|e| e.id), Some(1));
    }

    #[test]
    fn concurrent_requests_do_not_clear_each_other() {
        let mut ring = DumpRing::new();
        ring.push(frame_req(DumpCategory::Dump, "a"), 100);
        ring.push(frame_req(DumpCategory::Dump, "b"), 100);
        ring.push(frame_req(DumpCategory::Dump, "a"), 100);
        ring.push(frame_req(DumpCategory::Log, "b"), 100);
        assert_eq!(ring.list(0).events.len(), 4);
    }

    #[test]
    fn the_request_window_evicts_the_oldest_request_whole() {
        let mut ring = DumpRing::new();
        for i in 0..RETAINED_REQUESTS + 2 {
            ring.push(frame_req(DumpCategory::Dump, &format!("r{i}")), 100);
        }
        let page = ring.list(0);
        assert_eq!(page.events.len(), RETAINED_REQUESTS);
        assert!(!page.events.iter().any(|e| e.id == 1 || e.id == 2));
        assert_eq!(page.min_live_id, 3);
    }

    #[test]
    fn eviction_drops_the_oldest_over_the_cap() {
        let mut ring = DumpRing::new();
        for _ in 0..RING_CAP + 10 {
            ring.push(frame(DumpCategory::Dump), 100);
        }
        let page = ring.list(0);
        assert!(page.events.len() <= RING_CAP);
        assert!(page.events.iter().any(|e| e.id == RING_CAP as u64 + 10));
        assert!(!page.events.iter().any(|e| e.id == 1));
        assert!(page.min_live_id > 1);
    }

    #[test]
    fn list_since_filters_and_reports_removed() {
        let mut ring = DumpRing::new();
        ring.push(frame_req(DumpCategory::Dump, "a"), 100);
        ring.push(frame_req(DumpCategory::Dump, "b"), 100);
        ring.evict_request("a");
        let page = ring.list(2);
        assert!(page.events.is_empty(), "nothing newer than id 2");
        assert_eq!(page.removed_ids, vec![1]);
        assert_eq!(page.latest_id, 2);
    }

    #[test]
    fn clear_drops_everything_and_parks_the_cursor_past_the_end() {
        let mut ring = DumpRing::new();
        ring.push(frame(DumpCategory::Dump), 100);
        ring.clear();
        let page = ring.list(1);
        assert!(page.events.is_empty());
        assert_eq!(page.removed_ids, vec![1]);
        assert_eq!(page.counts.dumps, 0);
        assert_eq!(page.min_live_id, 2);
    }

    #[test]
    fn an_absent_timestamp_is_stamped_on_receipt_and_an_explicit_one_is_kept() {
        let mut ring = DumpRing::new();
        ring.push(frame(DumpCategory::Dump), 12_345);
        let mut explicit = frame(DumpCategory::Dump);
        explicit.ts = 999;
        ring.push(explicit, 12_345);
        let page = ring.list(0);
        assert_eq!(page.events[0].ts_ms, 12_345);
        assert_eq!(page.events[1].ts_ms, 999);
    }

    #[test]
    fn now_ms_is_past_the_epoch() {
        assert!(now_ms() > 0);
    }

    #[test]
    fn the_producers_frame_shape_parses() {
        let f: IncomingFrame = serde_json::from_str(
            r#"{"category":"dump","ts":1718360452123,"site":"demo-test.test",
                "request_id":"abc","payload":{"file":"x.php","line":3}}"#,
        )
        .unwrap();
        assert_eq!(f.category, DumpCategory::Dump);
        assert_eq!(f.ts, 1_718_360_452_123);
        assert_eq!(f.site, "demo-test.test");
        assert_eq!(f.request_id, "abc");

        let minimal: IncomingFrame =
            serde_json::from_str(r#"{"category":"log","payload":{}}"#).unwrap();
        assert_eq!(minimal.ts, 0);
        assert!(minimal.site.is_empty());
        assert!(minimal.request_id.is_empty());
    }

    #[test]
    fn every_category_the_producer_emits_is_accepted() {
        for tag in ["dump", "log", "request"] {
            let line = format!(r#"{{"category":"{tag}","payload":{{}}}}"#);
            assert!(
                serde_json::from_str::<IncomingFrame>(&line).is_ok(),
                "category `{tag}` must parse"
            );
        }
    }

    #[test]
    fn the_ini_quotes_the_script_and_uses_forward_slashes() {
        let ini = render_ini(Path::new(r"C:\Users\dev\AppData\Roaming\Kaarrot\dumps\kaarrot_dump.php"))
            .expect("an ordinary Windows path must render");
        assert!(
            ini.contains(
                "auto_prepend_file = \"C:/Users/dev/AppData/Roaming/Kaarrot/dumps/kaarrot_dump.php\""
            ),
            "{ini}"
        );
    }

    #[test]
    fn a_spaced_path_survives() {
        let ini = render_ini(Path::new(r"C:\Program Files\Kaarrot\dumps\kaarrot_dump.php")).unwrap();
        assert!(ini.contains("\"C:/Program Files/Kaarrot/dumps/kaarrot_dump.php\""), "{ini}");
    }

    #[test]
    fn a_path_that_cannot_be_expressed_yields_no_ini() {
        for bad in [
            "C:/k;evil/kaarrot_dump.php",
            "C:/k#evil/kaarrot_dump.php",
            "C:/k\nauto_prepend_file = evil.php\n/kaarrot_dump.php",
            "C:/k\"evil/kaarrot_dump.php",
            "",
        ] {
            assert!(
                render_ini(Path::new(bad)).is_none(),
                "must refuse to render for {bad:?}"
            );
        }
    }

    #[test]
    fn the_producer_matches_the_contract_this_module_serves() {
        assert!(SCRIPT.contains("kaarrot_dump"), "the helper must be defined");
        assert!(SCRIPT.contains("'request_id'"), "frames must carry a request id");
        assert!(SCRIPT.contains("/endpoint"), "the endpoint file is how it finds us");
        assert!(
            SCRIPT.contains("PHP_SAPI"),
            "CLI runs must opt out — conf.d is also on the tooling path"
        );
    }

    #[test]
    fn the_producer_can_neither_end_nor_write_to_a_request() {
        for banned in ["die(", "exit;", "exit(", "throw new", "echo ", "print "] {
            assert!(
                !SCRIPT.contains(banned),
                "the producer must not contain `{banned}`"
            );
        }
    }

    #[test]
    fn the_endpoint_is_empty_until_the_collector_binds() {
        let store = DumpStore::new();
        assert!(store.endpoint().is_empty());
        store.set_endpoint("127.0.0.1:51234");
        assert_eq!(store.endpoint(), "127.0.0.1:51234");
    }

    #[tokio::test]
    async fn frames_written_to_a_real_socket_land_in_the_ring() {
        use tokio::io::AsyncWriteExt as _;

        let store = Arc::new(DumpStore::new());
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let accepted = Arc::clone(&store);
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(read_frames(stream, Arc::clone(&accepted)));
            }
        });

        let mut client = TcpStream::connect(addr).await.unwrap();
        client
            .write_all(
                concat!(
                    r#"{"category":"dump","site":"demo-test.test","request_id":"r1","payload":{"a":1}}"#,
                    "\n",
                    "not json at all\n",
                    r#"{"category":"log","site":"demo-test.test","request_id":"r1","payload":{"b":2}}"#,
                    "\n",
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        client.shutdown().await.unwrap();

        for _ in 0..200 {
            if store.ring.lock().await.list(0).events.len() == 2 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        let page = store.ring.lock().await.list(0);
        assert_eq!(page.events.len(), 2, "the malformed line must not cost the others");
        assert_eq!(page.counts.dumps, 1);
        assert_eq!(page.counts.logs, 1);
        assert_eq!(page.events[0].site, "demo-test.test");
    }

    #[tokio::test]
    async fn an_unterminated_flood_is_bounded() {
        use tokio::io::AsyncWriteExt as _;

        let store = Arc::new(DumpStore::new());
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let accepted = Arc::clone(&store);
        let served = tokio::spawn(async move {
            if let Ok((stream, _)) = listener.accept().await {
                read_frames(stream, accepted).await;
            }
        });

        let mut client = TcpStream::connect(addr).await.unwrap();
        let payload = vec![b'x'; MAX_LINE_BYTES + 4096];
        let _ = client.write_all(&payload).await;
        let _ = client.shutdown().await;

        tokio::time::timeout(std::time::Duration::from_secs(5), served)
            .await
            .expect("the reader must return rather than buffer")
            .unwrap();
        assert!(store.ring.lock().await.list(0).events.is_empty());
    }

    #[test]
    fn the_script_and_endpoint_sit_together_outside_the_data_root() {
        let tmp = tempfile::tempdir().unwrap();
        let ctx = Ctx::with_dirs(
            tmp.path().to_path_buf(),
            None,
            Arc::new(kaarrot_platform::ctx::NullSink),
        );
        let dir = dumps_dir(&ctx).unwrap();
        assert_eq!(dir, tmp.path().join("dumps"));
        assert_eq!(script_path(&ctx).unwrap().parent(), Some(dir.as_path()));
        assert_eq!(endpoint_file(&ctx).unwrap().parent(), Some(dir.as_path()));
    }

    #[test]
    fn the_drop_in_lives_beside_the_xdebug_one() {
        let tmp = tempfile::tempdir().unwrap();
        let ctx = Ctx::with_dirs(
            tmp.path().to_path_buf(),
            None,
            Arc::new(kaarrot_platform::ctx::NullSink),
        );
        let ini = ini_path(&ctx).unwrap();
        assert_eq!(
            ini.parent(),
            kaarrot_vhost::php::xdebug_ini_path(&ctx).unwrap().parent(),
            "both toggles are scanned from the same PHP_INI_SCAN_DIR"
        );
        assert!(!capture_is_enabled(&ctx), "absent ini means off");
    }

    #[tokio::test]
    async fn enabling_writes_both_files_and_disabling_removes_only_the_ini() {
        let tmp = tempfile::tempdir().unwrap();
        let ctx = Ctx::with_dirs(
            tmp.path().to_path_buf(),
            None,
            Arc::new(kaarrot_platform::ctx::NullSink),
        );

        write_capture_ini(&ctx, true).await.unwrap();
        assert!(capture_is_enabled(&ctx));
        let script = script_path(&ctx).unwrap();
        assert!(script.is_file(), "the ini must never name a file that is absent");
        let ini = std::fs::read_to_string(ini_path(&ctx).unwrap()).unwrap();
        assert!(ini.contains("auto_prepend_file"), "{ini}");

        write_capture_ini(&ctx, false).await.unwrap();
        assert!(!capture_is_enabled(&ctx));
        assert!(
            script.is_file(),
            "the script is harmless when nothing prepends it; leaving it avoids a rewrite"
        );

        write_capture_ini(&ctx, false).await.unwrap();
    }

    #[tokio::test]
    async fn the_endpoint_file_is_published_and_cleared() {
        let tmp = tempfile::tempdir().unwrap();
        let ctx = Ctx::with_dirs(
            tmp.path().to_path_buf(),
            None,
            Arc::new(kaarrot_platform::ctx::NullSink),
        );
        std::fs::create_dir_all(dumps_dir(&ctx).unwrap()).unwrap();

        let addr: SocketAddr = "127.0.0.1:51234".parse().unwrap();
        write_endpoint(&ctx, addr).unwrap();
        let file = endpoint_file(&ctx).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "127.0.0.1:51234");

        clear_endpoint(&ctx);
        assert!(!file.exists(), "a stale endpoint would be dialled by every request");
        clear_endpoint(&ctx);
    }
}
