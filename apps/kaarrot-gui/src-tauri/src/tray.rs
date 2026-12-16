use anyhow::{anyhow, Result};
use tauri::menu::{MenuBuilder, MenuEvent};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, Window, WindowEvent};

const TRAY_ID: &str = "kaarrot-tray";

pub(crate) const MAIN_WINDOW: &str = "main";

const ITEM_SHOW: &str = "tray-show";
const ITEM_START_ALL: &str = "tray-start-all";
const ITEM_OPEN_PROJECTS: &str = "tray-open-projects";
const ITEM_QUIT: &str = "tray-quit";
const ITEM_QUIT_AND_STOP: &str = "tray-quit-and-stop";

const EVENT_START_ALL: &str = "tray:start-all";
const EVENT_OPEN_PROJECTS: &str = "tray:open-projects";

pub fn create(app: &AppHandle) -> Result<()> {
    let icon = app
        .default_window_icon()
        .cloned()
        .ok_or_else(|| anyhow!("this build has no application icon embedded"))?;

    let menu = MenuBuilder::new(app)
        .text(ITEM_SHOW, "Show Kaarrot")
        .separator()
        .text(ITEM_START_ALL, "Start all services")
        .text(ITEM_OPEN_PROJECTS, "Open projects")
        .separator()
        .text(ITEM_QUIT, "Quit Kaarrot")
        .text(ITEM_QUIT_AND_STOP, "Quit and stop services")
        .build()?;

    TrayIconBuilder::with_id(TRAY_ID)
        .icon(icon)
        .tooltip("Kaarrot")
        .show_menu_on_left_click(false)
        .menu(&menu)
        .on_menu_event(on_menu_event)
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_window(tray.app_handle());
            }
        })
        .build(app)?;

    Ok(())
}

pub fn on_window_event(window: &Window, event: &WindowEvent) {
    let WindowEvent::CloseRequested { api, .. } = event else {
        return;
    };
    if window.label() != MAIN_WINDOW {
        return;
    }
    if window.app_handle().tray_by_id(TRAY_ID).is_none() {
        tracing::warn!(
            "no tray icon to restore the window from — closing it rather than hiding it"
        );
        return;
    }
    match window.hide() {
        Ok(()) => api.prevent_close(),
        Err(e) => tracing::error!("could not hide the window ({e}) — closing it instead"),
    }
}

#[tauri::command]
pub fn quit_app(app: AppHandle) {
    quit(&app);
}

#[tauri::command]
pub fn quit_and_stop_app(app: AppHandle) {
    quit_and_stop(&app);
}

fn on_menu_event(app: &AppHandle, event: MenuEvent) {
    match event.id.as_ref() {
        ITEM_SHOW => show_window(app),
        ITEM_START_ALL => {
            show_window(app);
            emit(app, EVENT_START_ALL);
        }
        ITEM_OPEN_PROJECTS => {
            show_window(app);
            emit(app, EVENT_OPEN_PROJECTS);
        }
        ITEM_QUIT => quit(app),
        ITEM_QUIT_AND_STOP => quit_and_stop(app),
        other => tracing::error!("tray menu item `{other}` has nothing behind it"),
    }
}

pub(crate) fn show_window(app: &AppHandle) {
    let Some(window) = app.get_webview_window(MAIN_WINDOW) else {
        tracing::error!("there is no `{MAIN_WINDOW}` window to show");
        return;
    };
    if let Err(e) = window.show() {
        tracing::error!("could not show the window: {e}");
    }
    if let Err(e) = window.unminimize() {
        tracing::error!("could not unminimize the window: {e}");
    }
    if let Err(e) = window.set_focus() {
        tracing::error!("could not focus the window: {e}");
    }
}

fn emit(app: &AppHandle, event: &str) {
    if let Err(e) = app.emit(event, ()) {
        tracing::error!("could not deliver `{event}` to the window: {e}");
    }
}

fn quit(app: &AppHandle) {
    tracing::info!("quitting — the daemon and the services it runs stay up");
    app.exit(0);
}

fn quit_and_stop(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let stopped = match app.try_state::<crate::client::Connection>() {
            Some(connection) => connection.stop_daemon().await,
            None => Err("Kaarrot is not connected to its background service".to_owned()),
        };
        match stopped {
            Ok(()) => {
                tracing::info!("quitting — the daemon is stopping its services");
                app.exit(0);
            }
            Err(e) => {
                use tauri_plugin_dialog::{DialogExt as _, MessageDialogKind};
                tracing::error!("could not stop the background service: {e}");
                show_window(&app);
                app.dialog()
                    .message(format!(
                        "Kaarrot couldn't stop its background service, so it is still open \
                         and your services are still running.\n\n{e}"
                    ))
                    .title("Kaarrot")
                    .kind(MessageDialogKind::Error)
                    .show(|_| {});
            }
        }
    });
}
