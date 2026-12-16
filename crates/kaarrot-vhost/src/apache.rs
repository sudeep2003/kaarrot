use std::path::{Path, PathBuf};

use anyhow::Result;

use kaarrot_platform::ctx::Ctx;

use crate::pure::{apache_conf, phpmyadmin_conf};

pub fn config_root(ctx: &Ctx) -> Result<PathBuf> {
    Ok(ctx.app_data_dir()?.join("apache"))
}

pub fn main_config_path(ctx: &Ctx) -> Result<PathBuf> {
    Ok(config_root(ctx)?.join("httpd.conf"))
}

pub fn user_config_path(ctx: &Ctx) -> Result<PathBuf> {
    Ok(config_root(ctx)?.join("httpd-user.conf"))
}

pub fn default_config_path(ctx: &Ctx) -> Result<PathBuf> {
    Ok(config_root(ctx)?.join("httpd.default.conf"))
}

pub fn vhosts_dir(ctx: &Ctx) -> Result<PathBuf> {
    Ok(config_root(ctx)?.join("vhosts"))
}

pub fn logs_dir(ctx: &Ctx) -> Result<PathBuf> {
    Ok(config_root(ctx)?.join("logs"))
}

pub fn autologin_dir(ctx: &Ctx) -> Result<PathBuf> {
    Ok(ctx.app_data_dir()?.join("autologin"))
}

pub fn autologin_script(ctx: &Ctx) -> Result<PathBuf> {
    Ok(autologin_dir(ctx)?.join("wordpress_autologin.php"))
}

pub fn autologin_endpoint_file(ctx: &Ctx) -> Result<PathBuf> {
    Ok(autologin_dir(ctx)?.join("wordpress-autologin-endpoint"))
}

fn find_apache_server_root(install_root: &Path) -> Option<PathBuf> {
    let candidates = [
        install_root.to_path_buf(),
        install_root.join("Apache24"),
    ];
    for c in candidates {
        if c.join("modules").is_dir() && c.join("bin").is_dir() {
            return Some(c);
        }
    }
    if let Ok(entries) = std::fs::read_dir(install_root) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() && p.join("modules").is_dir() && p.join("bin").is_dir() {
                return Some(p);
            }
        }
    }
    None
}

fn is_phpmyadmin_docroot(dir: &Path) -> bool {
    dir.join("index.php").is_file() && dir.join("config.sample.inc.php").is_file()
}

pub async fn ensure_phpmyadmin_config(docroot: &Path, mariadb_port: u16) -> Result<()> {
    if !is_phpmyadmin_docroot(docroot) {
        tracing::debug!(
            path = %docroot.display(),
            "not a phpMyAdmin install — no config written"
        );
        return Ok(());
    }

    let config = docroot.join("config.inc.php");
    if let Ok(existing) = tokio::fs::read_to_string(&config).await {
        if !existing.contains(phpmyadmin_conf::MANAGED_MARKER) {
            tracing::debug!(
                path = %config.display(),
                "phpMyAdmin config was edited by hand — leaving it alone"
            );
            return Ok(());
        }
        let secret = managed_blowfish_secret(&existing).unwrap_or_else(fresh_blowfish_secret);
        let body = phpmyadmin_conf::config_inc_php(
            phpmyadmin_conf::DEFAULT_MYSQL_HOST,
            phpmyadmin_conf::DEFAULT_MYSQL_PORT,
            mariadb_port,
            &secret,
        );
        if existing == body {
            return Ok(());
        }
        tokio::fs::write(&config, body).await?;
        tracing::info!("phpMyAdmin config refreshed at {}", config.display());
        return Ok(());
    }

    let body = phpmyadmin_conf::config_inc_php(
        phpmyadmin_conf::DEFAULT_MYSQL_HOST,
        phpmyadmin_conf::DEFAULT_MYSQL_PORT,
        mariadb_port,
        &fresh_blowfish_secret(),
    );
    tokio::fs::write(&config, body).await?;
    tracing::info!("phpMyAdmin config written at {}", config.display());
    Ok(())
}

fn fresh_blowfish_secret() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

fn managed_blowfish_secret(existing: &str) -> Option<String> {
    let start = existing.find("$cfg['blowfish_secret'] = '")? + "$cfg['blowfish_secret'] = '".len();
    let rest = existing.get(start..)?;
    let secret = rest.get(..rest.find('\'')?)?;
    (secret.len() == phpmyadmin_conf::BLOWFISH_SECRET_BYTES
        && secret.bytes().all(|b| b.is_ascii_hexdigit()))
    .then(|| secret.to_owned())
}

