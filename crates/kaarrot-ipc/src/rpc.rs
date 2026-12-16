use serde::{Deserialize, Serialize};

use crate::event::Event;
use crate::types::{CreateProjectInput, DbEngine, UpdateProjectInput, WatcherConfig};

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(tag = "method", content = "params", rename_all = "snake_case")]
pub enum Request {
    Ping,
    Version,
    Hello { client_version: String },
    Shutdown,
    ForgetSystemChanges,
    GetLogDir,
    Doctor,

    GetStatus,
    StartService { name: String },
    StopService { name: String },
    RestartService { name: String },
    StartAll,
    StopAll,

    GetSystemMetrics,

    GetProjects,
    CreateProject { input: CreateProjectInput },
    UpdateProject { input: UpdateProjectInput },
    DeleteProject { id: String },
    ListWordpressLoginCapable,
    WordpressLoginUrl { id: String },
    WordpressAdminUsers { id: String },

    ListAppTemplates,
    AvailableWordpressVersions,
    ShouldShowMkcertExplainer,
    AcknowledgeMkcertExplainer,

    ListCerts,
    GetCertDetails { host: String },
    GetRootCaTrusted,
    TrustRootCa,
    RenewCert { domain: String },

    GetSetting { key: String },
    SetSetting { key: String, value: String },

    ReadProjectEnv { id: String },
    WriteProjectEnv { id: String, content: String },
    ReadPhpUserIni,
    WritePhpUserIni { content: String },

    ReadServiceConfig { service: String },
    WriteServiceConfig { service: String, content: String },
    ReadServiceDefaultConfig { service: String },
    ResetServiceConfig { service: String },

    GetPhpVersions,
    SwitchPhp { version: String, project_id: Option<String> },

    ListPhpExtensions { version: String },
    SetPhpExtension {
        version: String,
        name: String,
        enabled: bool,
    },

    NodeList,
    NodeUse { version: String, project_id: Option<String> },
    DetectProjectNode { id: String },
    CheckProjectPhp { id: String, php_version: String },

    ListAvailableBinaries,
    GetBinaries,
    InstallBinary { name: String },
    ReinstallBinary { name: String },
    RemoveBinary { name: String },

    DbList(Option<DbTarget>),
    DbCreate {
        name: String,
        #[serde(default)]
        engine: DbEngine,
    },
    DbDrop {
        name: String,
        #[serde(default)]
        engine: DbEngine,
    },
    DbBackupNow {
        folder: String,
        keep: u32,
        #[serde(default)]
        engine: DbEngine,
    },

    ListExternalClients,
    DetectExternalClient { name: String },
    LaunchExternalClient {
        name: String,
        #[serde(default)]
        engine: DbEngine,
    },
    OpenExternalClientDownload { name: String },
    OpenUrl { url: String },

    RunTool {
        project_id: String,
        program: String,
        args: Vec<String>,
    },
    PrepareTool {
        project_id: String,
        program: String,
        args: Vec<String>,
    },

    StartTunnel {
        project_id: String,
        provider: kaarrot_core::TunnelProvider,
    },
    StopTunnel { project_id: String },
    ListTunnels,
    SetNgrokToken { token: String },

    ListWorkers { project_id: String },
    SetWorkerEnabled {
        project_id: String,
        kind: kaarrot_core::WorkerKind,
        enabled: bool,
    },
    SetWorkerArgs {
        project_id: String,
        kind: kaarrot_core::WorkerKind,
        extra_args: String,
    },
    StartWorker {
        project_id: String,
        kind: kaarrot_core::WorkerKind,
    },
    StopWorker {
        project_id: String,
        kind: kaarrot_core::WorkerKind,
    },
    RestartWorker {
        project_id: String,
        kind: kaarrot_core::WorkerKind,
    },
    TailWorkerLog {
        project_id: String,
        kind: kaarrot_core::WorkerKind,
        #[serde(default = "default_tail_lines")]
        lines: u32,
    },

