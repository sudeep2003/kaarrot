use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;

#[derive(Clone, Debug)]
pub struct WorkerSpec {
    pub php_cgi: PathBuf,
    pub ini: Option<PathBuf>,
    pub ini_scan_dir: Option<PathBuf>,
}

async fn free_port() -> Result<u16> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .context("could not reserve a loopback port for a worker")?;
    let port = listener.local_addr()?.port();
    drop(listener);
    Ok(port)
}

const MAX_LINE_LEN: usize = 8 * 1024;

fn shape_line(mut line: String) -> Option<String> {
    if line.trim().is_empty() {
        return None;
    }
    if line.len() > MAX_LINE_LEN {
        let end = (0..=MAX_LINE_LEN)
            .rev()
            .find(|i| line.is_char_boundary(*i))
            .unwrap_or(0);
        line.truncate(end);
        line.push_str(" …(truncated)");
    }
    Some(line)
}

fn forward_output<R>(reader: R, port: u16, stream: &'static str)
where
    R: AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut lines = BufReader::new(reader).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let Some(line) = shape_line(line) else {
                continue;
            };
            tracing::warn!(port, stream, "php: {line}");
        }
    });
}

pub struct Worker {
    pub port: u16,
    pub pid: Option<u32>,
    in_flight: AtomicUsize,
    served: AtomicU64,
    base: Instant,
    idle_since_ms: AtomicU64,
    retiring: AtomicBool,
    child: Mutex<Option<Child>>,
}

impl Worker {
    pub async fn spawn(spec: &WorkerSpec, ready_timeout: Duration) -> Result<Self> {
        let port = free_port().await?;
        let dir = spec
            .php_cgi
            .parent()
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));

        let mut cmd = Command::new(&spec.php_cgi);
        cmd.current_dir(&dir)
            .arg("-b")
            .arg(format!("127.0.0.1:{port}"))
            .env("PHP_FCGI_MAX_REQUESTS", "0")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(ini) = &spec.ini {
            cmd.env("PHPRC", ini).arg("-c").arg(ini);
        }
        if let Some(scan) = &spec.ini_scan_dir {
            cmd.env("PHP_INI_SCAN_DIR", scan);
        }
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd
            .spawn()
            .with_context(|| format!("could not start a worker from {}", spec.php_cgi.display()))?;
        let pid = child.id();

        if let Some(out) = child.stdout.take() {
            forward_output(out, port, "stdout");
        }
        if let Some(err) = child.stderr.take() {
            forward_output(err, port, "stderr");
        }

        let worker = Self {
            port,
            pid,
            in_flight: AtomicUsize::new(0),
            served: AtomicU64::new(0),
            base: Instant::now(),
            idle_since_ms: AtomicU64::new(0),
            retiring: AtomicBool::new(false),
            child: Mutex::new(Some(child)),
        };

        if let Err(e) = worker.wait_until_ready(ready_timeout).await {
            worker.shutdown().await;
            return Err(e);
        }
        Ok(worker)
    }

    async fn wait_until_ready(&self, timeout: Duration) -> Result<()> {
        let deadline = Instant::now() + timeout;
        loop {
            if TcpStream::connect(("127.0.0.1", self.port)).await.is_ok() {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(anyhow!(
                    "worker on port {} did not start listening within {timeout:?}",
                    self.port
                ));
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    pub fn in_flight(&self) -> usize {
        self.in_flight.load(Ordering::Acquire)
    }

    pub fn served(&self) -> u64 {
        self.served.load(Ordering::Relaxed)
    }

    pub fn is_retiring(&self) -> bool {
        self.retiring.load(Ordering::Acquire)
    }

    pub fn retire(&self) {
        self.retiring.store(true, Ordering::Release);
    }

    pub fn reserve(&self) {
        self.in_flight.fetch_add(1, Ordering::AcqRel);
    }

    pub fn release(&self) {
        let remaining = self.in_flight.fetch_sub(1, Ordering::AcqRel).saturating_sub(1);
        self.served.fetch_add(1, Ordering::Relaxed);
        if remaining == 0 {
            self.idle_since_ms
                .store(self.age_ms(), Ordering::Release);
        }
    }

    fn age_ms(&self) -> u64 {
        u64::try_from(self.base.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    pub fn idle_for(&self) -> Option<Duration> {
        if self.in_flight() > 0 {
            return None;
        }
        let idle_at = self.idle_since_ms.load(Ordering::Acquire);
        Some(Duration::from_millis(self.age_ms().saturating_sub(idle_at)))
    }

    pub async fn has_exited(&self) -> bool {
        let mut guard = self.child.lock().await;
        match guard.as_mut() {
            Some(child) => match child.try_wait() {
                Ok(Some(_)) => true,
                Ok(None) => false,
                Err(_) => true,
            },
            None => true,
        }
    }

    pub async fn shutdown(&self) {
        let Some(mut child) = self.child.lock().await.take() else {
            return;
        };
        let _ = child.kill().await;
        let _ = child.wait().await;
    }

    pub fn status(&self) -> serde_json::Value {
        serde_json::json!({
            "pid": self.pid,
            "port": self.port,
            "in_flight": self.in_flight(),
            "served": self.served(),
            "retiring": self.is_retiring(),
        })
    }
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

    #[test]
    fn a_real_diagnostic_line_is_kept_verbatim() {
        let fatal = "PHP Fatal error:  Uncaught Error: Class \"Foo\" not found";
        assert_eq!(shape_line(fatal.to_owned()).as_deref(), Some(fatal));

        let startup = "PHP Startup: Unable to load dynamic library 'php_gd.dll'";
        assert_eq!(shape_line(startup.to_owned()).as_deref(), Some(startup));
    }

    #[test]
    fn blank_padding_is_dropped() {
        assert_eq!(shape_line(String::new()), None);
        assert_eq!(shape_line("   \t ".to_owned()), None);
    }

    #[test]
    fn an_over_long_line_is_bounded_and_marked() {
        let shaped = shape_line("x".repeat(MAX_LINE_LEN * 2)).unwrap();
        assert!(shaped.ends_with("…(truncated)"));
        assert!(
            shaped.len() <= MAX_LINE_LEN + " …(truncated)".len(),
            "a runaway line must not be buffered whole"
        );
    }

    #[test]
    fn truncation_never_splits_a_codepoint() {
        for pad in 0..8 {
            let mut line = "a".repeat(MAX_LINE_LEN - pad);
            line.push_str(&"é".repeat(16));
            let shaped = shape_line(line).unwrap();
            assert!(shaped.ends_with("…(truncated)"));
        }
        for pad in 0..8 {
            let mut line = "a".repeat(MAX_LINE_LEN - pad);
            line.push_str(&"→".repeat(16));
            assert!(shape_line(line).unwrap().ends_with("…(truncated)"));
        }
    }

    #[test]
    fn a_line_at_the_limit_is_not_truncated() {
        let exact = "y".repeat(MAX_LINE_LEN);
        assert_eq!(shape_line(exact.clone()), Some(exact));
    }

    #[tokio::test]
    async fn forwarding_drains_a_stream_to_eof() {
        let (client, server) = tokio::io::duplex(64);
        forward_output(server, 9000, "stderr");

        let mut client = client;
        tokio::io::AsyncWriteExt::write_all(
            &mut client,
            "PHP Warning: something\n".repeat(200).as_bytes(),
        )
        .await
        .unwrap();
        drop(client);
    }
}
