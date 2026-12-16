#![forbid(unsafe_code)]

pub mod report;

use kaarrot_core::domain::service_directives;
use kaarrot_core::domain::PhpVersion;

pub use crate::report::{
    BrowserTrust, CaStatus, Diagnosis, DiagnosisCode, DomainShadow, FixReport, FixResult,
    MailStatus, PhpPoolStatus, PoolRunState, PortRedirectTargets, PortStatus, ServiceRunState,
    ServiceStatus, Severity, SiteCounts, StatusReport, UnboundWeb,
};

const PRIVILEGED_PORT_CEILING: u16 = 1024;

pub const DROPPED_CODES: [DiagnosisCode; 6] = [
    DiagnosisCode::DnsPortUnbound,
    DiagnosisCode::ResolverNotInstalled,
    DiagnosisCode::ResolverBackupSaved,
    DiagnosisCode::PortRedirectStale,
    DiagnosisCode::LanRedirectStale,
    DiagnosisCode::SymlinkProtectionDisabled,
];

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum FixAction {
    RestartFpm(PhpVersion),
    RebuildPhpCaBundle,
}

#[must_use]
pub fn diagnose(
    report: &StatusReport,
    path_needs_setup: Option<bool>,
    local_override_files: &[(String, String, String)],
) -> Vec<Diagnosis> {
    let mut out = Vec::new();

    out.extend(port_findings(report));
    out.extend(trust_findings(report));
    out.extend(php_state_findings(report));
    out.extend(service_findings(report));
    out.extend(service_override_findings(local_override_files));
    out.extend(php_update_findings(report));
    out.extend(no_sites_finding(report));
    out.extend(shadow_findings(report));

    if path_needs_setup == Some(true) {
        out.push(warn(
            DiagnosisCode::BinDirNotOnPath,
            "Kaarrot's bin directory isn't on your PATH",
            "A dev tool is installed, but its commands won't resolve in your shell \
             until Kaarrot's bin directory is on PATH."
                .to_owned(),
            "Add Kaarrot's bin directory to your PATH, then open a new terminal",
        ));
    }

    if !out
        .iter()
        .any(|d| matches!(d.severity, Severity::Warn | Severity::Fail))
    {
        out.push(Diagnosis {
            code: DiagnosisCode::AllGood,
            severity: Severity::Ok,
            title: "All checks passed".to_owned(),
            detail: "Daemon, ports, certificates, PHP and services look healthy.".to_owned(),
            remedy: None,
        });
    }

    out
}

fn trust_findings(report: &StatusReport) -> Vec<Diagnosis> {
    let mut out = Vec::new();
    if report.ca.trusted_system == Some(false) {
        out.push(warn(
            DiagnosisCode::CaNotTrusted,
            "Local CA not trusted",
            "HTTPS sites will show certificate warnings until the local certificate \
             authority is trusted by the operating system."
                .to_owned(),
            "kaarrot ssl trust   (or open Kaarrot ▸ SSL)",
        ));
    }
    match report.ca.browser_trust {
        Some(BrowserTrust::Untrusted) => out.push(warn(
            DiagnosisCode::CaNotTrustedByBrowsers,
            "Browsers don't trust the local CA",
            browser_untrusted_detail().to_owned(),
            "kaarrot ssl trust   (or open Kaarrot ▸ SSL)",
        )),
        Some(BrowserTrust::ToolMissing) => out.push(warn(
            DiagnosisCode::CaNotTrustedByBrowsers,
            "Can't establish browser trust (certutil missing)",
            certutil_missing_detail().to_owned(),
            "Install certutil, then trust the root certificate again from Kaarrot ▸ SSL",
        )),
        _ => {}
    }
    if report.ca.php_trusts_ca == Some(false) {
        out.push(warn(
            DiagnosisCode::PhpCaNotTrusted,
            "PHP doesn't trust the local CA",
            "PHP HTTPS calls to .test sites fail with cURL error 60 until the \
             CA bundle is rebuilt."
                .to_owned(),
            "Restart Kaarrot — the CA bundle is rebuilt at startup",
        ));
    }
    out
}

fn browser_untrusted_detail() -> &'static str {
    if cfg!(any(target_os = "macos", target_os = "windows")) {
        "Firefox keeps its own certificate store, separate from the system \
         store, so it shows HTTPS warnings on .test sites until the CA is \
         added there."
    } else {
        "Brave, Chrome and Firefox keep their own certificate store, separate \
         from the system store, so they show HTTPS warnings on .test sites \
         until the CA is added there."
    }
}

