use std::ffi::OsString;
use std::path::Path;

use crate::origin::OriginTarget;

fn origincert_tunnel_prefix(origincert: &Path) -> Vec<OsString> {
    vec![
        "--origincert".into(),
        origincert.as_os_str().to_os_string(),
        "tunnel".into(),
    ]
}

#[must_use]
pub fn quick_tunnel_args(origin: &OriginTarget) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec![
        "tunnel".into(),
        "--no-autoupdate".into(),
        "--url".into(),
        origin.url().into(),
        "--http-host-header".into(),
        origin.host_header.clone().into(),
    ];
    push_origin_tls(&mut args, origin);
    args.push("--loglevel".into());
    args.push("info".into());
    args
}

#[must_use]
pub fn ngrok_args(origin: &OriginTarget, config: &Path) -> Vec<OsString> {
    let mut config_arg = OsString::from("--config=");
    config_arg.push(config.as_os_str());
    vec![
        "http".into(),
        origin.url().into(),
        format!("--host-header={}", origin.host_header).into(),
        "--log=stdout".into(),
        "--log-format=logfmt".into(),
        config_arg,
    ]
}

#[must_use]
pub fn ngrok_config(authtoken: &str) -> String {
    format!(
        "version: \"3\"\nagent:\n  authtoken: {}\n  update_check: false\n  web_addr: false\n",
        authtoken.trim()
    )
}

#[must_use]
pub fn named_run_args(config_path: &Path, origincert: &Path) -> Vec<OsString> {
    vec![
        "--no-autoupdate".into(),
        "--origincert".into(),
        origincert.as_os_str().to_os_string(),
        "--config".into(),
        config_path.as_os_str().to_os_string(),
        "tunnel".into(),
        "run".into(),
    ]
}

#[must_use]
pub fn login_args(origincert: &Path) -> Vec<OsString> {
    let mut args = origincert_tunnel_prefix(origincert);
    args.push("login".into());
    args
}

#[must_use]
pub fn create_args(name: &str, origincert: &Path, credentials_file: &Path) -> Vec<OsString> {
    let mut args = origincert_tunnel_prefix(origincert);
    args.extend([
        "create".into(),
        "--credentials-file".into(),
        credentials_file.as_os_str().to_os_string(),
        name.into(),
    ]);
    args
}

#[must_use]
pub fn route_dns_args(tunnel: &str, hostname: &str, origincert: &Path) -> Vec<OsString> {
    let mut args = origincert_tunnel_prefix(origincert);
    args.extend([
        "route".into(),
        "dns".into(),
        "--overwrite-dns".into(),
        tunnel.into(),
        hostname.into(),
    ]);
    args
}

#[must_use]
pub fn cleanup_args(tunnel: &str, origincert: &Path) -> Vec<OsString> {
    let mut args = origincert_tunnel_prefix(origincert);
    args.extend(["cleanup".into(), tunnel.into()]);
    args
}

#[must_use]
pub fn delete_args(tunnel: &str, origincert: &Path) -> Vec<OsString> {
    let mut args = origincert_tunnel_prefix(origincert);
    args.extend(["delete".into(), tunnel.into()]);
    args
}

#[must_use]
pub fn list_args(origincert: &Path) -> Vec<OsString> {
    let mut args = origincert_tunnel_prefix(origincert);
    args.extend(["list".into(), "--output".into(), "json".into()]);
    args
}

fn push_origin_tls(args: &mut Vec<OsString>, origin: &OriginTarget) {
    if let Some(sni) = origin.origin_server_name.as_ref() {
        args.push("--origin-server-name".into());
        args.push(sni.clone().into());
    }
    if origin.no_tls_verify {
        args.push("--no-tls-verify".into());
    }
}

#[cfg(test)]
#[allow(clippy::indexing_slicing)]
mod tests {
    use super::*;
    use crate::origin::OriginTarget;

