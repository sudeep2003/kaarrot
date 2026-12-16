use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use anyhow::Result;
use chrono::Utc;
use tokio::io::{
    AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWriteExt, BufReader,
};
use tokio::process::{ChildStderr, ChildStdout};
use tokio::sync::Mutex;

use kaarrot_ipc::Event;
use kaarrot_platform::ctx::Ctx;

use crate::pure::{ansi, severity};

pub use kaarrot_core::{LogLevel, LogLine};

const MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;

const FOLLOW_POLL: std::time::Duration = std::time::Duration::from_millis(300);

const FOLLOW_CHUNK_LIMIT: u64 = 1024 * 1024;

pub fn service_log_dir(ctx: &Ctx) -> Result<PathBuf> {
    Ok(ctx.app_data_dir()?.join("logs").join("services"))
}

pub fn service_log_path(ctx: &Ctx, service: &str) -> Result<PathBuf> {
    Ok(service_log_dir(ctx)?.join(format!("{service}.log")))
}

pub fn service_error_log_path(ctx: &Ctx, service: &str) -> Result<PathBuf> {
    Ok(service_log_dir(ctx)?.join(format!("{service}-error.log")))
}

pub fn worker_log_dir(ctx: &Ctx) -> Result<PathBuf> {
    Ok(ctx.app_data_dir()?.join("logs").join("workers"))
}

pub fn project_worker_log_dir(ctx: &Ctx, project_id: &str) -> Result<PathBuf> {
    Ok(worker_log_dir(ctx)?.join(project_id))
}

pub fn worker_log_path(ctx: &Ctx, project_id: &str, worker: &str) -> Result<PathBuf> {
    Ok(project_worker_log_dir(ctx, project_id)?.join(format!("{worker}.log")))
}

pub fn persist_lines_blocking(reader: impl std::io::Read, source: &str, path: &Path) {
    use std::io::{BufRead as _, Write as _};

    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let open = |p: &Path| {
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(p)
    };
    let mut written = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let mut file = match open(path) {
        Ok(f) => Some(f),
        Err(e) => {
            tracing::debug!("could not open {}: {e}", path.display());
            None
        }
    };
    let mut lines = std::io::BufReader::new(reader);
    let mut raw = Vec::new();
    loop {
        raw.clear();
        match lines.read_until(b'\n', &mut raw) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let text = String::from_utf8_lossy(&raw);
        let Some(line) = to_log_line(source, text.trim_end_matches(['\r', '\n'])) else {
            continue;
        };
        let rendered = format_line(&line);
        if let Some(f) = file.as_mut() {
            if let Err(e) = f.write_all(rendered.as_bytes()) {
                tracing::debug!("could not persist {source} log line: {e}");
            }
        }
        written += rendered.len() as u64;
        if written > MAX_LOG_BYTES {
            drop(file.take());
            roll_blocking(path);
            written = 0;
            file = open(path).ok();
        }
    }
}

pub async fn append_note(path: &Path, source: &str, level: LogLevel, message: &str) {
    if let Some(parent) = path.parent() {
        let _ = tokio::fs::create_dir_all(parent).await;
    }
    let line = LogLine {
        service: source.into(),
        level,
        message: message.to_owned(),
        timestamp: Utc::now().to_rfc3339(),
    };
    let opened = tokio::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .await;
    match opened {
        Ok(mut f) => {
            if let Err(e) = f.write_all(format_line(&line).as_bytes()).await {
                tracing::debug!("could not write to {}: {e}", path.display());
            }
        }
        Err(e) => tracing::debug!("could not open {}: {e}", path.display()),
    }
}

