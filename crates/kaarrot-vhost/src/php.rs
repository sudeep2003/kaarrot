use std::path::{Path, PathBuf};

use anyhow::{anyhow, Result};

use kaarrot_platform::ctx::Ctx;

pub fn config_root(ctx: &Ctx) -> Result<PathBuf> {
    Ok(ctx.app_data_dir()?.join("php"))
}

pub fn ini_path(ctx: &Ctx) -> Result<PathBuf> {
    Ok(config_root(ctx)?.join("php.ini"))
}

pub fn overrides_ini_path(ctx: &Ctx) -> Result<PathBuf> {
    Ok(conf_d_dir(ctx)?.join("zz-overrides.ini"))
}

fn legacy_user_ini_path(ctx: &Ctx) -> Result<PathBuf> {
    Ok(config_root(ctx)?.join("php-user.ini"))
}

fn managed_directive(name: &str) -> Option<&'static str> {
    let is = |d: &str| name.eq_ignore_ascii_case(d);
    if is("extension_dir") {
        Some("Kaarrot sets it for each PHP version, and one value can't point at every version's own extensions")
    } else if is("cgi.force_redirect") || is("cgi.fix_pathinfo") {
        Some("the web server needs Kaarrot's value to hand requests to PHP")
    } else if is("SMTP") || is("smtp_port") {
        Some("Kaarrot sends PHP's mail to its local mail capture")
    } else if is("openssl.cafile") || is("curl.cainfo") {
        Some("Kaarrot points it at its certificate bundle so HTTPS to your local sites is trusted")
    } else if is("auto_prepend_file") {
        Some("Kaarrot's request capture (the Dumps screen) uses it")
    } else {
        None
    }
}

fn ini_value(raw: &str) -> &str {
    let raw = raw.trim();
    match raw.strip_prefix('"') {
        Some(rest) => rest.split('"').next().unwrap_or(rest),
        None => raw.split(';').next().unwrap_or(raw).trim(),
    }
}

pub fn check_overrides(text: &str) -> std::result::Result<(), String> {
    for (i, raw) in text.lines().enumerate() {
        let n = i + 1;
        let line = raw.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') || line.starts_with('[') {
            continue;
        }
        let Some((name, value)) = line.split_once('=') else {
            return Err(format!(
                "Line {n}: `{line}` has no `=`, so PHP would skip it. Write it as `name = value`."
            ));
        };
        let name = name.trim();
        if kaarrot_core::domain::php_directives::validate_name(name).is_err() {
            return Err(format!("Line {n}: `{name}` isn't a PHP setting name."));
        }
        if let Some(why) = managed_directive(name) {
            return Err(format!("Line {n}: `{name}` can't be overridden, because {why}."));
        }
        let is_extension =
            name.eq_ignore_ascii_case("extension") || name.eq_ignore_ascii_case("zend_extension");
        if is_extension && ini_value(value).contains(['/', '\\', ':']) {
            return Err(format!(
                "Line {n}: give `{name}` a bare name (for example `extension=intl`) so each PHP \
                 version loads its own copy — a path only fits one version."
            ));
        }
    }
    Ok(())
}

pub async fn check_overrides_with_php(
    ctx: &Ctx,
    php_exe: &Path,
    text: &str,
) -> std::result::Result<(), String> {
    const PARSE: &str = "$r = @parse_ini_file($argv[1], true, INI_SCANNER_NORMAL); \
        if ($r === false) { $e = error_get_last(); echo $e === null ? 'unreadable' : $e['message']; exit(3); }";

    let dir = config_root(ctx).map_err(|e| e.to_string())?;
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| format!("could not create {}: {e}", dir.display()))?;
    let seq = CHECK_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let draft = dir.join(format!("overrides-check.{}.{seq}.tmp", std::process::id()));
    tokio::fs::write(&draft, text)
        .await
        .map_err(|e| format!("could not write {}: {e}", draft.display()))?;

    let mut cmd = tokio::process::Command::new(php_exe);
    cmd.arg("-n").arg("-r").arg(PARSE).arg(&draft);
    #[cfg(target_os = "windows")]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = cmd.output().await;
    let _ = tokio::fs::remove_file(&draft).await;
    let out = out.map_err(|e| format!("could not run {} to check the file: {e}", php_exe.display()))?;

    match out.status.code() {
        Some(0) => Ok(()),
        Some(3) => {
            let message = String::from_utf8_lossy(&out.stdout)
                .replace(&format!(" in {}", draft.display()), "");
            Err(format!("PHP can't read this: {}.", message.trim()))
        }
        _ => Err(format!(
            "{} exited with {} while checking the file: {}",
            php_exe.display(),
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        )),
    }
}

