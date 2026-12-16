#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use kaarrot_platform::ctx::{Ctx, NullSink};
use kaarrot_vhost::{apache, nginx};

fn ctx() -> (tempfile::TempDir, Ctx) {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let ctx = Ctx::with_dirs(data, None, Arc::new(NullSink));
    (tmp, ctx)
}

fn fake_nginx(root: &Path) -> PathBuf {
    let install = root.join("nginx-install");
    std::fs::create_dir_all(install.join("conf")).unwrap();
    std::fs::write(install.join("nginx.exe"), b"").unwrap();
    install
}

const APACHE_RULE: &str = "<LocationMatch \"/\\.(?!well-known(/|$))\">\n        Require all denied\n    </LocationMatch>";

#[tokio::test]
async fn apache_denies_dotfiles_on_every_vhost_of_a_site() {
    let (_tmp, ctx) = ctx();
    apache::write_vhost(&ctx, "shop.test", &[], Path::new("C:/dev/shop"), Some(("C:/c.pem", "C:/k.pem")), 9083)
        .await
        .unwrap();
    let conf = std::fs::read_to_string(apache::vhosts_dir(&ctx).unwrap().join("shop.test.conf")).unwrap();
    assert_eq!(conf.matches(APACHE_RULE).count(), 2, "one rule per vhost (:80 and :443):\n{conf}");
    assert!(conf.contains("Options Indexes FollowSymLinks"), "listings are kept by decision");
}

#[tokio::test]
async fn nginx_denies_dotfiles_before_anything_can_hand_them_to_php() {
    let (tmp, ctx) = ctx();
    let install = fake_nginx(tmp.path());
    nginx::write_server_block(&ctx, &install, "shop.test", &[], Path::new("C:/dev/shop"), Some(("C:/c.pem", "C:/k.pem")), 9083)
        .await
        .unwrap();
    let conf = std::fs::read_to_string(nginx::sites_dir(&ctx).unwrap().join("shop.test.conf")).unwrap();

    let rule = "location ~ /\\.(?!well-known(/|$)) {\n        deny all;\n    }";
    assert_eq!(conf.matches(rule).count(), 2, "one rule per server block:\n{conf}");
    for server in conf.split("server {").skip(1) {
        let deny = server.find(rule).expect("rule in this server");
        let php = server.find("location ~* \\.php$").expect("php location in this server");
        assert!(deny < php, "dotfile rule after the PHP location:\n{server}");
    }
}
