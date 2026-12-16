pub mod domain;

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ServiceStatus {
    pub name: String,
    pub display_name: String,
    pub running: bool,
    pub port: Option<u16>,
    pub pid: Option<u32>,
    pub memory_mb: Option<u64>,
    pub uptime_secs: Option<u64>,
    pub version: Option<String>,
    #[serde(default)]
    pub conflict: bool,
}

impl ServiceStatus {
    pub fn stopped(name: &str, display_name: &str, port: u16) -> Self {
        Self {
            name: name.into(),
            display_name: display_name.into(),
            running: false,
            port: Some(port),
            pid: None,
            memory_mb: None,
            uptime_secs: None,
            version: None,
            conflict: false,
        }
    }

    pub fn adopted_running(name: &str, display_name: &str, port: u16, pid: u32) -> Self {
        Self {
            name: name.into(),
            display_name: display_name.into(),
            running: true,
            port: Some(port),
            pid: Some(pid),
            memory_mb: None,
            uptime_secs: None,
            version: None,
            conflict: false,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ServiceError {
    pub name: String,
    pub message: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct BulkResult {
    pub statuses: Vec<ServiceStatus>,
    pub errors: Vec<ServiceError>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LogLevel {
    Debug,
    #[default]
    Info,
    Notice,
    Warn,
    Error,
}

impl LogLevel {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Debug => "debug",
            Self::Info => "info",
            Self::Notice => "notice",
            Self::Warn => "warn",
            Self::Error => "error",
        }
    }

    #[must_use]
    pub fn from_wire(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "debug" | "trace" => Self::Debug,
            "notice" => Self::Notice,
            "warn" | "warning" => Self::Warn,
            "error" | "err" | "fatal" | "crit" | "critical" | "emerg" | "emergency" | "alert" => {
                Self::Error
            }
            _ => Self::Info,
        }
    }
}

impl std::fmt::Display for LogLevel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.pad(self.as_str())
    }
}

