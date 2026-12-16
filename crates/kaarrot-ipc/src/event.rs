use serde::{Deserialize, Serialize};

use crate::types::{
    AppInstallProgress, InstallProgress, LogLine, Project, ServiceStatus, SystemMetrics,
};

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ProjectDeleted {
    pub id: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ProjectSetup {
    pub domain: String,
    pub message: String,
    pub admin_username: Option<String>,
    pub admin_password: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ProjectWarning {
    pub domain: String,
    pub message: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct BinaryInstalled {
    pub name: String,
    pub version: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct BinaryRemoved {
    pub name: String,
    pub version: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct PhpSwitched {
    pub version: String,
    pub project_id: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct DatabaseChanged {
    pub name: String,
    #[serde(default)]
    pub engine: kaarrot_core::DbEngine,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct MailReceived {
    pub id: String,
    pub subject: String,
    pub from: String,
    pub to: Vec<String>,
    pub date_epoch: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct XdebugChanged {
    pub enabled: bool,
    pub installed: bool,
    #[serde(default)]
    pub unavailable_for: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct PhpExtensionsChanged {
    pub version: String,
    pub extensions: Vec<crate::types::PhpExtension>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct TunnelStopped {
    pub project_id: String,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct DaemonStopping {
    pub requested: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(tag = "event", content = "data", rename_all = "snake_case")]
pub enum Event {
    ServiceStarted(ServiceStatus),
    ServiceStopped(ServiceStatus),
    ServiceMetrics(Vec<ServiceStatus>),
    SystemMetrics(SystemMetrics),
    ServiceLog(LogLine),
    ProjectCreated(Project),
    ProjectUpdated(Project),
    ProjectDeleted(ProjectDeleted),
    ProjectSetup(ProjectSetup),
    ProjectWarning(ProjectWarning),
    AppInstall(AppInstallProgress),
    BinaryDownload(InstallProgress),
    BinaryInstalled(BinaryInstalled),
    BinaryRemoved(BinaryRemoved),
    PhpSwitched(PhpSwitched),
    DatabaseCreated(DatabaseChanged),
    DatabaseDropped(DatabaseChanged),
    MailReceived(MailReceived),
    XdebugChanged(XdebugChanged),
    PhpExtensionsChanged(PhpExtensionsChanged),
    TunnelStarted(crate::types::TunnelInfo),
    TunnelStopped(TunnelStopped),
    TunnelProviders(crate::types::TunnelOverview),
    WorkerChanged(crate::types::WorkerInfo),
    DaemonStopping(DaemonStopping),
}

impl Event {
    pub fn tauri_name(&self) -> &'static str {
        match self {
            Event::ServiceStarted(_) => "service:started",
            Event::ServiceStopped(_) => "service:stopped",
            Event::ServiceMetrics(_) => "service:metrics",
            Event::SystemMetrics(_) => "system:metrics",
            Event::ServiceLog(_) => "service:log",
            Event::ProjectCreated(_) => "project:created",
            Event::ProjectUpdated(_) => "project:updated",
            Event::ProjectDeleted(_) => "project:deleted",
            Event::ProjectSetup(_) => "project:setup",
            Event::ProjectWarning(_) => "project:warning",
            Event::AppInstall(_) => "app:install",
            Event::BinaryDownload(_) => "binary:download",
            Event::BinaryInstalled(_) => "binary:installed",
            Event::BinaryRemoved(_) => "binary:removed",
            Event::PhpSwitched(_) => "php:switched",
            Event::DatabaseCreated(_) => "database:created",
            Event::DatabaseDropped(_) => "database:dropped",
            Event::MailReceived(_) => "mail:received",
            Event::XdebugChanged(_) => "xdebug:changed",
            Event::PhpExtensionsChanged(_) => "php:extensions",
            Event::TunnelStarted(_) => "tunnel:started",
            Event::TunnelStopped(_) => "tunnel:stopped",
            Event::TunnelProviders(_) => "tunnel:providers",
            Event::WorkerChanged(_) => "worker:changed",
            Event::DaemonStopping(_) => "daemon:stopping",
        }
    }

    pub fn payload(&self) -> serde_json::Value {
        match self {
            Event::ServiceStarted(s) | Event::ServiceStopped(s) => serde_json::to_value(s),
            Event::ServiceMetrics(v) => serde_json::to_value(v),
            Event::SystemMetrics(m) => serde_json::to_value(m),
            Event::ServiceLog(l) => serde_json::to_value(l),
            Event::ProjectCreated(p) | Event::ProjectUpdated(p) => serde_json::to_value(p),
            Event::ProjectDeleted(p) => serde_json::to_value(p),
            Event::ProjectSetup(p) => serde_json::to_value(p),
            Event::ProjectWarning(p) => serde_json::to_value(p),
            Event::AppInstall(p) => serde_json::to_value(p),
            Event::BinaryDownload(p) => serde_json::to_value(p),
            Event::BinaryInstalled(p) => serde_json::to_value(p),
            Event::BinaryRemoved(p) => serde_json::to_value(p),
            Event::PhpSwitched(p) => serde_json::to_value(p),
            Event::DatabaseCreated(d) | Event::DatabaseDropped(d) => serde_json::to_value(d),
            Event::MailReceived(m) => serde_json::to_value(m),
            Event::XdebugChanged(x) => serde_json::to_value(x),
            Event::PhpExtensionsChanged(x) => serde_json::to_value(x),
            Event::TunnelStarted(t) => serde_json::to_value(t),
            Event::TunnelStopped(t) => serde_json::to_value(t),
            Event::TunnelProviders(o) => serde_json::to_value(o),
            Event::WorkerChanged(w) => serde_json::to_value(w),
            Event::DaemonStopping(p) => serde_json::to_value(p),
        }
        .unwrap_or(serde_json::Value::Null)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn refresh_events_carry_their_payload_under_a_stable_name() {
        let created = Event::DatabaseCreated(DatabaseChanged {
            name: "ab12_shop".into(),
            engine: kaarrot_core::DbEngine::Mariadb,
        });
        assert_eq!(created.tauri_name(), "database:created");
        assert_eq!(created.payload()["name"], "ab12_shop");
        assert_eq!(created.payload()["engine"], "mariadb");

        let dropped = Event::DatabaseDropped(DatabaseChanged {
            name: "ab12_shop".into(),
            engine: kaarrot_core::DbEngine::Mysql,
        });
        assert_eq!(dropped.tauri_name(), "database:dropped");

        let mail = Event::MailReceived(MailReceived {
            id: "000003".into(),
            subject: "Order #1234".into(),
            from: "Shop <shop@example.test>".into(),
            to: vec!["me@example.test".into()],
            date_epoch: 0,
        });
        assert_eq!(mail.tauri_name(), "mail:received");
        assert_eq!(mail.payload()["id"], "000003");
        assert_eq!(mail.payload()["subject"], "Order #1234");

        let removed = Event::BinaryRemoved(BinaryRemoved {
            name: "php-8.3".into(),
            version: "8.3.35".into(),
        });
        assert_eq!(removed.tauri_name(), "binary:removed");
        assert_eq!(removed.payload()["name"], "php-8.3");

        let started = Event::TunnelStarted(crate::types::TunnelInfo {
            project_id: "p1".into(),
            domain: "shop.test".into(),
            provider: crate::types::TunnelProvider::Cloudflare,
            url: Some("https://calm-river.trycloudflare.com".into()),
            running: true,
            pid: Some(42),
            started_at: "2026-10-20T00:00:00Z".into(),
        });
        assert_eq!(started.tauri_name(), "tunnel:started");
        assert_eq!(started.payload()["provider"], "cloudflare");
        assert_eq!(started.payload()["url"], "https://calm-river.trycloudflare.com");
        let stopped = Event::TunnelStopped(TunnelStopped { project_id: "p1".into(), reason: None });
        assert_eq!(stopped.tauri_name(), "tunnel:stopped");
        let providers = Event::TunnelProviders(crate::types::TunnelOverview {
            ngrok_token_saved: true,
            ..Default::default()
        });
        assert_eq!(providers.tauri_name(), "tunnel:providers");
        assert_eq!(providers.payload()["ngrok_token_saved"], true);

        let worker = Event::WorkerChanged(crate::types::WorkerInfo {
            project_id: "p1".into(),
            kind: crate::types::WorkerKind::Queue,
            enabled: true,
            extra_args: String::new(),
            state: crate::types::WorkerState::BackingOff,
            pid: None,
            uptime_secs: None,
            restarts: 2,
            last_error: Some("exit 1".into()),
            command: "php artisan queue:work".into(),
            blocked: None,
        });
        assert_eq!(worker.tauri_name(), "worker:changed");
        assert_eq!(worker.payload()["kind"], "queue");
        assert_eq!(worker.payload()["state"], "backing_off");

        let ext = Event::PhpExtensionsChanged(PhpExtensionsChanged {
            version: "8.4".into(),
            extensions: vec![],
        });
        assert_eq!(ext.tauri_name(), "php:extensions");
        assert_eq!(ext.payload()["version"], "8.4");

        let xdebug = Event::XdebugChanged(XdebugChanged {
            enabled: true,
            installed: true,
            unavailable_for: vec!["8.3".into()],
        });
        assert_eq!(xdebug.tauri_name(), "xdebug:changed");
        assert_eq!(xdebug.payload()["enabled"], true);
        assert_eq!(xdebug.payload()["unavailable_for"][0], "8.3");
    }

    #[test]
    fn new_events_round_trip_through_the_tagged_envelope() {
        let e = Event::MailReceived(MailReceived {
            id: "000001".into(),
            subject: "Hi".into(),
            from: "a@b.c".into(),
            to: vec![],
            date_epoch: 1,
        });
        let json = serde_json::to_string(&e).unwrap();
        assert!(json.contains("\"event\":\"mail_received\""), "{json}");
        let back: Event = serde_json::from_str(&json).unwrap();
        assert_eq!(back.tauri_name(), "mail:received");
    }
}
