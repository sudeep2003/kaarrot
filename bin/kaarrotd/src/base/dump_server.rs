use std::collections::VecDeque;
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio::io::AsyncReadExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{watch, Mutex, Notify};

use kaarrot_config::DumpsSection;
use kaarrot_ipc::base::{DumpCategory, DumpCounts, DumpEvent, DumpExtStatus, Response};
use kaarrot_platform::PlatformDirs;

use crate::base::state::DaemonState;

const RING_CAP: usize = 2000;
const REMOVED_LOG_CAP: usize = 4096;
const RETAINED_REQUESTS: usize = 25;
const MAX_LINE_BYTES: usize = 256 * 1024;

const FEATURES: &[&str] = &[
    "dumps", "queries", "jobs", "views", "requests", "logs", "cache", "http",
];

fn feature_default(name: &str) -> bool {
    name != "http"
}

pub struct DumpStore {
    ring: Mutex<DumpRing>,
    rebind: Notify,
    bound: AtomicBool,
    persist: AtomicBool,
}

impl DumpStore {
    #[must_use]
    pub fn new() -> Self {
        Self {
            ring: Mutex::new(DumpRing::new()),
            rebind: Notify::new(),
            bound: AtomicBool::new(false),
            persist: AtomicBool::new(false),
        }
    }

    pub fn request_rebind(&self) {
        self.rebind.notify_one();
    }

    pub fn set_persist(&self, persist: bool) {
        self.persist.store(persist, Ordering::Release);
    }
}

impl Default for DumpStore {
    fn default() -> Self {
        Self::new()
    }
}

struct DumpPage {
    events: Vec<DumpEvent>,
    removed: Vec<u64>,
    counts: DumpCounts,
    latest_id: u64,
    min_live_id: u64,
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

    fn push(&mut self, frame: IncomingFrame, now_ms: u64, persist: bool) {
        if !self.recent_requests.iter().any(|r| r == &frame.request_id) {
            self.recent_requests.push_back(frame.request_id.clone());
            while self.recent_requests.len() > RETAINED_REQUESTS {
                if let Some(old) = self.recent_requests.pop_front() {
                    if !persist {
                        self.evict_request(&old);
                    }
                }
            }
        }
        self.next_id = self.next_id.saturating_add(1);
        let ts_ms = if frame.ts != 0 { frame.ts } else { now_ms };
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

    fn delete(&mut self, id: u64) {
        if let Some(idx) = self.events.iter().position(|e| e.id == id) {
            if self.events.remove(idx).is_some() {
                self.note_removed(id);
            }
        }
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

    fn list(&self, since_id: u64) -> DumpPage {
        let events = self
            .events
            .iter()
            .filter(|e| e.id > since_id)
            .cloned()
            .collect();
        let removed = self
            .removed
            .iter()
            .copied()
            .filter(|&id| id <= since_id)
            .collect();
        let min_live_id = self
            .events
            .front()
            .map_or(self.next_id.saturating_add(1), |e| e.id);
        DumpPage {
            events,
            removed,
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

pub async fn run(state: Arc<DaemonState>, mut shutdown_rx: watch::Receiver<bool>) {
    loop {
        let port = state.config.lock().await.dumps.port;
        let listener = match TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await {
            Ok(l) => {
                state.dumps.bound.store(true, Ordering::Release);
                tracing::info!(port, "dump server bound");
                l
            }
            Err(e) => {
                state.dumps.bound.store(false, Ordering::Release);
                tracing::warn!(port, error = %e, "dump server bind failed; will retry on port change");
                tokio::select! {
                    () = state.dumps.rebind.notified() => continue,
                    _ = shutdown_rx.changed() => return,
                }
            }
        };

        loop {
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    state.dumps.bound.store(false, Ordering::Release);
                    return;
                }
                () = state.dumps.rebind.notified() => break,
                accepted = listener.accept() => {
                    match accepted {
                        Ok((stream, _peer)) => {
                            let store = state.dumps.clone();
                            tokio::spawn(handle_conn(stream, store));
                        }
                        Err(e) => tracing::debug!(error = %e, "dump server accept failed"),
                    }
                }
            }
        }
        state.dumps.bound.store(false, Ordering::Release);
    }
}

async fn handle_conn(stream: TcpStream, store: Arc<DumpStore>) {
    let mut stream = stream;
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
                let persist = store.persist.load(Ordering::Acquire);
                let mut ring = store.ring.lock().await;
                ring.push(frame, now_ms(), persist);
            }
        }
    }
}

