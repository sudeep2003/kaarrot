use std::path::{Path, PathBuf};

use anyhow::Result;

use kaarrot_platform::ctx::Ctx;

pub fn config_root(ctx: &Ctx) -> Result<PathBuf> {
    Ok(ctx.app_data_dir()?.join("nginx"))
}

pub fn main_config_path(ctx: &Ctx) -> Result<PathBuf> {
    Ok(config_root(ctx)?.join("nginx.conf"))
}

pub fn user_config_path(ctx: &Ctx) -> Result<PathBuf> {
    Ok(config_root(ctx)?.join("nginx-user.conf"))
}

pub fn default_config_path(ctx: &Ctx) -> Result<PathBuf> {
    Ok(config_root(ctx)?.join("nginx.default.conf"))
}

pub fn sites_dir(ctx: &Ctx) -> Result<PathBuf> {
    Ok(config_root(ctx)?.join("sites"))
}

pub fn logs_dir(ctx: &Ctx) -> Result<PathBuf> {
    Ok(config_root(ctx)?.join("logs"))
}

fn find_nginx_prefix(install_root: &Path) -> Option<PathBuf> {
    let candidates = [
        install_root.to_path_buf(),
        install_root.join("nginx"),
    ];
    for c in candidates {
        if c.join("nginx.exe").exists() || c.join("nginx").exists() {
            return Some(c);
        }
    }
    if let Ok(entries) = std::fs::read_dir(install_root) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir()
                && (p.join("nginx.exe").exists() || p.join("conf/mime.types").exists())
            {
                return Some(p);
            }
        }
    }
    None
}

pub fn nginx_prefix(install_root: &Path) -> Result<PathBuf> {
    find_nginx_prefix(install_root).ok_or_else(|| {
        anyhow::anyhow!(
            "Could not locate nginx.exe under {}",
            install_root.display()
        )
    })
}

pub async fn ensure_config_files(
    ctx: &Ctx,
    install_root: &Path,
    default_tls: Option<(&str, &str)>,
) -> Result<()> {
    let cfg_root = config_root(ctx)?;
    let sites = sites_dir(ctx)?;
    let logs = logs_dir(ctx)?;
    tokio::fs::create_dir_all(&sites).await?;
    tokio::fs::create_dir_all(&logs).await?;

    let placeholder = sites.join("_kaarrot-placeholder.conf");
    if !placeholder.exists() {
        tokio::fs::write(&placeholder, "# Kaarrot placeholder — real project blocks are added on create.\n")
            .await?;
    }

    let prefix = nginx_prefix(install_root)?;
    let prefix_str = prefix.display().to_string().replace('\\', "/");
    let cfg_root_str = cfg_root.display().to_string().replace('\\', "/");
    let logs_str = logs.display().to_string().replace('\\', "/");
    let sites_str = sites.display().to_string().replace('\\', "/");
    let mime_types = format!("{prefix_str}/conf/mime.types");
    let fastcgi_params = format!("{prefix_str}/conf/fastcgi_params");
    let placeholder_ssl = default_tls
        .map(|(cert, key)| {
            placeholder_ssl_server(&cfg_root_str, &logs_str, &cert.replace('\\', "/"), &key.replace('\\', "/"))
        })
        .unwrap_or_default();

    let conf = format!(
        r#"# Kaarrot-managed nginx.conf — do not edit by hand.
worker_processes 1;
error_log "{logs_str}/error.log";
pid "{cfg_root_str}/nginx.pid";

events {{
    worker_connections 1024;
}}

http {{
    include "{mime_types}";
    default_type application/octet-stream;
    # A domain may be 63 characters plus the suffix; the default bucket is too
    # small for that, and nginx then refuses the whole configuration.
    server_names_hash_bucket_size 128;
    sendfile on;
    keepalive_timeout 65;

    # Loopback only — Kaarrot is a local dev tool. `default_server`: a name
    # no site claims lands here, not on whichever site block comes first.
    server {{
        listen 127.0.0.1:8080 default_server;
        server_name localhost;
        root "{cfg_root_str}/default";
        index index.html;

        location / {{
            try_files $uri $uri/ =404;
        }}
    }}
{placeholder_ssl}
    include "{sites_str}/*.conf";
}}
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
            "<!doctype html><title>Kaarrot</title><h1>Nginx is running.</h1>\
             <p>Create a project from Kaarrot to add a pretty URL on port 8080.</p>",
        )
        .await?;
    }

    let _ = fastcgi_params;

    tracing::info!("Nginx config ready at {}", main_config_path(ctx)?.display());
    Ok(())
}

