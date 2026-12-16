use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use rand::Rng as _;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncReadExt as _, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

use kaarrot_platform::ctx::Ctx;

const TOKEN_TTL: Duration = Duration::from_secs(30);

const TOKEN_BYTES: usize = 32;

const MAX_REQUEST_BYTES: u64 = 4 * 1024;

const READ_TIMEOUT: Duration = Duration::from_secs(5);

const SCRIPT: &str = include_str!("../assets/wordpress_autologin.php");

#[derive(Clone, Debug)]
struct Grant {
    site: String,
    user: String,
    expires_at: Instant,
}

pub struct LoginTokenRegistry {
    inner: Mutex<HashMap<String, Grant>>,
}

impl LoginTokenRegistry {
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(HashMap::new()),
        }
    }

    pub fn mint(&self, site: &str, target_user: Option<&str>) -> String {
        let mut bytes = [0u8; TOKEN_BYTES];
        rand::rng().fill_bytes(&mut bytes);
        let token = hex::encode(bytes);

        let now = Instant::now();
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.retain(|_, g| g.expires_at > now);
        guard.insert(
            token.clone(),
            Grant {
                site: site.to_owned(),
                user: target_user.unwrap_or("").to_owned(),
                expires_at: now + TOKEN_TTL,
            },
        );
        token
    }

    pub fn consume(&self, site: &str, token: &str) -> Option<String> {
        let grant = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(token)?;
        (grant.expires_at > Instant::now() && grant.site == site).then_some(grant.user)
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }
}

impl Default for LoginTokenRegistry {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Deserialize)]
struct RedeemRequest {
    token: String,
    site: String,
}

#[derive(Serialize)]
struct RedeemReply {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    user: Option<String>,
}

impl RedeemReply {
    fn refused() -> Self {
        Self {
            ok: false,
            user: None,
        }
    }
}

fn handle_request(registry: &LoginTokenRegistry, line: &str) -> RedeemReply {
    let Ok(req) = serde_json::from_str::<RedeemRequest>(line) else {
        return RedeemReply::refused();
    };
    match registry.consume(&req.site, &req.token) {
        Some(user) => RedeemReply {
            ok: true,
            user: Some(user),
        },
        None => RedeemReply::refused(),
    }
}

pub fn write_script(ctx: &Ctx) -> Result<PathBuf> {
    let dir = kaarrot_vhost::apache::autologin_dir(ctx)?;
    std::fs::create_dir_all(&dir)
        .with_context(|| format!("could not create {}", dir.display()))?;
    let script = kaarrot_vhost::apache::autologin_script(ctx)?;
    kaarrot_platform::atomic_write::write(&script, SCRIPT.as_bytes())
        .with_context(|| format!("could not write {}", script.display()))?;
    Ok(dir)
}

fn write_endpoint(ctx: &Ctx, addr: SocketAddr) -> Result<()> {
    let file = kaarrot_vhost::apache::autologin_endpoint_file(ctx)?;
    kaarrot_platform::atomic_write::write(&file, addr.to_string().as_bytes())
        .with_context(|| format!("could not write {}", file.display()))
}

pub fn clear_endpoint(ctx: &Ctx) {
    if let Ok(file) = kaarrot_vhost::apache::autologin_endpoint_file(ctx) {
        let _ = std::fs::remove_file(file);
    }
}

pub async fn serve(ctx: &Ctx, registry: std::sync::Arc<LoginTokenRegistry>) -> Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .context("could not bind the WordPress login redemption listener")?;
    let addr = listener.local_addr()?;
    write_endpoint(ctx, addr)?;
    tracing::info!(%addr, "WordPress one-click login ready");

    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                let registry = std::sync::Arc::clone(&registry);
                tokio::spawn(async move {
                    if let Err(e) = serve_one(&registry, stream).await {
                        tracing::debug!("login redemption connection ended: {e}");
                    }
                });
            }
            Err(e) => tracing::warn!("could not accept a login redemption: {e}"),
        }
    }
}

async fn serve_one(registry: &LoginTokenRegistry, stream: TcpStream) -> Result<()> {
    let (read_half, mut write_half) = stream.into_split();
    let mut line = String::new();
    let read = tokio::time::timeout(
        READ_TIMEOUT,
        BufReader::new(read_half.take(MAX_REQUEST_BYTES)).read_line(&mut line),
    )
    .await;

    let reply = match read {
        Ok(Ok(n)) if n > 0 => handle_request(registry, line.trim()),
        _ => RedeemReply::refused(),
    };

    let mut body = serde_json::to_vec(&reply)?;
    body.push(b'\n');
    write_half.write_all(&body).await?;
    write_half.shutdown().await?;
    Ok(())
}

#[must_use]
pub fn login_url(domain: &str, ssl: bool, token: &str) -> String {
    let scheme = if ssl { "https" } else { "http" };
    format!("{scheme}://{domain}/wp-admin/?kaarrot_login_token={token}")
}