pub async fn tail_persisted(path: &Path, source: &str, count: usize) -> Vec<LogLine> {
    let mut rolled = path.as_os_str().to_os_string();
    rolled.push(".1");
    let current = read_lossy(path).await;
    let mut lines: Vec<LogLine> = current
        .lines()
        .filter_map(|l| parse_persisted_line(source, l))
        .collect();
    if lines.len() < count {
        let older = read_lossy(Path::new(&rolled)).await;
        let mut previous: Vec<LogLine> = older
            .lines()
            .filter_map(|l| parse_persisted_line(source, l))
            .collect();
        previous.append(&mut lines);
        lines = previous;
    }
    let start = lines.len().saturating_sub(count);
    lines.split_off(start)
}

async fn read_lossy(path: &Path) -> String {
    tokio::fs::read(path)
        .await
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default()
}

#[must_use]
pub fn parse_persisted_line(source: &str, text: &str) -> Option<LogLine> {
    if text.trim().is_empty() {
        return None;
    }
    let parsed = text.split_once(' ').and_then(|(timestamp, rest)| {
        let rest = rest.strip_prefix('[')?;
        let (level, message) = rest.split_once("] ").or_else(|| {
            rest.strip_suffix(']').map(|level| (level, ""))
        })?;
        chrono::DateTime::parse_from_rfc3339(timestamp).ok()?;
        Some(LogLine {
            service: source.into(),
            level: LogLevel::from_wire(level),
            message: message.to_owned(),
            timestamp: timestamp.to_owned(),
        })
    });
    Some(parsed.unwrap_or_else(|| LogLine {
        service: source.into(),
        level: severity::classify(text),
        message: text.to_owned(),
        timestamp: String::new(),
    }))
}

fn roll_blocking(path: &Path) {
    let mut rolled = path.as_os_str().to_os_string();
    rolled.push(".1");
    let rolled = PathBuf::from(rolled);
    let _ = std::fs::remove_file(&rolled);
    if let Err(e) = std::fs::rename(path, &rolled) {
        tracing::debug!("could not roll {}: {e}", path.display());
    }
}

#[derive(Clone)]
pub struct LogFile {
    inner: Arc<Mutex<tokio::fs::File>>,
}

impl LogFile {
    pub async fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        roll_if_oversized(path).await;
        let file = tokio::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .await?;
        Ok(Self {
            inner: Arc::new(Mutex::new(file)),
        })
    }

    pub async fn append(&self, line: &LogLine) {
        let rendered = format_line(line);
        let mut guard = self.inner.lock().await;
        if let Err(e) = guard.write_all(rendered.as_bytes()).await {
            tracing::debug!("could not persist {} log line: {e}", line.service);
        }
    }
}

fn format_line(line: &LogLine) -> String {
    format!(
        "{} [{}] {}\n",
        line.timestamp,
        line.level.as_str(),
        line.message
    )
}

async fn roll_if_oversized(path: &Path) {
    let Ok(meta) = tokio::fs::metadata(path).await else {
        return;
    };
    if meta.len() <= MAX_LOG_BYTES {
        return;
    }
    let mut rolled = path.as_os_str().to_os_string();
    rolled.push(".1");
    let rolled = PathBuf::from(rolled);
    let _ = tokio::fs::remove_file(&rolled).await;
    if let Err(e) = tokio::fs::rename(path, &rolled).await {
        tracing::debug!("could not roll {}: {e}", path.display());
    }
}

pub fn pump(
    ctx: Ctx,
    service: &'static str,
    stdout: Option<ChildStdout>,
    stderr: Option<ChildStderr>,
) {
    tokio::spawn(async move {
        let sink = open_sink(&ctx, service).await;
        if let Some(out) = stdout {
            spawn_stream(ctx.clone(), service, out, sink.clone());
        }
        if let Some(err) = stderr {
            spawn_stream(ctx, service, err, sink);
        }
    });
}

async fn open_sink(ctx: &Ctx, service: &str) -> Option<LogFile> {
    let path = match service_log_path(ctx, service) {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!("no data dir for {service} logs: {e}");
            return None;
        }
    };
    match LogFile::open(&path).await {
        Ok(f) => Some(f),
        Err(e) => {
            tracing::warn!("could not open {}: {e}", path.display());
            None
        }
    }
}