fn placeholder_ssl_server(cfg_root: &str, logs: &str, cert: &str, key: &str) -> String {
    format!(
        r#"
    # The default on 8443: an unknown host, or a site with HTTPS off, gets the
    # placeholder page instead of some other site.
    server {{
        listen 127.0.0.1:8443 ssl default_server;
        server_name {host};
        root "{cfg_root}/default";
        index index.html;

        ssl_certificate "{cert}";
        ssl_certificate_key "{key}";

        location / {{
            try_files $uri $uri/ =404;
        }}

        access_log "{logs}/{host}-ssl-access.log";
        error_log "{logs}/{host}-ssl-error.log";
    }}
"#,
        host = crate::PLACEHOLDER_SSL_HOST,
    )
}

fn server_names(domain: &str, aliases: &[String]) -> String {
    let mut names = vec![domain];
    names.extend(
        aliases
            .iter()
            .map(String::as_str)
            .filter(|a| !a.trim().is_empty()),
    );
    names.join(" ")
}

pub async fn write_server_block(
    ctx: &Ctx,
    install_root: &Path,
    domain: &str,
    aliases: &[String],
    root_path: &Path,
    ssl: Option<(&str, &str)>,
    php_port: u16,
) -> Result<()> {
    let sites = sites_dir(ctx)?;
    tokio::fs::create_dir_all(&sites).await?;

    let prefix = nginx_prefix(install_root)?;
    let prefix_str = prefix.display().to_string().replace('\\', "/");
    let doc_root = root_path.display().to_string().replace('\\', "/");
    let logs = logs_dir(ctx)?;
    let logs_str = logs.display().to_string().replace('\\', "/");
    let fastcgi_params = format!("{prefix_str}/conf/fastcgi_params");
    let names = server_names(domain, aliases);
    let tls = ssl.map(|(cert, key)| (cert.replace('\\', "/"), key.replace('\\', "/")));

    let mut quoted: Vec<(&str, &str)> = vec![
        ("the project folder", doc_root.as_str()),
        ("the log folder", logs_str.as_str()),
        ("the nginx install", fastcgi_params.as_str()),
    ];
    if let Some((cert, key)) = &tls {
        quoted.push(("the certificate", cert.as_str()));
        quoted.push(("the certificate key", key.as_str()));
    }
    for (what, value) in quoted {
        if let Some(c) = nginx_unquotable(value) {
            remove_server_block(ctx, domain).await?;
            anyhow::bail!(
                "Nginx can't serve {domain}: {what} `{value}` contains `{}`, which nginx reads \
                 as syntax inside a path and cannot escape. The site is still served by Apache; \
                 rename the folder to serve it on Nginx too.",
                c.escape_default()
            );
        }
    }

    let mut body = format!(
        r#"# Kaarrot-managed server block for {domain}
server {{
    listen 127.0.0.1:8080;
    server_name {names};
    root "{doc_root}";
    index index.php index.html;

    location / {{
        try_files $uri $uri/ /index.php?$query_string;
    }}

    # Dotfiles (.env, .git/, ...) are never served; /.well-known/ stays
    # reachable. Before the PHP location: nginx uses the first regex that matches.
    location ~ /\.(?!well-known(/|$)) {{
        deny all;
    }}

    location ~* \.php$ {{
        try_files $uri =404;
        fastcgi_pass 127.0.0.1:{php_port};
        fastcgi_index index.php;
        include "{fastcgi_params}";
        fastcgi_param SCRIPT_FILENAME $document_root$fastcgi_script_name;
    }}

    access_log "{logs_str}/{domain}-access.log";
    error_log "{logs_str}/{domain}-error.log";
}}
"#
    );

    if let Some((cert_str, key_str)) = &tls {
        body.push_str(&format!(
            r#"
server {{
    listen 127.0.0.1:8443 ssl;
    server_name {names};
    root "{doc_root}";
    index index.php index.html;

    ssl_certificate "{cert_str}";
    ssl_certificate_key "{key_str}";

    location / {{
        try_files $uri $uri/ /index.php?$query_string;
    }}

    # Dotfiles (.env, .git/, ...) are never served; /.well-known/ stays
    # reachable. Before the PHP location: nginx uses the first regex that matches.
    location ~ /\.(?!well-known(/|$)) {{
        deny all;
    }}

    location ~* \.php$ {{
        try_files $uri =404;
        fastcgi_pass 127.0.0.1:{php_port};
        fastcgi_index index.php;
        include "{fastcgi_params}";
        fastcgi_param SCRIPT_FILENAME $document_root$fastcgi_script_name;
    }}

    access_log "{logs_str}/{domain}-ssl-access.log";
    error_log "{logs_str}/{domain}-ssl-error.log";
}}
"#
        ));
    }

    tokio::fs::write(sites.join(format!("{domain}.conf")), body).await?;
    Ok(())
}

