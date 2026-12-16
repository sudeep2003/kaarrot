#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use kaarrot_platform::ctx::{Ctx, NullSink};
use kaarrot_vhost::apache;
use kaarrot_vhost::pure::apache_conf::ACTIVE_PHP_FCGI_PORT;
use kaarrot_vhost::pure::phpmyadmin_conf;

const MARIADB: u16 = phpmyadmin_conf::DEFAULT_MARIADB_PORT;

fn fixture() -> (tempfile::TempDir, Ctx, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let apache = tmp.path().join("apache-install");
    std::fs::create_dir_all(apache.join("modules")).unwrap();
    std::fs::create_dir_all(apache.join("bin")).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    let ctx = Ctx::with_dirs(data, None, Arc::new(NullSink));
    (tmp, ctx, apache)
}

fn fake_phpmyadmin(at: &Path) -> PathBuf {
    std::fs::create_dir_all(at).unwrap();
    std::fs::write(at.join("index.php"), "<?php // phpMyAdmin").unwrap();
    std::fs::write(at.join("config.sample.inc.php"), "<?php // sample").unwrap();
    at.to_path_buf()
}

async fn render(ctx: &Ctx, apache_root: &Path, pma: Option<&Path>) -> String {
    apache::ensure_config_files(ctx, apache_root, pma, None)
        .await
        .unwrap();
    tokio::fs::read_to_string(apache::main_config_path(ctx).unwrap())
        .await
        .unwrap()
}

#[tokio::test]
async fn no_alias_when_phpmyadmin_is_not_installed() {
    let (_tmp, ctx, apache_root) = fixture();
    let conf = render(&ctx, &apache_root, None).await;
    assert!(
        !conf.contains("/phpmyadmin"),
        "an unused feature must not appear in the config at all"
    );
}

#[tokio::test]
async fn no_alias_when_the_docroot_has_gone_away() {
    let (_tmp, ctx, apache_root) = fixture();
    let vanished = apache_root.parent().unwrap().join("uninstalled-phpmyadmin");
    let conf = render(&ctx, &apache_root, Some(&vanished)).await;
    assert!(!conf.contains("Alias /phpmyadmin"));
}

#[tokio::test]
async fn no_alias_for_a_directory_that_only_looks_like_php() {
    let (_tmp, ctx, apache_root) = fixture();
    let impostor = apache_root.parent().unwrap().join("some-site");
    std::fs::create_dir_all(&impostor).unwrap();
    std::fs::write(impostor.join("index.php"), "<?php // a site").unwrap();
    let conf = render(&ctx, &apache_root, Some(&impostor)).await;
    assert!(!conf.contains("Alias /phpmyadmin"));
}