static CHECK_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub fn conf_d_dir(ctx: &Ctx) -> Result<PathBuf> {
    Ok(config_root(ctx)?.join("conf.d"))
}

pub fn xdebug_ini_path(ctx: &Ctx) -> Result<PathBuf> {
    Ok(conf_d_dir(ctx)?.join("xdebug.ini"))
}

pub fn ca_bundle_path(ctx: &Ctx) -> Result<PathBuf> {
    Ok(ctx.app_data_dir()?.join("cacert.pem"))
}

fn ca_bundle_block(bundle: Option<&Path>) -> String {
    let Some(safe) = bundle.and_then(kaarrot_core::domain::php_settings::sanitize_ca_bundle_path)
    else {
        return String::new();
    };
    format!(
        "\n; Local CA trust: host public roots + Kaarrot's own CA, so PHP accepts\n\
         ; certificates for local sites. Covers both TLS clients PHP ships with.\n\
         openssl.cafile = {safe}\n\
         curl.cainfo = {safe}\n"
    )
}

pub const MAIL_CAPTURE_PORT: u16 = 1025;

fn mail_block() -> String {
    format!(
        "\n; Mail: PHP's mail() goes to Kaarrot's local mail capture, so mail an\n\
         ; app sends is caught and shown in Kaarrot instead of failing.\n\
         SMTP = 127.0.0.1\n\
         smtp_port = {MAIL_CAPTURE_PORT}\n"
    )
}

pub fn fpm_dir(ctx: &Ctx, label: &str) -> Result<PathBuf> {
    Ok(config_root(ctx)?.join("fpm").join(label))
}

pub struct FpmPool<'a> {
    pub label: &'a str,
    pub port: u16,
    pub pid_file: &'a Path,
    pub error_log: &'a Path,
    pub slow_log: &'a Path,
    pub max_children: u32,
    pub start_servers: u32,
    pub max_requests: u32,
}

pub fn render_fpm_config(pool: &FpmPool<'_>) -> String {
    let max_children = pool.max_children.max(1);
    let start_servers = pool.start_servers.clamp(1, max_children);
    let min_spare = start_servers;
    let max_spare = (max_children / 2).clamp(start_servers, max_children);

    format!(
        "; Generated by Kaarrot for `{label}` — rewritten on every start, do not edit.\n\
         ; User overrides belong in php-user.ini, which survives regeneration.\n\
         \n\
         [global]\n\
         pid = {pid}\n\
         error_log = {error_log}\n\
         ; The daemon supervises this process, so it must stay in the foreground.\n\
         daemonize = no\n\
         \n\
         [kaarrot]\n\
         listen = 127.0.0.1:{port}\n\
         ; Loopback only — a dev machine must not expose PHP to the network.\n\
         listen.allowed_clients = 127.0.0.1\n\
         \n\
         pm = dynamic\n\
         pm.max_children = {max_children}\n\
         pm.start_servers = {start_servers}\n\
         pm.min_spare_servers = {min_spare}\n\
         pm.max_spare_servers = {max_spare}\n\
         ; A worker never returns memory it has grown into, so replace it.\n\
         pm.max_requests = {max_requests}\n\
         \n\
         ; Send worker stdout/stderr to the log rather than discarding it.\n\
         catch_workers_output = yes\n\
         \n\
         ; Deliberately no request_terminate_timeout: a long import or a paused\n\
         ; debugger session is normal on a dev machine, and killing it mid-write\n\
         ; is worse than letting it run. The slow log gives the diagnostic\n\
         ; without the execution.\n\
         request_slowlog_timeout = 10s\n\
         slowlog = {slow_log}\n",
        label = pool.label,
        pid = pool.pid_file.display(),
        error_log = pool.error_log.display(),
        slow_log = pool.slow_log.display(),
        port = pool.port,
        max_children = max_children,
        start_servers = start_servers,
        min_spare = min_spare,
        max_spare = max_spare,
        max_requests = pool.max_requests,
    )
}