pub async fn list(state: &DaemonState, since_id: u64) -> Response {
    let page = state.dumps.ring.lock().await.list(since_id);
    Response::Dumps {
        events: page.events,
        removed_ids: page.removed,
        counts: page.counts,
        latest_id: page.latest_id,
        min_live_id: page.min_live_id,
    }
}

pub async fn clear(state: &DaemonState) -> Response {
    state.dumps.ring.lock().await.clear();
    Response::Ok
}

pub async fn delete(state: &DaemonState, id: u64) -> Response {
    state.dumps.ring.lock().await.delete(id);
    Response::Ok
}

pub async fn status(state: &DaemonState) -> Response {
    let (enabled, port, persist, features) = {
        let c = state.config.lock().await;
        let features = FEATURES
            .iter()
            .map(|&f| {
                (
                    (*f).to_string(),
                    c.dumps
                        .features
                        .get(f)
                        .copied()
                        .unwrap_or_else(|| feature_default(f)),
                )
            })
            .collect();
        (c.dumps.enabled, c.dumps.port, c.dumps.persist, features)
    };
    let counts = state.dumps.ring.lock().await.counts();
    let running = state.dumps.bound.load(Ordering::Acquire);
    let extensions = extension_presence(&state.dirs);
    Response::DumpsStatus {
        enabled,
        port,
        running,
        persist,
        extensions,
        counts,
        features,
    }
}

pub async fn set_persist(state: &DaemonState, persist: bool) -> Response {
    let resp = apply_config(state, |d| d.persist = persist).await;
    if matches!(resp, Response::Ok) {
        state.dumps.set_persist(persist);
    }
    resp
}

pub async fn set_enabled(state: &DaemonState, enabled: bool) -> Response {
    let was = state.config.lock().await.dumps.enabled;
    let resp = apply_config(state, |d| d.enabled = enabled).await;
    if matches!(resp, Response::Ok) && enabled && !was {
        ensure_ext_and_restart(state).await;
    }
    resp
}

async fn ensure_ext_and_restart(state: &DaemonState) {
    let dl = crate::base::php_install::ReqwestDownloader::new();
    let ensure = crate::base::ext_install::ensure_for_installed(&state.dirs, &dl);
    if tokio::time::timeout(std::time::Duration::from_secs(30), ensure)
        .await
        .is_err()
    {
        tracing::warn!("kaarrot-dump extension download timed out");
    }
    let mut mgr = state.php_manager.lock().await;
    for snap in mgr.snapshots() {
        if let Err(e) = mgr.restart(snap.version).await {
            tracing::warn!(version = %snap.version, error = %e, "failed to restart FPM pool after enabling dumps");
        }
    }
}

pub async fn set_feature(state: &DaemonState, feature: String, enabled: bool) -> Response {
    if !FEATURES.contains(&feature.as_str()) {
        return Response::Error {
            code: kaarrot_ipc::base::ErrorCode::NotFound,
            message: format!("unknown dump feature: {feature}"),
        };
    }
    apply_config(state, |d| {
        d.features.insert(feature, enabled);
    })
    .await
}

pub async fn set_port(state: &DaemonState, port: u16) -> Response {
    if port == 0 {
        return Response::Error {
            code: kaarrot_ipc::base::ErrorCode::Internal,
            message: "dump server port must be non-zero".into(),
        };
    }
    if port == state.config.lock().await.dumps.port {
        return Response::Ok;
    }
    match TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await {
        Ok(l) => drop(l),
        Err(e) => {
            return Response::Error {
                code: kaarrot_ipc::base::ErrorCode::PortInUse,
                message: format!("cannot bind dump server port {port}: {e}"),
            };
        }
    }
    let resp = apply_config(state, |d| d.port = port).await;
    if matches!(resp, Response::Ok) {
        state.dumps.request_rebind();
    }
    resp
}

