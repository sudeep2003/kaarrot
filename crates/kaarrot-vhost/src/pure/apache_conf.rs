use std::path::Path;

pub fn load_module_block(present: &[(&str, &str)]) -> String {
    present
        .iter()
        .map(|(name, file)| format!("LoadModule {name} modules/{file}"))
        .collect::<Vec<_>>()
        .join("\n")
}

pub const ACTIVE_PHP_FCGI_PORT: u16 = 9000;

pub fn php_fcgi_handler_block(windows: bool) -> String {
    if windows {
        format!(
            r#"# Route .php to php-cgi on 127.0.0.1:{ACTIVE_PHP_FCGI_PORT} (Windows mod_proxy_fcgi).
<IfModule proxy_fcgi_module>
    ProxyFCGIBackendType GENERIC
    ProxyFCGISetEnvIf "reqenv('SCRIPT_FILENAME') =~ m#^/?(.*)$#" SCRIPT_FILENAME "$1"
</IfModule>
<FilesMatch \.php$>
    SetHandler "proxy:fcgi://127.0.0.1:{ACTIVE_PHP_FCGI_PORT}/"
</FilesMatch>
"#
        )
    } else {
        format!(
            r#"# Route .php to PHP-FPM / php-cgi on 127.0.0.1:{ACTIVE_PHP_FCGI_PORT}.
<FilesMatch \.php$>
    SetHandler "proxy:fcgi://127.0.0.1:{ACTIVE_PHP_FCGI_PORT}/"
</FilesMatch>
"#
        )
    }
}

pub const PHPMYADMIN_HOST_RULE: &str =
    r#"Require expr "%{HTTP_HOST} =~ /^(localhost|127\.0\.0\.1|\[::1\])(:[0-9]+)?$/i""#;

pub fn phpmyadmin_alias_block(docroot: &Path) -> String {
    let doc_str = docroot.display().to_string().replace('\\', "/");
    format!(
        r#"
    # phpMyAdmin — bundled DB manager (served at http://localhost/phpmyadmin)
    Alias /phpmyadmin "{doc_str}"
    <Directory "{doc_str}">
        Options FollowSymLinks
        AllowOverride None
        <RequireAll>
            {PHPMYADMIN_HOST_RULE}
            <IfModule authz_host_module>
                Require local
            </IfModule>
        </RequireAll>
        DirectoryIndex index.php
        <FilesMatch \.php$>
            SetHandler "proxy:fcgi://127.0.0.1:{ACTIVE_PHP_FCGI_PORT}/"
        </FilesMatch>
    </Directory>
    # The wizard would rewrite the connection settings Kaarrot generates.
    <Directory "{doc_str}/setup">
        Require all denied
    </Directory>
"#
    )
}

pub const ROOT_DIRECTORY_BLOCK: &str = "# Nothing outside a site's document root is served or consulted for .htaccess.
<Directory />
    AllowOverride None
    Require all denied
</Directory>
";

pub const PLACEHOLDER_SSL_HOST: &str = "localhost";

pub fn placeholder_ssl_vhost(docroot: &str, cert: &str, key: &str) -> String {
    format!(
        r#"# The first *:443 vhost: answers for any name no site's HTTPS vhost claims
# (an unknown host, or a site with HTTPS off) with the placeholder page.
<IfModule ssl_module>
<VirtualHost *:443>
    ServerName {PLACEHOLDER_SSL_HOST}
    DocumentRoot "{docroot}"
    SSLEngine on
    SSLCertificateFile "{cert}"
    SSLCertificateKeyFile "{key}"
    <Directory "{docroot}">
        Options Indexes FollowSymLinks
        AllowOverride None
        Require all granted
    </Directory>
</VirtualHost>
</IfModule>
"#
    )
}

pub const DOTFILE_DENY_BLOCK: &str = "    # Dotfiles are never served; /.well-known/ stays reachable.
    <LocationMatch \"/\\.(?!well-known(/|$))\">
        Require all denied
    </LocationMatch>
";

pub fn vhost_php_handler(php_port: u16) -> String {
    format!(
        "    <FilesMatch \\.php$>\n        SetHandler \"proxy:fcgi://127.0.0.1:{php_port}/\"\n    </FilesMatch>\n"
    )
}

pub fn server_alias_block(aliases: &[String]) -> String {
    let names: Vec<&str> = aliases
        .iter()
        .map(String::as_str)
        .filter(|a| !a.trim().is_empty())
        .collect();
    if names.is_empty() {
        return String::new();
    }
    format!("    ServerAlias {}\n", names.join(" "))
}

pub const AUTOLOGIN_URL_PATH: &str = "/__kaarrot-autologin.php";

const TOKEN_VAR: &str = "KAARROT_TOK";

pub const NOLOG_VAR: &str = "KAARROT_NOLOG";

const TOKEN_HEX_LEN: usize = 64;