pub async fn ensure_fpm_config(
    ctx: &Ctx,
    label: &str,
    port: u16,
    max_children: u32,
    start_servers: u32,
    max_requests: u32,
) -> Result<PathBuf> {
    let dir = fpm_dir(ctx, label)?;
    tokio::fs::create_dir_all(&dir).await?;

    let config_path = dir.join("php-fpm.conf");
    let body = render_fpm_config(&FpmPool {
        label,
        port,
        pid_file: &dir.join("php-fpm.pid"),
        error_log: &dir.join("php-fpm.log"),
        slow_log: &dir.join("php-fpm-slow.log"),
        max_children,
        start_servers,
        max_requests,
    });
    tokio::fs::write(&config_path, body).await?;
    Ok(config_path)
}

pub async fn write_xdebug_ini(ctx: &Ctx, enabled: bool) -> Result<()> {
    let dir = conf_d_dir(ctx)?;
    tokio::fs::create_dir_all(&dir).await?;
    let path = dir.join("xdebug.ini");
    if enabled {
        let body = "; Kaarrot-managed — toggle via the Debug screen / `kaarrot xdebug off`.\n\
zend_extension=xdebug\n\
xdebug.mode=develop,debug\n\
xdebug.start_with_request=yes\n\
xdebug.client_host=127.0.0.1\n\
xdebug.client_port=9003\n";
        tokio::fs::write(&path, body).await?;
    } else if path.exists() {
        tokio::fs::remove_file(&path).await?;
    }
    Ok(())
}

pub fn xdebug_is_enabled(ctx: &Ctx) -> bool {
    xdebug_ini_path(ctx).map(|p| p.exists()).unwrap_or(false)
}

pub fn find_php_root(install_root: &Path) -> Option<PathBuf> {
    if install_root.join("ext").is_dir() {
        return Some(install_root.to_path_buf());
    }
    if let Ok(entries) = std::fs::read_dir(install_root) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() && p.join("ext").is_dir() {
                return Some(p);
            }
        }
    }
    None
}

const DEV_EXTENSIONS: &[&str] = &[
    "curl",
    "fileinfo",
    "gd",
    "intl",
    "mbstring",
    "mysqli",
    "openssl",
    "pdo_mysql",
    "pdo_pgsql",
    "pdo_sqlite",
    "pgsql",
    "redis",
    "sqlite3",
    "zip",
];

pub const ZEND_EXTENSIONS: &[&str] = &["opcache", "xdebug"];

pub const REQUIRED_EXTENSIONS: &[&str] = &["mysqli"];

#[must_use]
pub fn default_extensions() -> Vec<String> {
    DEV_EXTENSIONS.iter().map(|s| (*s).to_owned()).collect()
}

pub fn extension_choices_dir(ctx: &Ctx) -> Result<PathBuf> {
    Ok(config_root(ctx)?.join("extensions"))
}

fn is_minor_label(minor: &str) -> bool {
    let mut parts = minor.split('.');
    let ok = |p: Option<&str>| p.is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    ok(parts.next()) && ok(parts.next()) && parts.next().is_none()
}

pub fn extension_choices_path(ctx: &Ctx, minor: &str) -> Result<PathBuf> {
    if !is_minor_label(minor) {
        return Err(anyhow!("`{minor}` is not a PHP version like 8.4"));
    }
    Ok(extension_choices_dir(ctx)?.join(format!("{minor}.ini")))
}

