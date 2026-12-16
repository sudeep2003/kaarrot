use kaarrot_ipc::types::{CreateProjectInput, DbEngine, UpdateProjectInput, WatcherConfig};
use kaarrot_ipc::Request;
use serde_json::Value;
use tauri::State;

use crate::client::Connection;

type Cmd = Result<Value, String>;

#[tauri::command]
pub async fn version(client: State<'_, Connection>) -> Cmd {
    client.call(Request::Version).await
}

#[tauri::command]
pub fn daemon_link(client: State<'_, Connection>) -> kaarrot_client::Link {
    client.current_link()
}

#[tauri::command]
pub fn daemon_reconnect(client: State<'_, Connection>) {
    client.reconnect();
}

#[tauri::command]
pub async fn daemon_restart(client: State<'_, Connection>) -> Result<(), String> {
    client.restart_daemon().await
}

#[tauri::command]
pub async fn cached_update_status(client: State<'_, Connection>) -> Cmd {
    client.call(Request::CachedUpdateStatus).await
}

#[tauri::command]
pub async fn check_update(client: State<'_, Connection>) -> Cmd {
    client.call(Request::CheckUpdate { channel: None }).await
}

#[tauri::command]
pub async fn get_log_dir(client: State<'_, Connection>) -> Cmd {
    client.call(Request::GetLogDir).await
}

#[tauri::command]
pub async fn doctor(client: State<'_, Connection>) -> Cmd {
    client.call(Request::Doctor).await
}

#[tauri::command]
pub async fn get_status(client: State<'_, Connection>) -> Cmd {
    client.call(Request::GetStatus).await
}

#[tauri::command]
pub async fn start_service(client: State<'_, Connection>, name: String) -> Cmd {
    client.call(Request::StartService { name }).await
}

#[tauri::command]
pub async fn stop_service(client: State<'_, Connection>, name: String) -> Cmd {
    client.call(Request::StopService { name }).await
}

#[tauri::command]
pub async fn restart_service(client: State<'_, Connection>, name: String) -> Cmd {
    client.call(Request::RestartService { name }).await
}

#[tauri::command]
pub async fn start_all(client: State<'_, Connection>) -> Cmd {
    client.call(Request::StartAll).await
}

#[tauri::command]
pub async fn stop_all(client: State<'_, Connection>) -> Cmd {
    client.call(Request::StopAll).await
}

#[tauri::command]
pub async fn get_system_metrics(client: State<'_, Connection>) -> Cmd {
    client.call(Request::GetSystemMetrics).await
}

#[tauri::command]
pub async fn get_projects(client: State<'_, Connection>) -> Cmd {
    client.call(Request::GetProjects).await
}

#[tauri::command]
pub async fn create_project(client: State<'_, Connection>, input: CreateProjectInput) -> Cmd {
    client.call(Request::CreateProject { input }).await
}

#[tauri::command]
pub async fn update_project(client: State<'_, Connection>, input: UpdateProjectInput) -> Cmd {
    client.call(Request::UpdateProject { input }).await
}

#[tauri::command]
pub async fn delete_project(client: State<'_, Connection>, id: String) -> Cmd {
    client.call(Request::DeleteProject { id }).await
}

#[tauri::command]
pub async fn list_wordpress_login_capable(client: State<'_, Connection>) -> Cmd {
    client.call(Request::ListWordpressLoginCapable).await
}

#[tauri::command]
pub async fn wordpress_login_url(client: State<'_, Connection>, id: String) -> Cmd {
    client.call(Request::WordpressLoginUrl { id }).await
}

#[tauri::command]
pub async fn list_app_templates(client: State<'_, Connection>) -> Cmd {
    client.call(Request::ListAppTemplates).await
}

#[tauri::command]
pub async fn should_show_mkcert_explainer(client: State<'_, Connection>) -> Cmd {
    client.call(Request::ShouldShowMkcertExplainer).await
}

#[tauri::command]
pub async fn acknowledge_mkcert_explainer(client: State<'_, Connection>) -> Cmd {
    client.call(Request::AcknowledgeMkcertExplainer).await
}

#[tauri::command]
pub async fn list_certs(client: State<'_, Connection>) -> Cmd {
    client.call(Request::ListCerts).await
}