impl Serialize for LogLevel {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for LogLevel {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(d)?;
        Ok(Self::from_wire(&raw))
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct LogLine {
    pub service: String,
    pub level: LogLevel,
    pub message: String,
    pub timestamp: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub domain: String,
    pub php_version: String,
    pub root_path: String,
    pub ssl_enabled: bool,
    pub public_dir: Option<String>,
    pub app_type: String,
    pub created_database: Option<String>,
    #[serde(default)]
    pub created_database_engine: Option<DbEngine>,
    pub setup_options: Option<String>,
    pub install_status: String,
    #[serde(default)]
    pub extra_domains: Vec<String>,
    #[serde(default)]
    pub node_version: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct CreateProjectInput {
    pub name: String,
    pub php_version: String,
    pub root_path: Option<String>,
    pub ssl_enabled: Option<bool>,
    pub app_type: Option<String>,
    pub wordpress: Option<WordPressSetupOptions>,
    #[serde(default)]
    pub laravel: Option<LaravelSetupOptions>,
    #[serde(default)]
    pub extra_domains: Option<Vec<String>>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct UpdateProjectInput {
    pub id: String,
    pub name: Option<String>,
    pub php_version: Option<String>,
    pub ssl_enabled: Option<bool>,
    #[serde(default)]
    pub extra_domains: Option<Vec<String>>,
    #[serde(default)]
    pub node_version: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum TunnelProvider {
    Cloudflare,
    Ngrok,
}

impl TunnelProvider {
    #[must_use]
    pub const fn binary(self) -> &'static str {
        match self {
            Self::Cloudflare => "cloudflared",
            Self::Ngrok => "ngrok",
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Cloudflare => "cloudflare",
            Self::Ngrok => "ngrok",
        }
    }
}

impl std::str::FromStr for TunnelProvider {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "cloudflare" | "cloudflared" | "cf" => Ok(Self::Cloudflare),
            "ngrok" => Ok(Self::Ngrok),
            other => Err(format!("unknown tunnel provider `{other}` (use cloudflare or ngrok)")),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct TunnelInfo {
    pub project_id: String,
    pub domain: String,
    pub provider: TunnelProvider,
    pub url: Option<String>,
    pub running: bool,
    pub pid: Option<u32>,
    pub started_at: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
pub struct TunnelOverview {
    pub tunnels: Vec<TunnelInfo>,
    pub cloudflared_installed: bool,
    pub ngrok_installed: bool,
    pub ngrok_token_saved: bool,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum WorkerKind {
    Queue,
    Schedule,
    Horizon,
}

impl WorkerKind {
    pub const ALL: [Self; 3] = [Self::Queue, Self::Schedule, Self::Horizon];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Queue => "queue",
            Self::Schedule => "schedule",
            Self::Horizon => "horizon",
        }
    }

    #[must_use]
    pub const fn artisan_command(self) -> &'static str {
        match self {
            Self::Queue => "queue:work",
            Self::Schedule => "schedule:work",
            Self::Horizon => "horizon",
        }
    }
}

impl std::str::FromStr for WorkerKind {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "queue" | "queue:work" | "worker" => Ok(Self::Queue),
            "schedule" | "schedule:work" | "scheduler" => Ok(Self::Schedule),
            "horizon" => Ok(Self::Horizon),
            other => Err(format!(
                "unknown worker `{other}` (use queue, schedule or horizon)"
            )),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum WorkerState {
    #[default]
    Stopped,
    Starting,
    Running,
    BackingOff,
    Failed,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct WorkerInfo {
    pub project_id: String,
    pub kind: WorkerKind,
    pub enabled: bool,
    pub extra_args: String,
    pub state: WorkerState,
    pub pid: Option<u32>,
    pub uptime_secs: Option<u64>,
    pub restarts: u32,
    pub last_error: Option<String>,
    pub command: String,
    pub blocked: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct PhpExtension {
    pub name: String,
    pub zend: bool,
    pub enabled: bool,
    pub loaded: bool,
    pub locked: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct NodeDetection {
    pub file: Option<String>,
    pub requested: Option<String>,
    pub matched: Option<String>,
    pub node_version: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct PhpCompatibility {
    pub php_version: String,
    pub compatible: bool,
    pub declared: Option<String>,
    pub resolved_min: Option<String>,
    pub warning: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct WordPressSetupOptions {
    #[serde(default = "default_wp_install_mode")]
    pub install_mode: String,
    pub site_title: Option<String>,
    pub admin_user: Option<String>,
    pub admin_password: Option<String>,
    pub admin_email: Option<String>,
    pub blog_public: Option<bool>,
    pub locale: Option<String>,
    #[serde(default)]
    pub core_version: Option<String>,
    #[serde(default)]
    pub pretty_permalinks: Option<bool>,
}

fn default_wp_install_mode() -> String {
    "wpcli".into()
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct WordPressAdminUser {
    pub login: String,
    pub display_name: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct WordPressRelease {
    pub version: String,
    pub branch: String,
    pub status: WordPressReleaseStatus,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WordPressReleaseStatus {
    Latest,
    Outdated,
    Insecure,
}

impl WordPressReleaseStatus {
    #[must_use]
    pub fn from_wire(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "latest" => Self::Latest,
            "insecure" => Self::Insecure,
            _ => Self::Outdated,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub struct LaravelSetupOptions {
    #[serde(default)]
    pub starter_kit: LaravelStarterKit,
    #[serde(default)]
    pub auth: LaravelAuthProvider,
    #[serde(default)]
    pub livewire_class_components: bool,
    #[serde(default)]
    pub teams: bool,
    #[serde(default)]
    pub testing: LaravelTesting,
    #[serde(default)]
    pub database: LaravelDatabase,
    #[serde(default)]
    pub js: LaravelJsRuntime,
    #[serde(default)]
    pub git: bool,
    #[serde(default)]
    pub boost: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LaravelStarterKit {
    #[default]
    None,
    React,
    Vue,
    Livewire,
    Svelte,
    Community(String),
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LaravelAuthProvider {
    #[default]
    Laravel,
    WorkOs,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LaravelTesting {
    #[default]
    Pest,
    PhpUnit,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LaravelDatabase {
    Sqlite,
    #[default]
    Mysql,
    Mariadb,
    Pgsql,
    Sqlsrv,
}

impl LaravelDatabase {
    #[must_use]
    pub const fn server_engine(self) -> Option<DbEngine> {
        match self {
            Self::Mysql => Some(DbEngine::Mysql),
            Self::Mariadb => Some(DbEngine::Mariadb),
            Self::Pgsql => Some(DbEngine::Postgres),
            Self::Sqlite | Self::Sqlsrv => None,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LaravelJsRuntime {
    Npm,
    Bun,
    #[default]
    Skip,
}

impl WordPressSetupOptions {
    pub fn uses_wpcli(&self) -> bool {
        self.install_mode == "wpcli"
    }

    pub fn wants_pretty_permalinks(&self) -> bool {
        self.pretty_permalinks.unwrap_or(true)
    }

    pub fn validate_wpcli(&self) -> Result<(), String> {
        if !self.uses_wpcli() {
            return Ok(());
        }
        if self.site_title.as_ref().is_none_or(|s| s.trim().is_empty()) {
            return Err("WordPress site title is required for automatic install".into());
        }
        if self.admin_user.as_ref().is_none_or(|s| s.trim().is_empty()) {
            return Err("WordPress admin username is required for automatic install".into());
        }
        if self.admin_password.as_ref().is_none_or(|s| s.is_empty()) {
            return Err("WordPress admin password is required for automatic install".into());
        }
        if self.admin_email.as_ref().is_none_or(|s| s.trim().is_empty()) {
            return Err("WordPress admin email is required for automatic install".into());
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct PhpVersion {
    pub version: String,
    pub binary_path: String,
    pub is_active: bool,
    pub installed_at: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct NodeVersion {
    pub version: String,
    pub binary_path: String,
    pub is_active: bool,
    pub installed_at: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct WatcherConfig {
    pub enabled: bool,
    pub dir: Option<String>,
    #[serde(default)]
    pub auto_ssl: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct BinarySpec {
    pub name: String,
    pub version: String,
    pub url: String,
    pub sha256: Option<String>,
    pub archive: ArchiveKind,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum ArchiveKind {
    Zip,
    TarGz,
    Raw,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct InstalledBinary {
    pub name: String,
    pub version: String,
    pub install_path: String,
    pub installed_at: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct InstallProgress {
    pub name: String,
    pub progress_pct: u8,
    #[serde(default)]
    pub downloaded_bytes: u64,
    #[serde(default)]
    pub total_bytes: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct AppTemplate {
    pub id: String,
    pub display_name: String,
    pub description: String,
    pub public_dir: Option<String>,
    pub min_php: String,
    pub requires_composer: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct AppInstallProgress {
    pub app_type: String,
    pub message: String,
    pub progress_pct: u8,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct CommandOutput {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct SystemCleanup {
    pub hosts_entries_removed: usize,
    pub ca_untrusted: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct HelloReply {
    pub daemon_version: String,
    pub same_version: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub daemon_build: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ToolPlan {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: String,
    pub env: Vec<(String, String)>,
    pub path_prefix: Vec<String>,
    pub search_path: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct SslCert {
    pub name: String,
    pub host: String,
    pub state: String,
    pub expiry: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct CertDetails {
    pub issuer: String,
    pub subject: String,
    pub valid_from: String,
    pub valid_to: String,
    pub serial: String,
    pub fingerprint: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct SystemMetrics {
    pub cpu: f32,
    pub ram_used_mb: u64,
    pub ram_total_mb: u64,
    pub disk: f32,
    pub uptime_secs: u64,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum DbEngine {
    #[default]
    Mysql,
    Mariadb,
    Postgres,
}

impl DbEngine {
    pub const ALL: [Self; 3] = [Self::Mysql, Self::Mariadb, Self::Postgres];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Mysql => "mysql",
            Self::Mariadb => "mariadb",
            Self::Postgres => "postgres",
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Mysql => "MySQL",
            Self::Mariadb => "MariaDB",
            Self::Postgres => "PostgreSQL",
        }
    }

    #[must_use]
    pub const fn default_port(self) -> u16 {
        match self {
            Self::Mysql => 3306,
            Self::Mariadb => 3307,
            Self::Postgres => 5432,
        }
    }
}

impl std::str::FromStr for DbEngine {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "mysql" => Ok(Self::Mysql),
            "mariadb" => Ok(Self::Mariadb),
            "postgres" | "postgresql" | "pgsql" => Ok(Self::Postgres),
            other => Err(format!(
                "unknown database engine `{other}` — use mysql, mariadb or postgres"
            )),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ExternalClientStatus {
    pub name: String,
    pub display_name: String,
    pub installed: bool,
    pub install_path: Option<String>,
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use serde_test::{assert_tokens, Token};

    #[test]
    fn db_engine_wire_spelling_is_the_service_id() {
        for engine in DbEngine::ALL {
            assert_tokens(
                &engine,
                &[Token::UnitVariant { name: "DbEngine", variant: engine.as_str() }],
            );
            assert_eq!(engine.as_str().parse::<DbEngine>(), Ok(engine));
        }
        assert_eq!(DbEngine::default(), DbEngine::Mysql, "absent means MySQL");
        assert_eq!("pgsql".parse::<DbEngine>(), Ok(DbEngine::Postgres));
        assert!("sqlite".parse::<DbEngine>().is_err());
    }

    #[test]
    fn log_level_wire_spelling_round_trips_as_a_plain_string() {
        assert_tokens(&LogLevel::Debug, &[Token::Str("debug")]);
        assert_tokens(&LogLevel::Info, &[Token::Str("info")]);
        assert_tokens(&LogLevel::Notice, &[Token::Str("notice")]);
        assert_tokens(&LogLevel::Warn, &[Token::Str("warn")]);
        assert_tokens(&LogLevel::Error, &[Token::Str("error")]);
    }

    #[test]
    fn log_line_serializes_level_as_a_bare_lowercase_string() {
        let line = LogLine {
            service: "mysql".into(),
            level: LogLevel::Notice,
            message: "ready for connections".into(),
            timestamp: "2026-09-05T18:27:06+00:00".into(),
        };
        let v = serde_json::to_value(&line).unwrap();
        assert_eq!(v["level"], serde_json::json!("notice"));
        assert!(v["level"].is_string(), "level must stay a string on the wire");
    }

    #[test]
    fn unknown_levels_decode_to_info_never_error() {
        for raw in ["\"trace5\"", "\"\"", "\"weird\"", "\"SYSTEM\""] {
            let lvl: LogLevel = serde_json::from_str(raw).unwrap();
            assert_eq!(lvl, LogLevel::Info, "{raw} should decode to info");
        }
    }

    #[test]
    fn from_wire_is_case_insensitive_and_accepts_aliases() {
        assert_eq!(LogLevel::from_wire("WARNING"), LogLevel::Warn);
        assert_eq!(LogLevel::from_wire("  Warn "), LogLevel::Warn);
        assert_eq!(LogLevel::from_wire("ERROR"), LogLevel::Error);
        assert_eq!(LogLevel::from_wire("err"), LogLevel::Error);
        assert_eq!(LogLevel::from_wire("Fatal"), LogLevel::Error);
        assert_eq!(LogLevel::from_wire("crit"), LogLevel::Error);
        assert_eq!(LogLevel::from_wire("emerg"), LogLevel::Error);
        assert_eq!(LogLevel::from_wire("alert"), LogLevel::Error);
        assert_eq!(LogLevel::from_wire("Notice"), LogLevel::Notice);
        assert_eq!(LogLevel::from_wire("trace"), LogLevel::Debug);
        assert_eq!(LogLevel::from_wire("DEBUG"), LogLevel::Debug);
        assert_eq!(LogLevel::from_wire("verbose"), LogLevel::Info);
        assert_eq!(LogLevel::from_wire("note"), LogLevel::Info);
    }

    #[test]
    fn display_honours_width_specs_and_matches_the_wire_spelling() {
        assert_eq!(format!("{:<6}|", LogLevel::Warn), "warn  |");
        assert_eq!(LogLevel::Error.to_string(), LogLevel::Error.as_str());
    }

    #[test]
    fn ordering_runs_least_to_most_severe() {
        assert!(LogLevel::Debug < LogLevel::Info);
        assert!(LogLevel::Info < LogLevel::Notice);
        assert!(LogLevel::Notice < LogLevel::Warn);
        assert!(LogLevel::Warn < LogLevel::Error);
        assert_eq!(LogLevel::default(), LogLevel::Info);
    }
}
