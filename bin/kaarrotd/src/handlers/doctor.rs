use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::str::FromStr as _;

use kaarrot_doctor::report::{
    CaStatus, Diagnosis, MailStatus, PhpPoolStatus, PoolRunState, PortStatus, ServiceRunState,
    SiteCounts, StatusReport,
};
use kaarrot_platform::ctx::Ctx;
use kaarrot_platform::{ActiveTrustStore, CaFingerprint, TrustStore as _};

use crate::state::AppState;

const TLD: &str = "test";

const APACHE_HTTPS_PORT: u16 = 443;

const APACHE_HTTP_PORT: u16 = 80;

const PEM_CERT_BEGIN: &str = "-----BEGIN CERTIFICATE-----";

const PHP_SERVICE: &str = "php";

const WEB_SERVICES: [&str; 2] = ["apache", "nginx"];

pub async fn diagnose(ctx: &Ctx, state: &AppState) -> Result<Vec<Diagnosis>, String> {
    let facts = collect(ctx, state).await?;
    let report = compose(facts);
    let mut findings = kaarrot_doctor::diagnose(
        &report,
        None,
        &[],
    );
    add_vc_runtime_finding(&mut findings, kaarrot_platform::vc_runtime::installed_x64());
    Ok(findings)
}

fn add_vc_runtime_finding(findings: &mut Vec<Diagnosis>, installed: Option<(u32, u32, u32)>) {
    use kaarrot_doctor::report::{DiagnosisCode, Severity};
    use kaarrot_platform::vc_runtime;

    if !cfg!(windows) || vc_runtime::is_sufficient(installed) {
        return;
    }
    let (major, minor) = vc_runtime::MINIMUM;
    let detail = match installed {
        Some((a, b, c)) => format!(
            "Version {a}.{b}.{c} is installed; Apache and PHP need {major}.{minor} or newer, \
             so they cannot start."
        ),
        None => "It is not installed, so Apache and PHP cannot start.".to_owned(),
    };
    findings.retain(|f| f.code != DiagnosisCode::AllGood);
    findings.insert(
        0,
        Diagnosis {
            code: DiagnosisCode::VcRuntimeMissing,
            severity: Severity::Fail,
            title: "The Microsoft Visual C++ runtime is missing".to_owned(),
            detail,
            remedy: Some(
                "Install the latest Visual C++ Redistributable (x64) from \
                 https://aka.ms/vs/17/release/vc_redist.x64.exe, then start the services again."
                    .to_owned(),
            ),
        },
    );
}

#[derive(Debug, Clone)]
pub struct Facts {
    pub daemon_pid: u32,
    pub uptime_secs: u64,
    pub daemon_rss_bytes: Option<u64>,
    pub daemon_version: String,
    pub services: Vec<kaarrot_core::ServiceStatus>,
    pub php: Vec<kaarrot_core::PhpVersion>,
    pub projects: Vec<kaarrot_core::Project>,
    pub ca: CaStatus,
    pub mail: Option<MailStatus>,
    pub blockers: BTreeMap<String, String>,
}

async fn collect(ctx: &Ctx, state: &AppState) -> Result<Facts, String> {
    let services = state
        .orchestrator
        .status_all()
        .await
        .map_err(|e| e.to_string())?;

    let blockers = describe_blockers(&services).await;

    let php = crate::handlers::php::get_php_versions(state)
        .await
        .unwrap_or_else(|e| {
            tracing::warn!("doctor: PHP versions unavailable ({e})");
            Vec::new()
        });
    let projects = crate::handlers::projects::get_projects(state)
        .await
        .unwrap_or_else(|e| {
            tracing::warn!("doctor: project list unavailable ({e})");
            Vec::new()
        });

    let root_ca_installed = state.certs.root_ca_installed().await;
    let ca = ca_facts(ctx, root_ca_installed).await;

    let mail = mail_status(state, &services).await;
    let (uptime_secs, daemon_rss_bytes) = daemon_process_facts();

    Ok(Facts {
        daemon_pid: std::process::id(),
        uptime_secs,
        daemon_rss_bytes,
        daemon_version: env!("CARGO_PKG_VERSION").to_owned(),
        services,
        php,
        projects,
        ca,
        mail,
        blockers,
    })
}

