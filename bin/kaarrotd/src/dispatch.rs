use std::sync::Arc;

use crate::handlers;
use kaarrot_platform::ctx::Ctx;
use crate::state::AppState;
use kaarrot_ipc::Request;
use serde_json::{json, Value};

fn hello(client_version: &str) -> kaarrot_core::HelloReply {
    let daemon_version = env!("CARGO_PKG_VERSION");
    let same_version = client_version == daemon_version;
    if !same_version {
        tracing::warn!(
            "a client of version {client_version} connected to this {daemon_version} daemon"
        );
    }
    kaarrot_core::HelloReply {
        daemon_version: daemon_version.to_owned(),
        same_version,
        daemon_build: crate::build_stamp::own().map(str::to_owned),
    }
}

fn jv<T: serde::Serialize>(r: Result<T, String>) -> Result<Value, String> {
    r.and_then(|v| serde_json::to_value(v).map_err(|e| e.to_string()))
}

pub async fn dispatch(req: Request, ctx: &Ctx, state: &Arc<AppState>) -> Result<Value, String> {
    match req {
        Request::Ping => Ok(json!("pong")),
        Request::Version => Ok(json!(env!("CARGO_PKG_VERSION"))),
        Request::Hello { client_version } => jv(Ok(hello(&client_version))),
        Request::ForgetSystemChanges => jv(handlers::system::forget_system_changes(ctx).await),
        Request::Shutdown => {
            state.shutdown_requested.notify_one();
            Ok(Value::Null)
        }
        Request::GetLogDir => jv(handlers::logs::get_log_dir()),
        Request::Doctor => jv(handlers::doctor::diagnose(ctx, state).await),

        Request::GetStatus => jv(handlers::services::get_status(state).await),
        Request::StartService { name } => jv(handlers::services::start_service(ctx, state, name).await),
        Request::StopService { name } => jv(handlers::services::stop_service(ctx, state, name).await),
        Request::RestartService { name } => jv(handlers::services::restart_service(ctx, state, name).await),
        Request::StartAll => jv(handlers::services::start_all(ctx, state).await),
        Request::StopAll => jv(handlers::services::stop_all(ctx, state).await),

        Request::GetSystemMetrics => jv(handlers::settings::get_system_metrics().await),

        Request::GetProjects => jv(handlers::projects::get_projects(state).await),
        Request::CreateProject { input } => jv(handlers::projects::create_project(ctx, state, input).await),
        Request::UpdateProject { input } => jv(handlers::projects::update_project(ctx, state, input).await),
        Request::DeleteProject { id } => jv(handlers::projects::delete_project(ctx, state, id).await),
        Request::ListWordpressLoginCapable => {
            jv(handlers::projects::wordpress_login_capable(ctx, state).await)
        }
        Request::WordpressLoginUrl { id } => {
            jv(handlers::projects::wordpress_login_url(ctx, state, id).await)
        }
        Request::WordpressAdminUsers { id } => {
            jv(handlers::projects::wordpress_admin_users(ctx, state, id).await)
        }

        Request::ListAppTemplates => jv(Ok(handlers::settings::list_app_templates())),
        Request::AvailableWordpressVersions => {
            jv(handlers::projects::available_wordpress_versions().await)
        }
        Request::ShouldShowMkcertExplainer => jv(handlers::settings::should_show_mkcert_explainer(state).await),
        Request::AcknowledgeMkcertExplainer => jv(handlers::settings::acknowledge_mkcert_explainer(state).await),

        Request::ListCerts => jv(handlers::ssl::list_certs(ctx).await),
        Request::GetCertDetails { host } => jv(handlers::ssl::get_cert_details(ctx, host).await),
        Request::GetRootCaTrusted => jv(handlers::ssl::get_root_ca_trusted(ctx, state).await),
        Request::TrustRootCa => jv(handlers::ssl::trust_root_ca(ctx, state).await),
        Request::RenewCert { domain } => jv(handlers::ssl::renew_cert(ctx, state, domain).await),

        Request::GetSetting { key } => jv(handlers::settings::get_setting(state, key).await),
        Request::SetSetting { key, value } => jv(handlers::settings::set_setting(state, key, value).await),

        Request::ReadProjectEnv { id } => jv(handlers::settings::read_project_env(state, id).await),
        Request::WriteProjectEnv { id, content } => {
            jv(handlers::settings::write_project_env(state, id, content).await)
        }
        Request::ReadPhpUserIni => jv(handlers::settings::read_php_user_ini(ctx).await),
        Request::WritePhpUserIni { content } => {
            jv(handlers::settings::write_php_user_ini(ctx, state, content).await)
        }

        Request::ReadServiceConfig { service } => jv(handlers::settings::read_service_config(ctx, service).await),
        Request::WriteServiceConfig { service, content } => {
            jv(handlers::settings::write_service_config(ctx, state, service, content).await)
        }
        Request::ReadServiceDefaultConfig { service } => {
            jv(handlers::settings::read_service_default_config(ctx, service).await)
        }
        Request::ResetServiceConfig { service } => jv(handlers::settings::reset_service_config(ctx, service).await),

        Request::GetPhpVersions => jv(handlers::php::get_php_versions(state).await),
        Request::SwitchPhp { version, project_id } => {
            jv(handlers::php::switch_php(ctx, state, version, project_id).await)
        }

        Request::ListPhpExtensions { version } => {
            jv(handlers::php::list_php_extensions(ctx, state, version).await)
        }
        Request::SetPhpExtension { version, name, enabled } => {
            jv(handlers::php::set_php_extension(ctx, state, version, name, enabled).await)
        }

        Request::NodeList => jv(handlers::tooling::node_list(state).await),
        Request::NodeUse { version, project_id } => {
            jv(handlers::tooling::node_use(ctx, state, version, project_id).await)
        }
        Request::DetectProjectNode { id } => {
            jv(handlers::tooling::detect_project_node(ctx, state, id).await)
        }
        Request::CheckProjectPhp { id, php_version } => {
            jv(handlers::projects::check_project_php(state, id, php_version).await)
        }

        Request::ListAvailableBinaries => jv(Ok(handlers::binaries::list_available_binaries(ctx).await)),
        Request::GetBinaries => jv(handlers::binaries::get_binaries(state).await),
        Request::InstallBinary { name } => jv(handlers::binaries::install_binary(ctx, state, name).await),
        Request::ReinstallBinary { name } => jv(handlers::binaries::reinstall_binary(ctx, state, name).await),
        Request::RemoveBinary { name } => jv(handlers::binaries::remove_binary(ctx, state, name).await),

        Request::DbList(target) => {
            jv(handlers::database::db_list(state, target.unwrap_or_default().engine).await)
        }
        Request::DbCreate { name, engine } => jv(handlers::database::db_create(ctx, state, name, engine).await),
        Request::DbDrop { name, engine } => jv(handlers::database::db_drop(ctx, state, name, engine).await),
        Request::DbBackupNow { folder, keep, engine } => jv(handlers::database::db_backup_now(ctx, state, folder, keep, engine).await),

        Request::ListExternalClients => jv(Ok(handlers::database::list_external_clients())),
        Request::DetectExternalClient { name } => jv(handlers::database::detect_external_client(name)),
        Request::LaunchExternalClient { name, engine } => jv(handlers::database::launch_external_client(state, name, engine)),
        Request::OpenExternalClientDownload { name } => jv(handlers::database::open_external_client_download(name)),
        Request::OpenUrl { url } => jv(handlers::database::open_url(url)),

        Request::RunTool { project_id, program, args } => {
            jv(handlers::tooling::run_tool(ctx, state, project_id, program, args).await)
        }
        Request::PrepareTool { project_id, program, args } => {
            jv(handlers::tooling::prepare_tool(ctx, state, project_id, program, args).await)
        }

        Request::StartTunnel { project_id, provider } => {
            jv(handlers::tunnels::start_tunnel(ctx, state, project_id, provider).await)
        }
        Request::StopTunnel { project_id } => jv(handlers::tunnels::stop_tunnel(ctx, state, project_id).await),
        Request::ListTunnels => jv(handlers::tunnels::list_tunnels(ctx, state).await),
        Request::SetNgrokToken { token } => jv(handlers::tunnels::set_ngrok_token(ctx, state, token).await),

        Request::ListWorkers { project_id } => jv(handlers::workers::list_workers(state, project_id).await),
        Request::SetWorkerEnabled { project_id, kind, enabled } => {
            jv(handlers::workers::set_worker_enabled(ctx, state, project_id, kind, enabled).await)
        }
        Request::SetWorkerArgs { project_id, kind, extra_args } => {
            jv(handlers::workers::set_worker_args(ctx, state, project_id, kind, extra_args).await)
        }
        Request::StartWorker { project_id, kind } => {
            jv(handlers::workers::start_worker(ctx, state, project_id, kind).await)
        }
        Request::StopWorker { project_id, kind } => {
            jv(handlers::workers::stop_worker(ctx, state, project_id, kind).await)
        }
        Request::RestartWorker { project_id, kind } => {
            jv(handlers::workers::restart_worker(ctx, state, project_id, kind).await)
        }
        Request::TailWorkerLog { project_id, kind, lines } => {
            jv(handlers::workers::tail_worker_log(ctx, state, project_id, kind, lines).await)
        }

        Request::GetWatcher => jv(handlers::settings::get_watcher(state).await),
        Request::SetWatcher { config } => jv(handlers::settings::set_watcher(ctx, state, config).await),

        Request::GetXdebug => jv(handlers::php::get_xdebug(ctx).await),
        Request::SetXdebug { enabled } => jv(handlers::php::set_xdebug(ctx, state, enabled).await),
        Request::XdebugStatus => jv(handlers::php::xdebug_status(ctx, state).await),
        Request::InstallXdebug => jv(handlers::php::install_xdebug(ctx, state).await),
        Request::RemoveXdebug => jv(handlers::php::remove_xdebug(ctx, state).await),

        Request::MailpitMessages => jv(handlers::mail::mailpit_messages().await),
        Request::MailpitMessage { id } => jv(handlers::mail::mailpit_message(id).await),
        Request::MailpitMessageRaw { id } => jv(handlers::mail::mailpit_message_raw(id).await),
        Request::MailpitClearAll => jv(handlers::mail::mailpit_clear_all().await),
        Request::MailpitDelete { id } => jv(handlers::mail::mailpit_delete(id).await),

        Request::InstallBinaryJob { name } => {
            jv(handlers::binaries::install_binary_job(ctx, state, name, false).await)
        }
        Request::ReinstallBinaryJob { name } => {
            jv(handlers::binaries::install_binary_job(ctx, state, name, true).await)
        }
        Request::InstallPhpJob { version } => jv(handlers::php::install_php_job(ctx, state, version).await),
        Request::SetXdebugJob { enabled } => jv(handlers::php::set_xdebug_job(ctx, state, enabled).await),
        Request::SwitchPhpJob { version, project_id } => {
            jv(handlers::php::switch_php_job(ctx, state, version, project_id).await)
        }
        Request::JobStatus { job_id, cursor } => jv(crate::jobs::poll_job(job_id, cursor).await),
        Request::JobCancel { job_id } => jv(crate::jobs::cancel_job(job_id).await),

        Request::CachedUpdateStatus => jv(crate::update::cached_status(ctx, &state.db).await),
        Request::CheckUpdate { channel } => {
            jv(crate::update::check(ctx, &state.db, channel, &crate::update::Feed::production()).await)
        }
        Request::SetUpdateChannel { channel } => {
            jv(crate::update::set_channel(&state.db, channel).await)
        }
        Request::StageUpdate { channel } => {
            jv(crate::update::stage(ctx, &state.db, channel, &crate::update::Feed::production()).await)
        }

        Request::LanSetupStart { port } => jv(crate::lan_setup::start(ctx, port).await),
        Request::LanSetupStop => jv(crate::lan_setup::stop().await),
        Request::LanSetupStatus => jv(crate::lan_setup::status()),

        Request::ListDumps { since_id } => jv(crate::dumps::list(state, since_id).await),
        Request::ClearDumps => jv(crate::dumps::clear(state).await),
        Request::DumpsStatus => jv(crate::dumps::status(ctx, state).await),
        Request::SetDumpCapture { enabled } => jv(crate::dumps::set_capture(ctx, state, enabled).await),
    }
}