async fn apply_config<F: FnOnce(&mut DumpsSection)>(state: &DaemonState, mutate: F) -> Response {
    let snapshot = {
        let mut cfg = state.config.lock().await;
        mutate(&mut cfg.dumps);
        if let Err(e) = cfg.save(&state.config_path) {
            return Response::Error {
                code: kaarrot_ipc::base::ErrorCode::Internal,
                message: format!("failed to save config: {e}"),
            };
        }
        cfg.dumps.clone()
    };
    if let Err(e) = write_state_file(&state.dirs, &snapshot) {
        tracing::warn!(error = %e, "failed to write dump state file");
    }
    Response::Ok
}

#[derive(Serialize)]
struct StateFile<'a> {
    enabled: bool,
    port: u16,
    features: std::collections::BTreeMap<&'a str, bool>,
}

pub fn write_state_file(dirs: &PlatformDirs, dumps: &DumpsSection) -> std::io::Result<()> {
    let dir = dirs.state.join("dumps");
    std::fs::create_dir_all(&dir)?;
    let features = FEATURES
        .iter()
        .map(|&f| {
            (
                f,
                dumps
                    .features
                    .get(f)
                    .copied()
                    .unwrap_or_else(|| feature_default(f)),
            )
        })
        .collect();
    let body = StateFile {
        enabled: dumps.enabled,
        port: dumps.port,
        features,
    };
    let json = serde_json::to_vec(&body).map_err(std::io::Error::other)?;
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!("state.json.{}.{}.tmp", std::process::id(), seq));
    let final_path = dir.join("state.json");
    std::fs::write(&tmp, &json)?;
    std::fs::rename(&tmp, &final_path)?;
    Ok(())
}

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn extension_presence(dirs: &PlatformDirs) -> Vec<DumpExtStatus> {
    let mut out: Vec<DumpExtStatus> = crate::base::ext_install::installed_versions(dirs)
        .into_iter()
        .map(|version| DumpExtStatus {
            version,
            present: crate::base::ext_install::so_path(dirs, version).is_file(),
            legacy: version.is_legacy(),
        })
        .collect();
    out.sort_by_key(|s| (s.version.major, s.version.minor));
    out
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

    fn frame(category: DumpCategory) -> IncomingFrame {
        frame_req(category, "req")
    }

    fn frame_req(category: DumpCategory, req: &str) -> IncomingFrame {
        IncomingFrame {
            category,
            ts: 0,
            site: "blog.test".into(),
            request_id: req.to_string(),
            payload: serde_json::json!({"x": 1}),
        }
    }

    #[test]
    fn concurrent_requests_do_not_clear_each_other() {
        let mut ring = DumpRing::new();
        ring.push(frame_req(DumpCategory::Query, "a"), 100, false);
        ring.push(frame_req(DumpCategory::Query, "b"), 100, false);
        ring.push(frame_req(DumpCategory::Query, "a"), 100, false);
        ring.push(frame_req(DumpCategory::Dump, "b"), 100, false);
        let page = ring.list(0);
        assert_eq!(
            page.events.len(),
            4,
            "interleaved concurrent requests coexist, not annihilate"
        );
    }

    #[test]
    fn non_persist_evicts_oldest_request_beyond_window() {
        let mut ring = DumpRing::new();
        for i in 0..RETAINED_REQUESTS + 2 {
            ring.push(frame_req(DumpCategory::Query, &format!("r{i}")), 100, false);
        }
        let page = ring.list(0);
        assert_eq!(page.events.len(), RETAINED_REQUESTS, "window-bounded");
        assert!(!page.events.iter().any(|e| e.id == 1 || e.id == 2));
        assert_eq!(page.min_live_id, 3);
    }

    #[test]
    fn persist_keeps_events_across_requests() {
        let mut ring = DumpRing::new();
        ring.push(frame_req(DumpCategory::Query, "r1"), 100, true);
        ring.push(frame_req(DumpCategory::Query, "r2"), 100, true);
        assert_eq!(
            ring.list(0).events.len(),
            2,
            "persist accumulates across requests"
        );
    }

    #[test]
    fn push_assigns_monotonic_ids_and_counts() {
        let mut ring = DumpRing::new();
        ring.push(frame(DumpCategory::Query), 100, false);
        ring.push(frame(DumpCategory::Query), 100, false);
        ring.push(frame(DumpCategory::Dump), 100, false);
        let page = ring.list(0);
        assert_eq!(page.events.len(), 3);
        assert!(page.removed.is_empty());
        assert_eq!(page.counts.queries, 2);
        assert_eq!(page.counts.dumps, 1);
        assert_eq!(page.latest_id, 3);
        assert_eq!(page.min_live_id, 1);
        assert_eq!(page.events.first().map(|e| e.id), Some(1));
    }

    #[test]
    fn list_since_filters_and_reports_removed() {
        let mut ring = DumpRing::new();
        ring.push(frame(DumpCategory::Query), 100, false);
        ring.push(frame(DumpCategory::Query), 100, false);
        ring.delete(1);
        let page = ring.list(2);
        assert!(page.events.is_empty(), "no events newer than id 2");
        assert_eq!(page.removed, vec![1], "id 1 was deleted and is <= since_id");
        assert_eq!(page.latest_id, 2);
    }

    #[test]
    fn eviction_drops_oldest_over_cap() {
        let mut ring = DumpRing::new();
        for _ in 0..RING_CAP + 10 {
            ring.push(frame(DumpCategory::Query), 100, false);
        }
        let page = ring.list(0);
        assert!(page.events.len() <= RING_CAP);
        let newest = RING_CAP as u64 + 10;
        assert!(
            page.events.iter().any(|e| e.id == newest),
            "newest retained"
        );
        assert!(!page.events.iter().any(|e| e.id == 1), "oldest evicted");
        assert!(page.min_live_id > 1);
    }

    #[test]
    fn clear_drops_everything() {
        let mut ring = DumpRing::new();
        ring.push(frame(DumpCategory::Dump), 100, false);
        ring.clear();
        let page = ring.list(1);
        assert!(page.events.is_empty());
        assert_eq!(page.removed, vec![1]);
        assert_eq!(page.counts.dumps, 0);
        assert_eq!(page.min_live_id, 2, "min_live_id = next_id + 1 when empty");
    }

    #[test]
    fn incoming_frame_accepts_canonical_wire_shape() {
        let f: IncomingFrame = serde_json::from_str(
            r#"{"category":"query","ts":1718360452123,"site":"blog.test","request_id":"abc","payload":{"sql":"select 1"}}"#,
        )
        .unwrap();
        assert_eq!(f.category, DumpCategory::Query);
        assert_eq!(f.ts, 1_718_360_452_123);
        assert_eq!(f.site, "blog.test");
        assert_eq!(f.request_id, "abc");
        assert_eq!(f.payload, serde_json::json!({"sql": "select 1"}));
        let minimal: IncomingFrame =
            serde_json::from_str(r#"{"category":"dump","payload":{}}"#).unwrap();
        assert_eq!(minimal.ts, 0);
        assert!(minimal.site.is_empty());
        assert!(minimal.request_id.is_empty());
    }

    #[test]
    fn state_file_byte_shape() {
        let body = StateFile {
            enabled: true,
            port: 2304,
            features: [("queries", true), ("http", false)].into_iter().collect(),
        };
        let s = serde_json::to_string(&body).unwrap();
        assert_eq!(
            s,
            r#"{"enabled":true,"port":2304,"features":{"http":false,"queries":true}}"#
        );
    }

    #[test]
    fn feature_default_only_http_is_off() {
        assert!(!feature_default("http"));
        for f in [
            "dumps", "queries", "jobs", "views", "requests", "logs", "cache",
        ] {
            assert!(feature_default(f), "{f} should default on");
        }
        for &f in FEATURES {
            let _ = feature_default(f);
        }
    }

    #[test]
    fn now_ms_is_nonzero() {
        assert!(now_ms() > 0, "wall clock should be well past the epoch");
    }

    #[test]
    fn push_stamps_now_when_ts_zero_and_preserves_explicit_ts() {
        let mut ring = DumpRing::new();
        ring.push(frame_req(DumpCategory::Dump, "r"), 12_345, false);
        let mut f = frame_req(DumpCategory::Dump, "r");
        f.ts = 999;
        ring.push(f, 12_345, false);
        let page = ring.list(0);
        assert_eq!(page.events[0].ts_ms, 12_345, "stamped on receipt");
        assert_eq!(page.events[1].ts_ms, 999, "explicit ts preserved");
    }

    #[test]
    fn delete_missing_id_is_noop() {
        let mut ring = DumpRing::new();
        ring.push(frame(DumpCategory::Query), 100, false);
        ring.delete(42);
        let page = ring.list(0);
        assert_eq!(page.events.len(), 1);
        assert!(page.removed.is_empty(), "no spurious removed entry");
    }

    #[test]
    fn counts_reflect_only_live_events_after_delete() {
        let mut ring = DumpRing::new();
        ring.push(frame(DumpCategory::Query), 100, false);
        ring.push(frame(DumpCategory::Dump), 100, false);
        ring.delete(2);
        let c = ring.counts();
        assert_eq!(c.queries, 1);
        assert_eq!(c.dumps, 0);
    }

    #[test]
    fn extension_presence_empty_without_installed_php() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = kaarrot_platform::PlatformDirs {
            config: tmp.path().join("c"),
            data: tmp.path().join("d"),
            state: tmp.path().join("s"),
            cache: tmp.path().join("ca"),
            runtime: tmp.path().join("r"),
        };
        assert!(extension_presence(&dirs).is_empty());
    }

    #[test]
    fn write_state_file_round_trips() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = kaarrot_platform::PlatformDirs {
            config: tmp.path().join("c"),
            data: tmp.path().join("d"),
            state: tmp.path().join("s"),
            cache: tmp.path().join("ca"),
            runtime: tmp.path().join("r"),
        };
        let mut features = std::collections::BTreeMap::new();
        features.insert("queries".to_string(), false);
        let dumps = DumpsSection {
            enabled: true,
            features,
            ..DumpsSection::default()
        };
        write_state_file(&dirs, &dumps).unwrap();
        let body = std::fs::read_to_string(dirs.state.join("dumps").join("state.json")).unwrap();
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["enabled"], serde_json::json!(true));
        assert_eq!(v["port"], serde_json::json!(2304));
        assert_eq!(v["features"]["queries"], serde_json::json!(false));
        assert_eq!(v["features"]["dumps"], serde_json::json!(true));
    }

    use crate::base::state::DaemonState;
    use crate::base::test_support::state_in;

    async fn push_live(state: &DaemonState, category: DumpCategory, req: &str) {
        state
            .dumps
            .ring
            .lock()
            .await
            .push(frame_req(category, req), 100, false);
    }

    #[tokio::test]
    async fn list_handler_pages_live_ring() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        push_live(&state, DumpCategory::Query, "r1").await;
        push_live(&state, DumpCategory::Dump, "r1").await;

        match list(&state, 0).await {
            Response::Dumps {
                events,
                removed_ids,
                counts,
                latest_id,
                min_live_id,
            } => {
                assert_eq!(events.len(), 2);
                assert!(removed_ids.is_empty());
                assert_eq!(counts.queries, 1);
                assert_eq!(counts.dumps, 1);
                assert_eq!(latest_id, 2);
                assert_eq!(min_live_id, 1);
            }
            other => panic!("expected Dumps, got {other:?}"),
        }

        match list(&state, 2).await {
            Response::Dumps { events, .. } => assert!(events.is_empty()),
            other => panic!("expected Dumps, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn delete_handler_removes_one_and_clear_empties() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        push_live(&state, DumpCategory::Query, "r").await;
        push_live(&state, DumpCategory::Query, "r").await;

        assert!(matches!(delete(&state, 1).await, Response::Ok));
        match list(&state, 0).await {
            Response::Dumps { events, .. } => {
                assert_eq!(events.len(), 1);
                assert_eq!(events[0].id, 2);
            }
            other => panic!("expected Dumps, got {other:?}"),
        }

        assert!(matches!(clear(&state).await, Response::Ok));
        match list(&state, 0).await {
            Response::Dumps { events, counts, .. } => {
                assert!(events.is_empty());
                assert_eq!(counts.queries, 0);
            }
            other => panic!("expected Dumps, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn status_handler_reports_defaults_and_counts() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        push_live(&state, DumpCategory::Query, "r").await;

        match status(&state).await {
            Response::DumpsStatus {
                enabled,
                port,
                running,
                persist,
                extensions,
                counts,
                features,
            } => {
                assert!(!enabled);
                assert_eq!(port, 2304);
                assert!(!running);
                assert!(!persist);
                assert!(extensions.is_empty());
                assert_eq!(counts.queries, 1);
                assert_eq!(features.len(), FEATURES.len());
                assert_eq!(features.get("http"), Some(&false));
                assert_eq!(features.get("dumps"), Some(&true));
            }
            other => panic!("expected DumpsStatus, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn set_persist_updates_config_flag_and_state_file() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());

        assert!(matches!(set_persist(&state, true).await, Response::Ok));
        assert!(state.config.lock().await.dumps.persist);
        assert!(state.dumps.persist.load(Ordering::Acquire));
        let reloaded = kaarrot_config::Config::load(&state.config_path).unwrap();
        assert!(reloaded.dumps.persist);
        let sf = state.dirs.state.join("dumps").join("state.json");
        assert!(sf.is_file());

        assert!(matches!(set_persist(&state, false).await, Response::Ok));
        assert!(!state.dumps.persist.load(Ordering::Acquire));
    }

    #[tokio::test]
    async fn set_feature_known_persists_unknown_is_not_found() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());

        assert!(matches!(
            set_feature(&state, "queries".into(), false).await,
            Response::Ok
        ));
        assert_eq!(
            state.config.lock().await.dumps.features.get("queries"),
            Some(&false)
        );

        match set_feature(&state, "bogus".into(), true).await {
            Response::Error { code, message } => {
                assert!(matches!(code, kaarrot_ipc::base::ErrorCode::NotFound));
                assert!(message.contains("bogus"), "{message}");
            }
            other => panic!("expected NotFound, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn set_enabled_config_only_branches_are_ok() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());

        assert!(matches!(set_enabled(&state, false).await, Response::Ok));
        assert!(!state.config.lock().await.dumps.enabled);

        state.config.lock().await.dumps.enabled = true;
        assert!(matches!(set_enabled(&state, true).await, Response::Ok));
        assert!(state.config.lock().await.dumps.enabled);
        let reloaded = kaarrot_config::Config::load(&state.config_path).unwrap();
        assert!(reloaded.dumps.enabled);
    }

    #[tokio::test]
    async fn set_port_rejects_zero_noops_same_and_moves_to_new() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());

        match set_port(&state, 0).await {
            Response::Error { code, .. } => {
                assert!(matches!(code, kaarrot_ipc::base::ErrorCode::Internal));
            }
            other => panic!("expected Error, got {other:?}"),
        }

        let cur = state.config.lock().await.dumps.port;
        assert!(matches!(set_port(&state, cur).await, Response::Ok));

        let probe = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let free = probe.local_addr().unwrap().port();
        drop(probe);
        assert_ne!(free, cur);
        assert!(matches!(set_port(&state, free).await, Response::Ok));
        assert_eq!(state.config.lock().await.dumps.port, free);
        let reloaded = kaarrot_config::Config::load(&state.config_path).unwrap();
        assert_eq!(reloaded.dumps.port, free);
    }

    #[tokio::test]
    async fn apply_config_writes_state_file_matching_config() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());

        assert!(matches!(
            set_feature(&state, "cache".into(), false).await,
            Response::Ok
        ));
        let sf = state.dirs.state.join("dumps").join("state.json");
        let body = std::fs::read_to_string(sf).unwrap();
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["features"]["cache"], serde_json::json!(false));
        assert_eq!(v["features"]["queries"], serde_json::json!(true));
        assert_eq!(v["enabled"], serde_json::json!(false));
    }
}