#[must_use]
pub fn compose(facts: Facts) -> StatusReport {
    let http_port = service_port(&facts.services, "apache").unwrap_or(APACHE_HTTP_PORT);

    StatusReport {
        daemon_pid: facts.daemon_pid,
        uptime_secs: facts.uptime_secs,
        daemon_rss_bytes: facts.daemon_rss_bytes,
        tld: TLD.to_owned(),
        http: PortStatus {
            requested: http_port,
            bound: http_port,
            fell_back: false,
        },
        https: PortStatus {
            requested: APACHE_HTTPS_PORT,
            bound: APACHE_HTTPS_PORT,
            fell_back: false,
        },
        dns_addr: SocketAddr::from(([127, 0, 0, 1], kaarrot_platform::dns::PORT)),
        ca: facts.ca,
        resolver_installed: None,
        port_redirect: None,
        foreign_web_listener: foreign_web_listener(&facts.services),
        resolver_backup: None,
        default_php: default_php(&facts.php),
        php: php_pools(&facts.php, &facts.services),
        sites: site_counts(&facts.projects),
        load_avg: None,
        daemon_version: facts.daemon_version,
        services: doctor_services(&facts.services, &facts.blockers),
        mail: facts.mail,
        web_unbound: None,
        dns_unbound: None,
        boot_id: None,
        shared_sites: 0,
        symlink_protection: true,
        shadows: shadows(&facts.projects),
        mcp_enabled: false,
        lan_enabled: false,
        lan_ip: None,
        lan_setup_bound: None,
        port_redirect_targets: None,
        lan_redirect_targets: None,
    }
}

fn service_port(services: &[kaarrot_core::ServiceStatus], name: &str) -> Option<u16> {
    services.iter().find(|s| s.name == name)?.port
}

fn service<'a>(
    services: &'a [kaarrot_core::ServiceStatus],
    name: &str,
) -> Option<&'a kaarrot_core::ServiceStatus> {
    services.iter().find(|s| s.name == name)
}

fn foreign_web_listener(services: &[kaarrot_core::ServiceStatus]) -> Option<bool> {
    service(services, "apache").map(|s| s.conflict)
}

fn any_web_server_running(services: &[kaarrot_core::ServiceStatus]) -> bool {
    WEB_SERVICES
        .iter()
        .any(|w| service(services, w).is_some_and(|s| s.running))
}

fn default_php(installed: &[kaarrot_core::PhpVersion]) -> kaarrot_core::domain::PhpVersion {
    let parsed = |p: &kaarrot_core::PhpVersion| parse_php(&p.version);
    installed
        .iter()
        .find(|p| p.is_active)
        .and_then(parsed)
        .or_else(|| installed.iter().filter_map(parsed).max())
        .unwrap_or(kaarrot_core::domain::FIRST_SUPPORTED_MINOR)
}

fn parse_php(raw: &str) -> Option<kaarrot_core::domain::PhpVersion> {
    let mut parts = raw.trim().split('.');
    let major = parts.next()?;
    let minor = parts.next()?;
    kaarrot_core::domain::PhpVersion::from_str(&format!("{major}.{minor}")).ok()
}

fn php_pools(
    installed: &[kaarrot_core::PhpVersion],
    services: &[kaarrot_core::ServiceStatus],
) -> Vec<PhpPoolStatus> {
    let pool = service(services, PHP_SERVICE);
    let running = pool.is_some_and(|s| s.running);
    let failed = pool.is_some_and(|s| s.conflict)
        || (!running && pool.is_some() && any_web_server_running(services));

    installed
        .iter()
        .filter_map(|p| {
            let version = parse_php(&p.version)?;
            let state = if !p.is_active {
                PoolRunState::Stopped
            } else if running {
                PoolRunState::Running
            } else if failed {
                PoolRunState::Failed
            } else {
                PoolRunState::Stopped
            };
            let live = p.is_active && running;
            Some(PhpPoolStatus {
                version,
                installed_patch: None,
                state,
                pid: live.then(|| pool.and_then(|s| s.pid)).flatten(),
                listen: live
                    .then(|| pool.and_then(|s| s.port).map(|p| format!("127.0.0.1:{p}")))
                    .flatten(),
                rss_bytes: None,
                update_available: None,
            })
        })
        .collect()
}

