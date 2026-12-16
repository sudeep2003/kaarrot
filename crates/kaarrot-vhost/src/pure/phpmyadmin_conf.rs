pub const MANAGED_MARKER: &str = "Kaarrot-managed phpMyAdmin config";

pub const BLOWFISH_SECRET_BYTES: usize = 32;

pub const DEFAULT_MYSQL_HOST: &str = "127.0.0.1";
pub const DEFAULT_MYSQL_PORT: u16 = 3306;

pub const DEFAULT_MARIADB_PORT: u16 = kaarrot_core::DbEngine::Mariadb.default_port();

pub const MARIADB_SERVER_INDEX: u8 = 2;

pub fn config_inc_php(host: &str, port: u16, mariadb_port: u16, blowfish_secret: &str) -> String {
    format!(
        r#"<?php
/**
 * {MANAGED_MARKER} — auto-generated, regenerated on every start.
 * Connects to the local MySQL and MariaDB instances started by Kaarrot.
 * Delete this header to keep your own edits; Kaarrot will stop rewriting it.
 */
declare(strict_types=1);

$cfg['blowfish_secret'] = '{blowfish_secret}';
$i = 0;
$i++;
$cfg['Servers'][$i]['verbose'] = 'MySQL';
$cfg['Servers'][$i]['auth_type'] = 'config';
$cfg['Servers'][$i]['host'] = '{host}';
$cfg['Servers'][$i]['port'] = '{port}';
$cfg['Servers'][$i]['user'] = 'root';
$cfg['Servers'][$i]['password'] = '';
$cfg['Servers'][$i]['AllowNoPassword'] = true;
$i++;
$cfg['Servers'][$i]['verbose'] = 'MariaDB';
$cfg['Servers'][$i]['auth_type'] = 'config';
$cfg['Servers'][$i]['host'] = '{host}';
$cfg['Servers'][$i]['port'] = '{mariadb_port}';
$cfg['Servers'][$i]['user'] = 'root';
$cfg['Servers'][$i]['password'] = '';
$cfg['Servers'][$i]['AllowNoPassword'] = true;
"#
    )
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

    const SECRET: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn config_carries_the_secret_it_is_given() {
        let body = config_inc_php(DEFAULT_MYSQL_HOST, DEFAULT_MYSQL_PORT, DEFAULT_MARIADB_PORT, SECRET);
        assert!(body.contains(&format!("$cfg['blowfish_secret'] = '{SECRET}';")));
        assert!(!body.contains("kaarrot-local-dev-phpmyadmin-key"), "the old shared constant");
    }

    #[test]
    fn config_points_at_the_server_it_is_given() {
        let body = config_inc_php("127.0.0.1", 3399, DEFAULT_MARIADB_PORT, SECRET);
        assert!(body.contains(r#"$cfg['Servers'][$i]['host'] = '127.0.0.1';"#));
        assert!(body.contains(r#"$cfg['Servers'][$i]['port'] = '3399';"#));
    }

    #[test]
    fn mariadb_is_listed_as_the_second_server() {
        let body = config_inc_php(DEFAULT_MYSQL_HOST, DEFAULT_MYSQL_PORT, DEFAULT_MARIADB_PORT, SECRET);
        let mysql = body.find("'verbose'] = 'MySQL'").unwrap();
        let maria = body.find("'verbose'] = 'MariaDB'").unwrap();
        assert!(mysql < maria);
        assert_eq!(body.matches("$i++;").count(), usize::from(MARIADB_SERVER_INDEX));
        assert!(body[maria..].contains("['port'] = '3307';"), "{body}");
        assert!(body[mysql..maria].contains("['port'] = '3306';"), "{body}");
        assert_eq!(body.matches("['auth_type'] = 'config';").count(), 2);
    }

    #[test]
    fn mariadb_is_listed_on_the_port_it_is_given() {
        let body = config_inc_php(DEFAULT_MYSQL_HOST, DEFAULT_MYSQL_PORT, 3308, SECRET);
        let maria = body.find("'verbose'] = 'MariaDB'").unwrap();
        assert!(body[maria..].contains("['port'] = '3308';"), "{body}");
        assert!(!body.contains("'3307'"), "{body}");
    }

    #[test]
    fn config_authenticates_without_a_login_screen() {
        let body = config_inc_php(DEFAULT_MYSQL_HOST, DEFAULT_MYSQL_PORT, DEFAULT_MARIADB_PORT, SECRET);
        assert!(body.contains(r#"['auth_type'] = 'config';"#));
        assert!(body.contains(r#"['AllowNoPassword'] = true;"#));
    }

    #[test]
    fn rendered_config_carries_the_managed_marker() {
        assert!(config_inc_php(DEFAULT_MYSQL_HOST, DEFAULT_MYSQL_PORT, DEFAULT_MARIADB_PORT, SECRET).contains(MANAGED_MARKER));
    }

    #[test]
    fn declare_is_the_first_statement() {
        let body = config_inc_php(DEFAULT_MYSQL_HOST, DEFAULT_MYSQL_PORT, DEFAULT_MARIADB_PORT, SECRET);
        let before = body
            .split("declare(strict_types=1);")
            .next()
            .unwrap_or_default();
        assert!(before.starts_with("<?php"));
        assert!(
            !before.contains('$'),
            "nothing may execute before the declare"
        );
    }
}