#[must_use]
pub fn minor_of_install(install_root: &Path) -> Option<String> {
    install_root.components().rev().find_map(|c| {
        let part = c.as_os_str().to_str()?;
        let minor = part.strip_prefix("php-")?;
        is_minor_label(minor).then(|| minor.to_owned())
    })
}

#[must_use]
pub fn parse_extension_choices(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| {
            let l = l.split(';').next().unwrap_or("").trim();
            let (key, value) = l.split_once('=')?;
            let key = key.trim();
            (key.eq_ignore_ascii_case("extension") || key.eq_ignore_ascii_case("zend_extension"))
                .then(|| value.trim().trim_matches('"').to_owned())
        })
        .filter(|n| !n.is_empty())
        .collect()
}

#[must_use]
pub fn render_extension_choices(minor: &str, names: &[String]) -> String {
    let mut out = format!(
        "; Kaarrot-managed — the extensions PHP {minor} loads. Switch them on the PHP screen or\n\
         ; with `kaarrot php ext on|off <name> --php {minor}`; Kaarrot writes this list into\n\
         ; PHP {minor}'s php.ini. Hand edits are overwritten by the next switch.\n"
    );
    for name in names {
        let key = if ZEND_EXTENSIONS.contains(&name.as_str()) { "zend_extension" } else { "extension" };
        out.push_str(&format!("{key}={name}\n"));
    }
    out
}