pub async fn is_wordpress(root_path: &Path, public_dir: Option<&str>) -> bool {
    let served = kaarrot_apps::document_root(root_path, public_dir);
    tokio::task::spawn_blocking(move || kaarrot_apps::is_wordpress(&served))
        .await
        .unwrap_or(false)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn a_token_redeems_exactly_once() {
        let reg = LoginTokenRegistry::new();
        let token = reg.mint("blog.test", None);
        assert_eq!(reg.consume("blog.test", &token), Some(String::new()));
        assert_eq!(
            reg.consume("blog.test", &token),
            None,
            "a redeemed token must never work again"
        );
    }

    #[test]
    fn concurrent_redemptions_produce_exactly_one_winner() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::{Arc, Barrier};

        for _ in 0..64 {
            let reg = Arc::new(LoginTokenRegistry::new());
            let token = reg.mint("blog.test", Some("admin"));
            let wins = Arc::new(AtomicUsize::new(0));
            let gate = Arc::new(Barrier::new(8));

            let handles: Vec<_> = (0..8)
                .map(|_| {
                    let (reg, token, wins, gate) = (
                        Arc::clone(&reg),
                        token.clone(),
                        Arc::clone(&wins),
                        Arc::clone(&gate),
                    );
                    std::thread::spawn(move || {
                        gate.wait();
                        if reg.consume("blog.test", &token).is_some() {
                            wins.fetch_add(1, Ordering::SeqCst);
                        }
                    })
                })
                .collect();
            for h in handles {
                h.join().unwrap();
            }
            assert_eq!(wins.load(Ordering::SeqCst), 1, "exactly one may win");
        }
    }

    #[test]
    fn an_unknown_token_is_refused() {
        let reg = LoginTokenRegistry::new();
        assert_eq!(reg.consume("blog.test", "never-minted"), None);
    }

    #[test]
    fn a_token_is_refused_on_another_site_and_burned_anyway() {
        let reg = LoginTokenRegistry::new();
        let token = reg.mint("blog.test", None);
        assert_eq!(reg.consume("other.test", &token), None);
        assert_eq!(
            reg.consume("blog.test", &token),
            None,
            "presenting on the wrong site must not leave the token usable"
        );
    }

    fn expire(reg: &LoginTokenRegistry, token: &str) {
        let mut guard = reg.inner.lock().unwrap();
        if let Some(g) = guard.get_mut(token) {
            g.expires_at = Instant::now()
                .checked_sub(Duration::from_secs(1))
                .expect("clock is past the epoch");
        }
    }

    #[test]
    fn an_expired_token_is_refused() {
        let reg = LoginTokenRegistry::new();
        let token = reg.mint("blog.test", None);
        expire(&reg, &token);
        assert_eq!(reg.consume("blog.test", &token), None);
    }

    #[test]
    fn minting_sweeps_expired_entries() {
        let reg = LoginTokenRegistry::new();
        let stale = reg.mint("blog.test", None);
        expire(&reg, &stale);
        reg.mint("blog.test", None);
        assert_eq!(reg.len(), 1, "the abandoned token must not accumulate");
    }

    #[test]
    fn the_ttl_is_short() {
        assert!(
            TOKEN_TTL <= Duration::from_secs(60),
            "a login token must not stay valid for long"
        );
    }

    #[test]
    fn tokens_are_distinct_and_full_width() {
        let reg = LoginTokenRegistry::new();
        let a = reg.mint("blog.test", None);
        let b = reg.mint("blog.test", None);
        assert_ne!(a, b);
        assert_eq!(a.len(), TOKEN_BYTES * 2);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit() && !c.is_uppercase()));
    }

    #[test]
    fn the_target_user_is_resolved_at_mint_time_and_carried_through() {
        let reg = LoginTokenRegistry::new();
        let token = reg.mint("blog.test", Some("editor"));
        assert_eq!(reg.consume("blog.test", &token).as_deref(), Some("editor"));
    }

    #[test]
    fn no_preference_redeems_to_the_empty_string() {
        let reg = LoginTokenRegistry::new();
        let token = reg.mint("blog.test", None);
        assert_eq!(reg.consume("blog.test", &token).as_deref(), Some(""));
    }

    fn reply_of(registry: &LoginTokenRegistry, line: &str) -> serde_json::Value {
        serde_json::to_value(handle_request(registry, line)).unwrap()
    }

    #[test]
    fn a_valid_request_is_answered_with_the_username() {
        let reg = LoginTokenRegistry::new();
        let token = reg.mint("blog.test", Some("admin"));
        let line = serde_json::json!({ "token": token, "site": "blog.test" }).to_string();
        assert_eq!(
            reply_of(&reg, &line),
            serde_json::json!({ "ok": true, "user": "admin" })
        );
    }

    #[test]
    fn a_replayed_request_is_refused() {
        let reg = LoginTokenRegistry::new();
        let token = reg.mint("blog.test", Some("admin"));
        let line = serde_json::json!({ "token": token, "site": "blog.test" }).to_string();
        assert_eq!(
            reply_of(&reg, &line),
            serde_json::json!({ "ok": true, "user": "admin" })
        );
        assert_eq!(
            reply_of(&reg, &line),
            serde_json::json!({ "ok": false }),
            "a replay must reveal nothing and grant nothing"
        );
    }

    #[test]
    fn every_refusal_is_indistinguishable() {
        let reg = LoginTokenRegistry::new();
        let expired = reg.mint("blog.test", None);
        expire(&reg, &expired);
        let wrong_site = reg.mint("blog.test", None);
        let refused = serde_json::json!({ "ok": false });

        for line in [
            String::from("not json at all"),
            String::from("{}"),
            serde_json::json!({ "token": "0".repeat(64), "site": "blog.test" }).to_string(),
            serde_json::json!({ "token": expired, "site": "blog.test" }).to_string(),
            serde_json::json!({ "token": wrong_site, "site": "evil.test" }).to_string(),
        ] {
            assert_eq!(reply_of(&reg, &line), refused, "for input: {line}");
        }
    }

    #[test]
    fn the_login_url_carries_the_token_on_the_wp_admin_path() {
        assert_eq!(
            login_url("blog.test", false, "abc123"),
            "http://blog.test/wp-admin/?kaarrot_login_token=abc123"
        );
        assert_eq!(
            login_url("blog.test", true, "abc123"),
            "https://blog.test/wp-admin/?kaarrot_login_token=abc123"
        );
    }

    #[test]
    fn the_bootstrap_script_gates_and_delegates() {
        assert!(SCRIPT.contains("KAARROT_LOGIN_TOKEN"));
        assert!(SCRIPT.contains("http_response_code(404)"));
        assert!(SCRIPT.contains("kaarrot_redeem_login_token"));
        assert!(SCRIPT.contains("home_url()"));
        assert!(SCRIPT.contains("is_ssl()"));
        assert!(SCRIPT.contains("wp_set_auth_cookie"));
    }

    #[test]
    fn the_bootstrap_script_never_echoes_the_token() {
        for banned in ["error_log", "var_dump", "print_r", "echo $token"] {
            assert!(
                !SCRIPT.contains(banned),
                "the bootstrap must not contain {banned}"
            );
        }
    }

    #[tokio::test]
    async fn a_token_redeems_once_over_the_real_listener() {
        use std::sync::Arc;

        let registry = Arc::new(LoginTokenRegistry::new());
        let token = registry.mint("blog.test", Some("admin"));

        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let served = Arc::clone(&registry);
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let served = Arc::clone(&served);
                tokio::spawn(async move {
                    let _ = serve_one(&served, stream).await;
                });
            }
        });

        async fn redeem(addr: SocketAddr, token: &str) -> String {
            let stream = TcpStream::connect(addr).await.unwrap();
            let (r, mut w) = stream.into_split();
            let body = serde_json::json!({ "token": token, "site": "blog.test" }).to_string();
            w.write_all(format!("{body}\n").as_bytes()).await.unwrap();
            let mut line = String::new();
            BufReader::new(r).read_line(&mut line).await.unwrap();
            line
        }

        let first: serde_json::Value = serde_json::from_str(&redeem(addr, &token).await).unwrap();
        assert_eq!(first, serde_json::json!({ "ok": true, "user": "admin" }));

        let second: serde_json::Value = serde_json::from_str(&redeem(addr, &token).await).unwrap();
        assert_eq!(second, serde_json::json!({ "ok": false }));
    }

    #[tokio::test]
    async fn an_oversized_request_is_bounded_and_refused() {
        use std::sync::Arc;

        let registry = Arc::new(LoginTokenRegistry::new());
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            if let Ok((stream, _)) = listener.accept().await {
                let _ = serve_one(&registry, stream).await;
            }
        });

        let stream = TcpStream::connect(addr).await.unwrap();
        let (r, mut w) = stream.into_split();
        #[allow(clippy::cast_possible_truncation)]
        let payload = vec![b'x'; MAX_REQUEST_BYTES as usize];
        w.write_all(&payload).await.unwrap();
        w.shutdown().await.unwrap();

        let mut line = String::new();
        BufReader::new(r).read_line(&mut line).await.unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(line.trim()).unwrap(),
            serde_json::json!({ "ok": false }),
            "an over-long request must be bounded and refused, never buffered"
        );
    }

    #[tokio::test]
    async fn only_a_real_wordpress_root_qualifies() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(!is_wordpress(tmp.path(), None).await);

        std::fs::write(tmp.path().join("wp-load.php"), "<?php\n").unwrap();
        assert!(is_wordpress(tmp.path(), None).await);
    }

    #[tokio::test]
    async fn detection_follows_the_public_dir() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("wp-load.php"), "<?php\n").unwrap();
        assert!(
            !is_wordpress(tmp.path(), Some("public")).await,
            "WordPress outside the served root must not count"
        );

        let public = tmp.path().join("public");
        std::fs::create_dir(&public).unwrap();
        std::fs::write(public.join("wp-load.php"), "<?php\n").unwrap();
        assert!(is_wordpress(tmp.path(), Some("public")).await);
    }
}