fn spawn_stream<R: AsyncRead + Unpin + Send + 'static>(
    ctx: Ctx,
    service: &'static str,
    reader: R,
    sink: Option<LogFile>,
) {
    tokio::spawn(async move {
        let mut lines = BufReader::new(reader).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            deliver(&ctx, service, &line, sink.as_ref()).await;
        }
    });
}

async fn deliver(ctx: &Ctx, service: &str, raw: &str, sink: Option<&LogFile>) {
    let Some(payload) = to_log_line(service, raw) else {
        return;
    };
    if let Some(file) = sink {
        file.append(&payload).await;
    }
    ctx.emit(Event::ServiceLog(payload));
}

#[derive(Clone)]
pub struct LogFollower {
    cancel: Arc<AtomicBool>,
}

impl LogFollower {
    pub fn stop(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

pub fn follow(ctx: Ctx, service: &'static str, path: PathBuf, from: u64) -> LogFollower {
    let cancel = Arc::new(AtomicBool::new(false));
    let handle = LogFollower {
        cancel: Arc::clone(&cancel),
    };
    tokio::spawn(async move {
        let sink = open_sink(&ctx, service).await;
        let mut offset = from;
        let mut pending: Vec<u8> = Vec::new();
        while !cancel.load(Ordering::Relaxed) {
            match read_new_bytes(&path, &mut offset).await {
                Ok(chunk) => {
                    if !chunk.is_empty() {
                        pending.extend_from_slice(&chunk);
                        drain_complete_lines(&ctx, service, &mut pending, sink.as_ref()).await;
                    }
                }
                Err(e) => {
                    tracing::trace!("following {}: {e}", path.display());
                }
            }
            tokio::time::sleep(FOLLOW_POLL).await;
        }
    });
    handle
}

pub fn follow_dir(ctx: Ctx, service: &'static str, dir: PathBuf) -> LogFollower {
    let cancel = Arc::new(AtomicBool::new(false));
    let handle = LogFollower {
        cancel: Arc::clone(&cancel),
    };
    tokio::spawn(async move {
        let mut tailed: std::collections::HashMap<PathBuf, TailedFile> =
            std::collections::HashMap::new();
        let mut primed = false;
        while !cancel.load(Ordering::Relaxed) {
            let present = log_files_in(&dir).await;
            tailed.retain(|path, _| present.contains(path));
            for path in &present {
                if tailed.contains_key(path) {
                    continue;
                }
                let offset = if primed {
                    0
                } else {
                    tokio::fs::metadata(path).await.map(|m| m.len()).unwrap_or(0)
                };
                tailed.insert(path.clone(), TailedFile::new(path, offset));
            }
            primed = true;

            for (path, file) in &mut tailed {
                match read_new_bytes(path, &mut file.offset).await {
                    Ok(chunk) if !chunk.is_empty() => {
                        file.pending.extend_from_slice(&chunk);
                        drain_labelled_lines(&ctx, service, &file.label, &mut file.pending).await;
                    }
                    Ok(_) => {}
                    Err(e) => tracing::trace!("following {}: {e}", path.display()),
                }
            }
            tokio::time::sleep(FOLLOW_POLL).await;
        }
    });
    handle
}

struct TailedFile {
    label: String,
    offset: u64,
    pending: Vec<u8>,
}

impl TailedFile {
    fn new(path: &Path, offset: u64) -> Self {
        Self {
            label: path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default(),
            offset,
            pending: Vec::new(),
        }
    }
}

async fn log_files_in(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let Ok(mut entries) = tokio::fs::read_dir(dir).await else {
        return files;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let path = entry.path();
        let is_log = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("log"));
        if is_log && entry.file_type().await.is_ok_and(|t| t.is_file()) {
            files.push(path);
        }
    }
    files.sort();
    files
}

async fn drain_labelled_lines(ctx: &Ctx, service: &str, label: &str, buf: &mut Vec<u8>) {
    while let Some(pos) = buf.iter().position(|b| *b == b'\n') {
        let line: Vec<u8> = buf.drain(..=pos).collect();
        let text = String::from_utf8_lossy(&line);
        let Some(mut payload) = to_log_line(service, text.trim_end_matches(['\r', '\n'])) else {
            continue;
        };
        if !label.is_empty() {
            payload.message = format!("{label}: {}", payload.message);
        }
        ctx.emit(Event::ServiceLog(payload));
    }
}

async fn drain_complete_lines(
    ctx: &Ctx,
    service: &str,
    buf: &mut Vec<u8>,
    sink: Option<&LogFile>,
) {
    while let Some(pos) = buf.iter().position(|b| *b == b'\n') {
        let line: Vec<u8> = buf.drain(..=pos).collect();
        let text = String::from_utf8_lossy(&line);
        deliver(ctx, service, text.trim_end_matches(['\r', '\n']), sink).await;
    }
}

async fn read_new_bytes(path: &Path, offset: &mut u64) -> std::io::Result<Vec<u8>> {
    let mut file = tokio::fs::File::open(path).await?;
    let len = file.metadata().await?.len();
    if len < *offset {
        *offset = 0;
    }
    if len == *offset {
        return Ok(Vec::new());
    }
    let want = (len - *offset).min(FOLLOW_CHUNK_LIMIT);
    file.seek(std::io::SeekFrom::Start(*offset)).await?;
    let mut buf = Vec::new();
    let read = file.take(want).read_to_end(&mut buf).await?;
    *offset += read as u64;
    Ok(buf)
}

fn to_log_line(service: &str, raw: &str) -> Option<LogLine> {
    let message = ansi::strip(raw);
    if message.trim().is_empty() {
        return None;
    }
    Some(LogLine {
        service: service.into(),
        level: severity::classify(&message),
        message,
        timestamp: Utc::now().to_rfc3339(),
    })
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
    use kaarrot_platform::ctx::EventSink;
    use std::sync::Mutex as StdMutex;

    struct Recorder {
        seen: StdMutex<Vec<LogLine>>,
    }

    impl EventSink for Recorder {
        fn emit(&self, event: Event) {
            if let Event::ServiceLog(line) = event {
                if let Ok(mut g) = self.seen.lock() {
                    g.push(line);
                }
            }
        }
    }

    fn recording_ctx(dir: &Path) -> (Ctx, Arc<Recorder>) {
        let rec = Arc::new(Recorder {
            seen: StdMutex::new(Vec::new()),
        });
        let ctx = Ctx::with_dirs(dir.to_path_buf(), None, Arc::clone(&rec) as Arc<dyn EventSink>);
        (ctx, rec)
    }

    fn lines_of(rec: &Recorder) -> Vec<LogLine> {
        rec.seen.lock().unwrap().clone()
    }

    #[tokio::test]
    async fn follow_dir_tails_every_log_in_the_folder_and_picks_up_new_files() {
        let tmp = tempfile::tempdir().unwrap();
        let logs = tmp.path().join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(logs.join("error.log"), "history line\n").unwrap();
        let (ctx, rec) = recording_ctx(tmp.path());

        let follower = follow_dir(ctx, "apache", logs.clone());
        tokio::time::sleep(FOLLOW_POLL * 2).await;

        {
            use std::io::Write as _;
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .open(logs.join("error.log"))
                .unwrap();
            writeln!(f, "[Sat Sep 05 17:48:09.240032 2026] [core:error] [pid 1] AH00015: boom").unwrap();
        }
        std::fs::write(
            logs.join("shop.test-access.log"),
            "127.0.0.1 - - [05/Sep/2026:17:48:10 +0000] \"GET / HTTP/1.1\" 200 12\n",
        )
        .unwrap();
        std::fs::write(logs.join("notes.txt"), "not a log\n").unwrap();

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while lines_of(&rec).len() < 2 && std::time::Instant::now() < deadline {
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        follower.stop();

        let seen = lines_of(&rec);
        let messages: Vec<&str> = seen.iter().map(|l| l.message.as_str()).collect();
        assert_eq!(seen.len(), 2, "{messages:?}");
        assert!(seen.iter().all(|l| l.service == "apache"));
        let error = seen.iter().find(|l| l.message.starts_with("error: ")).expect("error.log line");
        assert!(error.message.contains("AH00015: boom"), "{}", error.message);
        assert_eq!(error.level, LogLevel::Error, "levelled from the line, not the label");
        let access = seen
            .iter()
            .find(|l| l.message.starts_with("shop.test-access: "))
            .expect("per-site access line");
        assert!(access.message.contains("GET / HTTP/1.1"), "{}", access.message);
        assert!(!messages.iter().any(|m| m.contains("history line")), "{messages:?}");
        assert!(!messages.iter().any(|m| m.contains("not a log")), "{messages:?}");
    }

    #[test]
    fn level_comes_from_the_line_not_the_stream() {
        let mysql = to_log_line(
            "mysql",
            "2026-09-05T20:22:06.438386Z 0 [System] [MY-010116] [Server] mysqld.exe (mysqld 8.0.39) starting as process 11620",
        )
        .unwrap();
        assert_eq!(mysql.level, LogLevel::Notice);
        assert_eq!(mysql.service, "mysql");

        let apache = to_log_line(
            "apache",
            "[Sat Sep 05 17:48:09.240032 2026] [mpm_winnt:notice] [pid 17808:tid 388] AH00354: Child: Starting 64 worker threads.",
        )
        .unwrap();
        assert_eq!(apache.level, LogLevel::Notice);

        let boom = to_log_line(
            "mysql",
            "2026-09-05T20:22:06.456791Z 0 [ERROR] [MY-010119] [Server] Aborting",
        )
        .unwrap();
        assert_eq!(boom.level, LogLevel::Error);
    }

    #[test]
    fn escape_sequences_are_stripped_from_the_message() {
        let line = to_log_line("redis", "\x1b[32m123:M 05 Sep 2026 18:27:06.123 * Ready\x1b[0m")
            .unwrap();
        assert_eq!(line.message, "123:M 05 Sep 2026 18:27:06.123 * Ready");
        assert_eq!(line.level, LogLevel::Notice);
    }

    #[test]
    fn lines_with_nothing_left_after_stripping_are_dropped() {
        assert!(to_log_line("php", "\x1b[?25l\x1b[2A\x1b[999D").is_none());
        assert!(to_log_line("php", "").is_none());
        assert!(to_log_line("php", "   ").is_none());
    }

    #[test]
    fn unclassifiable_output_is_neutral() {
        let line = to_log_line("mailpit", "starting on [::]:8025").unwrap();
        assert_eq!(line.level, LogLevel::Info);
    }

    #[test]
    fn timestamp_is_rfc3339() {
        let line = to_log_line("mysql", "hello").unwrap();
        assert!(
            chrono::DateTime::parse_from_rfc3339(&line.timestamp).is_ok(),
            "not rfc3339: {}",
            line.timestamp
        );
    }

    #[test]
    fn the_followed_file_is_never_the_file_we_write() {
        let dir = tempfile::tempdir().unwrap();
        let (ctx, _rec) = recording_ctx(dir.path());
        let ours = service_log_path(&ctx, "mysql").unwrap();
        let theirs = service_error_log_path(&ctx, "mysql").unwrap();
        assert_ne!(ours, theirs);
        assert_eq!(ours.parent(), theirs.parent());
    }

    #[test]
    fn persisted_line_round_trips_its_level() {
        let line = LogLine {
            service: "mysql".into(),
            level: LogLevel::Warn,
            message: "CA certificate ca.pem is self signed.".into(),
            timestamp: "2026-09-06T02:35:06.371450+00:00".into(),
        };
        let rendered = format_line(&line);
        assert!(rendered.ends_with('\n'));
        assert!(rendered.contains("[warn]"));
        assert!(rendered.contains(&line.message));
        let level_token = rendered
            .split_whitespace()
            .nth(1)
            .unwrap()
            .trim_matches(['[', ']']);
        assert_eq!(LogLevel::from_wire(level_token), LogLevel::Warn);
    }

    #[tokio::test]
    async fn pumped_lines_are_persisted_and_survive_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let (ctx, _rec) = recording_ctx(dir.path());
        let path = service_log_path(&ctx, "mysql").unwrap();

        let sink = LogFile::open(&path).await.unwrap();
        deliver(
            &ctx,
            "mysql",
            "2026-09-05T20:22:06.456791Z 0 [ERROR] [MY-010119] [Server] Aborting",
            Some(&sink),
        )
        .await;
        drop(sink);

        let sink = LogFile::open(&path).await.unwrap();
        deliver(&ctx, "mysql", "second run", Some(&sink)).await;

        let body = tokio::fs::read_to_string(&path).await.unwrap();
        assert!(body.contains("[error]"), "level not persisted: {body}");
        assert!(body.contains("Aborting"));
        assert!(body.contains("second run"), "reopen truncated: {body}");
        assert_eq!(body.lines().count(), 2);
    }

    #[tokio::test]
    async fn oversized_log_rolls_to_one_previous_generation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mysql.log");
        tokio::fs::write(&path, vec![b'x'; (MAX_LOG_BYTES + 1) as usize])
            .await
            .unwrap();

        let sink = LogFile::open(&path).await.unwrap();
        sink.append(&LogLine {
            service: "mysql".into(),
            level: LogLevel::Info,
            message: "fresh".into(),
            timestamp: Utc::now().to_rfc3339(),
        })
        .await;

        let rolled = dir.path().join("mysql.log.1");
        assert!(rolled.exists(), "previous generation was not kept");
        let body = tokio::fs::read_to_string(&path).await.unwrap();
        assert!(body.contains("fresh"));
        assert!(
            body.len() < 200,
            "current generation should have restarted empty"
        );
    }