fn doctor_services(
    services: &[kaarrot_core::ServiceStatus],
    blockers: &BTreeMap<String, String>,
) -> Vec<kaarrot_doctor::report::ServiceStatus> {
    services
        .iter()
        .filter(|s| s.name != PHP_SERVICE)
        .map(|s| {
            let state = if s.running {
                ServiceRunState::Running
            } else if s.conflict {
                ServiceRunState::Failed
            } else {
                ServiceRunState::Stopped
            };
            kaarrot_doctor::report::ServiceStatus {
                service: s.name.clone(),
                display_name: s.display_name.clone(),
                installed_versions: Vec::new(),
                selected_version: None,
                state,
                pid: s.pid,
                listen: s
                    .running
                    .then(|| s.port.map(|p| format!("127.0.0.1:{p}")))
                    .flatten(),
                port: s.port.unwrap_or(0),
                enabled: false,
                supports_databases: matches!(s.name.as_str(), "mysql" | "mariadb" | "postgres"),
                type_id: s.name.clone(),
                site: None,
                error: (state == ServiceRunState::Failed)
                    .then(|| {
                        blockers.get(&s.name).map(|holder| {
                            format!(
                                "port {} is held by {holder}; close it, then restart",
                                s.port.unwrap_or(0)
                            )
                        })
                    })
                    .flatten(),
                supports_overrides: false,
            }
        })
        .collect()
}

fn site_counts(projects: &[kaarrot_core::Project]) -> SiteCounts {
    SiteCounts {
        parked: 0,
        linked: projects.len(),
        secured: projects.iter().filter(|p| p.ssl_enabled).count(),
    }
}

fn shadows(projects: &[kaarrot_core::Project]) -> Vec<kaarrot_doctor::report::DomainShadow> {
    let mut seen: BTreeMap<&str, &str> = BTreeMap::new();
    let mut out = Vec::new();
    for p in projects {
        match seen.get(p.domain.as_str()) {
            Some(winner) => out.push(kaarrot_doctor::report::DomainShadow {
                site: p.name.clone(),
                shadowed_by: (*winner).to_owned(),
            }),
            None => {
                seen.insert(&p.domain, &p.name);
            }
        }
    }
    out
}

async fn mail_status(
    state: &AppState,
    services: &[kaarrot_core::ServiceStatus],
) -> Option<MailStatus> {
    let row = service(services, "mailpit")?;
    let (count, unread) = state.mail.counts().await;
    Some(MailStatus {
        enabled: true,
        port: row.port.unwrap_or(kaarrot_services::mailpit::DEFAULT_PORT),
        listening: row.running,
        count,
        unread,
    })
}

async fn describe_blockers(services: &[kaarrot_core::ServiceStatus]) -> BTreeMap<String, String> {
    let wanted: Vec<(String, u16)> = services
        .iter()
        .filter(|s| s.conflict)
        .filter_map(|s| s.port.map(|p| (s.name.clone(), p)))
        .collect();
    if wanted.is_empty() {
        return BTreeMap::new();
    }
    tokio::task::spawn_blocking(move || {
        wanted
            .into_iter()
            .filter_map(|(name, port)| {
                let described = kaarrot_services::ports::describe_port_blockers("127.0.0.1", port);
                (!described.is_empty()).then_some((name, described))
            })
            .collect()
    })
    .await
    .unwrap_or_default()
}

fn daemon_process_facts() -> (u64, Option<u64>) {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, RefreshKind, System};

    let pid = Pid::from_u32(std::process::id());
    let mut sys = System::new_with_specifics(
        RefreshKind::nothing().with_processes(ProcessRefreshKind::nothing().with_memory()),
    );
    sys.refresh_processes(ProcessesToUpdate::Some(&[pid]), true);
    match sys.process(pid) {
        Some(p) => (p.run_time(), Some(p.memory())),
        None => (0, None),
    }
}