pub fn find_phpmyadmin_docroot(install_root: &Path) -> Option<PathBuf> {
    if is_phpmyadmin_docroot(install_root) {
        return Some(install_root.to_path_buf());
    }
    if let Ok(entries) = std::fs::read_dir(install_root) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() && is_phpmyadmin_docroot(&p) {
                return Some(p);
            }
        }
    }
    None
}

const APACHE_MODULES: &[(&str, &str)] = &[
    ("authn_core_module", "mod_authn_core.so"),
    ("authz_core_module", "mod_authz_core.so"),
    ("authz_host_module", "mod_authz_host.so"),
    ("access_compat_module", "mod_access_compat.so"),
    ("dir_module", "mod_dir.so"),
    ("mime_module", "mod_mime.so"),
    ("log_config_module", "mod_log_config.so"),
    ("unixd_module", "mod_unixd.so"),
    ("mpm_winnt_module", "mod_mpm_winnt.so"),
    ("mpm_prefork_module", "mod_mpm_prefork.so"),
    ("rewrite_module", "mod_rewrite.so"),
    ("headers_module", "mod_headers.so"),
    ("env_module", "mod_env.so"),
    ("alias_module", "mod_alias.so"),
    ("vhost_alias_module", "mod_vhost_alias.so"),
    ("proxy_module", "mod_proxy.so"),
    ("proxy_fcgi_module", "mod_proxy_fcgi.so"),
    ("setenvif_module", "mod_setenvif.so"),
    ("ssl_module", "mod_ssl.so"),
    ("socache_shmcb_module", "mod_socache_shmcb.so"),
];

fn build_load_module_block(server_root: &Path) -> String {
    let modules_dir = server_root.join("modules");
    let present: Vec<(&str, &str)> = APACHE_MODULES
        .iter()
        .filter(|(_, file)| {
            let found = modules_dir.join(file).exists();
            if !found {
                tracing::debug!("Apache module {file} not present — skipping");
            }
            found
        })
        .copied()
        .collect();
    apache_conf::load_module_block(&present)
}

fn php_fcgi_handler_block() -> String {
    apache_conf::php_fcgi_handler_block(cfg!(target_os = "windows"))
}

fn phpmyadmin_alias_block(docroot: &Path) -> String {
    apache_conf::phpmyadmin_alias_block(docroot)
}

pub async fn ensure_config_files(
    ctx: &Ctx,
    install_root: &Path,
    phpmyadmin_root: Option<&Path>,
    default_tls: Option<(&str, &str)>,
) -> Result<()> {
    let cfg_root = config_root(ctx)?;
    let vhosts = vhosts_dir(ctx)?;
    let logs = logs_dir(ctx)?;
    tokio::fs::create_dir_all(&vhosts).await?;
    tokio::fs::create_dir_all(&logs).await?;

    let server_root = find_apache_server_root(install_root).ok_or_else(|| {
        anyhow::anyhow!(
            "Could not locate Apache modules/ directory under {}",
            install_root.display()
        )
    })?;

    let server_root_str = server_root.display().to_string().replace('\\', "/");
    let cfg_root_str = cfg_root.display().to_string().replace('\\', "/");
    let logs_str = logs.display().to_string().replace('\\', "/");
    let vhosts_str = vhosts.display().to_string().replace('\\', "/");
    let phpmyadmin_block = phpmyadmin_root
        .filter(|root| {
            let installed = is_phpmyadmin_docroot(root);
            if !installed {
                tracing::warn!(
                    path = %root.display(),
                    "phpMyAdmin docroot missing or incomplete — /phpmyadmin alias not emitted"
                );
            }
            installed
        })
        .map(phpmyadmin_alias_block)
        .unwrap_or_default();

    let load_modules = build_load_module_block(&server_root);
    let php_fcgi = php_fcgi_handler_block();
    let root_directory = apache_conf::ROOT_DIRECTORY_BLOCK;
    let default_docroot_str = format!("{cfg_root_str}/default");
    let placeholder_ssl = default_tls
        .map(|(cert, key)| {
            apache_conf::placeholder_ssl_vhost(
                &default_docroot_str,
                &cert.replace('\\', "/"),
                &key.replace('\\', "/"),
            )
        })
        .unwrap_or_default();
    let ssl_block = if server_root.join("modules/mod_ssl.so").exists() {
        r#"
# Required on Windows when mod_ssl is loaded (no /dev/random).
<IfModule ssl_module>
SSLRandomSeed startup builtin
SSLRandomSeed connect builtin
</IfModule>
"#
    } else {
        ""
    };

    let conf = format!(
        r#"# Kaarrot-managed httpd.conf — do not edit by hand.
ServerRoot "{server_root_str}"
# Bind to loopback only — Kaarrot is a local dev tool, never expose to the LAN.
Listen 127.0.0.1:80
Listen 127.0.0.1:443
ServerName localhost:80

# Required modules (only those present under ServerRoot/modules/ are loaded)
{load_modules}
{ssl_block}
# Global log + pid locations under our config root.
ErrorLog "{logs_str}/error.log"
PidFile  "{cfg_root_str}/httpd.pid"
LogFormat "%h %l %u %t \"%r\" %>s %b" common

# Default content type / index files.
DirectoryIndex index.php index.html
TypesConfig "{server_root_str}/conf/mime.types"

{root_directory}
{php_fcgi}
# A safe default catch-all vhost so Apache starts even with zero projects.
<VirtualHost *:80>
    ServerName localhost
    DocumentRoot "{default_docroot_str}"
    <Directory "{default_docroot_str}">
        Options Indexes FollowSymLinks
        AllowOverride None
        Require all granted
    </Directory>
{phpmyadmin_block}
</VirtualHost>

{placeholder_ssl}
# Per-project vhosts (IncludeOptional: safe when zero projects exist).
IncludeOptional "{vhosts_str}/*.conf"
"#
    );

    tokio::fs::write(default_config_path(ctx)?, &conf).await?;
    let effective = match tokio::fs::read_to_string(user_config_path(ctx)?).await {
        Ok(user) if !user.trim().is_empty() => user,
        _ => conf,
    };
    tokio::fs::write(main_config_path(ctx)?, &effective).await?;

    let default_docroot = cfg_root.join("default");
    tokio::fs::create_dir_all(&default_docroot).await?;
    let index = default_docroot.join("index.html");
    if !index.exists() {
        tokio::fs::write(
            &index,
            "<!doctype html><title>Kaarrot</title><h1>Apache is running.</h1>\
             <p>Create a project from Kaarrot to add a pretty URL.</p>",
        )
        .await?;
    }

    tracing::info!("Apache config ready at {}", main_config_path(ctx)?.display());
    Ok(())
}

