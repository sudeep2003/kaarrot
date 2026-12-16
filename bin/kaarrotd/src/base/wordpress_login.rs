use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use rand::Rng as _;
use kaarrot_ipc::base::{ErrorCode, Response};

use crate::base::state::DaemonState;

const TOKEN_TTL: Duration = Duration::from_secs(30);

const TOKEN_BYTES: usize = 32;

pub struct LoginTokenRegistry {
    inner: Mutex<HashMap<String, (String, String, Instant)>>,
}

impl LoginTokenRegistry {
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(HashMap::new()),
        }
    }

    #[allow(clippy::missing_panics_doc)]
    pub fn mint(&self, site: &str, target_user: Option<&str>) -> String {
        let mut bytes = [0u8; TOKEN_BYTES];
        rand::rng().fill_bytes(&mut bytes);
        let token = hex::encode(bytes);

        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let now = Instant::now();
        guard.retain(|_, (_, _, expires_at)| *expires_at > now);
        guard.insert(
            token.clone(),
            (
                site.to_owned(),
                target_user.unwrap_or("").to_owned(),
                now + TOKEN_TTL,
            ),
        );
        token
    }
}

impl Default for LoginTokenRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl kaarrot_proxy::LoginTokenConsumer for LoginTokenRegistry {
    fn consume(&self, site: &str, token: &str) -> Option<String> {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (stored_site, target_user, expires_at) = guard.remove(token)?;
        (expires_at > Instant::now() && stored_site == site).then_some(target_user)
    }
}

const PREPEND_SCRIPT: &str = include_str!("../../assets/wordpress_autologin_prepend.php");

pub fn write_prepend_script(data_dir: &std::path::Path) -> Option<std::path::PathBuf> {
    let path = data_dir.join("wordpress-autologin-prepend.php");
    match std::fs::write(&path, PREPEND_SCRIPT) {
        Ok(()) => Some(path),
        Err(e) => {
            tracing::warn!(
                error = %e,
                path = %path.display(),
                "couldn't write the WordPress auto-login prepend script; one-click login is unavailable this boot"
            );
            None
        }
    }
}