fn certutil_missing_detail() -> &'static str {
    if cfg!(target_os = "macos") {
        "Browsers won't trust the local CA until certutil is installed: \
         `brew install nss` (Homebrew) or `sudo port install nss` (MacPorts). \
         Install it, then run trust again."
    } else if cfg!(target_os = "windows") {
        "Firefox won't trust the local CA until certutil.exe is available. It \
         ships with the NSS tools; put it on your PATH, then run trust again. \
         Other browsers use the Windows certificate store and are unaffected."
    } else {
        "Browsers won't trust the local CA until certutil is installed: \
         libnss3-tools (Debian/Ubuntu), nss-tools (Fedora), nss (Arch), \
         or `brew install nss` (macOS). Install it, then run trust again."
    }
}

fn php_state_findings(report: &StatusReport) -> Vec<Diagnosis> {
    let mut out = Vec::new();
    if report.php.is_empty() {
        out.push(fail(
            DiagnosisCode::NoPhpInstalled,
            "No PHP versions installed",
            "No site can be served until a PHP version is installed.".to_owned(),
            Some("kaarrot binary available   (then: kaarrot binary install php-<version>)".to_owned()),
        ));
    } else if !report.php.iter().any(|p| p.version == report.default_php) {
        out.push(fail(
            DiagnosisCode::DefaultPhpNotInstalled,
            "Default PHP not installed",
            format!(
                "The configured default PHP {} is not installed.",
                report.default_php
            ),
            Some(format!("kaarrot binary install php-{}", report.default_php)),
        ));
    }
    for pool in &report.php {
        if pool.state == PoolRunState::Failed {
            out.push(fail(
                DiagnosisCode::FpmPoolFailed,
                "PHP worker pool is not running",
                format!(
                    "The PHP {} worker pool is not running, so .test sites will not execute PHP.",
                    pool.version
                ),
                Some("kaarrot restart apache   (PHP starts with the web server that uses it)".to_owned()),
            ));
        }
    }
    out
}

fn service_findings(report: &StatusReport) -> Vec<Diagnosis> {
    let mut out = Vec::new();
    for svc in &report.services {
        if svc.state == ServiceRunState::Failed {
            let detail = match &svc.error {
                Some(why) => format!("The {} service is not running: {why}", svc.display_name),
                None => format!("The {} service is not running.", svc.display_name),
            };
            out.push(fail(
                DiagnosisCode::ServiceFailed,
                "Service failed",
                detail,
                Some(format!("kaarrot restart {}", svc.service)),
            ));
        }
    }
    out
}

fn service_override_findings(files: &[(String, String, String)]) -> Vec<Diagnosis> {
    let mut out = Vec::new();
    for (service_id, path, content) in files {
        let Some(dialect) = service_directives::dialect_for(service_id) else {
            continue;
        };
        for issue in service_directives::scan_local(dialect, content) {
            let detail = match &issue.key {
                Some(key) => format!("{path} line {}: {key} - {}", issue.line, issue.problem),
                None => format!("{path} line {}: {}", issue.line, issue.problem),
            };
            out.push(warn(
                DiagnosisCode::ServiceOverrideInvalid,
                "Service override needs attention",
                detail,
                &format!(
                    "edit {path} (Kaarrot never rewrites it), then \
                     `kaarrot restart {service_id}`"
                ),
            ));
        }
    }
    out
}

fn php_update_findings(report: &StatusReport) -> Vec<Diagnosis> {
    let mut out = Vec::new();
    for pool in &report.php {
        if let Some(latest) = &pool.update_available {
            out.push(Diagnosis {
                code: DiagnosisCode::PhpUpdateAvailable,
                severity: Severity::Ok,
                title: "PHP update available".to_owned(),
                detail: format!("PHP {} can be updated to {latest}.", pool.version),
                remedy: Some(format!("kaarrot binary reinstall php-{}", pool.version)),
            });
        }
    }
    out
}

fn no_sites_finding(report: &StatusReport) -> Option<Diagnosis> {
    (report.sites.parked == 0 && report.sites.linked == 0).then(|| Diagnosis {
        code: DiagnosisCode::NoSites,
        severity: Severity::Ok,
        title: "No sites configured".to_owned(),
        detail: "Nothing is being served yet.".to_owned(),
        remedy: Some("kaarrot site add <name> --php <version>".to_owned()),
    })
}

#[must_use]
pub fn plan_auto_fixes(report: &StatusReport) -> Vec<FixAction> {
    let mut fixes: Vec<FixAction> = report
        .php
        .iter()
        .filter(|p| p.state == PoolRunState::Failed)
        .map(|p| FixAction::RestartFpm(p.version))
        .collect();
    if report.ca.php_trusts_ca == Some(false) {
        fixes.push(FixAction::RebuildPhpCaBundle);
    }
    fixes
}