    #[tokio::test]
    async fn follow_emits_lines_appended_after_the_start_offset() {
        let dir = tempfile::tempdir().unwrap();
        let (ctx, rec) = recording_ctx(dir.path());
        let err_log = service_error_log_path(&ctx, "mysql").unwrap();
        tokio::fs::create_dir_all(err_log.parent().unwrap())
            .await
            .unwrap();
        tokio::fs::write(&err_log, "OLD RUN LINE\n").await.unwrap();
        let from = tokio::fs::metadata(&err_log).await.unwrap().len();

        let follower = follow(ctx.clone(), "mysql", err_log.clone(), from);

        let mut f = tokio::fs::OpenOptions::new()
            .append(true)
            .open(&err_log)
            .await
            .unwrap();
        f.write_all(
            b"2026-09-06T02:35:06.371450Z 0 [Warning] [MY-010068] [Server] CA certificate ca.pem is self signed.\n\
              2026-09-06T02:35:06.372404Z 0 [ERROR] [MY-010119] [Server] Aborting\n",
        )
        .await
        .unwrap();
        f.flush().await.unwrap();
        drop(f);

        let seen = wait_for_lines(&rec, 2).await;
        follower.stop();

        assert_eq!(seen.len(), 2, "got: {seen:?}");
        assert!(
            !seen.iter().any(|l| l.message.contains("OLD RUN LINE")),
            "history was replayed: {seen:?}"
        );
        assert_eq!(seen[0].level, LogLevel::Warn);
        assert_eq!(seen[1].level, LogLevel::Error);
        assert!(seen[1].message.contains("Aborting"));

        let ours = tokio::fs::read_to_string(service_log_path(&ctx, "mysql").unwrap())
            .await
            .unwrap();
        assert!(ours.contains("[error]"), "not persisted: {ours}");
        assert!(!ours.contains("OLD RUN LINE"));
    }