pub async fn mint_wordpress_login_token(site: &str, state: &DaemonState) -> Response {
    let (auto_login, target_user) = {
        let guard = state.router.read().await;
        match guard.get(site) {
            Some(s) => (s.wp_auto_login(), s.wp_auto_login_user().map(str::to_owned)),
            None => {
                return Response::Error {
                    code: ErrorCode::NotFound,
                    message: format!("no site named \"{site}\""),
                }
            }
        }
    };
    let is_wordpress = state
        .wordpress_sites
        .read()
        .await
        .get(site)
        .copied()
        .unwrap_or(false);
    if !is_wordpress {
        return Response::Error {
            code: ErrorCode::NotFound,
            message: format!("\"{site}\" is not a WordPress site"),
        };
    }
    if !auto_login {
        return Response::Error {
            code: ErrorCode::NotFound,
            message: format!("WordPress auto-login is not enabled for \"{site}\""),
        };
    }
    if state.wordpress_login_prepend_script.is_none() {
        return Response::Error {
            code: ErrorCode::NotFound,
            message: "WordPress one-click login is unavailable this boot".to_owned(),
        };
    }
    Response::WordpressLoginToken {
        token: state
            .wordpress_login_tokens
            .mint(site, target_user.as_deref()),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    use kaarrot_core::domain::{PhpVersion, Site};
    use kaarrot_proxy::LoginTokenConsumer;

    fn state_in(tmp: &Path) -> DaemonState {
        let mut state = crate::base::test_support::state_in(tmp);
        state.wordpress_login_prepend_script = Some(PathBuf::from("/opt/kaarrot/prepend.php"));
        state
    }

    async fn insert_wordpress_site(
        state: &DaemonState,
        name: &str,
        auto_login: bool,
        auto_login_user: Option<&str>,
    ) {
        let mut site = Site::linked(name, "/srv/www/blog", PhpVersion::new(8, 3)).unwrap();
        site.set_wp_auto_login(auto_login);
        site.set_wp_auto_login_user(auto_login_user.map(str::to_owned));
        state.router.write().await.insert(site).unwrap();
        state
            .wordpress_sites
            .write()
            .await
            .insert(name.to_owned(), true);
    }

    #[tokio::test]
    async fn mint_login_token_not_found_for_unknown_site() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        let resp = mint_wordpress_login_token("blog", &state).await;
        assert!(matches!(
            resp,
            Response::Error {
                code: ErrorCode::NotFound,
                ..
            }
        ));
    }

    #[tokio::test]
    async fn mint_login_token_not_found_when_not_wordpress() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        let mut site = Site::linked("blog", "/srv/www/blog", PhpVersion::new(8, 3)).unwrap();
        site.set_wp_auto_login(true);
        state.router.write().await.insert(site).unwrap();

        let resp = mint_wordpress_login_token("blog", &state).await;
        assert!(matches!(
            resp,
            Response::Error {
                code: ErrorCode::NotFound,
                ..
            }
        ));
    }

    #[tokio::test]
    async fn mint_login_token_not_found_when_auto_login_disabled() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        insert_wordpress_site(&state, "blog", false, None).await;

        let resp = mint_wordpress_login_token("blog", &state).await;
        assert!(matches!(
            resp,
            Response::Error {
                code: ErrorCode::NotFound,
                ..
            }
        ));
    }

    #[tokio::test]
    async fn mint_login_token_not_found_when_prepend_script_unavailable() {
        let tmp = tempfile::tempdir().unwrap();
        let mut state = state_in(tmp.path());
        state.wordpress_login_prepend_script = None;
        insert_wordpress_site(&state, "blog", true, None).await;

        let resp = mint_wordpress_login_token("blog", &state).await;
        assert!(matches!(
            resp,
            Response::Error {
                code: ErrorCode::NotFound,
                ..
            }
        ));
    }

    #[tokio::test]
    async fn mint_login_token_succeeds_and_token_resolves_target_user() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        insert_wordpress_site(&state, "blog", true, Some("editor")).await;

        let resp = mint_wordpress_login_token("blog", &state).await;
        let Response::WordpressLoginToken { token } = resp else {
            panic!("expected WordpressLoginToken, got {resp:?}");
        };
        assert_eq!(
            state
                .wordpress_login_tokens
                .consume("blog", &token)
                .as_deref(),
            Some("editor")
        );
    }

    #[test]
    fn mint_then_consume_succeeds_once() {
        let reg = LoginTokenRegistry::new();
        let token = reg.mint("blog", None);
        assert_eq!(reg.consume("blog", &token), Some(String::new()));
        assert_eq!(
            reg.consume("blog", &token),
            None,
            "a consumed token must not be usable again"
        );
    }

    #[test]
    fn mint_with_target_user_carries_it_through_consume() {
        let reg = LoginTokenRegistry::new();
        let token = reg.mint("blog", Some("editor"));
        assert_eq!(reg.consume("blog", &token).as_deref(), Some("editor"));
    }

    #[test]
    fn consume_rejects_wrong_site() {
        let reg = LoginTokenRegistry::new();
        let token = reg.mint("blog", None);
        assert_eq!(reg.consume("other-site", &token), None);
        assert_eq!(reg.consume("blog", &token), None);
    }

    #[test]
    fn consume_rejects_unknown_token() {
        let reg = LoginTokenRegistry::new();
        assert_eq!(reg.consume("blog", "never-minted"), None);
    }

    #[test]
    fn mint_produces_distinct_tokens() {
        let reg = LoginTokenRegistry::new();
        let a = reg.mint("blog", None);
        let b = reg.mint("blog", None);
        assert_ne!(a, b);
    }

    #[test]
    fn expired_token_is_rejected() {
        let reg = LoginTokenRegistry::new();
        let token = reg.mint("blog", None);
        {
            let mut guard = reg.inner.lock().unwrap();
            let (site, target_user, _) = guard.get(&token).unwrap().clone();
            guard.insert(
                token.clone(),
                (
                    site,
                    target_user,
                    Instant::now().checked_sub(Duration::from_secs(1)).unwrap(),
                ),
            );
        }
        assert_eq!(reg.consume("blog", &token), None);
    }

    #[test]
    fn mint_sweeps_expired_entries() {
        let reg = LoginTokenRegistry::new();
        let stale = reg.mint("blog", None);
        {
            let mut guard = reg.inner.lock().unwrap();
            let (site, target_user, _) = guard.get(&stale).unwrap().clone();
            guard.insert(
                stale.clone(),
                (
                    site,
                    target_user,
                    Instant::now().checked_sub(Duration::from_secs(1)).unwrap(),
                ),
            );
        }
        reg.mint("blog", None);
        let guard = reg.inner.lock().unwrap();
        assert!(
            !guard.contains_key(&stale),
            "an expired entry must be swept out by the next mint"
        );
    }
}