#[must_use]
pub fn is_auto_fixable(code: DiagnosisCode) -> bool {
    matches!(
        code,
        DiagnosisCode::FpmPoolFailed | DiagnosisCode::PhpCaNotTrusted
    )
}

fn port_findings(report: &StatusReport) -> Vec<Diagnosis> {
    let mut out = Vec::new();
    let foreign_listener = report.foreign_web_listener == Some(true);
    if foreign_listener {
        out.push(warn(
            DiagnosisCode::ForeignWebListener,
            "Another process is using port 80/443",
            "A program other than Kaarrot is listening on a privileged web port (80/443). \
             Kaarrot can't serve your .test sites there until it's stopped."
                .to_owned(),
            foreign_listener_remedy(),
        ));
    }
    if let Some(unbound) = report.web_unbound {
        out.push(fail(
            DiagnosisCode::WebPortsUnbound,
            "Not serving any sites",
            format!(
                "Kaarrot couldn't bind its web ports (HTTP {}, HTTPS {}) — likely because \
                 another process holds them — so no .test sites are being served.",
                unbound.http, unbound.https
            ),
            Some(
                "Free those ports, or change Kaarrot's web ports in Settings, then restart \
                 the daemon."
                    .to_owned(),
            ),
        ));
        return out;
    }
    if privileged_fallback(report) && report.port_redirect != Some(true) && !foreign_listener {
        out.push(warn(
            DiagnosisCode::PortFallback,
            "Privileged ports not bound",
            format!(
                "HTTP {}→{}, HTTPS {}→{}: {}",
                report.http.requested,
                report.http.bound,
                report.https.requested,
                report.https.bound,
                port_fallback_cause()
            ),
            port_fallback_remedy(report.lan_enabled),
        ));
    }
    out
}

fn foreign_listener_remedy() -> &'static str {
    if cfg!(target_os = "windows") {
        "Stop whatever else is serving on port 80/443, then `kaarrot restart apache`"
    } else {
        "Stop whatever else is serving on port 80/443, then `sudo kaarrot elevate ports`"
    }
}

fn port_fallback_cause() -> &'static str {
    if cfg!(target_os = "windows") {
        "another process holds 80/443, serving on the fallback ports."
    } else {
        "80/443 need elevation, serving on the rootless ports."
    }
}

fn port_fallback_remedy(lan_enabled: bool) -> &'static str {
    if cfg!(target_os = "windows") {
        "Stop whatever else is listening on 80/443, then restart Kaarrot"
    } else if cfg!(target_os = "macos") && lan_enabled {
        "sudo kaarrot elevate ports  (then, for LAN devices: sudo kaarrot elevate lan)"
    } else {
        "sudo kaarrot elevate ports"
    }
}

fn shadow_findings(report: &StatusReport) -> Vec<Diagnosis> {
    report
        .shadows
        .iter()
        .map(|s| {
            warn(
                DiagnosisCode::DomainShadowed,
                "Domain claimed by another site",
                format!(
                    "{}'s domain is also claimed by {}, so only one of them can be served. \
                     Which one wins depends on the order the web server loads their vhosts, \
                     so it may change when Kaarrot restarts.",
                    s.site, s.shadowed_by
                ),
                "give each site its own name with `kaarrot site update <site> --name <new-name>`",
            )
        })
        .collect()
}

fn privileged_fallback(report: &StatusReport) -> bool {
    (report.http.requested < PRIVILEGED_PORT_CEILING && report.http.fell_back)
        || (report.https.requested < PRIVILEGED_PORT_CEILING && report.https.fell_back)
}

fn warn(code: DiagnosisCode, title: &str, detail: String, remedy: &str) -> Diagnosis {
    Diagnosis {
        code,
        severity: Severity::Warn,
        title: title.to_owned(),
        detail,
        remedy: Some(remedy.to_owned()),
    }
}

