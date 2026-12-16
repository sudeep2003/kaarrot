use std::net::SocketAddr;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use kaarrot_core::domain::PhpVersion;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusReport {
    pub daemon_pid: u32,
    pub uptime_secs: u64,
    pub daemon_rss_bytes: Option<u64>,
    pub tld: String,
    pub http: PortStatus,
    pub https: PortStatus,
    pub dns_addr: SocketAddr,
    pub ca: CaStatus,
    pub resolver_installed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port_redirect: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foreign_web_listener: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolver_backup: Option<String>,
    pub default_php: PhpVersion,
    pub php: Vec<PhpPoolStatus>,
    pub sites: SiteCounts,
    pub load_avg: Option<[u32; 3]>,
    #[serde(default)]
    pub daemon_version: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub services: Vec<ServiceStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mail: Option<MailStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_unbound: Option<UnboundWeb>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dns_unbound: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boot_id: Option<u64>,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub shared_sites: u32,
    #[serde(default = "default_true")]
    pub symlink_protection: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shadows: Vec<DomainShadow>,
    #[serde(default)]
    pub mcp_enabled: bool,
    #[serde(default)]
    pub lan_enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lan_ip: Option<std::net::Ipv4Addr>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lan_setup_bound: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port_redirect_targets: Option<PortRedirectTargets>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lan_redirect_targets: Option<PortRedirectTargets>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortRedirectTargets {
    pub http: u16,
    pub https: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DomainShadow {
    pub site: String,
    pub shadowed_by: String,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_zero_u32(n: &u32) -> bool {
    *n == 0
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnboundWeb {
    pub http: u16,
    pub https: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailStatus {
    pub enabled: bool,
    pub port: u16,
    pub listening: bool,
    pub count: u32,
    #[serde(default)]
    pub unread: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailSummary {
    pub id: String,
    pub from: String,
    pub to: Vec<String>,
    pub subject: String,
    pub date_epoch: u64,
    #[serde(default)]
    pub read: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailHeader {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailAttachment {
    pub filename: String,
    pub content_type: String,
    pub size: usize,
    pub data: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailDetail {
    pub id: String,
    pub from: String,
    pub to: Vec<String>,
    pub subject: String,
    pub date_epoch: u64,
    pub headers: Vec<MailHeader>,
    pub html_body: Option<String>,
    pub text_body: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<MailAttachment>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortStatus {
    pub requested: u16,
    pub bound: u16,
    pub fell_back: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaStatus {
    pub path: PathBuf,
    pub fingerprint: String,
    pub trusted_system: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub php_trusts_ca: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser_trust: Option<BrowserTrust>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum BrowserTrust {
    Trusted,
    Untrusted,
    ToolMissing,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiteCounts {
    pub parked: usize,
    pub linked: usize,
    pub secured: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhpPoolStatus {
    pub version: PhpVersion,
    pub installed_patch: Option<String>,
    pub state: PoolRunState,
    pub pid: Option<u32>,
    pub listen: Option<String>,
    pub rss_bytes: Option<u64>,
    pub update_available: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PoolRunState {
    Running,
    Stopped,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ServiceRunState {
    Running,
    Stopped,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceStatus {
    pub service: String,
    pub display_name: String,
    pub installed_versions: Vec<String>,
    pub selected_version: Option<String>,
    pub state: ServiceRunState,
    pub pid: Option<u32>,
    pub listen: Option<String>,
    pub port: u16,
    pub enabled: bool,
    pub supports_databases: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub type_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub supports_overrides: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddableServiceType {
    pub type_id: String,
    pub display_name: String,
    pub multiplicity: String,
    pub requires_site: bool,
    pub requires_version: bool,
    pub already_installed: bool,
    pub available_versions: Vec<String>,
    pub default_port: u16,
    pub suggested_port: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceAvailability {
    pub service: String,
    pub available: Vec<String>,
    pub installed: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WordPressVersionInfo {
    pub branch: String,
    pub latest: String,
    pub min_php: PhpVersion,
    pub max_php: PhpVersion,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DatabaseSummary {
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolStatus {
    pub id: String,
    pub display_name: String,
    pub installed: bool,
    pub version: Option<String>,
    pub binaries: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub external: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagnosis {
    pub code: DiagnosisCode,
    pub severity: Severity,
    pub title: String,
    pub detail: String,
    pub remedy: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Severity {
    Ok,
    Warn,
    Fail,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum DiagnosisCode {
    DaemonDown,
    PortFallback,
    WebPortsUnbound,
    ForeignWebListener,
    DnsPortUnbound,
    CaNotTrusted,
    CaNotTrustedByBrowsers,
    ResolverNotInstalled,
    NoPhpInstalled,
    DefaultPhpNotInstalled,
    FpmPoolFailed,
    PhpUpdateAvailable,
    ServiceFailed,
    NoSites,
    ResolverBackupSaved,
    BinDirNotOnPath,
    PhpCaNotTrusted,
    SymlinkProtectionDisabled,
    DomainShadowed,
    PortRedirectStale,
    LanRedirectStale,
    ServiceOverrideInvalid,
    VcRuntimeMissing,
    AllGood,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FixReport {
    pub performed: Vec<FixResult>,
    pub manual: Vec<Diagnosis>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FixResult {
    pub code: DiagnosisCode,
    pub ok: bool,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum TunnelKind {
    Quick,
    Named,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum TunnelRunState {
    Running,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TunnelInfo {
    pub site: String,
    pub kind: TunnelKind,
    pub state: TunnelRunState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hostname: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NamedTunnelMeta {
    pub name: String,
    pub uuid: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiteHostname {
    pub site: String,
    pub hostname: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CloudflaredSource {
    Managed,
    System,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudflaredStatus {
    pub installed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<CloudflaredSource>,
    #[serde(default)]
    pub logged_in: bool,
}
