use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use kaarrot_core::domain::{PhpVersion, Site};

use crate::wire::dump::{DumpCounts, DumpEvent, DumpExtStatus};
use crate::wire::status::{
    AddableServiceType, CloudflaredStatus, DatabaseSummary, Diagnosis, FixReport, MailDetail,
    MailSummary, NamedTunnelMeta, ServiceAvailability, ServiceStatus, SiteHostname, StatusReport,
    ToolStatus, TunnelInfo, WordPressVersionInfo,
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Response {
    Pong,
    Sites {
        sites: Vec<SiteEntry>,
    },
    Ok,
    Proxies {
        proxies: Vec<ProxyEntry>,
        rules: Vec<ProxyRuleEntry>,
    },
    Error {
        code: ErrorCode,
        message: String,
    },
    Parked {
        paths: Vec<String>,
    },
    Info {
        dns_addr: SocketAddr,
        tld: String,
        ca_path: PathBuf,
        ca_fingerprint: String,
        #[serde(default)]
        http_port: u16,
        #[serde(default)]
        https_port: u16,
        #[serde(default)]
        fallback_http: u16,
        #[serde(default)]
        fallback_https: u16,
        #[serde(default)]
        dns_port: u16,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lan_ip: Option<std::net::Ipv4Addr>,
    },
    RemoteSetup {
        code: String,
        url: String,
        script_sha256: String,
        expires_in_secs: u64,
    },
    PhpVersions {
        installed: Vec<PhpVersion>,
        default: PhpVersion,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        updates: Vec<PhpUpdate>,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        settings: BTreeMap<String, String>,
        #[serde(default, skip_serializing_if = "boxed_version_map_is_empty")]
        version_settings: Box<BTreeMap<PhpVersion, BTreeMap<String, String>>>,
        #[serde(default, skip_serializing_if = "boxed_version_map_is_empty")]
        directives: Box<BTreeMap<PhpVersion, BTreeMap<String, String>>>,
        #[serde(default, skip_serializing_if = "boxed_version_map_is_empty")]
        pool: Box<BTreeMap<PhpVersion, BTreeMap<String, String>>>,
    },
    AvailablePhp {
        available: Vec<PhpVersion>,
        installed: Vec<PhpVersion>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        legacy: Vec<PhpVersion>,
    },
    PhpExtensions {
        by_version: BTreeMap<PhpVersion, Vec<PhpExtInfo>>,
    },
    Status {
        report: Box<StatusReport>,
    },
    Diagnoses {
        items: Vec<Diagnosis>,
    },
    DoctorFix {
        report: FixReport,
    },
    Services {
        services: Vec<ServiceStatus>,
    },
    AvailableServices {
        services: Vec<ServiceAvailability>,
    },
    AddableServices {
        types: Vec<AddableServiceType>,
    },
    ServiceInstanceId {
        id: String,
    },
    WordpressVersions {
        versions: Vec<WordPressVersionInfo>,
    },
    WordpressLoginToken {
        token: String,
    },
    WordpressAdminUsers {
        users: Vec<WordPressAdminUser>,
    },
    ServiceOverrides {
        overrides: BTreeMap<String, String>,
    },
    ServiceLogs {
        lines: Vec<String>,
    },
    Databases {
        databases: Vec<DatabaseSummary>,
    },
    Dumps {
        events: Vec<DumpEvent>,
        removed_ids: Vec<u64>,
        counts: DumpCounts,
        latest_id: u64,
        min_live_id: u64,
    },
    DumpsStatus {
        enabled: bool,
        port: u16,
        running: bool,
        persist: bool,
        extensions: Vec<DumpExtStatus>,
        counts: DumpCounts,
        features: BTreeMap<String, bool>,
    },
    Mails {
        mails: Vec<MailSummary>,
    },
    Mail {
        mail: Box<MailDetail>,
    },
    Tools {
        tools: Vec<ToolStatus>,
    },
    JobStarted {
        job_id: crate::wire::JobId,
    },
    JobProgress {
        state: crate::wire::JobState,
        phase: String,
        log: Vec<String>,
        next_cursor: u64,
        error: Option<String>,
    },
    UpdateStatus {
        current: String,
        latest_stable: Option<String>,
        latest_edge: Option<String>,
        channel: crate::wire::Channel,
        available: bool,
        target: Option<String>,
        ahead_of_stable: bool,
        source: crate::wire::UpdateSource,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        checked_at_epoch: Option<u64>,
    },
    Staged {
        path: String,
        version: String,
        kind: crate::wire::StagedArtifact,
    },
    Tunnels {
        tunnels: Vec<TunnelInfo>,
        cloudflared: CloudflaredStatus,
    },
    NamedTunnels {
        tunnels: Vec<NamedTunnelMeta>,
        sites: Vec<SiteHostname>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        zone: Option<String>,
    },
    Groups {
        order: Vec<String>,
        members: BTreeMap<String, String>,
    },
    BrowserTrust {
        attempted: usize,
        succeeded: usize,
        certutil_missing: bool,
    },
    Routes {
        rules: Vec<RouteRuleEntry>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhpExtInfo {
    pub name: String,
    pub path: String,
    pub zend: bool,
    pub present: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiteEntry {
    #[serde(flatten)]
    pub site: Site,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_wordpress: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary_domain: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub domains: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apex_shadowed_by: Option<String>,
    #[serde(default)]
    pub uses_front_controller: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_laravel: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxyEntry {
    pub name: String,
    pub target: String,
    pub secure: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary_domain: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub domains: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxyRuleEntry {
    pub site: String,
    pub prefix: String,
    pub target: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteRuleEntry {
    pub site: String,
    pub prefix: String,
    pub target: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WordPressAdminUser {
    pub login: String,
    pub display_name: String,
}

fn boxed_version_map_is_empty(m: &BTreeMap<PhpVersion, BTreeMap<String, String>>) -> bool {
    m.is_empty()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhpUpdate {
    pub version: PhpVersion,
    pub installed: String,
    pub latest: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ErrorCode {
    NotFound,
    AlreadyExists,
    InvalidPath,
    PortInUse,
    ExtensionLoadFailed,
    PortReserved,
    SiteNotFound,
    SiteNotLaravel,
    UnknownServiceType,
    InstanceAlreadyExists,
    LanNotReady,
    LegacyRestricted,
    Internal,
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::match_same_arms
)]
mod variant_name_pinning {
    use super::*;

    #[allow(dead_code)]
    fn pin_response(r: Response) {
        match r {
            Response::Pong => {}
            Response::Sites { .. } => {}
            Response::Ok => {}
            Response::Error { .. } => {}
            Response::Parked { .. } => {}
            Response::Info { .. } => {}
            Response::RemoteSetup { .. } => {}
            Response::PhpVersions { .. } => {}
            Response::AvailablePhp { .. } => {}
            Response::PhpExtensions { .. } => {}
            Response::Status { .. } => {}
            Response::Diagnoses { .. } => {}
            Response::DoctorFix { .. } => {}
            Response::Services { .. } => {}
            Response::AvailableServices { .. } => {}
            Response::AddableServices { .. } => {}
            Response::ServiceInstanceId { .. } => {}
            Response::WordpressVersions { .. } => {}
            Response::WordpressLoginToken { .. } => {}
            Response::WordpressAdminUsers { .. } => {}
            Response::ServiceOverrides { .. } => {}
            Response::ServiceLogs { .. } => {}
            Response::Databases { .. } => {}
            Response::Dumps { .. } => {}
            Response::DumpsStatus { .. } => {}
            Response::Mails { .. } => {}
            Response::Mail { .. } => {}
            Response::Tools { .. } => {}
            Response::JobStarted { .. } => {}
            Response::JobProgress { .. } => {}
            Response::UpdateStatus { .. } => {}
            Response::Staged { .. } => {}
            Response::Tunnels { .. } => {}
            Response::NamedTunnels { .. } => {}
            Response::Groups { .. } => {}
            Response::BrowserTrust { .. } => {}
            Response::Proxies { .. } => {}
            Response::Routes { .. } => {}
        }
    }

    #[allow(dead_code)]
    fn pin_code(c: ErrorCode) {
        match c {
            ErrorCode::NotFound => {}
            ErrorCode::AlreadyExists => {}
            ErrorCode::InvalidPath => {}
            ErrorCode::PortInUse => {}
            ErrorCode::ExtensionLoadFailed => {}
            ErrorCode::PortReserved => {}
            ErrorCode::SiteNotFound => {}
            ErrorCode::SiteNotLaravel => {}
            ErrorCode::UnknownServiceType => {}
            ErrorCode::InstanceAlreadyExists => {}
            ErrorCode::LanNotReady => {}
            ErrorCode::LegacyRestricted => {}
            ErrorCode::Internal => {}
        }
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn touch_every_variant() {
        pin_response(Response::Pong);
        pin_response(Response::Sites { sites: vec![] });
        pin_response(Response::Ok);
        pin_response(Response::Error {
            code: ErrorCode::Internal,
            message: "x".into(),
        });
        pin_response(Response::Parked {
            paths: vec!["/x".into()],
        });
        pin_response(Response::Info {
            dns_addr: "127.0.0.1:1053".parse().unwrap(),
            tld: "test".into(),
            ca_path: PathBuf::from("/x/ca.cert.pem"),
            ca_fingerprint: "ab".repeat(32),
            http_port: 8080,
            https_port: 8443,
            fallback_http: 8080,
            fallback_https: 8443,
            dns_port: 1053,
            lan_ip: None,
        });
        pin_response(Response::RemoteSetup {
            code: "abc123".into(),
            url: "http://192.168.1.42:7073/remote-setup?code=abc123".into(),
            script_sha256: "ab".repeat(32),
            expires_in_secs: 900,
        });
        pin_response(Response::PhpVersions {
            installed: vec![PhpVersion::new(8, 5)],
            default: PhpVersion::new(8, 5),
            updates: vec![],
            settings: BTreeMap::new(),
            version_settings: Box::new(BTreeMap::new()),
            directives: Box::new(BTreeMap::new()),
            pool: Box::new(BTreeMap::new()),
        });
        pin_response(Response::AvailablePhp {
            available: vec![PhpVersion::new(8, 4), PhpVersion::new(8, 5)],
            installed: vec![PhpVersion::new(8, 5)],
            legacy: vec![],
        });
        pin_response(Response::PhpExtensions {
            by_version: BTreeMap::from([(
                PhpVersion::new(8, 5),
                vec![PhpExtInfo {
                    name: "scrypt".into(),
                    path: "/a/scrypt.so".into(),
                    zend: false,
                    present: true,
                }],
            )]),
        });
        pin_response(Response::Status {
            report: Box::new(crate::wire::status::StatusReport {
                daemon_pid: 1,
                uptime_secs: 0,
                daemon_rss_bytes: None,
                tld: "test".into(),
                http: crate::wire::status::PortStatus {
                    requested: 80,
                    bound: 8080,
                    fell_back: true,
                },
                https: crate::wire::status::PortStatus {
                    requested: 443,
                    bound: 8443,
                    fell_back: true,
                },
                dns_addr: "127.0.0.1:1053".parse().unwrap(),
                ca: crate::wire::status::CaStatus {
                    path: PathBuf::from("/x/ca.cert.pem"),
                    fingerprint: "ab".repeat(32),
                    trusted_system: Some(false),
                    php_trusts_ca: None,
                    browser_trust: None,
                },
                resolver_installed: None,
                port_redirect: None,
                foreign_web_listener: None,
                resolver_backup: None,
                default_php: PhpVersion::new(8, 5),
                php: vec![],
                sites: crate::wire::status::SiteCounts::default(),
                load_avg: Some([100, 50, 25]),
                daemon_version: "9.9.9".into(),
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
            }),
        });
        pin_response(Response::Diagnoses {
            items: vec![crate::wire::status::Diagnosis {
                code: crate::wire::status::DiagnosisCode::AllGood,
                severity: crate::wire::status::Severity::Ok,
                title: "x".into(),
                detail: "x".into(),
                remedy: None,
            }],
        });
        pin_response(Response::DoctorFix {
            report: crate::wire::status::FixReport {
                performed: vec![],
                manual: vec![],
            },
        });
        pin_response(Response::Services { services: vec![] });
        pin_response(Response::AvailableServices { services: vec![] });
        pin_response(Response::AddableServices { types: vec![] });
        pin_response(Response::ServiceInstanceId {
            id: "reverb:blog".into(),
        });
        pin_response(Response::WordpressVersions {
            versions: vec![WordPressVersionInfo {
                branch: "6.7".into(),
                latest: "6.7.5".into(),
                min_php: PhpVersion::new(7, 3),
                max_php: PhpVersion::new(8, 4),
            }],
        });
        pin_response(Response::WordpressLoginToken {
            token: "deadbeef".into(),
        });
        pin_response(Response::WordpressAdminUsers {
            users: vec![WordPressAdminUser {
                login: "admin".into(),
                display_name: "Admin".into(),
            }],
        });
        pin_response(Response::ServiceOverrides {
            overrides: BTreeMap::new(),
        });
        pin_response(Response::ServiceLogs { lines: vec![] });
        pin_response(Response::Databases {
            databases: vec![DatabaseSummary { name: "app".into() }],
        });
        pin_response(Response::Dumps {
            events: vec![],
            removed_ids: vec![],
            counts: DumpCounts::default(),
            latest_id: 0,
            min_live_id: 0,
        });
        pin_response(Response::DumpsStatus {
            enabled: true,
            port: 2304,
            running: true,
            persist: false,
            extensions: vec![],
            counts: DumpCounts::default(),
            features: BTreeMap::new(),
        });
        pin_response(Response::Mails {
            mails: vec![crate::wire::status::MailSummary {
                id: "000001".into(),
                from: "Example <hello@example.com>".into(),
                to: vec!["test@test.com".into()],
                subject: "Hi".into(),
                date_epoch: 1_700_000_000,
                read: false,
            }],
        });
        pin_response(Response::Mail {
            mail: Box::new(crate::wire::status::MailDetail {
                id: "000001".into(),
                from: "Example <hello@example.com>".into(),
                to: vec!["test@test.com".into()],
                subject: "Hi".into(),
                date_epoch: 1_700_000_000,
                headers: vec![crate::wire::status::MailHeader {
                    name: "Subject".into(),
                    value: "Hi".into(),
                }],
                html_body: Some("<p>Hi</p>".into()),
                text_body: Some("Hi".into()),
                attachments: vec![],
            }),
        });
        pin_response(Response::Tools {
            tools: vec![crate::wire::status::ToolStatus {
                id: "node".into(),
                display_name: "Node.js".into(),
                installed: true,
                version: Some("v24.17.0".into()),
                binaries: vec!["node".into(), "npm".into(), "npx".into()],
                external: false,
                external_path: None,
            }],
        });
        pin_response(Response::JobStarted {
            job_id: "j1".into(),
        });
        pin_response(Response::JobProgress {
            state: crate::wire::JobState::Running,
            phase: "Scaffolding".into(),
            log: vec!["line".into()],
            next_cursor: 1,
            error: None,
        });
        pin_response(Response::UpdateStatus {
            current: "2.0.2-rc.3".into(),
            latest_stable: Some("2.0.1".into()),
            latest_edge: Some("2.0.2-rc.3".into()),
            channel: crate::wire::Channel::Stable,
            available: false,
            target: None,
            ahead_of_stable: true,
            source: crate::wire::UpdateSource::Live,
            checked_at_epoch: Some(1_719_445_200),
        });
        pin_response(Response::Staged {
            path: "/x/Kaarrot.app.tar.gz".into(),
            version: "2.0.5".into(),
            kind: crate::wire::StagedArtifact::AppTarGz,
        });
        pin_response(Response::Tunnels {
            tunnels: vec![crate::wire::status::TunnelInfo {
                site: "app".into(),
                kind: crate::wire::status::TunnelKind::Quick,
                state: crate::wire::status::TunnelRunState::Running,
                url: Some("https://calm-river-1234.trycloudflare.com".into()),
                hostname: None,
            }],
            cloudflared: crate::wire::status::CloudflaredStatus {
                installed: true,
                version: Some("2026.6.1".into()),
                source: Some(crate::wire::status::CloudflaredSource::Managed),
                logged_in: false,
            },
        });
        pin_response(Response::NamedTunnels {
            tunnels: vec![crate::wire::status::NamedTunnelMeta {
                name: "mysite".into(),
                uuid: "uuid-123".into(),
            }],
            sites: vec![crate::wire::status::SiteHostname {
                site: "app".into(),
                hostname: "app.example.com".into(),
            }],
            zone: None,
        });
        pin_response(Response::Groups {
            order: vec!["Blog".into(), "Shop".into()],
            members: BTreeMap::from([("app".into(), "Blog".into())]),
        });
        pin_response(Response::Proxies {
            proxies: vec![ProxyEntry {
                name: "reverb".into(),
                target: "http://127.0.0.1:8080".into(),
                secure: false,
                primary_domain: None,
                domains: vec![],
            }],
            rules: vec![ProxyRuleEntry {
                site: "app".into(),
                prefix: "/app".into(),
                target: "http://127.0.0.1:8080".into(),
            }],
        });
        pin_response(Response::Routes {
            rules: vec![RouteRuleEntry {
                site: "portal".into(),
                prefix: "/api".into(),
                target: "api/index.php".into(),
            }],
        });
        for c in [
            ErrorCode::NotFound,
            ErrorCode::AlreadyExists,
            ErrorCode::InvalidPath,
            ErrorCode::PortInUse,
            ErrorCode::ExtensionLoadFailed,
            ErrorCode::PortReserved,
            ErrorCode::SiteNotFound,
            ErrorCode::SiteNotLaravel,
            ErrorCode::UnknownServiceType,
            ErrorCode::InstanceAlreadyExists,
            ErrorCode::LanNotReady,
            ErrorCode::LegacyRestricted,
            ErrorCode::Internal,
        ] {
            pin_code(c);
        }
    }
}