fn fail(code: DiagnosisCode, title: &str, detail: String, remedy: Option<String>) -> Diagnosis {
    Diagnosis {
        code,
        severity: Severity::Fail,
        title: title.to_owned(),
        detail,
        remedy,
    }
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
    use crate::report::{
        CaStatus, PhpPoolStatus, PortRedirectTargets, PortStatus, SiteCounts, StatusReport,
    };

    fn healthy() -> StatusReport {
        StatusReport {
            daemon_pid: 1,
            uptime_secs: 10,
            daemon_rss_bytes: Some(2048),
            tld: "test".into(),
            http: PortStatus {
                requested: 80,
                bound: 80,
                fell_back: false,
            },
            https: PortStatus {
                requested: 443,
                bound: 443,
                fell_back: false,
            },
            dns_addr: "127.0.0.1:1053".parse().unwrap(),
            ca: CaStatus {
                path: "/x/ca.cert.pem".into(),
                fingerprint: "ab".repeat(32),
                trusted_system: Some(true),
                php_trusts_ca: Some(true),
                browser_trust: Some(BrowserTrust::Trusted),
            },
            resolver_installed: Some(true),
            port_redirect: None,
            foreign_web_listener: None,
            resolver_backup: None,
            default_php: PhpVersion::new(8, 5),
            php: vec![PhpPoolStatus {
                version: PhpVersion::new(8, 5),
                installed_patch: Some("8.5.6".into()),
                state: PoolRunState::Running,
                pid: Some(99),
                listen: Some("127.0.0.1:9000".into()),
                rss_bytes: Some(1024),
                update_available: None,
            }],
            sites: SiteCounts {
                parked: 1,
                linked: 0,
                secured: 0,
            },
            load_avg: Some([10, 5, 1]),
            daemon_version: "2.0.1".into(),
            services: vec![],
            mail: None,
            web_unbound: None,
            dns_unbound: None,
            boot_id: None,
            shared_sites: 0,
            symlink_protection: true,
            shadows: vec![],
            mcp_enabled: false,
            lan_enabled: false,
            lan_ip: None,
            lan_setup_bound: None,
            port_redirect_targets: None,
            lan_redirect_targets: None,
        }
    }

    fn codes(ds: &[Diagnosis]) -> Vec<DiagnosisCode> {
        ds.iter().map(|d| d.code).collect()
    }

    #[test]
    fn healthy_report_is_all_good_only() {
        let ds = diagnose(&healthy(), None, &[]);
        assert_eq!(codes(&ds), vec![DiagnosisCode::AllGood]);
        assert!(plan_auto_fixes(&healthy()).is_empty());
    }

    #[test]
    fn dropped_checks_stay_dropped_even_when_their_inputs_scream() {
        let mut r = healthy();
        r.dns_unbound = Some(1053);
        r.resolver_installed = Some(false);
        r.resolver_backup = Some("/Library/…/resolver-backups/test-1.conf".into());
        r.symlink_protection = false;
        r.lan_enabled = true;
        r.http = PortStatus {
            requested: 80,
            bound: 8080,
            fell_back: true,
        };
        r.https = PortStatus {
            requested: 443,
            bound: 8443,
            fell_back: true,
        };
        r.port_redirect_targets = Some(PortRedirectTargets {
            http: 9090,
            https: 9443,
        });
        r.lan_redirect_targets = Some(PortRedirectTargets {
            http: 80,
            https: 443,
        });

        let cs = codes(&diagnose(&r, None, &[]));
        for dropped in DROPPED_CODES {
            assert!(
                !cs.contains(&dropped),
                "{dropped:?} was dropped but still fired: {cs:?}"
            );
        }
        assert!(cs.contains(&DiagnosisCode::PortFallback));
    }

    #[test]
    fn no_remedy_names_a_command_this_cli_does_not_have() {
        let mut r = healthy();
        r.ca.trusted_system = Some(false);
        r.ca.php_trusts_ca = Some(false);
        r.ca.browser_trust = Some(BrowserTrust::Untrusted);
        r.php[0].state = PoolRunState::Failed;
        r.php[0].update_available = Some("8.5.7".into());
        r.sites = SiteCounts::default();
        r.shadows = vec![report::DomainShadow {
            site: "blog".into(),
            shadowed_by: "shop".into(),
        }];
        r.services = vec![failed_service("mysql", "MySQL")];
        r.foreign_web_listener = Some(true);

        let mut all: Vec<Diagnosis> = diagnose(&r, Some(true), &[]);
        let mut empty = healthy();
        empty.php.clear();
        all.extend(diagnose(&empty, None, &[]));
        let mut wrong_default = healthy();
        wrong_default.php[0].version = PhpVersion::new(8, 4);
        all.extend(diagnose(&wrong_default, None, &[]));

        const ABSENT: [&str; 8] = [
            "kaarrot elevate",
            "kaarrot park",
            "kaarrot link",
            "kaarrot use ",
            "kaarrot install php",
            "kaarrot update php",
            "kaarrot service restart",
            "kaarrot path install",
        ];
        for d in &all {
            let Some(remedy) = d.remedy.as_deref() else {
                continue;
            };
            for bad in ABSENT {
                assert!(
                    !remedy.contains(bad),
                    "{:?} remedy names a nonexistent command: {remedy}",
                    d.code
                );
            }
        }
        assert!(all.len() > 8, "the sweep must actually cover findings");
    }

    fn failed_service(id: &str, display: &str) -> ServiceStatus {
        ServiceStatus {
            service: id.to_owned(),
            display_name: display.to_owned(),
            installed_versions: vec![],
            selected_version: None,
            state: ServiceRunState::Failed,
            pid: None,
            listen: None,
            port: 3306,
            enabled: false,
            supports_databases: true,
            type_id: id.to_owned(),
            site: None,
            error: Some("port 3306 is held by another process".into()),
            supports_overrides: false,
        }
    }

    #[test]
    fn a_failed_service_carries_its_error_and_a_real_restart_command() {
        let mut r = healthy();
        r.services = vec![failed_service("mysql", "MySQL")];
        let d = diagnose(&r, None, &[])
            .into_iter()
            .find(|d| d.code == DiagnosisCode::ServiceFailed)
            .expect("failed service warns");
        assert_eq!(d.severity, Severity::Fail);
        assert!(d.detail.contains("held by another process"), "{}", d.detail);
        assert_eq!(d.remedy.as_deref(), Some("kaarrot restart mysql"));
    }

    fn local_file(service_id: &str, content: &str) -> (String, String, String) {
        (
            service_id.to_owned(),
            format!("/s/services/{service_id}/conf.d/50-local.cnf"),
            content.to_owned(),
        )
    }

    fn override_findings(files: &[(String, String, String)]) -> Vec<Diagnosis> {
        diagnose(&healthy(), None, files)
            .into_iter()
            .filter(|d| d.code == DiagnosisCode::ServiceOverrideInvalid)
            .collect()
    }

    #[test]
    fn a_clean_local_override_file_produces_no_finding() {
        assert!(override_findings(&[]).is_empty());
        assert!(override_findings(&[local_file(
            "mysql",
            "# my notes\n[mysqld]\nmax_connections = 500\n\nsql_mode = STRICT_ALL_TABLES\n"
        )])
        .is_empty());
    }

    #[test]
    fn a_reserved_key_warns_and_carries_its_hint() {
        let ds = override_findings(&[local_file("mysql", "[mysqld]\nbind-address = 0.0.0.0\n")]);
        assert_eq!(ds.len(), 1);
        let finding = &ds[0];
        assert_eq!(finding.severity, Severity::Warn);
        assert!(finding.detail.contains("line 2"), "{}", finding.detail);
        assert!(
            finding.detail.contains("bind-address"),
            "{}",
            finding.detail
        );
        let hint = service_directives::reserved(
            service_directives::OverrideDialect::MyCnf,
            "bind-address",
        )
        .unwrap();
        assert!(finding.detail.contains(hint), "{}", finding.detail);
        let remedy = finding.remedy.as_deref().unwrap();
        assert!(remedy.contains("50-local.cnf"), "{remedy}");
        assert!(remedy.contains("kaarrot restart mysql"), "{remedy}");
        assert!(!is_auto_fixable(DiagnosisCode::ServiceOverrideInvalid));
    }

    #[test]
    fn a_garbage_line_warns_and_names_the_line() {
        let ds = override_findings(&[local_file("mysql", "[mysqld]\n@@@ nonsense\n")]);
        assert_eq!(ds.len(), 1);
        assert!(ds[0].detail.contains("line 2"), "{}", ds[0].detail);
    }

    #[test]
    fn a_service_without_a_dialect_is_skipped() {
        assert!(override_findings(&[local_file("meilisearch", "@@@ nonsense")]).is_empty());
        assert!(override_findings(&[local_file("nope", "@@@ nonsense")]).is_empty());
    }

    #[test]
    fn an_override_finding_suppresses_the_all_good_line() {
        let ds = diagnose(
            &healthy(),
            None,
            &[local_file("mysql", "[mysqld]\nport = 3307\n")],
        );
        assert!(codes(&ds).contains(&DiagnosisCode::ServiceOverrideInvalid));
        assert!(!codes(&ds).contains(&DiagnosisCode::AllGood));
    }

    #[test]
    fn shadowed_domain_warns_once_per_losing_site() {
        let mut r = healthy();
        assert!(!codes(&diagnose(&r, None, &[])).contains(&DiagnosisCode::DomainShadowed));

        r.shadows = vec![report::DomainShadow {
            site: "blog".into(),
            shadowed_by: "shop".into(),
        }];
        let ds = diagnose(&r, None, &[]);
        let finding = ds
            .iter()
            .find(|d| d.code == DiagnosisCode::DomainShadowed)
            .expect("shadow finding present");
        assert_eq!(finding.severity, Severity::Warn);
        assert!(finding.detail.contains("blog"));
        assert!(finding.detail.contains("shop"));
        assert!(finding.remedy.is_some());
        assert!(!codes(&ds).contains(&DiagnosisCode::AllGood));
        assert!(!is_auto_fixable(DiagnosisCode::DomainShadowed));
    }

    #[test]
    fn privileged_fallback_warns_but_high_ports_do_not() {
        let mut r = healthy();
        r.http.requested = 80;
        r.http.bound = 8080;
        r.http.fell_back = true;
        assert!(codes(&diagnose(&r, None, &[])).contains(&DiagnosisCode::PortFallback));

        let mut r2 = healthy();
        r2.http.requested = 8080;
        r2.http.bound = 8081;
        r2.http.fell_back = true;
        assert!(!codes(&diagnose(&r2, None, &[])).contains(&DiagnosisCode::PortFallback));
    }

    #[test]
    fn port_fallback_warning_carries_the_hosts_remedy() {
        let mut r = healthy();
        r.http.requested = 80;
        r.http.bound = 8080;
        r.http.fell_back = true;
        let d = diagnose(&r, None, &[])
            .into_iter()
            .find(|d| d.code == DiagnosisCode::PortFallback)
            .expect("port fallback warning present");
        let remedy = d.remedy.as_deref().expect("with a remedy");
        #[cfg(target_os = "windows")]
        {
            assert!(!remedy.contains("elevate"), "{remedy}");
            assert!(remedy.contains("listening on 80/443"), "{remedy}");
            assert!(d.detail.contains("another process holds"), "{}", d.detail);
        }
        #[cfg(not(target_os = "windows"))]
        {
            assert!(remedy.contains("sudo kaarrot elevate ports"), "{remedy}");
            assert!(d.detail.contains("need elevation"), "{}", d.detail);
        }
    }

    #[test]
    fn port_fallback_remedy_is_platform_aware_in_lan_mode() {
        let lan = port_fallback_remedy(true);
        #[cfg(target_os = "macos")]
        {
            assert_eq!(port_fallback_remedy(false), "sudo kaarrot elevate ports");
            assert!(
                lan.contains("sudo kaarrot elevate ports") && lan.contains("elevate lan"),
                "macOS LAN needs the separate pf rule"
            );
        }
        #[cfg(target_os = "linux")]
        {
            assert_eq!(port_fallback_remedy(false), "sudo kaarrot elevate ports");
            assert!(
                lan.contains("sudo kaarrot elevate ports") && !lan.contains("elevate lan"),
                "on Linux `elevate lan` == `elevate ports`; don't tell users to run both"
            );
        }
        #[cfg(target_os = "windows")]
        {
            assert_eq!(port_fallback_remedy(false), port_fallback_remedy(true));
            assert!(!lan.contains("elevate"), "{lan}");
        }
    }

    #[test]
    fn web_unbound_fails_and_supersedes_fallback() {
        let mut r = healthy();
        r.http.requested = 80;
        r.http.bound = 0;
        r.http.fell_back = true;
        r.https.requested = 443;
        r.https.bound = 0;
        r.https.fell_back = true;
        r.web_unbound = Some(report::UnboundWeb {
            http: 8080,
            https: 8443,
        });
        let cs = codes(&diagnose(&r, None, &[]));
        assert!(cs.contains(&DiagnosisCode::WebPortsUnbound));
        assert!(!cs.contains(&DiagnosisCode::PortFallback));
        assert!(!cs.contains(&DiagnosisCode::AllGood));
    }

    #[test]
    fn active_port_redirect_suppresses_fallback_warning() {
        let mut r = healthy();
        r.http.requested = 80;
        r.http.bound = 8080;
        r.http.fell_back = true;
        r.port_redirect = Some(true);
        assert!(!codes(&diagnose(&r, None, &[])).contains(&DiagnosisCode::PortFallback));

        r.port_redirect = Some(false);
        assert!(codes(&diagnose(&r, None, &[])).contains(&DiagnosisCode::PortFallback));

        r.port_redirect = None;
        assert!(codes(&diagnose(&r, None, &[])).contains(&DiagnosisCode::PortFallback));
    }

    #[test]
    fn foreign_web_listener_warns_and_suppresses_fallback() {
        let mut r = healthy();
        r.http.requested = 80;
        r.http.bound = 8080;
        r.http.fell_back = true;
        r.foreign_web_listener = Some(true);
        let cs = codes(&diagnose(&r, None, &[]));
        assert!(cs.contains(&DiagnosisCode::ForeignWebListener));
        assert!(
            !cs.contains(&DiagnosisCode::PortFallback),
            "foreign-listener finding supersedes the elevate-ports advice"
        );
        assert!(!cs.contains(&DiagnosisCode::AllGood));

        r.foreign_web_listener = Some(false);
        let cs = codes(&diagnose(&r, None, &[]));
        assert!(!cs.contains(&DiagnosisCode::ForeignWebListener));
        assert!(cs.contains(&DiagnosisCode::PortFallback));

        r.foreign_web_listener = None;
        assert!(codes(&diagnose(&r, None, &[])).contains(&DiagnosisCode::PortFallback));
    }

    #[test]
    fn foreign_web_listener_warns_even_without_fallback() {
        let mut r = healthy();
        r.foreign_web_listener = Some(true);
        let cs = codes(&diagnose(&r, None, &[]));
        assert!(cs.contains(&DiagnosisCode::ForeignWebListener));
        assert!(!cs.contains(&DiagnosisCode::AllGood));
        let remedy = diagnose(&r, None, &[])
            .into_iter()
            .find(|d| d.code == DiagnosisCode::ForeignWebListener)
            .and_then(|d| d.remedy)
            .expect("with a remedy");
        #[cfg(target_os = "windows")]
        assert!(remedy.contains("kaarrot restart apache"), "{remedy}");
        #[cfg(not(target_os = "windows"))]
        assert!(remedy.contains("elevate ports"), "{remedy}");
    }

    #[test]
    fn ca_unknown_is_silent() {
        let mut r = healthy();
        r.ca.trusted_system = None;
        let cs = codes(&diagnose(&r, None, &[]));
        assert!(!cs.contains(&DiagnosisCode::CaNotTrusted));
    }

    #[test]
    fn ca_false_warns() {
        let mut r = healthy();
        r.ca.trusted_system = Some(false);
        assert!(codes(&diagnose(&r, None, &[])).contains(&DiagnosisCode::CaNotTrusted));
    }

    #[test]
    fn browser_untrusted_warns() {
        let mut r = healthy();
        r.ca.browser_trust = Some(BrowserTrust::Untrusted);
        let ds = diagnose(&r, None, &[]);
        assert!(ds.iter().any(
            |d| d.code == DiagnosisCode::CaNotTrustedByBrowsers && d.severity == Severity::Warn
        ));
        assert!(!is_auto_fixable(DiagnosisCode::CaNotTrustedByBrowsers));
    }

    #[test]
    fn browser_tool_missing_warns_with_install_hint() {
        let mut r = healthy();
        r.ca.browser_trust = Some(BrowserTrust::ToolMissing);
        let d = diagnose(&r, None, &[])
            .into_iter()
            .find(|d| d.code == DiagnosisCode::CaNotTrustedByBrowsers)
            .expect("tool-missing warns");
        assert!(d.detail.to_lowercase().contains("certutil"), "{}", d.detail);
    }

    #[test]
    fn browser_trust_details_are_platform_aware() {
        let untrusted = browser_untrusted_detail();
        let missing = certutil_missing_detail();
        assert!(untrusted.contains("Firefox"));
        #[cfg(target_os = "macos")]
        {
            assert!(
                !untrusted.contains("Chrome") && !untrusted.contains("Brave"),
                "macOS Chromium-family browsers read the system keychain, not NSS"
            );
            assert!(
                missing.starts_with(
                    "Browsers won't trust the local CA until certutil is installed: \
                     `brew install nss`"
                ),
                "macOS hint must lead with Homebrew"
            );
            assert!(!missing.contains("libnss3-tools"));
        }
        #[cfg(target_os = "windows")]
        {
            assert!(
                !untrusted.contains("Chrome") && !untrusted.contains("Brave"),
                "Windows Chromium-family browsers read the Windows certificate store"
            );
            assert!(!missing.contains("libnss3-tools"), "{missing}");
            assert!(!missing.contains("brew install"), "{missing}");
            assert!(missing.contains("certutil.exe"), "{missing}");
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            assert!(
                untrusted.contains("Chrome") && untrusted.contains("Brave"),
                "Linux Chromium-family browsers keep their own NSS store"
            );
            assert!(missing.contains("libnss3-tools"));
        }
    }

    #[test]
    fn browser_trusted_or_unknown_is_silent() {
        let mut r = healthy();
        r.ca.browser_trust = Some(BrowserTrust::Trusted);
        assert!(!codes(&diagnose(&r, None, &[])).contains(&DiagnosisCode::CaNotTrustedByBrowsers));
        r.ca.browser_trust = None;
        assert!(!codes(&diagnose(&r, None, &[])).contains(&DiagnosisCode::CaNotTrustedByBrowsers));
    }

    #[test]
    fn no_php_suppresses_default_not_installed() {
        let mut r = healthy();
        r.php.clear();
        let cs = codes(&diagnose(&r, None, &[]));
        assert!(cs.contains(&DiagnosisCode::NoPhpInstalled));
        assert!(!cs.contains(&DiagnosisCode::DefaultPhpNotInstalled));
    }

    #[test]
    fn default_not_installed_when_other_versions_present() {
        let mut r = healthy();
        r.php[0].version = PhpVersion::new(8, 4);
        let cs = codes(&diagnose(&r, None, &[]));
        assert!(cs.contains(&DiagnosisCode::DefaultPhpNotInstalled));
        assert!(!cs.contains(&DiagnosisCode::NoPhpInstalled));
    }

    #[test]
    fn failed_pool_is_fail_and_auto_fixable() {
        let mut r = healthy();
        r.php[0].state = PoolRunState::Failed;
        let ds = diagnose(&r, None, &[]);
        let finding = ds
            .iter()
            .find(|d| d.code == DiagnosisCode::FpmPoolFailed)
            .expect("failed pool reported");
        assert_eq!(finding.severity, Severity::Fail);
        assert!(!finding.title.contains("FPM"), "{}", finding.title);
        assert!(!finding.detail.contains("FPM"), "{}", finding.detail);
        assert_eq!(
            plan_auto_fixes(&r),
            vec![FixAction::RestartFpm(PhpVersion::new(8, 5))]
        );
        assert!(is_auto_fixable(DiagnosisCode::FpmPoolFailed));
        assert!(!is_auto_fixable(DiagnosisCode::CaNotTrusted));
    }

    #[test]
    fn php_ca_untrusted_warns_and_plans_rebuild() {
        let mut r = healthy();
        r.ca.php_trusts_ca = Some(false);
        let ds = diagnose(&r, None, &[]);
        assert!(ds
            .iter()
            .any(|d| d.code == DiagnosisCode::PhpCaNotTrusted && d.severity == Severity::Warn));
        assert!(plan_auto_fixes(&r).contains(&FixAction::RebuildPhpCaBundle));
        assert!(is_auto_fixable(DiagnosisCode::PhpCaNotTrusted));
    }

    #[test]
    fn php_ca_none_or_true_emits_no_finding() {
        let mut r = healthy();
        r.ca.php_trusts_ca = None;
        assert!(!codes(&diagnose(&r, None, &[])).contains(&DiagnosisCode::PhpCaNotTrusted));
        r.ca.php_trusts_ca = Some(true);
        assert!(!codes(&diagnose(&r, None, &[])).contains(&DiagnosisCode::PhpCaNotTrusted));
        assert!(!plan_auto_fixes(&r).contains(&FixAction::RebuildPhpCaBundle));
    }

    #[test]
    fn update_available_is_informational_and_still_all_good() {
        let mut r = healthy();
        r.php[0].update_available = Some("8.5.7".into());
        let ds = diagnose(&r, None, &[]);
        let cs = codes(&ds);
        assert!(cs.contains(&DiagnosisCode::PhpUpdateAvailable));
        assert!(cs.contains(&DiagnosisCode::AllGood));
    }

    #[test]
    fn no_sites_is_informational() {
        let mut r = healthy();
        r.sites = SiteCounts::default();
        assert!(codes(&diagnose(&r, None, &[])).contains(&DiagnosisCode::NoSites));
    }

    #[test]
    fn problems_suppress_all_good() {
        let mut r = healthy();
        r.ca.trusted_system = Some(false);
        assert!(!codes(&diagnose(&r, None, &[])).contains(&DiagnosisCode::AllGood));
    }

    #[test]
    fn bin_dir_not_on_path_warns_only_on_some_true() {
        let r = healthy();
        let on = codes(&diagnose(&r, Some(true), &[]));
        assert!(on.contains(&DiagnosisCode::BinDirNotOnPath));
        assert!(!on.contains(&DiagnosisCode::AllGood));
        assert!(!codes(&diagnose(&r, Some(false), &[])).contains(&DiagnosisCode::BinDirNotOnPath));
        assert!(!codes(&diagnose(&r, None, &[])).contains(&DiagnosisCode::BinDirNotOnPath));
    }

    #[test]
    fn report_types_are_the_ipc_types_not_a_second_copy() {
        let ipc: kaarrot_ipc::base::StatusReport = healthy();
        let back: StatusReport = ipc;
        assert_eq!(back.tld, "test");

        let d: kaarrot_ipc::base::Diagnosis = diagnose(&healthy(), None, &[])
            .into_iter()
            .next()
            .expect("at least one finding");
        assert_eq!(d.code, DiagnosisCode::AllGood);
    }
}
