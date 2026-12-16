use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use kaarrot_core::domain::PhpVersion;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Request {
    Ping,
    ListSites,
    Park {
        path: PathBuf,
    },
    Link {
        name: String,
        path: PathBuf,
    },
    Unlink {
        name: String,
    },
    ListParked,
    Unpark {
        path: String,
    },
    SetPhp {
        name: String,
        version: PhpVersion,
    },
    SetSecure {
        name: String,
        secure: bool,
    },
    SetWebRoot {
        name: String,
        path: Option<String>,
    },
    AddDomain {
        name: String,
        domain: String,
    },
    RemoveDomain {
        name: String,
        domain: String,
    },
    SetPrimaryDomain {
        name: String,
        domain: String,
    },
    ResetDomains {
        name: String,
    },
    AddProxy {
        name: String,
        url: String,
    },
    RemoveProxy {
        name: String,
    },
    AddProxyRule {
        site: String,
        prefix: String,
        url: String,
    },
    RemoveProxyRule {
        site: String,
        prefix: String,
    },
    ListProxies,
    DaemonInfo,
    InstallPhp {
        version: PhpVersion,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        confirm_legacy: bool,
    },
    InstallPhpStreamed {
        version: PhpVersion,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        confirm_legacy: bool,
    },
    SetDefaultPhp {
        version: PhpVersion,
    },
    ListPhp,
    UpdatePhp {
        version: Option<PhpVersion>,
    },
    CheckPhpUpdates,
    AvailablePhp,
    SetPhpSettings {
        settings: BTreeMap<String, String>,
    },
    SetPhpVersionSettings {
        version: PhpVersion,
        settings: BTreeMap<String, String>,
    },
    SetPhpDirectives {
        version: PhpVersion,
        directives: BTreeMap<String, String>,
    },
    SetPhpPoolSettings {
        version: PhpVersion,
        settings: BTreeMap<String, String>,
    },
    AddPhpExtension {
        version: PhpVersion,
        path: String,
        name: Option<String>,
        zend: bool,
    },
    RemovePhpExtension {
        version: PhpVersion,
        name: String,
    },
    ListPhpExtensions,
    RestartPhp {
        version: PhpVersion,
    },
    RestartAllPhp,
    UninstallPhp {
        version: PhpVersion,
    },
    Status,
    Diagnose,
    DoctorFix,
    RestartDaemon,
    ListServices,
    AvailableServices,
    AvailableWordpressVersions,
    MintWordpressLoginToken {
        site: String,
    },
    SetWordpressAutoLogin {
        name: String,
        enabled: bool,
        user: Option<String>,
    },
    WordpressAdminUsers {
        site: String,
    },
    InstallService {
        service: String,
        version: String,
    },
    UninstallService {
        service: String,
        version: String,
        purge: bool,
    },
    StartService {
        service: String,
    },
    StopService {
        service: String,
    },
    RestartService {
        service: String,
    },
    SetServicePort {
        service: String,
        port: u16,
    },
    SetServiceOverrides {
        service: String,
        overrides: BTreeMap<String, String>,
    },
    ServiceOverrides {
        service: String,
    },
    ServiceLogs {
        service: String,
        lines: u32,
    },
    AddService {
        type_id: String,
        site: Option<String>,
        port: Option<u16>,
        version: Option<String>,
        autostart: Option<bool>,
    },
    RemoveService {
        service: String,
        purge: bool,
    },
    SetServiceAutostart {
        service: String,
        enabled: bool,
    },
    SetServiceSite {
        service: String,
        site: String,
    },
    AddableServiceTypes,
    CreateDatabase {
        service: String,
        name: String,
    },
    ListDatabases {
        service: String,
    },
    DropDatabase {
        service: String,
        name: String,
    },
    BackupDatabase {
        service: String,
        name: String,
        path: PathBuf,
    },
    RestoreDatabase {
        service: String,
        name: String,
        path: PathBuf,
    },
    ChangeServiceVersion {
        service: String,
        version: String,
    },
    ListDumps {
        since_id: u64,
    },
    ClearDumps,
    DeleteDump {
        id: u64,
    },
    SetDumpsEnabled {
        enabled: bool,
    },
    SetDumpsPort {
        port: u16,
    },
    SetDumpFeature {
        feature: String,
        enabled: bool,
    },
    SetDumpsPersist {
        persist: bool,
    },
    DumpsStatus,
    ListMails,
    GetMail {
        id: String,
    },
    ClearMails,
    DeleteMails {
        ids: Vec<String>,
    },
    MarkMailsRead {
        ids: Vec<String>,
    },
    SetMailPort {
        port: u16,
    },
    SetFallbackPorts {
        http: u16,
        https: u16,
    },
    SetDnsPort {
        port: u16,
    },
    SetMailEnabled {
        enabled: bool,
    },
    ListTools,
    InstallTool {
        tool: String,
    },
    UninstallTool {
        tool: String,
    },
    InstallToolStreamed {
        tool: String,
    },
    CreateSite {
        spec: crate::base::CreateSiteSpec,
    },
    JobStatus {
        job_id: crate::base::JobId,
        cursor: u64,
    },
    JobCancel {
        job_id: crate::base::JobId,
    },
    CheckUpdate {
        channel: Option<crate::base::Channel>,
    },
    CachedUpdateStatus,
    SetUpdateChannel {
        channel: crate::base::Channel,
    },
    StageUpdate {
        channel: Option<crate::base::Channel>,
    },
    InstallCloudflaredStreamed,
    StartQuickTunnel {
        site: String,
    },
    StopTunnel {
        site: String,
    },
    TunnelStatus,
    CloudflaredLogin,
    CreateNamedTunnel {
        name: String,
    },
    ListNamedTunnels,
    RouteTunnelDns {
        tunnel: String,
        hostname: String,
    },
    SetSiteTunnel {
        site: String,
        hostname: Option<String>,
    },
    StartNamedTunnel,
    StopNamedTunnel,
    DeleteNamedTunnel {
        name: String,
    },
    ListGroups,
    CreateGroup {
        name: String,
    },
    DeleteGroup {
        name: String,
    },
    SetGroupOrder {
        order: Vec<String>,
    },
    SetSiteGroup {
        site: String,
        group: Option<String>,
    },
    RenameGroup {
        from: String,
        to: String,
    },
    SetSymlinkProtection {
        enabled: bool,
    },
    SetFrontController {
        name: String,
        enabled: bool,
    },
    SetMcpEnabled {
        enabled: bool,
    },
    SetLanEnabled {
        enabled: bool,
    },
    MintRemoteSetupCode,
    TrustBrowsers {
        uninstall: bool,
    },
    AddRouteRule {
        site: String,
        prefix: String,
        target: String,
    },
    RemoveRouteRule {
        site: String,
        prefix: String,
    },
    ListRoutes,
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
    use std::path::PathBuf;

    #[allow(dead_code, clippy::too_many_lines)]
    fn pin(r: Request) {
        match r {
            Request::Ping => {}
            Request::ListSites => {}
            Request::Park { .. } => {}
            Request::Link { .. } => {}
            Request::Unlink { .. } => {}
            Request::ListParked => {}
            Request::Unpark { .. } => {}
            Request::SetPhp { .. } => {}
            Request::SetSecure { .. } => {}
            Request::SetWebRoot { .. } => {}
            Request::AddDomain { .. } => {}
            Request::RemoveDomain { .. } => {}
            Request::SetPrimaryDomain { .. } => {}
            Request::ResetDomains { .. } => {}
            Request::DaemonInfo => {}
            Request::InstallPhp { .. } => {}
            Request::InstallPhpStreamed { .. } => {}
            Request::SetDefaultPhp { .. } => {}
            Request::ListPhp => {}
            Request::UpdatePhp { .. } => {}
            Request::CheckPhpUpdates => {}
            Request::AvailablePhp => {}
            Request::SetPhpSettings { .. } => {}
            Request::SetPhpVersionSettings { .. } => {}
            Request::SetPhpDirectives { .. } => {}
            Request::SetPhpPoolSettings { .. } => {}
            Request::AddPhpExtension { .. } => {}
            Request::RemovePhpExtension { .. } => {}
            Request::ListPhpExtensions => {}
            Request::RestartPhp { .. } => {}
            Request::RestartAllPhp => {}
            Request::UninstallPhp { .. } => {}
            Request::Status => {}
            Request::Diagnose => {}
            Request::DoctorFix => {}
            Request::RestartDaemon => {}
            Request::ListServices => {}
            Request::AvailableServices => {}
            Request::AvailableWordpressVersions => {}
            Request::MintWordpressLoginToken { .. } => {}
            Request::SetWordpressAutoLogin { .. } => {}
            Request::WordpressAdminUsers { .. } => {}
            Request::InstallService { .. } => {}
            Request::UninstallService { .. } => {}
            Request::StartService { .. } => {}
            Request::StopService { .. } => {}
            Request::RestartService { .. } => {}
            Request::SetServicePort { .. } => {}
            Request::SetServiceOverrides { .. } => {}
            Request::ServiceOverrides { .. } => {}
            Request::ServiceLogs { .. } => {}
            Request::AddService { .. } => {}
            Request::RemoveService { .. } => {}
            Request::SetServiceAutostart { .. } => {}
            Request::SetServiceSite { .. } => {}
            Request::AddableServiceTypes => {}
            Request::CreateDatabase { .. } => {}
            Request::ListDatabases { .. } => {}
            Request::DropDatabase { .. } => {}
            Request::BackupDatabase { .. } => {}
            Request::RestoreDatabase { .. } => {}
            Request::ChangeServiceVersion { .. } => {}
            Request::ListDumps { .. } => {}
            Request::ClearDumps => {}
            Request::DeleteDump { .. } => {}
            Request::SetDumpsEnabled { .. } => {}
            Request::SetDumpsPort { .. } => {}
            Request::SetDumpFeature { .. } => {}
            Request::SetDumpsPersist { .. } => {}
            Request::DumpsStatus => {}
            Request::ListMails => {}
            Request::GetMail { .. } => {}
            Request::ClearMails => {}
            Request::DeleteMails { .. } => {}
            Request::MarkMailsRead { .. } => {}
            Request::SetMailPort { .. } => {}
            Request::SetFallbackPorts { .. } => {}
            Request::SetDnsPort { .. } => {}
            Request::SetMailEnabled { .. } => {}
            Request::ListTools => {}
            Request::InstallTool { .. } => {}
            Request::UninstallTool { .. } => {}
            Request::InstallToolStreamed { .. } => {}
            Request::CreateSite { .. } => {}
            Request::JobStatus { .. } => {}
            Request::JobCancel { .. } => {}
            Request::CheckUpdate { .. } => {}
            Request::CachedUpdateStatus => {}
            Request::SetUpdateChannel { .. } => {}
            Request::StageUpdate { .. } => {}
            Request::InstallCloudflaredStreamed => {}
            Request::StartQuickTunnel { .. } => {}
            Request::StopTunnel { .. } => {}
            Request::TunnelStatus => {}
            Request::CloudflaredLogin => {}
            Request::CreateNamedTunnel { .. } => {}
            Request::ListNamedTunnels => {}
            Request::RouteTunnelDns { .. } => {}
            Request::SetSiteTunnel { .. } => {}
            Request::StartNamedTunnel => {}
            Request::StopNamedTunnel => {}
            Request::DeleteNamedTunnel { .. } => {}
            Request::ListGroups => {}
            Request::CreateGroup { .. } => {}
            Request::DeleteGroup { .. } => {}
            Request::SetGroupOrder { .. } => {}
            Request::SetSiteGroup { .. } => {}
            Request::RenameGroup { .. } => {}
            Request::SetSymlinkProtection { .. } => {}
            Request::SetFrontController { .. } => {}
            Request::AddProxy { .. } => {}
            Request::RemoveProxy { .. } => {}
            Request::AddProxyRule { .. } => {}
            Request::RemoveProxyRule { .. } => {}
            Request::ListProxies => {}
            Request::SetMcpEnabled { .. } => {}
            Request::SetLanEnabled { .. } => {}
            Request::MintRemoteSetupCode => {}
            Request::TrustBrowsers { .. } => {}
            Request::AddRouteRule { .. } => {}
            Request::RemoveRouteRule { .. } => {}
            Request::ListRoutes => {}
        }
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn touch_every_variant() {
        pin(Request::Ping);
        pin(Request::ListSites);
        pin(Request::Park {
            path: PathBuf::from("/x"),
        });
        pin(Request::Link {
            name: "x".into(),
            path: PathBuf::from("/x"),
        });
        pin(Request::Unlink { name: "x".into() });
        pin(Request::ListParked);
        pin(Request::Unpark { path: "/x".into() });
        pin(Request::SetPhp {
            name: "x".into(),
            version: PhpVersion::new(8, 3),
        });
        pin(Request::SetSecure {
            name: "x".into(),
            secure: true,
        });
        pin(Request::SetWebRoot {
            name: "x".into(),
            path: Some("public".into()),
        });
        pin(Request::AddDomain {
            name: "foo".into(),
            domain: "api.foo.test".into(),
        });
        pin(Request::RemoveDomain {
            name: "foo".into(),
            domain: "api.foo.test".into(),
        });
        pin(Request::SetPrimaryDomain {
            name: "foo".into(),
            domain: "corp.test".into(),
        });
        pin(Request::ResetDomains { name: "foo".into() });
        pin(Request::DaemonInfo);
        pin(Request::InstallPhp {
            version: PhpVersion::new(8, 5),
            confirm_legacy: false,
        });
        pin(Request::SetDefaultPhp {
            version: PhpVersion::new(8, 5),
        });
        pin(Request::ListPhp);
        pin(Request::UpdatePhp {
            version: Some(PhpVersion::new(8, 5)),
        });
        pin(Request::CheckPhpUpdates);
        pin(Request::AvailablePhp);
        pin(Request::SetPhpSettings {
            settings: BTreeMap::new(),
        });
        pin(Request::AddPhpExtension {
            version: PhpVersion::new(8, 5),
            path: "/a/scrypt.so".into(),
            name: None,
            zend: false,
        });
        pin(Request::RemovePhpExtension {
            version: PhpVersion::new(8, 5),
            name: "scrypt".into(),
        });
        pin(Request::ListPhpExtensions);
        pin(Request::RestartPhp {
            version: PhpVersion::new(8, 5),
        });
        pin(Request::RestartAllPhp);
        pin(Request::UninstallPhp {
            version: PhpVersion::new(8, 5),
        });
        pin(Request::Status);
        pin(Request::Diagnose);
        pin(Request::DoctorFix);
        pin(Request::RestartDaemon);
        pin(Request::ListServices);
        pin(Request::AvailableServices);
        pin(Request::AvailableWordpressVersions);
        pin(Request::MintWordpressLoginToken {
            site: "blog".into(),
        });
        pin(Request::SetWordpressAutoLogin {
            name: "blog".into(),
            enabled: true,
            user: Some("admin".into()),
        });
        pin(Request::WordpressAdminUsers {
            site: "blog".into(),
        });
        pin(Request::InstallService {
            service: "redis".into(),
            version: "8".into(),
        });
        pin(Request::UninstallService {
            service: "redis".into(),
            version: "8".into(),
            purge: false,
        });
        pin(Request::StartService {
            service: "redis".into(),
        });
        pin(Request::StopService {
            service: "redis".into(),
        });
        pin(Request::RestartService {
            service: "redis".into(),
        });
        pin(Request::SetServicePort {
            service: "redis".into(),
            port: 6380,
        });
        pin(Request::SetServiceOverrides {
            service: "mysql".into(),
            overrides: BTreeMap::new(),
        });
        pin(Request::ServiceOverrides {
            service: "mysql".into(),
        });
        pin(Request::ServiceLogs {
            service: "redis".into(),
            lines: 100,
        });
        pin(Request::CreateDatabase {
            service: "mysql".into(),
            name: "app".into(),
        });
        pin(Request::ListDatabases {
            service: "mysql".into(),
        });
        pin(Request::DropDatabase {
            service: "mysql".into(),
            name: "app".into(),
        });
        pin(Request::BackupDatabase {
            service: "mysql".into(),
            name: "app".into(),
            path: PathBuf::from("/x/app.sql"),
        });
        pin(Request::RestoreDatabase {
            service: "mysql".into(),
            name: "app".into(),
            path: PathBuf::from("/x/app.sql"),
        });
        pin(Request::ChangeServiceVersion {
            service: "redis".into(),
            version: "9.1.0".into(),
        });
        pin(Request::ListDumps { since_id: 0 });
        pin(Request::ClearDumps);
        pin(Request::DeleteDump { id: 1 });
        pin(Request::SetDumpsEnabled { enabled: true });
        pin(Request::SetDumpsPort { port: 2304 });
        pin(Request::SetDumpFeature {
            feature: "queries".into(),
            enabled: true,
        });
        pin(Request::SetDumpsPersist { persist: true });
        pin(Request::DumpsStatus);
        pin(Request::ListMails);
        pin(Request::GetMail {
            id: "000001".into(),
        });
        pin(Request::ClearMails);
        pin(Request::DeleteMails {
            ids: vec!["000001".into()],
        });
        pin(Request::MarkMailsRead {
            ids: vec!["000001".into()],
        });
        pin(Request::SetMailPort { port: 2525 });
        pin(Request::SetFallbackPorts {
            http: 8080,
            https: 8443,
        });
        pin(Request::SetMailEnabled { enabled: true });
        pin(Request::ListTools);
        pin(Request::InstallTool {
            tool: "node".into(),
        });
        pin(Request::UninstallTool {
            tool: "node".into(),
        });
        pin(Request::InstallToolStreamed {
            tool: "laravel".into(),
        });
        pin(Request::CreateSite {
            spec: crate::base::CreateSiteSpec {
                name: "blog".into(),
                parent_dir: PathBuf::from("/srv"),
                php: PhpVersion::new(8, 4),
                secure: true,
                framework: crate::base::Framework::Laravel {
                    options: laravel_options_fixture(),
                },
            },
        });
        pin(Request::JobStatus {
            job_id: "j1".into(),
            cursor: 0,
        });
        pin(Request::JobCancel {
            job_id: "j1".into(),
        });
        pin(Request::CheckUpdate {
            channel: Some(crate::base::Channel::Edge),
        });
        pin(Request::CachedUpdateStatus);
        pin(Request::SetUpdateChannel {
            channel: crate::base::Channel::Stable,
        });
        pin(Request::StageUpdate { channel: None });
        pin(Request::InstallCloudflaredStreamed);
        pin(Request::StartQuickTunnel { site: "app".into() });
        pin(Request::StopTunnel { site: "app".into() });
        pin(Request::TunnelStatus);
        pin(Request::CloudflaredLogin);
        pin(Request::CreateNamedTunnel {
            name: "mysite".into(),
        });
        pin(Request::ListNamedTunnels);
        pin(Request::RouteTunnelDns {
            tunnel: "mysite".into(),
            hostname: "app.example.com".into(),
        });
        pin(Request::SetSiteTunnel {
            site: "app".into(),
            hostname: Some("app.example.com".into()),
        });
        pin(Request::StartNamedTunnel);
        pin(Request::StopNamedTunnel);
        pin(Request::DeleteNamedTunnel {
            name: "mysite".into(),
        });
        pin(Request::ListGroups);
        pin(Request::CreateGroup {
            name: "Blog".into(),
        });
        pin(Request::DeleteGroup {
            name: "Blog".into(),
        });
        pin(Request::SetGroupOrder {
            order: vec!["Blog".into(), "Shop".into()],
        });
        pin(Request::SetSiteGroup {
            site: "app".into(),
            group: Some("Blog".into()),
        });
        pin(Request::RenameGroup {
            from: "Blog".into(),
            to: "Journal".into(),
        });
        pin(Request::SetSymlinkProtection { enabled: true });
        pin(Request::SetFrontController {
            name: "blog".to_owned(),
            enabled: true,
        });
        pin(Request::AddProxy {
            name: "reverb".to_owned(),
            url: "http://localhost:8080".to_owned(),
        });
        pin(Request::RemoveProxy {
            name: "reverb".to_owned(),
        });
        pin(Request::AddProxyRule {
            site: "app".to_owned(),
            prefix: "/app".to_owned(),
            url: "http://127.0.0.1:8080".to_owned(),
        });
        pin(Request::RemoveProxyRule {
            site: "app".to_owned(),
            prefix: "/app".to_owned(),
        });
        pin(Request::ListProxies);
        pin(Request::AddRouteRule {
            site: "portal".to_owned(),
            prefix: "/api".to_owned(),
            target: "api/index.php".to_owned(),
        });
        pin(Request::RemoveRouteRule {
            site: "portal".to_owned(),
            prefix: "/api".to_owned(),
        });
        pin(Request::ListRoutes);
        pin(Request::SetMcpEnabled { enabled: true });
        pin(Request::SetLanEnabled { enabled: true });
        pin(Request::MintRemoteSetupCode);
    }

    fn laravel_options_fixture() -> crate::base::LaravelOptions {
        crate::base::LaravelOptions {
            starter_kit: crate::base::StarterKit::React,
            auth: crate::base::AuthProvider::Laravel,
            livewire_class_components: false,
            teams: false,
            testing: crate::base::Testing::Pest,
            database: crate::base::Database::Sqlite,
            js: crate::base::JsRuntime::Npm,
            git: true,
            boost: false,
        }
    }
}