    GetWatcher,
    SetWatcher { config: WatcherConfig },

    GetXdebug,
    SetXdebug { enabled: bool },
    XdebugStatus,
    InstallXdebug,
    RemoveXdebug,

    MailpitMessages,
    MailpitMessage { id: String },
    MailpitMessageRaw { id: String },
    MailpitClearAll,
    MailpitDelete { id: String },

    InstallBinaryJob { name: String },
    ReinstallBinaryJob { name: String },
    InstallPhpJob { version: String },
    SwitchPhpJob {
        version: String,
        project_id: Option<String>,
    },
    SetXdebugJob { enabled: bool },
    JobStatus {
        job_id: JobId,
        #[serde(default)]
        cursor: u64,
    },
    JobCancel { job_id: JobId },

    CachedUpdateStatus,
    CheckUpdate {
        #[serde(default)]
        channel: Option<UpdateChannel>,
    },
    SetUpdateChannel { channel: UpdateChannel },
    StageUpdate {
        #[serde(default)]
        channel: Option<UpdateChannel>,
    },

    LanSetupStart {
        #[serde(default)]
        port: Option<u16>,
    },
    LanSetupStop,
    LanSetupStatus,

    ListDumps {
        #[serde(default)]
        since_id: u64,
    },
    ClearDumps,
    DumpsStatus,
    SetDumpCapture { enabled: bool },
}

