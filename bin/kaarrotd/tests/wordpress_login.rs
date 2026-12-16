#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use kaarrot_platform::ctx::{Ctx, NullSink};
use kaarrotd::wp_login::{self, LoginTokenRegistry};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

fn ctx_in(dir: &Path) -> Ctx {
    Ctx::with_dirs(dir.to_path_buf(), None, Arc::new(NullSink))
}

async fn start_listener(ctx: &Ctx, registry: Arc<LoginTokenRegistry>) -> String {
    let served_ctx = ctx.clone();
    tokio::spawn(async move {
        let _ = wp_login::serve(&served_ctx, registry).await;
    });

    let endpoint_file = kaarrot_vhost::apache::autologin_endpoint_file(ctx).unwrap();
    for _ in 0..200 {
        if let Ok(addr) = std::fs::read_to_string(&endpoint_file) {
            if !addr.trim().is_empty() {
                return addr.trim().to_owned();
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("the redemption listener never published an endpoint");
}

async fn redeem(addr: &str, token: &str, site: &str) -> serde_json::Value {
    let stream = TcpStream::connect(addr).await.unwrap();
    let (r, mut w) = stream.into_split();
    let body = serde_json::json!({ "token": token, "site": site }).to_string();
    w.write_all(format!("{body}\n").as_bytes()).await.unwrap();
    let mut line = String::new();
    BufReader::new(r).read_line(&mut line).await.unwrap();
    serde_json::from_str(line.trim()).unwrap()
}

#[tokio::test]
async fn the_script_and_endpoint_land_where_the_vhost_points() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());

    wp_login::write_script(&ctx).unwrap();
    let script = kaarrot_vhost::apache::autologin_script(&ctx).unwrap();
    assert!(script.is_file(), "the bootstrap script must exist on disk");

    let registry = Arc::new(LoginTokenRegistry::new());
    start_listener(&ctx, Arc::clone(&registry)).await;

    let body = std::fs::read_to_string(&script).unwrap();
    assert!(body.starts_with("<?php"));
    let endpoint_file = kaarrot_vhost::apache::autologin_endpoint_file(&ctx).unwrap();
    assert_eq!(script.parent(), endpoint_file.parent());
}

#[tokio::test]
async fn a_rendered_vhost_wires_the_script_the_daemon_wrote() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    wp_login::write_script(&ctx).unwrap();

    let docroot = tmp.path().join("sites").join("blog");
    std::fs::create_dir_all(&docroot).unwrap();
    kaarrot_vhost::apache::write_vhost(&ctx, "blog.test", &[], &docroot, None, 9084)
        .await
        .unwrap();

    let conf = std::fs::read_to_string(
        kaarrot_vhost::apache::vhosts_dir(&ctx)
            .unwrap()
            .join("blog.test.conf"),
    )
    .unwrap();

    let script = kaarrot_vhost::apache::autologin_script(&ctx)
        .unwrap()
        .display()
        .to_string()
        .replace('\\', "/");
    assert!(
        conf.contains(&script),
        "the vhost must Alias the script the daemon actually wrote"
    );

    assert!(conf.contains("QSD"), "the token must leave the query string");
    assert!(
        conf.contains(r#"REQUEST_URI "/wp-admin/""#),
        "REQUEST_URI must be overwritten or the unparsed URI keeps the token"
    );
    assert!(
        conf.contains("env=!KAARROT_NOLOG"),
        "a request carrying a token must be kept out of the access log"
    );
    assert!(conf.contains(r#"KAARROT_LOGIN_SITE "blog.test""#));
}

#[tokio::test]
async fn ssl_and_plain_vhosts_both_carry_the_plumbing() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    wp_login::write_script(&ctx).unwrap();

    let docroot = tmp.path().join("blog");
    std::fs::create_dir_all(&docroot).unwrap();
    kaarrot_vhost::apache::write_vhost(
        &ctx,
        "blog.test",
        &[],
        &docroot,
        Some(("C:/certs/blog.pem", "C:/certs/blog-key.pem")),
        9084,
    )
    .await
    .unwrap();

    let conf = std::fs::read_to_string(
        kaarrot_vhost::apache::vhosts_dir(&ctx)
            .unwrap()
            .join("blog.test.conf"),
    )
    .unwrap();

    assert_eq!(conf.matches("<VirtualHost").count(), 2);
    assert_eq!(
        conf.matches("kaarrot_login_token").count(),
        2,
        "both the :80 and :443 vhosts need the rewrite"
    );
    assert_eq!(conf.matches("env=!KAARROT_NOLOG").count(), 2);
}

#[tokio::test]
async fn a_token_survives_one_real_redemption_and_no_more() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    wp_login::write_script(&ctx).unwrap();

    let registry = Arc::new(LoginTokenRegistry::new());
    let addr = start_listener(&ctx, Arc::clone(&registry)).await;

    let token = registry.mint("blog.test", Some("admin"));
    assert_eq!(
        redeem(&addr, &token, "blog.test").await,
        serde_json::json!({ "ok": true, "user": "admin" })
    );
    assert_eq!(
        redeem(&addr, &token, "blog.test").await,
        serde_json::json!({ "ok": false }),
        "the same token must not log anyone in twice"
    );
}

#[tokio::test]
async fn a_token_minted_for_one_site_is_worthless_on_another() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    wp_login::write_script(&ctx).unwrap();

    let registry = Arc::new(LoginTokenRegistry::new());
    let addr = start_listener(&ctx, Arc::clone(&registry)).await;

    let token = registry.mint("blog.test", Some("admin"));
    assert_eq!(
        redeem(&addr, &token, "evil.test").await,
        serde_json::json!({ "ok": false })
    );
    assert_eq!(
        redeem(&addr, &token, "blog.test").await,
        serde_json::json!({ "ok": false }),
        "presenting on the wrong site must burn the token, not park it"
    );
}