#[tauri::command]
pub async fn get_cert_details(client: State<'_, Connection>, host: String) -> Cmd {
    client.call(Request::GetCertDetails { host }).await
}

#[tauri::command]
pub async fn get_root_ca_trusted(client: State<'_, Connection>) -> Cmd {
    client.call(Request::GetRootCaTrusted).await
}

#[tauri::command]
pub async fn trust_root_ca(client: State<'_, Connection>) -> Cmd {
    client.call(Request::TrustRootCa).await
}

#[tauri::command]
pub async fn renew_cert(client: State<'_, Connection>, domain: String) -> Cmd {
    client.call(Request::RenewCert { domain }).await
}

#[tauri::command]
pub async fn get_setting(client: State<'_, Connection>, key: String) -> Cmd {
    client.call(Request::GetSetting { key }).await
}

#[tauri::command]
pub async fn set_setting(client: State<'_, Connection>, key: String, value: String) -> Cmd {
    client.call(Request::SetSetting { key, value }).await
}

#[tauri::command]
pub async fn read_project_env(client: State<'_, Connection>, id: String) -> Cmd {
    client.call(Request::ReadProjectEnv { id }).await
}

#[tauri::command]
pub async fn write_project_env(
    client: State<'_, Connection>,
    id: String,
    content: String,
) -> Cmd {
    client.call(Request::WriteProjectEnv { id, content }).await
}

#[tauri::command]
pub async fn read_php_user_ini(client: State<'_, Connection>) -> Cmd {
    client.call(Request::ReadPhpUserIni).await
}

#[tauri::command]
pub async fn write_php_user_ini(client: State<'_, Connection>, content: String) -> Cmd {
    client.call(Request::WritePhpUserIni { content }).await
}

#[tauri::command]
pub async fn read_service_config(client: State<'_, Connection>, service: String) -> Cmd {
    client.call(Request::ReadServiceConfig { service }).await
}

#[tauri::command]
pub async fn write_service_config(
    client: State<'_, Connection>,
    service: String,
    content: String,
) -> Cmd {
    client
        .call(Request::WriteServiceConfig { service, content })
        .await
}

#[tauri::command]
pub async fn read_service_default_config(client: State<'_, Connection>, service: String) -> Cmd {
    client.call(Request::ReadServiceDefaultConfig { service }).await
}

#[tauri::command]
pub async fn reset_service_config(client: State<'_, Connection>, service: String) -> Cmd {
    client.call(Request::ResetServiceConfig { service }).await
}

#[tauri::command]
pub async fn get_php_versions(client: State<'_, Connection>) -> Cmd {
    client.call(Request::GetPhpVersions).await
}

#[tauri::command]
pub async fn switch_php(
    client: State<'_, Connection>,
    version: String,
    project_id: Option<String>,
) -> Cmd {
    client.call(Request::SwitchPhp { version, project_id }).await
}

#[tauri::command]
pub async fn list_php_extensions(client: State<'_, Connection>, version: String) -> Cmd {
    client.call(Request::ListPhpExtensions { version }).await
}

#[tauri::command]
pub async fn set_php_extension(
    client: State<'_, Connection>,
    version: String,
    name: String,
    enabled: bool,
) -> Cmd {
    client.call(Request::SetPhpExtension { version, name, enabled }).await
}

#[tauri::command]
pub async fn get_xdebug(client: State<'_, Connection>) -> Cmd {
    client.call(Request::GetXdebug).await
}

#[tauri::command]
pub async fn set_xdebug(client: State<'_, Connection>, enabled: bool) -> Cmd {
    client.call(Request::SetXdebug { enabled }).await
}

#[tauri::command]
pub async fn set_xdebug_job(client: State<'_, Connection>, enabled: bool) -> Cmd {
    client.call(Request::SetXdebugJob { enabled }).await
}

#[tauri::command]
pub async fn node_list(client: State<'_, Connection>) -> Cmd {
    client.call(Request::NodeList).await
}

#[tauri::command]
pub async fn node_use(
    client: State<'_, Connection>,
    version: String,
    project_id: Option<String>,
) -> Cmd {
    client.call(Request::NodeUse { version, project_id }).await
}

#[tauri::command]
pub async fn detect_project_node(client: State<'_, Connection>, id: String) -> Cmd {
    client.call(Request::DetectProjectNode { id }).await
}