fn default_tail_lines() -> u32 {
    100
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct DumpsPage {
    pub events: Vec<crate::base::DumpEvent>,
    pub removed_ids: Vec<u64>,
    pub counts: crate::base::DumpCounts,
    pub latest_id: u64,
    pub min_live_id: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct DumpsInfo {
    pub enabled: bool,
    pub listening: bool,
    pub endpoint: String,
    pub script_path: String,
    pub php_running: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct LanSetupInfo {
    pub url: String,
    pub lan_ip: String,
    pub port: u16,
    pub ca_path: String,
    pub ca_sha256: String,
    pub ca_fingerprint_sha256: String,
    pub expires_in_secs: u64,
    pub site_http_reachable: bool,
    pub site_https_reachable: bool,
    pub notes: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum UpdateChannel {
    #[default]
    Stable,
    Edge,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UpdateSource {
    Live,
    Cached,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct UpdateStatus {
    pub current: String,
    pub latest_stable: Option<String>,
    pub latest_edge: Option<String>,
    pub channel: UpdateChannel,
    pub available: bool,
    pub target: Option<String>,
    pub ahead_of_stable: bool,
    pub source: UpdateSource,
    pub checked_at_epoch: Option<u64>,
    pub blocked_reason: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StagedUpdateKind {
    WindowsZip,
    AppTarGz,
    Deb,
    Pacman,
    Rpm,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct StagedUpdate {
    pub path: String,
    pub signature_path: String,
    pub version: String,
    pub kind: StagedUpdateKind,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct XdebugInfo {
    pub php_version: String,
    pub php_build: String,
    pub xdebug_version: String,
    pub dll_path: String,
    pub installed: bool,
    pub source_url: String,
    pub sha256: String,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unavailable_for: Vec<String>,
}

pub type JobId = String;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

impl JobState {
    pub fn is_terminal(self) -> bool {
        !matches!(self, JobState::Running)
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct JobStarted {
    pub job_id: JobId,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct JobProgress {
    pub job_id: JobId,
    pub state: JobState,
    pub phase: String,
    pub log: Vec<String>,
    pub next_cursor: u64,
    pub error: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ClientMessage {
    pub id: u64,
    #[serde(flatten)]
    pub request: Request,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ServerMessage {
    Response {
        id: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ok: Option<serde_json::Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        err: Option<String>,
    },
    Event {
        #[serde(flatten)]
        event: Event,
    },
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DbTarget {
    #[serde(default)]
    pub engine: DbEngine,
}

impl Request {
    #[must_use]
    pub const fn db_list(engine: DbEngine) -> Self {
        Self::DbList(Some(DbTarget { engine }))
    }
}

impl ServerMessage {
    pub fn ok(id: u64, value: serde_json::Value) -> Self {
        ServerMessage::Response {
            id,
            ok: Some(value),
            err: None,
        }
    }

    pub fn err(id: u64, message: impl Into<String>) -> Self {
        ServerMessage::Response {
            id,
            ok: None,
            err: Some(message.into()),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn database_requests_default_to_mysql() {
        let bare: ClientMessage =
            serde_json::from_value(serde_json::json!({ "id": 1, "method": "db_list" })).unwrap();
        let engine = |r: &Request| match r {
            Request::DbList(target) => target.unwrap_or_default().engine,
            _ => panic!("not a db_list: {r:?}"),
        };
        assert_eq!(engine(&bare.request), DbEngine::Mysql);
        let maria = ClientMessage { id: 4, request: Request::db_list(DbEngine::Mariadb) };
        let wire = serde_json::to_value(&maria).unwrap();
        assert_eq!(wire.get("params"), Some(&serde_json::json!({ "engine": "mariadb" })));
        let back: ClientMessage = serde_json::from_value(wire).unwrap();
        assert_eq!(engine(&back.request), DbEngine::Mariadb);

        let old: ClientMessage = serde_json::from_value(serde_json::json!({
            "id": 2, "method": "db_create", "params": { "name": "shop" }
        }))
        .unwrap();
        assert!(matches!(
            old.request,
            Request::DbCreate { ref name, engine: DbEngine::Mysql } if name == "shop"
        ));

        let launch: ClientMessage = serde_json::from_value(serde_json::json!({
            "id": 5, "method": "launch_external_client", "params": { "name": "heidisql" }
        }))
        .unwrap();
        assert!(matches!(
            launch.request,
            Request::LaunchExternalClient { ref name, engine: DbEngine::Mysql } if name == "heidisql"
        ));
        let launch_pg = ClientMessage {
            id: 6,
            request: Request::LaunchExternalClient { name: "dbeaver".into(), engine: DbEngine::Postgres },
        };
        assert_eq!(
            serde_json::to_value(&launch_pg).unwrap().get("params"),
            Some(&serde_json::json!({ "name": "dbeaver", "engine": "postgres" }))
        );

        let pg = ClientMessage {
            id: 3,
            request: Request::DbDrop { name: "shop".into(), engine: DbEngine::Postgres },
        };
        assert_eq!(
            serde_json::to_value(&pg).unwrap(),
            serde_json::json!({
                "id": 3,
                "method": "db_drop",
                "params": { "name": "shop", "engine": "postgres" }
            })
        );
    }

    #[test]
    fn job_requests_use_the_live_envelope() {
        let msg = ClientMessage {
            id: 7,
            request: Request::InstallBinaryJob {
                name: "mkcert".into(),
            },
        };
        assert_eq!(
            serde_json::to_value(&msg).unwrap(),
            serde_json::json!({
                "id": 7,
                "method": "install_binary_job",
                "params": { "name": "mkcert" }
            })
        );
    }

    #[test]
    fn the_wordpress_reads_use_the_live_envelope() {
        let msg = ClientMessage {
            id: 3,
            request: Request::WordpressAdminUsers { id: "p1".into() },
        };
        assert_eq!(
            serde_json::to_value(&msg).unwrap(),
            serde_json::json!({
                "id": 3,
                "method": "wordpress_admin_users",
                "params": { "id": "p1" }
            })
        );

        let msg = ClientMessage {
            id: 4,
            request: Request::AvailableWordpressVersions,
        };
        assert_eq!(
            serde_json::to_value(&msg).unwrap(),
            serde_json::json!({ "id": 4, "method": "available_wordpress_versions" })
        );
    }

    #[test]
    fn the_login_url_request_shape_is_unchanged() {
        let line = r#"{"id":1,"method":"wordpress_login_url","params":{"id":"p1"}}"#;
        let msg: ClientMessage = serde_json::from_str(line).unwrap();
        match msg.request {
            Request::WordpressLoginUrl { id } => assert_eq!(id, "p1"),
            other => panic!("expected WordpressLoginUrl, got {other:?}"),
        }
    }

    #[test]
    fn the_tunnel_and_extension_requests_use_the_live_envelope() {
        let msg = ClientMessage {
            id: 5,
            request: Request::StartTunnel {
                project_id: "p1".into(),
                provider: kaarrot_core::TunnelProvider::Ngrok,
            },
        };
        assert_eq!(
            serde_json::to_value(&msg).unwrap(),
            serde_json::json!({
                "id": 5,
                "method": "start_tunnel",
                "params": { "project_id": "p1", "provider": "ngrok" }
            })
        );
        let line = r#"{"id":6,"method":"set_php_extension","params":{"version":"8.4","name":"intl","enabled":true}}"#;
        let msg: ClientMessage = serde_json::from_str(line).unwrap();
        assert!(matches!(msg.request, Request::SetPhpExtension { enabled: true, .. }));
        let line = r#"{"id":7,"method":"remove_binary","params":{"name":"php-8.3"}}"#;
        let msg: ClientMessage = serde_json::from_str(line).unwrap();
        assert!(matches!(msg.request, Request::RemoveBinary { .. }));
        let line = r#"{"id":8,"method":"list_tunnels"}"#;
        let msg: ClientMessage = serde_json::from_str(line).unwrap();
        assert!(matches!(msg.request, Request::ListTunnels));
    }

    #[test]
    fn the_worker_requests_use_the_live_envelope() {
        let msg = ClientMessage {
            id: 9,
            request: Request::SetWorkerEnabled {
                project_id: "p1".into(),
                kind: kaarrot_core::WorkerKind::Horizon,
                enabled: true,
            },
        };
        assert_eq!(
            serde_json::to_value(&msg).unwrap(),
            serde_json::json!({
                "id": 9,
                "method": "set_worker_enabled",
                "params": { "project_id": "p1", "kind": "horizon", "enabled": true }
            })
        );
        let line = r#"{"id":10,"method":"tail_worker_log","params":{"project_id":"p1","kind":"queue"}}"#;
        let msg: ClientMessage = serde_json::from_str(line).unwrap();
        match msg.request {
            Request::TailWorkerLog { kind, lines, .. } => {
                assert_eq!(kind, kaarrot_core::WorkerKind::Queue);
                assert_eq!(lines, 100);
            }
            other => panic!("expected TailWorkerLog, got {other:?}"),
        }
        let line = r#"{"id":11,"method":"list_workers","params":{"project_id":"p1"}}"#;
        let msg: ClientMessage = serde_json::from_str(line).unwrap();
        assert!(matches!(msg.request, Request::ListWorkers { .. }));
    }

    #[test]
    fn job_status_cursor_defaults_to_zero() {
        let line = r#"{"id":1,"method":"job_status","params":{"job_id":"job-0"}}"#;
        let msg: ClientMessage = serde_json::from_str(line).unwrap();
        match msg.request {
            Request::JobStatus { job_id, cursor } => {
                assert_eq!(job_id, "job-0");
                assert_eq!(cursor, 0);
            }
            other => panic!("expected JobStatus, got {other:?}"),
        }
    }

    #[test]
    fn the_update_requests_use_the_live_envelope() {
        let msg = ClientMessage {
            id: 9,
            request: Request::CheckUpdate { channel: None },
        };
        assert_eq!(
            serde_json::to_value(&msg).unwrap(),
            serde_json::json!({ "id": 9, "method": "check_update", "params": { "channel": null } })
        );

        let line = r#"{"id":2,"method":"check_update","params":{}}"#;
        let msg: ClientMessage = serde_json::from_str(line).unwrap();
        assert!(matches!(
            msg.request,
            Request::CheckUpdate { channel: None }
        ));

        let err = serde_json::from_str::<ClientMessage>(r#"{"id":2,"method":"check_update"}"#)
            .unwrap_err()
            .to_string();
        assert!(err.contains("params"), "{err}");

        let line = r#"{"id":3,"method":"set_update_channel","params":{"channel":"edge"}}"#;
        let msg: ClientMessage = serde_json::from_str(line).unwrap();
        match msg.request {
            Request::SetUpdateChannel { channel } => assert_eq!(channel, UpdateChannel::Edge),
            other => panic!("expected SetUpdateChannel, got {other:?}"),
        }

        let line = r#"{"id":4,"method":"cached_update_status"}"#;
        let msg: ClientMessage = serde_json::from_str(line).unwrap();
        assert!(matches!(msg.request, Request::CachedUpdateStatus));
    }

    #[test]
    fn update_status_round_trips_with_every_field() {
        let status = UpdateStatus {
            current: "0.1.0".into(),
            latest_stable: Some("2.0.5".into()),
            latest_edge: Some("2.1.0-rc.1".into()),
            channel: UpdateChannel::Edge,
            available: true,
            target: Some("2.1.0-rc.1".into()),
            ahead_of_stable: false,
            source: UpdateSource::Live,
            checked_at_epoch: Some(1_719_445_200),
            blocked_reason: Some("placeholder key".into()),
        };
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(json.get("channel").and_then(|v| v.as_str()), Some("edge"));
        assert_eq!(json.get("source").and_then(|v| v.as_str()), Some("live"));
        assert_eq!(
            json.get("blocked_reason").and_then(|v| v.as_str()),
            Some("placeholder key")
        );
        assert_eq!(
            serde_json::from_value::<UpdateStatus>(json).unwrap(),
            status
        );

        let staged = StagedUpdate {
            path: r"C:\cache\update\Kaarrot_Windows_x86_64_v2-0-2.zip".into(),
            signature_path: r"C:\cache\update\Kaarrot_Windows_x86_64_v2-0-2.zip.minisig".into(),
            version: "2.0.2".into(),
            kind: StagedUpdateKind::WindowsZip,
        };
        let json = serde_json::to_value(&staged).unwrap();
        assert_eq!(
            json.get("kind").and_then(|v| v.as_str()),
            Some("windows_zip")
        );
        assert_eq!(serde_json::from_value::<StagedUpdate>(json).unwrap(), staged);
    }

    #[test]
    fn job_state_is_snake_case_on_the_wire() {
        for (state, expected) in [
            (JobState::Running, "running"),
            (JobState::Succeeded, "succeeded"),
            (JobState::Failed, "failed"),
            (JobState::Cancelled, "cancelled"),
        ] {
            assert_eq!(serde_json::to_value(state).unwrap(), expected);
        }
        assert!(!JobState::Running.is_terminal());
        assert!(JobState::Cancelled.is_terminal());
    }

    #[test]
    fn job_progress_round_trips() {
        let p = JobProgress {
            job_id: "job-3".into(),
            state: JobState::Failed,
            phase: "Downloading".into(),
            log: vec!["a".into(), "b".into()],
            next_cursor: 2,
            error: Some("boom".into()),
        };
        let back: JobProgress = serde_json::from_value(serde_json::to_value(&p).unwrap()).unwrap();
        assert_eq!(back.job_id, "job-3");
        assert_eq!(back.state, JobState::Failed);
        assert_eq!(back.next_cursor, 2);
        assert_eq!(back.error.as_deref(), Some("boom"));
        assert_eq!(back.log, ["a", "b"]);
    }
}