pub async fn test_config(httpd: &Path, config_path: &Path) -> Result<()> {
    let httpd = httpd.to_path_buf();
    let config_path = config_path.to_path_buf();
    let output = tokio::task::spawn_blocking(move || {
        std::process::Command::new(&httpd)
            .arg("-t")
            .arg("-f")
            .arg(&config_path)
            .output()
    })
    .await
    .map_err(|e| anyhow::anyhow!("Config test task failed: {e}"))??;

    if output.status.success() {
        return Ok(());
    }

    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let detail = if !stderr.trim().is_empty() {
        stderr.trim().to_string()
    } else {
        stdout.trim().to_string()
    };
    Err(anyhow::anyhow!(
        "Apache configuration test failed: {detail}"
    ))
}

pub async fn error_log_tail(ctx: &Ctx, max_lines: usize) -> Option<String> {
    let path = logs_dir(ctx).ok()?.join("error.log");
    let content = tokio::fs::read_to_string(&path).await.ok()?;
    let lines: Vec<&str> = content.lines().collect();
    if lines.is_empty() {
        return None;
    }
    let start = lines.len().saturating_sub(max_lines);
    Some(lines.get(start..)?.join("\n"))
}

fn vhost_php_handler(php_port: u16) -> String {
    apache_conf::vhost_php_handler(php_port)
}