pub async fn read_extension_choices(ctx: &Ctx, minor: &str) -> Result<Option<Vec<String>>> {
    let path = extension_choices_path(ctx, minor)?;
    match tokio::fs::read_to_string(&path).await {
        Ok(text) => Ok(Some(parse_extension_choices(&text))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(anyhow!("could not read {}: {e}", path.display())),
    }
}

pub async fn write_extension_choices(ctx: &Ctx, minor: &str, names: &[String]) -> Result<()> {
    let path = extension_choices_path(ctx, minor)?;
    if let Some(dir) = path.parent() {
        tokio::fs::create_dir_all(dir).await?;
    }
    tokio::fs::write(&path, render_extension_choices(minor, names)).await?;
    Ok(())
}

pub async fn forget_extension_choices(ctx: &Ctx, minor: &str) -> Result<()> {
    let path = extension_choices_path(ctx, minor)?;
    match tokio::fs::remove_file(&path).await {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(anyhow!("could not delete {}: {e}", path.display())),
    }
}

fn extension_line(ext_dir: &Path, name: &str) -> Option<String> {
    let key = if ZEND_EXTENSIONS.contains(&name) { "zend_extension" } else { "extension" };
    if cfg!(target_os = "windows") {
        let dll = format!("php_{name}.dll");
        if ext_dir.join(&dll).exists() {
            Some(format!("{key}={dll}"))
        } else {
            tracing::debug!("PHP extension {dll} not found — skipping");
            None
        }
    } else {
        let so = format!("{name}.so");
        let path = ext_dir.join(&so);
        if path.exists() {
            let path_str = path.display().to_string().replace('\\', "/");
            Some(format!("{key}=\"{path_str}\""))
        } else {
            tracing::debug!("PHP extension {so} not found — skipping");
            None
        }
    }
}

pub async fn ensure_php_ini(ctx: &Ctx, install_root: &Path) -> Result<PathBuf> {
    let php_root = find_php_root(install_root).ok_or_else(|| {
        anyhow!(
            "Could not locate PHP root (ext/) under {}",
            install_root.display()
        )
    })?;

    let ext_dir = php_root.join("ext");
    let ext_dir_str = ext_dir.display().to_string().replace('\\', "/");

    let chosen = match minor_of_install(install_root) {
        Some(minor) => read_extension_choices(ctx, &minor).await?,
        None => None,
    };
    let mut names = chosen.unwrap_or_else(default_extensions);
    for required in REQUIRED_EXTENSIONS {
        if !names.iter().any(|n| n == required) {
            names.push((*required).to_owned());
        }
    }
    let extensions: Vec<String> = names
        .iter()
        .filter(|name| name.as_str() != "xdebug")
        .filter_map(|name| extension_line(&ext_dir, name))
        .collect();

    if !extensions.iter().any(|e| e.contains("mysqli")) {
        return Err(anyhow!(
            "php_mysqli extension not found under {} — phpMyAdmin requires mysqli",
            ext_dir.display()
        ));
    }

    let extension_lines = extensions.join("\n");

    let mail_block = mail_block();
    let cgi_block = if cfg!(target_os = "windows") {
        r#"
; Required for php-cgi FastCGI behind Apache mod_proxy_fcgi on Windows.
cgi.force_redirect = 0
cgi.fix_pathinfo = 1
"#
    } else {
        ""
    };

    let bundle = ca_bundle_path(ctx)?;
    let ca_block = if matches!(tokio::fs::try_exists(&bundle).await, Ok(true)) {
        ca_bundle_block(Some(&bundle))
    } else {
        tracing::debug!(
            path = %bundle.display(),
            "no managed CA bundle on disk — PHP keeps its built-in trust store"
        );
        String::new()
    };

    let body = format!(
        r#"; Kaarrot-managed php.ini — do not edit by hand.
; Regenerated when PHP starts. Put your own settings in the php.ini overrides
; (PHP screen → php.ini): PHP reads them after this file, so they win.
engine = On
short_open_tag = Off
display_errors = On
display_startup_errors = On
error_reporting = E_ALL
memory_limit = 256M
max_execution_time = 300
upload_max_filesize = 64M
post_max_size = 64M
date.timezone = UTC
default_charset = "UTF-8"
{mail_block}{cgi_block}{ca_block}
extension_dir = "{ext_dir_str}"
{extension_lines}
"#
    );

    let cfg = config_root(ctx)?;
    tokio::fs::create_dir_all(&cfg).await?;
    tokio::fs::create_dir_all(cfg.join("conf.d")).await?;

    let default_ini = ini_path(ctx)?;
    tokio::fs::write(&default_ini, &body).await?;

    if let Ok(legacy) = legacy_user_ini_path(ctx) {
        if matches!(tokio::fs::try_exists(&legacy).await, Ok(true)) {
            tracing::warn!(
                path = %legacy.display(),
                "this file is no longer read: move only the settings you changed into the \
                 php.ini overrides (PHP screen → php.ini), then delete it"
            );
        }
    }

    let primary_ini = php_root.join("php.ini");
    tokio::fs::write(&primary_ini, &body).await?;

    tracing::info!("PHP config written at {}", primary_ini.display());
    Ok(primary_ini)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::{ca_bundle_block, mail_block, render_fpm_config, FpmPool, MAIL_CAPTURE_PORT};
    use std::path::Path;

    fn pool(max_children: u32, start_servers: u32) -> String {
        render_fpm_config(&FpmPool {
            label: "8.3",
            port: 9083,
            pid_file: Path::new("/tmp/k/php-fpm.pid"),
            error_log: Path::new("/tmp/k/php-fpm.log"),
            slow_log: Path::new("/tmp/k/php-fpm-slow.log"),
            max_children,
            start_servers,
            max_requests: 500,
        })
    }

    fn directive<'a>(config: &'a str, key: &str) -> Option<&'a str> {
        config.lines().find_map(|line| {
            let (k, v) = line.split_once('=')?;
            (k.trim() == key).then(|| v.trim())
        })
    }

    #[test]
    fn mail_goes_to_the_local_mail_capture() {
        let block = mail_block();
        assert_eq!(directive(&block, "SMTP"), Some("127.0.0.1"));
        assert_eq!(
            directive(&block, "smtp_port"),
            Some(MAIL_CAPTURE_PORT.to_string().as_str())
        );
    }

    #[test]
    fn listens_on_the_versions_own_loopback_port() {
        let config = pool(8, 2);
        assert_eq!(directive(&config, "listen"), Some("127.0.0.1:9083"));
        assert_eq!(
            directive(&config, "listen.allowed_clients"),
            Some("127.0.0.1"),
            "a dev machine must not expose PHP to the network"
        );
    }

    #[test]
    fn stays_in_the_foreground_so_the_daemon_can_supervise_it() {
        assert_eq!(directive(&pool(8, 2), "daemonize"), Some("no"));
    }

    #[test]
    fn process_manager_bounds_are_internally_consistent() {
        for (max, start) in [(8, 2), (1, 1), (2, 5), (16, 1), (4, 4)] {
            let config = pool(max, start);
            let get = |k: &str| {
                directive(&config, k)
                    .and_then(|v| v.parse::<u32>().ok())
                    .unwrap_or_else(|| panic!("{k} missing for max={max} start={start}"))
            };
            let (children, started) = (get("pm.max_children"), get("pm.start_servers"));
            let (min_spare, max_spare) = (get("pm.min_spare_servers"), get("pm.max_spare_servers"));

            assert!(started <= children, "start_servers must fit in max_children");
            assert!(min_spare <= max_spare, "min_spare must not exceed max_spare");
            assert!(max_spare <= children, "max_spare must not exceed max_children");
            assert!(started >= 1 && children >= 1, "a pool needs at least one worker");
        }
    }

    #[test]
    fn workers_are_recycled_and_slow_requests_logged() {
        let config = pool(8, 2);
        assert_eq!(directive(&config, "pm.max_requests"), Some("500"));
        assert_eq!(directive(&config, "slowlog"), Some("/tmp/k/php-fpm-slow.log"));
        assert!(
            directive(&config, "request_terminate_timeout").is_none(),
            "a dev machine must not kill long-running requests"
        );
    }

    #[test]
    fn ca_bundle_sets_both_of_phps_tls_clients() {
        let block = ca_bundle_block(Some(Path::new(r"C:\Users\dev\AppData\Roaming\k\cacert.pem")));
        assert_eq!(
            directive(&block, "openssl.cafile"),
            Some(r"C:\Users\dev\AppData\Roaming\k\cacert.pem")
        );
        assert_eq!(
            directive(&block, "curl.cainfo"),
            Some(r"C:\Users\dev\AppData\Roaming\k\cacert.pem")
        );
    }

    #[test]
    fn a_spaced_windows_path_survives_verbatim() {
        let block = ca_bundle_block(Some(Path::new(r"C:\Program Files\Kaarrot\cacert.pem")));
        assert_eq!(
            directive(&block, "openssl.cafile"),
            Some(r"C:\Program Files\Kaarrot\cacert.pem")
        );
    }

    #[test]
    fn no_bundle_emits_nothing() {
        assert_eq!(ca_bundle_block(None), "");
    }

    #[test]
    fn an_unsafe_path_emits_nothing_rather_than_a_truncated_directive() {
        for bad in [
            "/data/k;evil/cacert.pem",
            "/data/k#evil/cacert.pem",
            "/data/k\nopenssl.cafile = /evil.pem\n/cacert.pem",
        ] {
            let block = ca_bundle_block(Some(Path::new(bad)));
            assert!(
                block.is_empty(),
                "must not emit a directive for {bad:?}, got: {block}"
            );
        }
    }

    #[test]
    fn a_unix_bundle_path_renders_too() {
        let block = ca_bundle_block(Some(Path::new("/home/dev/.local/share/kaarrot/cacert.pem")));
        assert_eq!(
            directive(&block, "curl.cainfo"),
            Some("/home/dev/.local/share/kaarrot/cacert.pem")
        );
    }

    #[test]
    fn everyday_overrides_are_accepted() {
        use super::check_overrides;
        let text = "; my settings\n\
                    \n\
                    memory_limit = 512M ; for imports\n\
                    upload_max_filesize=128M\n\
                    display_errors = Off\n\
                    error_reporting = E_ALL & ~E_DEPRECATED\n\
                    include_path = \".;C:\\php\\pear\"\n\
                    date.timezone = \"Asia/Kolkata\"\n\
                    extension = intl\n\
                    zend_extension = opcache\n\
                    xdebug.client_port = 9000\n\
                    [PATH=D:/sites/legacy]\n\
                    max_execution_time = 600\n";
        assert_eq!(check_overrides(text), Ok(()));
        assert_eq!(check_overrides(""), Ok(()));
    }

    #[test]
    fn a_line_php_would_silently_skip_is_refused_with_its_number() {
        use super::check_overrides;
        let err = check_overrides("memory_limit = 1G\nupload_max_filesize 64M\n").unwrap_err();
        assert!(err.starts_with("Line 2:"), "{err}");
        assert!(err.contains("has no `=`"), "{err}");
    }

    #[test]
    fn directives_kaarrot_depends_on_are_refused_with_the_reason() {
        use super::check_overrides;
        for (line, why) in [
            ("extension_dir = \"C:/php/8.4/ext\"", "each PHP version"),
            ("EXTENSION_DIR = ext", "each PHP version"),
            ("cgi.fix_pathinfo = 0", "hand requests to PHP"),
            ("SMTP = smtp.example.com", "mail capture"),
            ("smtp_port = 25", "mail capture"),
            ("openssl.cafile = C:/certs/ca.pem", "certificate bundle"),
            ("curl.cainfo = C:/certs/ca.pem", "certificate bundle"),
            ("auto_prepend_file = C:/x/prepend.php", "request capture"),
        ] {
            let err = check_overrides(line).unwrap_err();
            assert!(err.contains("can't be overridden"), "{line}: {err}");
            assert!(err.contains(why), "{line}: {err}");
        }
    }

    #[test]
    fn an_extension_given_as_a_path_is_refused() {
        use super::check_overrides;
        for line in [
            "extension = C:\\php\\8.4\\ext\\php_intl.dll",
            "extension=\"D:/php/ext/php_intl.dll\"",
            "zend_extension = ext/php_xdebug.dll",
        ] {
            let err = check_overrides(line).unwrap_err();
            assert!(err.contains("bare name"), "{line}: {err}");
        }
        assert_eq!(check_overrides("extension = intl ; see C:\\docs"), Ok(()));
    }

    #[test]
    fn a_malformed_name_is_refused() {
        use super::check_overrides;
        let err = check_overrides("memory limit = 1G").unwrap_err();
        assert!(err.contains("isn't a PHP setting name"), "{err}");
    }

    #[cfg(windows)]
    #[test]
    fn the_redis_client_loads_only_once_its_dll_is_in_ext() {
        use super::{extension_line, DEV_EXTENSIONS};
        assert!(DEV_EXTENSIONS.contains(&"redis"));
        let ext = tempfile::tempdir().unwrap();
        assert_eq!(extension_line(ext.path(), "redis"), None);
        std::fs::write(ext.path().join("php_redis.dll"), b"MZ").unwrap();
        assert_eq!(
            extension_line(ext.path(), "redis").as_deref(),
            Some("extension=php_redis.dll")
        );
    }

    use super::{
        ensure_php_ini, minor_of_install, parse_extension_choices, render_extension_choices,
        write_extension_choices,
    };

    fn ctx_at(dir: &Path) -> kaarrot_platform::ctx::Ctx {
        kaarrot_platform::ctx::Ctx::with_dirs(
            dir.to_path_buf(),
            None,
            std::sync::Arc::new(kaarrot_platform::ctx::NullSink),
        )
    }

    #[test]
    fn the_version_is_read_from_the_registry_layout() {
        assert_eq!(
            minor_of_install(Path::new(r"D:\k\binaries\php-8.4\8.4.26")).as_deref(),
            Some("8.4")
        );
        assert_eq!(minor_of_install(Path::new("/k/binaries/php-8.3")).as_deref(), Some("8.3"));
        assert_eq!(minor_of_install(Path::new(r"C:\php")), None);
        assert_eq!(minor_of_install(Path::new(r"C:\php-latest\x")), None);
    }

    #[test]
    fn choices_round_trip_and_zend_ones_say_so() {
        let names = vec!["intl".to_owned(), "opcache".to_owned(), "mysqli".to_owned()];
        let text = render_extension_choices("8.4", &names);
        assert!(text.contains("zend_extension=opcache"), "{text}");
        assert!(
            text.lines()
                .all(|l| l.starts_with("; ") || l.starts_with("extension=") || l.starts_with("zend_extension=")),
            "every line is a comment or a load line: {text}"
        );
        assert!(text.contains("\nextension=intl\n"), "{text}");
        assert_eq!(parse_extension_choices(&text), names);
        assert_eq!(
            parse_extension_choices("; c\nextension = \"gd\" ; on\nmemory_limit=1G\n"),
            vec!["gd".to_owned()]
        );
    }

    #[test]
    fn a_choices_path_is_only_ever_a_version_label() {
        let ctx = ctx_at(Path::new("/k"));
        assert!(super::extension_choices_path(&ctx, "8.4").is_ok());
        for bad in ["", "8", "8.4.1", "../x", "8.x", "a.b"] {
            assert!(super::extension_choices_path(&ctx, bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn intl_and_sqlite_are_on_by_default() {
        let defaults = super::default_extensions();
        for name in ["intl", "pdo_sqlite", "sqlite3", "mysqli", "pdo_mysql", "pdo_pgsql"] {
            assert!(defaults.iter().any(|d| d == name), "{name} missing from {defaults:?}");
        }
    }

    #[tokio::test]
    async fn the_generated_ini_loads_intl_and_sqlite_by_default() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let ctx = ctx_at(&data);
        let root = data.join("binaries").join("php-8.4").join("8.4.1");
        std::fs::create_dir_all(root.join("ext")).unwrap();
        for dll in ["php_mysqli.dll", "php_intl.dll", "php_pdo_sqlite.dll", "php_sqlite3.dll"] {
            std::fs::write(root.join("ext").join(dll), "x").unwrap();
        }
        let ini = std::fs::read_to_string(ensure_php_ini(&ctx, &root).await.unwrap()).unwrap();
        for dll in ["php_intl.dll", "php_pdo_sqlite.dll", "php_sqlite3.dll"] {
            assert!(ini.contains(&format!("extension={dll}")), "{dll} not loaded:
{ini}");
        }
    }

    #[tokio::test]
    async fn a_versions_php_ini_follows_its_own_choices() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let ctx = ctx_at(&data);
        let make = |minor: &str| {
            let root = data.join("binaries").join(format!("php-{minor}")).join(format!("{minor}.1"));
            std::fs::create_dir_all(root.join("ext")).unwrap();
            for dll in ["php_mysqli.dll", "php_intl.dll", "php_gd.dll", "php_opcache.dll", "php_curl.dll"] {
                std::fs::write(root.join("ext").join(dll), "x").unwrap();
            }
            root
        };
        let v84 = make("8.4");
        let v83 = make("8.3");

        write_extension_choices(&ctx, "8.4", &["intl".to_owned(), "opcache".to_owned()])
            .await
            .unwrap();
        let ini84 = std::fs::read_to_string(ensure_php_ini(&ctx, &v84).await.unwrap()).unwrap();
        assert!(ini84.contains("extension=php_intl.dll"), "{ini84}");
        assert!(ini84.contains("zend_extension=php_opcache.dll"), "{ini84}");
        assert!(ini84.contains("extension=php_mysqli.dll"), "required stays: {ini84}");
        assert!(!ini84.contains("php_gd.dll"), "a default not chosen is off: {ini84}");

        let ini83 = std::fs::read_to_string(ensure_php_ini(&ctx, &v83).await.unwrap()).unwrap();
        assert!(ini83.contains("extension=php_gd.dll"), "defaults elsewhere: {ini83}");
        assert!(!ini83.contains("php_opcache.dll"), "a non-default stays off elsewhere: {ini83}");
    }
}