#[tauri::command]
pub async fn check_project_php(
    client: State<'_, Connection>,
    id: String,
    php_version: String,
) -> Cmd {
    client.call(Request::CheckProjectPhp { id, php_version }).await
}

#[tauri::command]
pub async fn get_watcher(client: State<'_, Connection>) -> Cmd {
    client.call(Request::GetWatcher).await
}

#[tauri::command]
pub async fn set_watcher(client: State<'_, Connection>, config: WatcherConfig) -> Cmd {
    client.call(Request::SetWatcher { config }).await
}

#[tauri::command]
pub async fn run_tool(
    client: State<'_, Connection>,
    project_id: String,
    program: String,
    args: Vec<String>,
) -> Cmd {
    client
        .call(Request::RunTool { project_id, program, args })
        .await
}

#[tauri::command]
pub async fn list_available_binaries(client: State<'_, Connection>) -> Cmd {
    client.call(Request::ListAvailableBinaries).await
}

#[tauri::command]
pub async fn get_binaries(client: State<'_, Connection>) -> Cmd {
    client.call(Request::GetBinaries).await
}

#[tauri::command]
pub async fn install_binary(client: State<'_, Connection>, name: String) -> Cmd {
    client.call(Request::InstallBinary { name }).await
}

#[tauri::command]
pub async fn reinstall_binary(client: State<'_, Connection>, name: String) -> Cmd {
    client.call(Request::ReinstallBinary { name }).await
}

#[tauri::command]
pub async fn remove_binary(client: State<'_, Connection>, name: String) -> Cmd {
    client.call(Request::RemoveBinary { name }).await
}

#[tauri::command]
pub async fn install_binary_job(client: State<'_, Connection>, name: String) -> Cmd {
    client.call(Request::InstallBinaryJob { name }).await
}

#[tauri::command]
pub async fn reinstall_binary_job(client: State<'_, Connection>, name: String) -> Cmd {
    client.call(Request::ReinstallBinaryJob { name }).await
}

#[tauri::command]
pub async fn install_php_job(client: State<'_, Connection>, version: String) -> Cmd {
    client.call(Request::InstallPhpJob { version }).await
}

#[tauri::command]
pub async fn job_status(client: State<'_, Connection>, job_id: String, cursor: u64) -> Cmd {
    client.call(Request::JobStatus { job_id, cursor }).await
}

#[tauri::command]
pub async fn job_cancel(client: State<'_, Connection>, job_id: String) -> Cmd {
    client.call(Request::JobCancel { job_id }).await
}

#[tauri::command]
pub async fn db_list(client: State<'_, Connection>, engine: Option<DbEngine>) -> Cmd {
    client.call(Request::db_list(engine.unwrap_or_default())).await
}

#[tauri::command]
pub async fn db_create(
    client: State<'_, Connection>,
    name: String,
    engine: Option<DbEngine>,
) -> Cmd {
    client
        .call(Request::DbCreate { name, engine: engine.unwrap_or_default() })
        .await
}

#[tauri::command]
pub async fn db_drop(
    client: State<'_, Connection>,
    name: String,
    engine: Option<DbEngine>,
) -> Cmd {
    client
        .call(Request::DbDrop { name, engine: engine.unwrap_or_default() })
        .await
}

#[tauri::command]
pub async fn db_backup_now(
    client: State<'_, Connection>,
    folder: String,
    keep: u32,
    engine: Option<DbEngine>,
) -> Cmd {
    client
        .call(Request::DbBackupNow { folder, keep, engine: engine.unwrap_or_default() })
        .await
}

#[tauri::command]
pub async fn list_external_clients(client: State<'_, Connection>) -> Cmd {
    client.call(Request::ListExternalClients).await
}

#[tauri::command]
pub async fn detect_external_client(client: State<'_, Connection>, name: String) -> Cmd {
    client.call(Request::DetectExternalClient { name }).await
}

#[tauri::command]
pub async fn launch_external_client(
    client: State<'_, Connection>,
    name: String,
    engine: Option<DbEngine>,
) -> Cmd {
    client
        .call(Request::LaunchExternalClient { name, engine: engine.unwrap_or_default() })
        .await
}

#[tauri::command]
pub async fn open_external_client_download(client: State<'_, Connection>, name: String) -> Cmd {
    client.call(Request::OpenExternalClientDownload { name }).await
}