pub fn wordpress_autologin_block(domain: &str, docroot: &str, script: &Path) -> String {
    let script_str = script.display().to_string().replace('\\', "/");
    let script_dir = script
        .parent()
        .map(|p| p.display().to_string().replace('\\', "/"))
        .unwrap_or_default();

    format!(
        r#"
    # One-click WordPress admin login. Inert unless the daemon has minted a
    # single-use token for this site: the rewrite matches nothing otherwise.
    Alias {AUTOLOGIN_URL_PATH} "{script_str}"
    <Directory "{script_dir}">
        Require all granted
    </Directory>
    RewriteEngine On
    RewriteCond %{{QUERY_STRING}} (?:^|&)kaarrot_login_token=([0-9a-f]{{{TOKEN_HEX_LEN}}})(?:&|$)
    RewriteRule ^/?wp-admin/?$ {AUTOLOGIN_URL_PATH} [QSD,PT,E={TOKEN_VAR}:%1,E={NOLOG_VAR}:1,L]
    <IfModule proxy_fcgi_module>
        ProxyFCGISetEnvIf "reqenv('{TOKEN_VAR}') != ''" KAARROT_LOGIN_TOKEN "%{{reqenv:{TOKEN_VAR}}}"
        ProxyFCGISetEnvIf "reqenv('{TOKEN_VAR}') != ''" KAARROT_LOGIN_SITE "{domain}"
        ProxyFCGISetEnvIf "reqenv('{TOKEN_VAR}') != ''" KAARROT_LOGIN_DOCROOT "{docroot}"
        ProxyFCGISetEnvIf "reqenv('{TOKEN_VAR}') != ''" REQUEST_URI "/wp-admin/"
    </IfModule>
"#
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn load_module_block_renders_one_line_per_module() {
        let block = load_module_block(&[
            ("rewrite_module", "mod_rewrite.so"),
            ("proxy_module", "mod_proxy.so"),
        ]);
        assert_eq!(
            block,
            "LoadModule rewrite_module modules/mod_rewrite.so\n\
             LoadModule proxy_module modules/mod_proxy.so"
        );
    }

    #[test]
    fn load_module_block_is_empty_when_nothing_present() {
        assert_eq!(load_module_block(&[]), "");
    }

    #[test]
    fn windows_fcgi_url_keeps_its_trailing_slash() {
        let block = php_fcgi_handler_block(true);
        assert!(block.contains("proxy:fcgi://127.0.0.1:9000/\""));
        assert!(block.contains("ProxyFCGIBackendType GENERIC"));
    }

    #[test]
    fn unix_fcgi_block_omits_the_windows_workarounds() {
        let block = php_fcgi_handler_block(false);
        assert!(block.contains("proxy:fcgi://127.0.0.1:9000/\""));
        assert!(!block.contains("ProxyFCGIBackendType"));
    }

    #[test]
    fn phpmyadmin_alias_uses_forward_slashes() {
        let block = phpmyadmin_alias_block(&PathBuf::from(r"C:\kaarrot\phpmyadmin"));
        assert!(block.contains(r#"Alias /phpmyadmin "C:/kaarrot/phpmyadmin""#));
        assert!(block.contains(r#"<Directory "C:/kaarrot/phpmyadmin">"#));
        assert!(
            !block
                .replace(r"\.php$", "")
                .replace(PHPMYADMIN_HOST_RULE, "")
                .contains('\\'),
            "Apache needs forward slashes in paths"
        );
    }

    #[test]
    fn phpmyadmin_names_the_active_php_port_itself() {
        let block = phpmyadmin_alias_block(&PathBuf::from("/srv/pma"));
        assert!(
            block.contains(&format!(
                r#"SetHandler "proxy:fcgi://127.0.0.1:{ACTIVE_PHP_FCGI_PORT}/""#
            )),
            "the alias must route .php itself, not rely on the enclosing scope"
        );
        assert!(php_fcgi_handler_block(true)
            .contains(&format!("127.0.0.1:{ACTIVE_PHP_FCGI_PORT}/")));
        assert!(!block.contains("9084"));
    }

    #[test]
    fn phpmyadmin_block_closes_listings_overrides_and_the_setup_wizard() {
        let block = phpmyadmin_alias_block(&PathBuf::from("/srv/pma"));
        assert!(!block.contains("Indexes"), "no directory listing");
        assert!(block.contains("AllowOverride None"), "bundle ships no .htaccess");
        assert!(block.contains(r#"<Directory "/srv/pma/setup">"#));
        assert!(block.contains("Require all denied"));
    }

    #[test]
    fn phpmyadmin_answers_only_loopback_host_names() {
        let block = phpmyadmin_alias_block(&PathBuf::from("/srv/pma"));
        let all = block.split("<RequireAll>").nth(1).unwrap();
        let all = all.split("</RequireAll>").next().unwrap();
        assert!(all.contains(PHPMYADMIN_HOST_RULE), "{block}");
        assert!(all.contains("Require local"), "{block}");
        assert!(!block.contains("Require all granted"), "{block}");
        for host in ["localhost", r"127\.0\.0\.1", r"\[::1\]"] {
            assert!(PHPMYADMIN_HOST_RULE.contains(host), "{host}");
        }
        assert!(PHPMYADMIN_HOST_RULE.contains("%{HTTP_HOST}"), "anchored on the Host header");
        assert!(PHPMYADMIN_HOST_RULE.contains("/^(") && PHPMYADMIN_HOST_RULE.contains(")?$/"), "anchored both ends");
    }

    #[test]
    fn the_root_directory_denies_everything_and_reads_no_htaccess() {
        let block = ROOT_DIRECTORY_BLOCK;
        assert!(block.contains("<Directory />"), "{block}");
        assert!(block.contains("AllowOverride None"), "{block}");
        assert!(block.contains("Require all denied"), "{block}");
    }

    #[test]
    fn the_placeholder_ssl_vhost_serves_the_default_page_as_localhost() {
        let block = placeholder_ssl_vhost(
            "C:/k/apache/default",
            "C:/k/certs/localhost/cert.pem",
            "C:/k/certs/localhost/key.pem",
        );
        assert!(block.contains("<VirtualHost *:443>"), "{block}");
        assert!(block.contains("ServerName localhost"), "{block}");
        assert!(block.contains(r#"SSLCertificateFile "C:/k/certs/localhost/cert.pem""#), "{block}");
        assert!(block.contains(r#"SSLCertificateKeyFile "C:/k/certs/localhost/key.pem""#), "{block}");
        assert!(block.contains(r#"DocumentRoot "C:/k/apache/default""#), "{block}");
        assert!(block.contains("<IfModule ssl_module>"), "{block}");
    }

    #[test]
    fn vhost_handler_targets_the_projects_own_php_port() {
        let block = vhost_php_handler(9083);
        assert!(block.contains("proxy:fcgi://127.0.0.1:9083/"));
    }

    #[test]
    fn server_alias_block_is_empty_without_aliases() {
        assert_eq!(server_alias_block(&[]), "");
        assert_eq!(server_alias_block(&["  ".to_owned()]), "");
    }

    #[test]
    fn server_alias_block_puts_every_name_on_one_directive() {
        let block = server_alias_block(&[
            "www.shop.test".to_owned(),
            "acme-corp.test".to_owned(),
            "*.shop.test".to_owned(),
        ]);
        assert_eq!(
            block,
            "    ServerAlias www.shop.test acme-corp.test *.shop.test\n"
        );
    }

    #[test]
    fn server_alias_block_passes_wildcards_through_verbatim() {
        let block = server_alias_block(&["*.shop.test".to_owned()]);
        assert!(block.contains("*.shop.test"));
        assert!(!block.contains('"'));
        assert!(!block.contains('\\'));
    }

    fn autologin() -> String {
        wordpress_autologin_block(
            "blog.test",
            "C:/Users/dev/Kaarrot/blog",
            &PathBuf::from(r"C:\kaarrot\autologin\wordpress_autologin.php"),
        )
    }

    #[test]
    fn autologin_strips_the_token_from_everything_php_sees() {
        let block = autologin();
        assert!(block.contains("QSD"), "query string must be discarded");
        assert!(
            block.contains(r#"REQUEST_URI "/wp-admin/""#),
            "REQUEST_URI must be overwritten, or the unparsed URI leaks the token"
        );
    }

    #[test]
    fn autologin_marks_token_requests_as_unloggable() {
        assert!(autologin().contains(&format!("E={NOLOG_VAR}:1")));
    }

    #[test]
    fn autologin_pins_site_and_docroot_from_config() {
        let block = autologin();
        assert!(block.contains(r#"KAARROT_LOGIN_SITE "blog.test""#));
        assert!(block.contains(r#"KAARROT_LOGIN_DOCROOT "C:/Users/dev/Kaarrot/blog""#));
        assert!(
            !block.contains("HTTP_HOST") && !block.contains("SERVER_NAME"),
            "neither may be derived from the request"
        );
    }

    #[test]
    fn autologin_matches_only_a_full_width_hex_token() {
        let block = autologin();
        assert!(block.contains("([0-9a-f]{64})"));
        assert!(block.contains("^/?wp-admin/?$"));
    }

    #[test]
    fn autologin_rewrite_passes_back_through_alias() {
        let block = autologin();
        assert!(block.contains("PT"));
        assert!(block.contains(&format!(r#"Alias {AUTOLOGIN_URL_PATH} "#)));
    }

    #[test]
    fn autologin_grants_only_the_scripts_own_directory() {
        let block = autologin();
        assert!(block.contains(r#"<Directory "C:/kaarrot/autologin">"#));
        assert!(!block.contains('\\'), "Apache needs forward slashes");
    }
}