    #[tokio::test]
    async fn follow_stops_when_asked() {
        let dir = tempfile::tempdir().unwrap();
        let (ctx, rec) = recording_ctx(dir.path());
        let err_log = service_error_log_path(&ctx, "mysql").unwrap();
        tokio::fs::create_dir_all(err_log.parent().unwrap())
            .await
            .unwrap();
        tokio::fs::write(&err_log, "").await.unwrap();

        let follower = follow(ctx.clone(), "mysql", err_log.clone(), 0);
        follower.stop();
        tokio::time::sleep(FOLLOW_POLL * 4).await;
        tokio::fs::write(&err_log, "after cancel\n").await.unwrap();
        tokio::time::sleep(FOLLOW_POLL * 4).await;

        assert!(
            !lines_of(&rec).iter().any(|l| l.message == "after cancel"),
            "a cancelled follower kept reading"
        );
    }

    #[tokio::test]
    async fn a_drained_pipe_is_persisted_and_tails_back() {
        let dir = tempfile::tempdir().unwrap();
        let (ctx, _rec) = recording_ctx(dir.path());
        let path = worker_log_path(&ctx, "p1", "queue").unwrap();
        assert!(path.ends_with(Path::new("logs").join("workers").join("p1").join("queue.log")));

        let output: &[u8] = b"\x1b[32mProcessing\x1b[0m App\\Jobs\\Mail\r\n[error] failed job 7\n\n  \npartial";
        persist_lines_blocking(output, "queue", &path);
        append_note(&path, "queue", LogLevel::Warn, "exited (exit 1) - restarting in 1s").await;

        let all = tail_persisted(&path, "queue", 100).await;
        let messages: Vec<&str> = all.iter().map(|l| l.message.as_str()).collect();
        assert_eq!(
            messages,
            [
                r"Processing App\Jobs\Mail",
                "[error] failed job 7",
                "partial",
                "exited (exit 1) - restarting in 1s"
            ]
        );
        assert_eq!(all[1].level, LogLevel::Error);
        assert_eq!(all[3].level, LogLevel::Warn);
        assert!(all.iter().all(|l| l.service == "queue" && !l.timestamp.is_empty()));

        let last_two = tail_persisted(&path, "queue", 2).await;
        assert_eq!(last_two.len(), 2);
        assert_eq!(last_two[1].message, "exited (exit 1) - restarting in 1s");
        assert!(tail_persisted(&dir.path().join("none.log"), "queue", 5).await.is_empty());
    }

    #[test]
    fn a_line_in_another_shape_is_kept_whole() {
        let ours = parse_persisted_line("q", "2026-10-20T10:00:00+00:00 [warn] slow job").unwrap();
        assert_eq!((ours.level, ours.message.as_str()), (LogLevel::Warn, "slow job"));
        let foreign = parse_persisted_line("q", "[2026-10-20] local.ERROR: boom").unwrap();
        assert_eq!(foreign.message, "[2026-10-20] local.ERROR: boom");
        assert!(foreign.timestamp.is_empty());
        assert!(parse_persisted_line("q", "   ").is_none());
    }

    async fn wait_for_lines(rec: &Recorder, n: usize) -> Vec<LogLine> {
        for _ in 0..60 {
            let seen = lines_of(rec);
            if seen.len() >= n {
                return seen;
            }
            tokio::time::sleep(FOLLOW_POLL / 2).await;
        }
        lines_of(rec)
    }
}