    fn strings(args: &[OsString]) -> Vec<String> {
        args.iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn quick_secure_includes_host_rewrite_and_tls_flags() {
        let origin = OriginTarget::for_site("app.test", true, 8080, 8443);
        let args = strings(&quick_tunnel_args(&origin));
        assert_eq!(args[0], "tunnel");
        assert!(args.iter().any(|a| a == "--no-autoupdate"));
        assert!(args.iter().any(|a| a == "--url"));
        assert!(args.contains(&"https://127.0.0.1:8443".to_string()));
        assert!(args.iter().any(|a| a == "--http-host-header"));
        assert!(args.contains(&"app.test".to_string()));
        assert!(args.iter().any(|a| a == "--origin-server-name"));
        assert!(args.iter().any(|a| a == "--no-tls-verify"));
    }

    #[test]
    fn quick_non_secure_omits_tls_flags() {
        let origin = OriginTarget::for_site("blog.test", false, 8080, 8443);
        let args = strings(&quick_tunnel_args(&origin));
        assert!(args.contains(&"http://127.0.0.1:8080".to_string()));
        assert!(args.iter().any(|a| a == "--no-autoupdate"));
        assert!(!args.iter().any(|a| a == "--origin-server-name"));
        assert!(!args.iter().any(|a| a == "--no-tls-verify"));
        assert!(args.iter().any(|a| a == "--http-host-header"));
    }

    #[test]
    fn ngrok_rewrites_the_host_and_keeps_the_token_off_the_command_line() {
        let origin = OriginTarget::for_site("shop.test", false, 80, 443);
        let args = strings(&ngrok_args(&origin, Path::new("/t/ngrok.yml")));
        assert_eq!(
            args,
            vec![
                "http",
                "http://127.0.0.1:80",
                "--host-header=shop.test",
                "--log=stdout",
                "--log-format=logfmt",
                "--config=/t/ngrok.yml",
            ]
        );
        let cfg = ngrok_config(" tok_123 \n");
        assert!(cfg.contains("authtoken: tok_123\n"), "{cfg}");
        assert!(cfg.starts_with("version: \"3\""), "{cfg}");
    }

    #[test]
    fn named_run_passes_config_and_cert_then_subcommand() {
        let args = strings(&named_run_args(
            Path::new("/t/app.yml"),
            Path::new("/t/cert.pem"),
        ));
        assert_eq!(
            args,
            vec![
                "--no-autoupdate",
                "--origincert",
                "/t/cert.pem",
                "--config",
                "/t/app.yml",
                "tunnel",
                "run",
            ]
        );
    }

    #[test]
    fn login_pins_origincert() {
        let args = strings(&login_args(Path::new("/t/cert.pem")));
        assert_eq!(args, vec!["--origincert", "/t/cert.pem", "tunnel", "login"]);
    }

    #[test]
    fn create_passes_credentials_file_and_name_last() {
        let args = strings(&create_args(
            "mysite",
            Path::new("/t/cert.pem"),
            Path::new("/t/creds/uuid.json"),
        ));
        assert_eq!(args[2], "tunnel");
        assert_eq!(args[3], "create");
        assert!(args.iter().any(|a| a == "--credentials-file"));
        assert_eq!(args.last().map(String::as_str), Some("mysite"));
    }

    #[test]
    fn route_dns_orders_tunnel_then_hostname() {
        let args = strings(&route_dns_args(
            "mysite",
            "app.example.com",
            Path::new("/t/cert.pem"),
        ));
        assert_eq!(
            args,
            vec![
                "--origincert",
                "/t/cert.pem",
                "tunnel",
                "route",
                "dns",
                "--overwrite-dns",
                "mysite",
                "app.example.com",
            ]
        );
    }

    #[test]
    fn list_requests_json_output() {
        let args = strings(&list_args(Path::new("/t/cert.pem")));
        assert!(args.iter().any(|a| a == "--output"));
        assert!(args.iter().any(|a| a == "json"));
    }

    #[test]
    fn cleanup_then_delete_target_the_named_tunnel() {
        let cert = Path::new("/t/cert.pem");
        assert_eq!(
            strings(&cleanup_args("mysite", cert)),
            vec!["--origincert", "/t/cert.pem", "tunnel", "cleanup", "mysite"]
        );
        assert_eq!(
            strings(&delete_args("mysite", cert)),
            vec!["--origincert", "/t/cert.pem", "tunnel", "delete", "mysite"]
        );
    }
}