#[tauri::command]
pub async fn open_url(client: State<'_, Connection>, url: String) -> Cmd {
    client.call(Request::OpenUrl { url }).await
}

#[tauri::command]
pub async fn mailpit_messages(client: State<'_, Connection>) -> Cmd {
    client.call(Request::MailpitMessages).await
}

#[tauri::command]
pub async fn mailpit_message(client: State<'_, Connection>, id: String) -> Cmd {
    client.call(Request::MailpitMessage { id }).await
}

#[tauri::command]
pub async fn mailpit_message_raw(client: State<'_, Connection>, id: String) -> Cmd {
    client.call(Request::MailpitMessageRaw { id }).await
}

#[tauri::command]
pub async fn mailpit_clear_all(client: State<'_, Connection>) -> Cmd {
    client.call(Request::MailpitClearAll).await
}

#[tauri::command]
pub async fn mailpit_delete(client: State<'_, Connection>, id: String) -> Cmd {
    client.call(Request::MailpitDelete { id }).await
}

#[tauri::command]
pub async fn list_dumps(client: State<'_, Connection>, since_id: u64) -> Cmd {
    client.call(Request::ListDumps { since_id }).await
}

#[tauri::command]
pub async fn clear_dumps(client: State<'_, Connection>) -> Cmd {
    client.call(Request::ClearDumps).await
}

#[tauri::command]
pub async fn dumps_status(client: State<'_, Connection>) -> Cmd {
    client.call(Request::DumpsStatus).await
}

#[tauri::command]
pub async fn set_dump_capture(client: State<'_, Connection>, enabled: bool) -> Cmd {
    client.call(Request::SetDumpCapture { enabled }).await
}

#[tauri::command]
pub async fn start_tunnel(
    client: State<'_, Connection>,
    project_id: String,
    provider: kaarrot_ipc::types::TunnelProvider,
) -> Cmd {
    client.call(Request::StartTunnel { project_id, provider }).await
}

#[tauri::command]
pub async fn stop_tunnel(client: State<'_, Connection>, project_id: String) -> Cmd {
    client.call(Request::StopTunnel { project_id }).await
}

#[tauri::command]
pub async fn list_tunnels(client: State<'_, Connection>) -> Cmd {
    client.call(Request::ListTunnels).await
}

#[tauri::command]
pub async fn set_ngrok_token(client: State<'_, Connection>, token: String) -> Cmd {
    client.call(Request::SetNgrokToken { token }).await
}

#[tauri::command]
pub async fn list_workers(client: State<'_, Connection>, project_id: String) -> Cmd {
    client.call(Request::ListWorkers { project_id }).await
}

#[tauri::command]
pub async fn set_worker_enabled(
    client: State<'_, Connection>,
    project_id: String,
    kind: kaarrot_ipc::types::WorkerKind,
    enabled: bool,
) -> Cmd {
    client.call(Request::SetWorkerEnabled { project_id, kind, enabled }).await
}

#[tauri::command]
pub async fn set_worker_args(
    client: State<'_, Connection>,
    project_id: String,
    kind: kaarrot_ipc::types::WorkerKind,
    extra_args: String,
) -> Cmd {
    client.call(Request::SetWorkerArgs { project_id, kind, extra_args }).await
}

#[tauri::command]
pub async fn start_worker(
    client: State<'_, Connection>,
    project_id: String,
    kind: kaarrot_ipc::types::WorkerKind,
) -> Cmd {
    client.call(Request::StartWorker { project_id, kind }).await
}

#[tauri::command]
pub async fn stop_worker(
    client: State<'_, Connection>,
    project_id: String,
    kind: kaarrot_ipc::types::WorkerKind,
) -> Cmd {
    client.call(Request::StopWorker { project_id, kind }).await
}

#[tauri::command]
pub async fn restart_worker(
    client: State<'_, Connection>,
    project_id: String,
    kind: kaarrot_ipc::types::WorkerKind,
) -> Cmd {
    client.call(Request::RestartWorker { project_id, kind }).await
}

#[tauri::command]
pub async fn tail_worker_log(
    client: State<'_, Connection>,
    project_id: String,
    kind: kaarrot_ipc::types::WorkerKind,
    lines: u32,
) -> Cmd {
    client.call(Request::TailWorkerLog { project_id, kind, lines }).await
}