#[tokio::test]
async fn alias_and_directory_grant_are_emitted_when_installed() {
    let (_tmp, ctx, apache_root) = fixture();
    let pma = fake_phpmyadmin(&apache_root.parent().unwrap().join("pma"));
    let conf = render(&ctx, &apache_root, Some(&pma)).await;

    let doc = pma.display().to_string().replace('\\', "/");
    assert!(conf.contains(&format!(r#"Alias /phpmyadmin "{doc}""#)));
    assert!(conf.contains(&format!(r#"<Directory "{doc}">"#)));
}

#[tokio::test]
async fn the_database_manager_answers_the_local_machine_only() {
    let (_tmp, ctx, apache_root) = fixture();
    let pma = fake_phpmyadmin(&apache_root.parent().unwrap().join("pma"));
    let conf = render(&ctx, &apache_root, Some(&pma)).await;

    let doc = pma.display().to_string().replace('\\', "/");
    let open = format!(r#"<Directory "{doc}">"#);
    let start = conf.find(&open).expect("the phpMyAdmin directory block");
    let block = &conf[start..start + conf[start..].find("</Directory>").unwrap()];

    let all = block
        .split("<RequireAll>")
        .nth(1)
        .and_then(|rest| rest.split("</RequireAll>").next())
        .unwrap_or_else(|| panic!("no RequireAll around the grant:\n{block}"));
    assert!(
        all.contains("<IfModule authz_host_module>") && all.contains("Require local"),
        "phpMyAdmin is not restricted to the local machine:\n{block}"
    );
    assert!(
        all.contains(kaarrot_vhost::pure::apache_conf::PHPMYADMIN_HOST_RULE),
        "phpMyAdmin answers any Host name:\n{block}"
    );
    assert!(!block.contains("Require all granted"), "an unconditional grant remains:\n{block}");
}

#[tokio::test]
async fn alias_path_uses_forward_slashes_even_on_windows() {
    let (_tmp, ctx, apache_root) = fixture();
    let pma = fake_phpmyadmin(&apache_root.parent().unwrap().join("pma"));
    let conf = render(&ctx, &apache_root, Some(&pma)).await;

    let alias_line = conf
        .lines()
        .find(|l| l.trim_start().starts_with("Alias /phpmyadmin"))
        .expect("alias line present");
    assert!(
        !alias_line.contains('\\'),
        "backslash in {alias_line} — Apache needs forward slashes"
    );
    assert!(alias_line.contains('/'));
}

#[tokio::test]
async fn php_inside_the_alias_reaches_the_active_php_pool() {
    let (_tmp, ctx, apache_root) = fixture();
    let pma = fake_phpmyadmin(&apache_root.parent().unwrap().join("pma"));
    let conf = render(&ctx, &apache_root, Some(&pma)).await;

    let handler = format!(r#"SetHandler "proxy:fcgi://127.0.0.1:{ACTIVE_PHP_FCGI_PORT}/""#);
    assert!(
        conf.matches(handler.as_str()).count() >= 2,
        "the alias must route .php itself:\n{conf}"
    );
}

#[tokio::test]
async fn managed_config_is_written_and_then_refreshed_in_place() {
    let tmp = tempfile::tempdir().unwrap();
    let pma = fake_phpmyadmin(&tmp.path().join("pma"));
    let config = pma.join("config.inc.php");

    apache::ensure_phpmyadmin_config(&pma, MARIADB).await.unwrap();
    let first = std::fs::read_to_string(&config).unwrap();
    assert!(first.contains(phpmyadmin_conf::MANAGED_MARKER));
    assert!(first.contains(&format!("'{}'", phpmyadmin_conf::DEFAULT_MYSQL_HOST)));

    apache::ensure_phpmyadmin_config(&pma, MARIADB).await.unwrap();
    assert_eq!(std::fs::read_to_string(&config).unwrap(), first);

    std::fs::write(&config, format!("<?php /* {} */", phpmyadmin_conf::MANAGED_MARKER)).unwrap();
    apache::ensure_phpmyadmin_config(&pma, MARIADB).await.unwrap();
    let repaired = std::fs::read_to_string(&config).unwrap();
    assert_eq!(repaired.len(), first.len(), "the whole template again:\n{repaired}");
    assert_eq!(secret_of(&repaired).len(), phpmyadmin_conf::BLOWFISH_SECRET_BYTES);
}

#[tokio::test]
async fn managed_config_follows_mariadbs_port() {
    let tmp = tempfile::tempdir().unwrap();
    let pma = fake_phpmyadmin(&tmp.path().join("pma"));
    let config = pma.join("config.inc.php");

    apache::ensure_phpmyadmin_config(&pma, MARIADB).await.unwrap();
    let first = std::fs::read_to_string(&config).unwrap();
    assert!(first.contains("['port'] = '3307';"), "{first}");

    apache::ensure_phpmyadmin_config(&pma, 3308).await.unwrap();
    let moved = std::fs::read_to_string(&config).unwrap();
    assert!(moved.contains("['port'] = '3308';"), "{moved}");
    assert!(!moved.contains("'3307'"), "{moved}");
    assert_eq!(secret_of(&moved), secret_of(&first));
}

fn secret_of(config: &str) -> String {
    let start = config.find("$cfg['blowfish_secret'] = '").unwrap() + "$cfg['blowfish_secret'] = '".len();
    let rest = &config[start..];
    rest[..rest.find('\'').unwrap()].to_owned()
}

#[tokio::test]
async fn each_install_gets_its_own_secret_and_the_old_shared_one_is_replaced() {
    let tmp = tempfile::tempdir().unwrap();
    let a = fake_phpmyadmin(&tmp.path().join("a"));
    let b = fake_phpmyadmin(&tmp.path().join("b"));
    apache::ensure_phpmyadmin_config(&a, MARIADB).await.unwrap();
    apache::ensure_phpmyadmin_config(&b, MARIADB).await.unwrap();
    let secret_a = secret_of(&std::fs::read_to_string(a.join("config.inc.php")).unwrap());
    let secret_b = secret_of(&std::fs::read_to_string(b.join("config.inc.php")).unwrap());
    assert_ne!(secret_a, secret_b);
    assert!(secret_a.bytes().all(|c| c.is_ascii_hexdigit()), "{secret_a}");

    let config = a.join("config.inc.php");
    let body = std::fs::read_to_string(&config).unwrap();
    std::fs::write(&config, body.replace(&secret_a, "kaarrot-local-dev-phpmyadmin-key")).unwrap();
    apache::ensure_phpmyadmin_config(&a, MARIADB).await.unwrap();
    let refreshed = std::fs::read_to_string(&config).unwrap();
    assert!(!refreshed.contains("kaarrot-local-dev-phpmyadmin-key"));
    assert_eq!(secret_of(&refreshed).len(), phpmyadmin_conf::BLOWFISH_SECRET_BYTES);
}

#[tokio::test]
async fn a_hand_written_config_is_left_alone() {
    let tmp = tempfile::tempdir().unwrap();
    let pma = fake_phpmyadmin(&tmp.path().join("pma"));
    let config = pma.join("config.inc.php");
    let mine = "<?php $cfg['Servers'][1]['host'] = 'db.internal';\n";
    std::fs::write(&config, mine).unwrap();

    apache::ensure_phpmyadmin_config(&pma, MARIADB).await.unwrap();
    assert_eq!(std::fs::read_to_string(&config).unwrap(), mine);
}

#[tokio::test]
async fn no_config_is_written_outside_a_phpmyadmin_install() {
    let tmp = tempfile::tempdir().unwrap();
    let other = tmp.path().join("not-pma");
    std::fs::create_dir_all(&other).unwrap();

    apache::ensure_phpmyadmin_config(&other, MARIADB).await.unwrap();
    assert!(!other.join("config.inc.php").exists());
}

#[tokio::test]
async fn docroot_is_found_one_level_below_the_install_root() {
    let tmp = tempfile::tempdir().unwrap();
    let install = tmp.path().join("phpmyadmin").join("5.2.3");
    let web = fake_phpmyadmin(&install.join("phpMyAdmin-5.2.3-english"));
    std::fs::write(install.join(".kaarrot-installed"), "marker").unwrap();

    assert_eq!(apache::find_phpmyadmin_docroot(&install), Some(web));
}