async fn ca_facts(ctx: &Ctx, root_ca_installed: bool) -> CaStatus {
    let ca_path = kaarrot_tls::local_ca::root_ca_path(ctx).unwrap_or_default();
    let ca_pem = tokio::fs::read_to_string(&ca_path)
        .await
        .ok()
        .filter(|pem| pem.contains(PEM_CERT_BEGIN));

    let fingerprint = ca_pem.as_deref().and_then(CaFingerprint::from_pem);

    let trusted_system = match &fingerprint {
        Some(fp) => ActiveTrustStore.is_trusted(&ca_path, fp).ok(),
        None if !root_ca_installed => Some(false),
        None => None,
    };

    let browser_trust = fingerprint
        .as_ref()
        .and_then(|fp| ActiveTrustStore.browser_ca_trust(fp).ok())
        .map(map_browser_trust);

    CaStatus {
        path: ca_path,
        fingerprint: fingerprint.map(|f| f.to_hex()).unwrap_or_default(),
        trusted_system,
        php_trusts_ca: php_trusts_ca(ctx, ca_pem.as_deref()).await,
        browser_trust,
    }
}

fn map_browser_trust(
    trust: kaarrot_platform::BrowserCaTrust,
) -> kaarrot_doctor::report::BrowserTrust {
    use kaarrot_doctor::report::BrowserTrust as Wire;
    use kaarrot_platform::BrowserCaTrust as Native;
    match trust {
        Native::Trusted => Wire::Trusted,
        Native::Untrusted => Wire::Untrusted,
        Native::ToolMissing => Wire::ToolMissing,
    }
}