#[tokio::test]
async fn a_stale_endpoint_is_cleared_so_a_dead_port_is_never_dialled() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    wp_login::write_script(&ctx).unwrap();

    let endpoint_file = kaarrot_vhost::apache::autologin_endpoint_file(&ctx).unwrap();
    std::fs::write(&endpoint_file, "127.0.0.1:1").unwrap();
    wp_login::clear_endpoint(&ctx);
    assert!(!endpoint_file.exists());

    let addr = start_listener(&ctx, Arc::new(LoginTokenRegistry::new())).await;
    assert_ne!(addr, "127.0.0.1:1");
    assert!(endpoint_file.is_file());
}

#[tokio::test]
async fn an_old_vhost_is_distinguishable_from_a_current_one() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    let marker = kaarrot_vhost::pure::apache_conf::AUTOLOGIN_URL_PATH;

    let vhosts = kaarrot_vhost::apache::vhosts_dir(&ctx).unwrap();
    std::fs::create_dir_all(&vhosts).unwrap();
    let conf = vhosts.join("legacy.test.conf");
    std::fs::write(
        &conf,
        "<VirtualHost *:80>\n    ServerName legacy.test\n</VirtualHost>\n",
    )
    .unwrap();
    assert!(
        !std::fs::read_to_string(&conf).unwrap().contains(marker),
        "a pre-feature vhost must not look capable"
    );

    let docroot = tmp.path().join("legacy");
    std::fs::create_dir_all(&docroot).unwrap();
    kaarrot_vhost::apache::write_vhost(&ctx, "legacy.test", &[], &docroot, None, 9084)
        .await
        .unwrap();
    assert!(
        std::fs::read_to_string(&conf).unwrap().contains(marker),
        "rewriting the vhost must make it capable"
    );
}

#[tokio::test]
async fn only_a_directory_holding_wordpress_can_be_logged_into() {
    let tmp = tempfile::tempdir().unwrap();
    let root: PathBuf = tmp.path().join("site");
    std::fs::create_dir_all(&root).unwrap();

    std::fs::write(root.join("index.php"), "<?php\n").unwrap();
    assert!(!wp_login::is_wordpress(&root, None).await);

    std::fs::write(root.join("wp-load.php"), "<?php\n").unwrap();
    assert!(wp_login::is_wordpress(&root, None).await);
}