pub async fn write_vhost(
    ctx: &Ctx,
    domain: &str,
    aliases: &[String],
    root_path: &Path,
    ssl: Option<(&str, &str)>,
    php_port: u16,
) -> Result<()> {
    let vhosts = vhosts_dir(ctx)?;
    let logs = logs_dir(ctx)?;
    tokio::fs::create_dir_all(&vhosts).await?;

    let doc_root = root_path.display().to_string().replace('\\', "/");
    let logs_str = logs.display().to_string().replace('\\', "/");
    let php_handler = vhost_php_handler(php_port);
    let alias_line = apache_conf::server_alias_block(aliases);
    let autologin =
        apache_conf::wordpress_autologin_block(domain, &doc_root, &autologin_script(ctx)?);
    let nolog = apache_conf::NOLOG_VAR;
    let dotfiles = apache_conf::DOTFILE_DENY_BLOCK;

    let mut body = format!(
        r#"# Kaarrot-managed vhost for {domain} (PHP on 127.0.0.1:{php_port})
<VirtualHost *:80>
    ServerName {domain}
{alias_line}    DocumentRoot "{doc_root}"
    <Directory "{doc_root}">
        Options Indexes FollowSymLinks
        AllowOverride All
        Require all granted
    </Directory>
{dotfiles}{php_handler}{autologin}    ErrorLog "{logs_str}/{domain}-error.log"
    CustomLog "{logs_str}/{domain}-access.log" common env=!{nolog}
</VirtualHost>
"#
    );

    if let Some((cert, key)) = ssl {
        let cert_str = cert.replace('\\', "/");
        let key_str = key.replace('\\', "/");
        body.push_str(&format!(
            r#"
<VirtualHost *:443>
    ServerName {domain}
{alias_line}    DocumentRoot "{doc_root}"
    SSLEngine on
    SSLCertificateFile "{cert_str}"
    SSLCertificateKeyFile "{key_str}"
    <Directory "{doc_root}">
        Options Indexes FollowSymLinks
        AllowOverride All
        Require all granted
    </Directory>
{dotfiles}{php_handler}{autologin}    ErrorLog "{logs_str}/{domain}-ssl-error.log"
    CustomLog "{logs_str}/{domain}-ssl-access.log" common env=!{nolog}
</VirtualHost>
"#
        ));
    }

    tokio::fs::write(vhosts.join(format!("{domain}.conf")), body).await?;
    Ok(())
}

pub async fn remove_vhost(ctx: &Ctx, domain: &str) -> Result<()> {
    let file = vhosts_dir(ctx)?.join(format!("{domain}.conf"));
    if file.exists() {
        tokio::fs::remove_file(&file).await?;
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn fixture() -> (tempfile::TempDir, Ctx, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let install = tmp.path().join("apache-install");
        std::fs::create_dir_all(install.join("modules")).unwrap();
        std::fs::create_dir_all(install.join("bin")).unwrap();
        std::fs::write(install.join("modules").join("mod_ssl.so"), b"").unwrap();
        std::fs::create_dir_all(&data).unwrap();
        let ctx = Ctx::with_dirs(data, None, std::sync::Arc::new(kaarrot_platform::ctx::NullSink));
        (tmp, ctx, install)
    }

    async fn render(ctx: &Ctx, install: &Path, tls: Option<(&str, &str)>) -> String {
        ensure_config_files(ctx, install, None, tls).await.unwrap();
        std::fs::read_to_string(main_config_path(ctx).unwrap()).unwrap()
    }

    #[tokio::test]
    async fn the_main_config_closes_every_path_outside_a_document_root() {
        let (_tmp, ctx, install) = fixture();
        let conf = render(&ctx, &install, None).await;
        let root = conf.find("<Directory />").expect("no <Directory /> block");
        let end = root + conf[root..].find("</Directory>").unwrap();
        let block = &conf[root..end];
        assert!(block.contains("AllowOverride None"), "{block}");
        assert!(block.contains("Require all denied"), "{block}");
        let first_vhost = conf.find("<VirtualHost").unwrap();
        assert!(root < first_vhost, "the root block must come before any vhost:\n{conf}");
        assert!(conf.contains("AllowOverride None\n        Require all granted"), "{conf}");
    }

    #[tokio::test]
    async fn the_placeholder_ssl_vhost_comes_before_every_site() {
        let (_tmp, ctx, install) = fixture();
        let conf = render(
            &ctx,
            &install,
            Some((r"C:\k\certs\localhost\cert.pem", r"C:\k\certs\localhost\key.pem")),
        )
        .await;
        let ssl = conf.find("<VirtualHost *:443>").expect("no *:443 placeholder");
        let include = conf.find("IncludeOptional").unwrap();
        assert!(ssl < include, "the placeholder must precede the site includes:\n{conf}");
        let block = &conf[ssl..];
        assert!(block.contains("ServerName localhost"), "{block}");
        assert!(block.contains(r#"SSLCertificateFile "C:/k/certs/localhost/cert.pem""#), "{block}");
        assert!(block.contains(r#"SSLCertificateKeyFile "C:/k/certs/localhost/key.pem""#), "{block}");
        let default_docroot = format!(
            "{}/default",
            config_root(&ctx).unwrap().display().to_string().replace('\\', "/")
        );
        assert_eq!(conf.matches(&format!(r#"DocumentRoot "{default_docroot}""#)).count(), 2, "{conf}");
    }

    #[tokio::test]
    async fn no_certificate_means_no_ssl_placeholder() {
        let (_tmp, ctx, install) = fixture();
        let conf = render(&ctx, &install, None).await;
        assert!(!conf.contains("<VirtualHost *:443>"), "{conf}");
        assert!(conf.contains("<VirtualHost *:80>"), "{conf}");
    }
}