async fn php_trusts_ca(ctx: &Ctx, ca_pem: Option<&str>) -> Option<bool> {
    let ca = ca_pem?.trim();
    let bundle = kaarrot_vhost::php::ca_bundle_path(ctx).ok()?;
    let body = tokio::fs::read_to_string(&bundle).await.ok()?;
    Some(!ca.is_empty() && body.contains(ca))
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
    use kaarrot_doctor::report::DiagnosisCode;

    fn all_good() -> Vec<Diagnosis> {
        vec![Diagnosis {
            code: DiagnosisCode::AllGood,
            severity: kaarrot_doctor::report::Severity::Ok,
            title: "All good".to_owned(),
            detail: String::new(),
            remedy: None,
        }]
    }

    #[cfg(windows)]
    #[test]
    fn a_missing_or_old_visual_cpp_runtime_leads_the_findings() {
        for installed in [None, Some((14, 29, 30133))] {
            let mut findings = all_good();
            add_vc_runtime_finding(&mut findings, installed);
            assert_eq!(findings.len(), 1, "{findings:?}");
            assert_eq!(findings[0].code, DiagnosisCode::VcRuntimeMissing);
            assert!(findings[0].remedy.as_deref().unwrap().contains("vc_redist.x64.exe"));
        }
        let mut findings = all_good();
        add_vc_runtime_finding(&mut findings, Some((14, 51, 36247)));
        assert_eq!(findings[0].code, DiagnosisCode::AllGood);
    }

    fn svc(name: &str, running: bool, conflict: bool, port: u16) -> kaarrot_core::ServiceStatus {
        kaarrot_core::ServiceStatus {
            name: name.to_owned(),
            display_name: name.to_uppercase(),
            running,
            port: Some(port),
            pid: running.then_some(4242),
            memory_mb: None,
            uptime_secs: None,
            version: None,
            conflict,
        }
    }

    fn php(version: &str, active: bool) -> kaarrot_core::PhpVersion {
        kaarrot_core::PhpVersion {
            version: version.to_owned(),
            binary_path: format!(r"C:\kaarrot\php-{version}\php.exe"),
            is_active: active,
            installed_at: "2026-01-01".to_owned(),
        }
    }

    fn project(name: &str, domain: &str, ssl: bool) -> kaarrot_core::Project {
        kaarrot_core::Project {
            id: name.to_owned(),
            name: name.to_owned(),
            domain: domain.to_owned(),
            php_version: "8.4".to_owned(),
            root_path: format!(r"C:\sites\{name}"),
            ssl_enabled: ssl,
            public_dir: None,
            app_type: "blank".to_owned(),
            created_database: None,
            created_database_engine: None,
            setup_options: None,
            install_status: "ready".to_owned(),
            extra_domains: Vec::new(),
            node_version: None,
            created_at: "2026-01-01".to_owned(),
            updated_at: "2026-01-01".to_owned(),
        }
    }

    fn facts() -> Facts {
        Facts {
            daemon_pid: 1,
            uptime_secs: 12,
            daemon_rss_bytes: Some(8 * 1024 * 1024),
            daemon_version: "0.1.0".to_owned(),
            services: Vec::new(),
            php: Vec::new(),
            projects: Vec::new(),
            ca: CaStatus {
                path: std::path::PathBuf::new(),
                fingerprint: String::new(),
                trusted_system: None,
                php_trusts_ca: None,
                browser_trust: None,
            },
            mail: None,
            blockers: BTreeMap::new(),
        }
    }

    fn codes(f: Facts) -> Vec<DiagnosisCode> {
        kaarrot_doctor::diagnose(&compose(f), None, &[])
            .into_iter()
            .map(|d| d.code)
            .collect()
    }

    #[test]
    fn a_bare_daemon_reports_no_php_and_no_sites() {
        let cs = codes(facts());
        assert!(cs.contains(&DiagnosisCode::NoPhpInstalled));
        assert!(cs.contains(&DiagnosisCode::NoSites));
        assert!(!cs.contains(&DiagnosisCode::AllGood));
    }

    #[test]
    fn a_healthy_stack_is_all_good() {
        let mut f = facts();
        f.services = vec![
            svc("apache", true, false, 80),
            svc("mysql", true, false, 3306),
            svc("php", true, false, 9000),
        ];
        f.php = vec![php("8.4", true)];
        f.projects = vec![project("blog", "blog.test", true)];
        f.ca.trusted_system = Some(true);

        let report = compose(f);
        assert_eq!(report.sites.linked, 1);
        assert_eq!(report.sites.secured, 1);
        assert_eq!(report.php[0].state, PoolRunState::Running);
        assert_eq!(report.php[0].listen.as_deref(), Some("127.0.0.1:9000"));
        assert_eq!(report.default_php, kaarrot_core::domain::PhpVersion::new(8, 4));

        let cs: Vec<DiagnosisCode> = kaarrot_doctor::diagnose(&report, None, &[])
            .into_iter()
            .map(|d| d.code)
            .collect();
        assert_eq!(cs, vec![DiagnosisCode::AllGood]);
    }

    #[test]
    fn a_port_conflict_becomes_a_failed_service_with_its_blocker_named() {
        let mut f = facts();
        f.services = vec![svc("mysql", false, true, 3306)];
        f.blockers
            .insert("mysql".to_owned(), "another mysqld.exe (pid 9001)".to_owned());

        let report = compose(f);
        assert_eq!(report.services[0].state, ServiceRunState::Failed);
        assert_eq!(
            report.services[0].error.as_deref(),
            Some("port 3306 is held by another mysqld.exe (pid 9001); close it, then restart")
        );

        let d = kaarrot_doctor::diagnose(&report, None, &[])
            .into_iter()
            .find(|d| d.code == DiagnosisCode::ServiceFailed)
            .expect("failed service reported");
        assert!(d.detail.contains("pid 9001"), "{}", d.detail);
        assert_eq!(d.remedy.as_deref(), Some("kaarrot restart mysql"));
    }

    #[test]
    fn only_apache_drives_the_foreign_web_listener_probe() {
        let mut f = facts();
        assert_eq!(compose(f.clone()).foreign_web_listener, None);

        f.services = vec![svc("nginx", false, true, 8080)];
        assert_eq!(
            compose(f.clone()).foreign_web_listener,
            None,
            "nginx sits on unprivileged ports and carries a different remedy"
        );

        f.services.push(svc("apache", false, true, 80));
        assert_eq!(compose(f.clone()).foreign_web_listener, Some(true));

        f.services = vec![svc("apache", true, false, 80)];
        assert_eq!(compose(f).foreign_web_listener, Some(false));
    }

    #[test]
    fn a_web_server_without_its_pool_is_a_failed_pool() {
        let mut f = facts();
        f.php = vec![php("8.4", true)];
        f.services = vec![svc("apache", true, false, 80), svc("php", false, false, 9000)];

        let report = compose(f.clone());
        assert_eq!(report.php[0].state, PoolRunState::Failed);
        let d = kaarrot_doctor::diagnose(&report, None, &[])
            .into_iter()
            .find(|d| d.code == DiagnosisCode::FpmPoolFailed)
            .expect("dead pool reported");
        assert!(!d.title.contains("FPM"), "{}", d.title);

        f.services = vec![svc("apache", false, false, 80), svc("php", false, false, 9000)];
        assert_eq!(compose(f).php[0].state, PoolRunState::Stopped);
    }

    #[test]
    fn inactive_versions_are_stopped_not_running() {
        let mut f = facts();
        f.php = vec![php("8.4", true), php("8.3", false)];
        f.services = vec![svc("php", true, false, 9000)];

        let report = compose(f);
        assert_eq!(report.php.len(), 2);
        assert_eq!(report.php[0].state, PoolRunState::Running);
        assert_eq!(report.php[1].state, PoolRunState::Stopped);
        assert!(report.php[1].pid.is_none());
    }

    #[test]
    fn two_sites_on_one_domain_shadow_each_other_once() {
        let mut f = facts();
        f.projects = vec![
            project("shop", "shop.test", false),
            project("shop-2", "shop.test", false),
            project("blog", "blog.test", false),
        ];
        let report = compose(f.clone());
        assert_eq!(report.shadows.len(), 1);
        assert_eq!(report.shadows[0].site, "shop-2");
        assert_eq!(report.shadows[0].shadowed_by, "shop");

        assert!(codes(f).contains(&DiagnosisCode::DomainShadowed));
    }

    #[test]
    fn unmeasurable_fields_stay_neutral() {
        let r = compose(facts());
        assert_eq!(r.resolver_installed, None);
        assert_eq!(r.port_redirect, None);
        assert_eq!(r.resolver_backup, None);
        assert_eq!(r.dns_unbound, None);
        assert_eq!(r.web_unbound, None);
        assert_eq!(r.load_avg, None);
        assert_eq!(r.port_redirect_targets, None);
        assert_eq!(r.lan_redirect_targets, None);
        assert!(r.symlink_protection, "off would mean 'we checked'");
        assert!(!r.lan_enabled);
        assert_eq!(r.shared_sites, 0);
    }

    #[test]
    fn the_dns_address_matches_the_responder_the_daemon_starts() {
        let r = compose(facts());
        assert_eq!(r.dns_addr.port(), kaarrot_platform::dns::PORT);
        assert!(r.dns_addr.ip().is_loopback());
        assert_eq!(r.tld, "test");
    }

    #[test]
    fn version_strings_parse_with_or_without_a_prefix_or_patch() {
        use kaarrot_core::domain::PhpVersion as V;
        assert_eq!(parse_php("8.4"), Some(V::new(8, 4)));
        assert_eq!(parse_php("php8.4"), Some(V::new(8, 4)));
        assert_eq!(parse_php("8.4.3"), Some(V::new(8, 4)));
        assert_eq!(parse_php(" 8.4 "), Some(V::new(8, 4)));
        assert_eq!(parse_php("nonsense"), None);
        assert_eq!(parse_php(""), None);
    }

    #[test]
    fn the_default_php_is_active_then_newest_then_a_placeholder() {
        assert_eq!(
            default_php(&[php("8.3", false), php("8.5", true), php("8.4", false)]),
            kaarrot_core::domain::PhpVersion::new(8, 5)
        );
        assert_eq!(
            default_php(&[php("8.3", false), php("8.4", false)]),
            kaarrot_core::domain::PhpVersion::new(8, 4)
        );
        assert_eq!(
            default_php(&[]),
            kaarrot_core::domain::FIRST_SUPPORTED_MINOR
        );

        let mut f = facts();
        f.php = vec![php("8.3", false), php("8.4", false)];
        assert!(!codes(f).contains(&DiagnosisCode::DefaultPhpNotInstalled));
    }

    #[test]
    fn the_php_pool_is_not_also_listed_as_a_service() {
        let mut f = facts();
        f.services = vec![svc("php", false, true, 9000), svc("redis", true, false, 6379)];
        let names: Vec<String> = compose(f)
            .services
            .into_iter()
            .map(|s| s.service)
            .collect();
        assert_eq!(names, vec!["redis".to_owned()]);
    }
}