fn nginx_unquotable(value: &str) -> Option<char> {
    value.chars().find(|c| *c == '$' || *c == '"' || c.is_control())
}

pub async fn remove_server_block(ctx: &Ctx, domain: &str) -> Result<()> {
    let file = sites_dir(ctx)?.join(format!("{domain}.conf"));
    if file.exists() {
        tokio::fs::remove_file(&file).await?;
    }
    Ok(())
}

pub async fn test_config(nginx: &Path, prefix: &Path, config_path: &Path) -> Result<()> {
    let output = tokio::process::Command::new(nginx)
        .arg("-t")
        .arg("-p")
        .arg(prefix)
        .arg("-c")
        .arg(config_path)
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .map_err(|e| anyhow::anyhow!("Failed to run the Nginx configuration test: {e}"))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    anyhow::bail!("Nginx configuration test failed: {}", test_failure_detail(&stderr))
}

fn test_failure_detail(stderr: &str) -> String {
    let problems: Vec<&str> = stderr
        .lines()
        .map(str::trim)
        .filter(|l| ["[emerg]", "[alert]", "[crit]"].iter().any(|level| l.contains(level)))
        .map(|l| l.strip_prefix("nginx: ").unwrap_or(l))
        .collect();
    if problems.is_empty() {
        stderr.trim().to_owned()
    } else {
        problems.join("\n")
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn server_names_is_just_the_domain_without_aliases() {
        assert_eq!(server_names("shop.test", &[]), "shop.test");
    }

    #[test]
    fn server_names_lists_the_primary_first() {
        let names = server_names(
            "shop.test",
            &["www.shop.test".to_owned(), "*.shop.test".to_owned()],
        );
        assert_eq!(names, "shop.test www.shop.test *.shop.test");
    }

    #[test]
    fn server_names_drops_blank_entries() {
        let names = server_names("shop.test", &["".to_owned(), "  ".to_owned()]);
        assert_eq!(names, "shop.test");
    }

    fn fixture() -> (tempfile::TempDir, Ctx, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let install = tmp.path().join("nginx-install");
        std::fs::create_dir_all(install.join("conf")).unwrap();
        std::fs::write(install.join("nginx.exe"), b"").unwrap();
        std::fs::create_dir_all(&data).unwrap();
        let ctx = Ctx::with_dirs(data, None, std::sync::Arc::new(kaarrot_platform::ctx::NullSink));
        (tmp, ctx, install)
    }

    fn block_path(ctx: &Ctx, domain: &str) -> PathBuf {
        sites_dir(ctx).unwrap().join(format!("{domain}.conf"))
    }

    #[tokio::test]
    async fn the_placeholder_is_the_default_server_on_both_ports() {
        let (_tmp, ctx, install) = fixture();
        ensure_config_files(&ctx, &install, Some((r"C:\k\certs\localhost\cert.pem", r"C:\k\certs\localhost\key.pem")))
            .await
            .unwrap();
        let conf = std::fs::read_to_string(main_config_path(&ctx).unwrap()).unwrap();
        assert!(conf.contains("listen 127.0.0.1:8080 default_server;"), "{conf}");
        let ssl = conf.find("listen 127.0.0.1:8443 ssl default_server;").expect("no 8443 default");
        let include = conf.find("/*.conf\"").unwrap();
        assert!(ssl < include, "the placeholder must precede the site includes:\n{conf}");
        let block = &conf[ssl..];
        assert!(block.contains("server_name localhost;"), "{block}");
        assert!(block.contains(r#"ssl_certificate "C:/k/certs/localhost/cert.pem";"#), "{block}");
        assert!(block.contains(r#"ssl_certificate_key "C:/k/certs/localhost/key.pem";"#), "{block}");
        let default_root = format!("{}/default", config_root(&ctx).unwrap().display().to_string().replace('\\', "/"));
        assert_eq!(conf.matches(&format!(r#"root "{default_root}";"#)).count(), 2, "{conf}");
    }

    #[tokio::test]
    async fn no_certificate_means_no_ssl_placeholder() {
        let (_tmp, ctx, install) = fixture();
        ensure_config_files(&ctx, &install, None).await.unwrap();
        let conf = std::fs::read_to_string(main_config_path(&ctx).unwrap()).unwrap();
        assert!(!conf.contains("8443"), "{conf}");
        assert!(conf.contains("listen 127.0.0.1:8080 default_server;"), "{conf}");
    }

    fn php_locations(conf: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut rest = conf;
        while let Some(start) = rest.find("location ~") {
            let tail = &rest[start..];
            let Some(end) = tail.find("\n    }") else { break };
            let block = &tail[..end];
            if block.contains("fastcgi_pass") {
                out.push(block.to_owned());
            }
            rest = &tail[end..];
        }
        out
    }

    #[tokio::test]
    async fn php_is_only_handed_a_script_that_exists() {
        let (_tmp, ctx, install) = fixture();
        write_server_block(&ctx, &install, "shop.test", &[], Path::new("C:/dev/shop"), Some(("C:/c.pem", "C:/k.pem")), 9084)
            .await
            .unwrap();
        let conf = std::fs::read_to_string(block_path(&ctx, "shop.test")).unwrap();
        let blocks = php_locations(&conf);
        assert_eq!(blocks.len(), 2, "one PHP location per server (HTTP and HTTPS):\n{conf}");
        for block in blocks {
            assert!(block.contains("try_files $uri =404;"), "no existence check:\n{block}");
        }
    }

    #[tokio::test]
    async fn the_php_location_ignores_case() {
        let (_tmp, ctx, install) = fixture();
        write_server_block(&ctx, &install, "shop.test", &[], Path::new("C:/dev/shop"), None, 9084)
            .await
            .unwrap();
        let conf = std::fs::read_to_string(block_path(&ctx, "shop.test")).unwrap();
        let blocks = php_locations(&conf);
        assert!(!blocks.is_empty(), "{conf}");
        for block in blocks {
            assert!(block.starts_with("location ~* \\.php$"), "case-sensitive match:\n{block}");
        }
    }

    #[tokio::test]
    async fn a_path_nginx_would_read_as_a_variable_is_refused() {
        let (_tmp, ctx, install) = fixture();
        write_server_block(&ctx, &install, "shop.test", &[], Path::new("C:/dev/shop"), None, 9084)
            .await
            .unwrap();
        assert!(block_path(&ctx, "shop.test").exists());

        let err = write_server_block(&ctx, &install, "shop.test", &[], Path::new(r"C:\dev\my$proj"), None, 9084)
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains('$'), "the message must name the character: {err}");
        assert!(
            !block_path(&ctx, "shop.test").exists(),
            "the block for the old root was left serving the site"
        );
    }

    #[test]
    fn a_failed_test_reports_the_lines_that_name_the_problem() {
        let unopenable_log = "nginx: the configuration file D:\\nginx.conf syntax is ok\r\n\
             nginx: [emerg] CreateFile() \"D:/x/no-such-dir/broken.log\" failed (3: The system cannot find the path specified)\r\n\
             nginx: configuration file D:\\nginx.conf test failed\r\n";
        assert_eq!(
            test_failure_detail(unopenable_log),
            "[emerg] CreateFile() \"D:/x/no-such-dir/broken.log\" failed (3: The system cannot find the path specified)"
        );
        let missing_cert = "nginx: [emerg] cannot load certificate \"D:/x/missing.pem\": BIO_new_file() failed\r\n\
             nginx: configuration file D:\\nginx.conf test failed\r\n";
        assert_eq!(
            test_failure_detail(missing_cert),
            "[emerg] cannot load certificate \"D:/x/missing.pem\": BIO_new_file() failed"
        );
        assert_eq!(test_failure_detail("  something else went wrong  "), "something else went wrong");
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn the_config_test_runs_nginx_t_and_reports_a_rejection() {
        let tmp = tempfile::tempdir().unwrap();
        let args = tmp.path().join("args.txt");
        let fake = tmp.path().join("nginx.cmd");
        let write_fake = |exit: u8| {
            std::fs::write(
                &fake,
                format!(
                    "@echo off\r\n\
                     echo %*> \"{}\"\r\n\
                     if {exit}==1 echo nginx: [emerg] unknown directive \"bogus\" 1>&2\r\n\
                     exit /b {exit}\r\n",
                    args.display()
                ),
            )
            .unwrap();
        };
        let (prefix, config) = (tmp.path().join("prefix"), tmp.path().join("nginx.conf"));

        write_fake(0);
        test_config(&fake, &prefix, &config).await.unwrap();
        let passed = std::fs::read_to_string(&args).unwrap();
        assert_eq!(
            passed.trim().replace('"', ""),
            format!("-t -p {} -c {}", prefix.display(), config.display())
        );

        write_fake(1);
        let err = test_config(&fake, &prefix, &config).await.unwrap_err().to_string();
        assert!(err.contains("unknown directive") && err.contains("test failed"), "{err}");
    }
}
