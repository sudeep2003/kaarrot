mod client;
mod commands;
mod tray;

use tauri::Manager;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
fn report_startup_failure(app: &tauri::AppHandle, error: &anyhow::Error) {
    use tauri::Manager as _;
    use tauri_plugin_dialog::{DialogExt as _, MessageDialogKind};

    tracing::error!("could not reach the background service: {error:#}");
    if let Some(window) = app.get_webview_window(tray::MAIN_WINDOW) {
        if let Err(e) = window.hide() {
            tracing::error!("could not hide the window: {e}");
        }
    }
    let logs = kaarrot_ipc::paths::log_dir()
        .map(|dir| format!("

Its logs are in {}.", dir.display()))
        .unwrap_or_default();
    let exit = app.clone();
    app.dialog()
        .message(format!(
            "Kaarrot couldn't start its background service, so it can't open.

{error:#}{logs}"
        ))
        .title("Kaarrot")
        .kind(MessageDialogKind::Error)
        .show(move |_| exit.exit(1));
}

pub fn run() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "kaarrot_lib=info".into()),
        )
        .init();

    let builder = tauri::Builder::default();
    #[cfg(windows)]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
        tray::show_window(app);
    }));
    if let Err(e) = builder
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .setup(|app| {
            let handle = app.handle().clone();
            let client = match tauri::async_runtime::block_on(client::start(handle)) {
                Ok(client) => client,
                Err(e) => {
                    report_startup_failure(app.handle(), &e);
                    return Ok(());
                }
            };
            app.manage(client);

            if let Err(e) = tray::create(app.handle()) {
                tracing::error!("no system tray icon: {e}");
            }
            Ok(())
        })
        .on_window_event(tray::on_window_event)
        .invoke_handler(tauri::generate_handler![
            commands::version,
            commands::daemon_link,
            commands::daemon_reconnect,
            commands::daemon_restart,
            commands::cached_update_status,
            commands::check_update,
            commands::get_log_dir,
            commands::doctor,
            commands::get_status,
            commands::start_service,
            commands::stop_service,
            commands::restart_service,
            commands::start_all,
            commands::stop_all,
            commands::get_system_metrics,
            commands::get_projects,
            commands::create_project,
            commands::update_project,
            commands::delete_project,
            commands::list_wordpress_login_capable,
            commands::wordpress_login_url,
            commands::list_app_templates,
            commands::should_show_mkcert_explainer,
            commands::acknowledge_mkcert_explainer,
            commands::list_certs,
            commands::get_cert_details,
            commands::get_root_ca_trusted,
            commands::trust_root_ca,
            commands::renew_cert,
            commands::get_setting,
            commands::set_setting,
            commands::read_project_env,
            commands::write_project_env,
            commands::read_php_user_ini,
            commands::write_php_user_ini,
            commands::read_service_config,
            commands::write_service_config,
            commands::read_service_default_config,
            commands::reset_service_config,
            commands::get_php_versions,
            commands::switch_php,
            commands::list_php_extensions,
            commands::set_php_extension,
            commands::get_xdebug,
            commands::set_xdebug,
            commands::set_xdebug_job,
            commands::node_list,
            commands::node_use,
            commands::detect_project_node,
            commands::check_project_php,
            commands::get_watcher,
            commands::set_watcher,
            commands::run_tool,
            commands::start_tunnel,
            commands::stop_tunnel,
            commands::list_tunnels,
            commands::set_ngrok_token,
            commands::list_workers,
            commands::set_worker_enabled,
            commands::set_worker_args,
            commands::start_worker,
            commands::stop_worker,
            commands::restart_worker,
            commands::tail_worker_log,
            commands::list_available_binaries,
            commands::get_binaries,
            commands::install_binary,
            commands::reinstall_binary,
            commands::remove_binary,
            commands::install_binary_job,
            commands::reinstall_binary_job,
            commands::install_php_job,
            commands::job_status,
            commands::job_cancel,
            commands::db_list,
            commands::db_create,
            commands::db_drop,
            commands::db_backup_now,
            commands::list_external_clients,
            commands::detect_external_client,
            commands::launch_external_client,
            commands::open_external_client_download,
            commands::open_url,
            commands::mailpit_messages,
            commands::mailpit_message,
            commands::mailpit_message_raw,
            commands::mailpit_clear_all,
            commands::mailpit_delete,
            commands::list_dumps,
            commands::clear_dumps,
            commands::dumps_status,
            commands::set_dump_capture,
            tray::quit_app,
            tray::quit_and_stop_app,
        ])
        .run(tauri::generate_context!())
    {
        tracing::error!("Kaarrot exited with an error: {e}");
        std::process::exit(1);
    }
}
