#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
mod lan;
mod manager;
mod platform;
mod server;
mod storage;

use config::{AppResult, Settings};
use manager::{Manager, Snapshot};
use serde::Serialize;
use std::{path::{Path, PathBuf}, sync::Mutex, thread, time::Duration};
use tauri::{
    menu::{MenuBuilder, MenuItem, PredefinedMenuItem},
    path::BaseDirectory,
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, Manager as TauriManager, WindowEvent,
};
use tauri_plugin_opener::OpenerExt;
use uuid::Uuid;

struct Backend(Mutex<AppResult<Manager>>);
const REFRESH: &str = "localwebserver-refresh";
const TRAY_ERROR: &str = "localwebserver-error";
const TRAY_BUSY: &str = "localwebserver-busy";
const LAN_REFRESH_INTERVAL: Duration = Duration::from_secs(5);

async fn work<T: Send + 'static>(
    app: AppHandle,
    action: impl FnOnce(&mut Manager) -> AppResult<T> + Send + 'static,
) -> AppResult<T> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<Backend>();
        let mut backend = state.0.lock().map_err(|_| "无法读取应用状态。")?;
        let manager = backend.as_mut().map_err(|error| error.clone())?;
        action(manager)
    }).await.map_err(server::display)?
}

#[tauri::command]
async fn snapshot(app: AppHandle) -> AppResult<Snapshot> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<Backend>();
        let mut backend = state.0.lock().map_err(|_| "无法读取应用状态。")?;
        if backend.is_err() {
            *backend = initialize(&app);
        }
        backend.as_mut().map(Manager::snapshot).map_err(|error| error.clone())
    }).await.map_err(server::display)?
}

#[tauri::command]
async fn get_data_directory(app: AppHandle) -> AppResult<PathBuf> {
    work(app, |manager| Ok(manager.root().to_path_buf())).await
}

#[tauri::command]
async fn change_data_directory(app: AppHandle, parent: PathBuf) -> AppResult<Snapshot> {
    let local = app.path().app_local_data_dir().map_err(server::display)?;
    let resources = nginx_resources(&app)?;
    work(app, move |manager| {
        storage::change(manager, &parent, &local, &resources)?;
        Ok(manager.snapshot())
    }).await
}

#[tauri::command]
async fn prepare_update(app: AppHandle) -> AppResult<()> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<Backend>();
        let mut backend = state.0.lock().map_err(|_| "无法读取应用状态。")?;
        match backend.as_mut() {
            Ok(manager) => manager.shutdown(),
            Err(_) => Ok(()),
        }
    }).await.map_err(server::display)?
}

#[tauri::command]
async fn set_service(app: AppHandle, running: bool) -> AppResult<Snapshot> {
    work(app, move |manager| {
        if running { manager.start() } else { manager.stop() }
    }).await
}

#[tauri::command]
async fn inspect_folder(app: AppHandle, directory: PathBuf, updating: bool) -> AppResult<Option<u16>> {
    work(app, move |manager| {
        if updating {
            manager.inspect_update(&directory)?;
            Ok(None)
        } else {
            manager.inspect(&directory).map(Some)
        }
    }).await
}

#[derive(Serialize)]
struct ImportResult {
    snapshot: Snapshot,
    id: Uuid,
}

#[tauri::command]
async fn import_site(app: AppHandle, directory: PathBuf, name: String, port: u16) -> AppResult<ImportResult> {
    work(app, move |manager| {
        let (snapshot, id) = manager.import(&directory, name, port)?;
        Ok(ImportResult { snapshot, id })
    }).await
}

#[tauri::command]
async fn update_site(app: AppHandle, id: Uuid, directory: PathBuf) -> AppResult<Snapshot> {
    work(app, move |manager| manager.update(id, &directory)).await
}

#[tauri::command]
async fn set_site_enabled(app: AppHandle, id: Uuid, enabled: bool) -> AppResult<Snapshot> {
    work(app, move |manager| manager.enabled(id, enabled)).await
}

#[tauri::command]
async fn rename_site_host(app: AppHandle, id: Uuid, local_host: String) -> AppResult<Snapshot> {
    work(app, move |manager| manager.rename_host(id, local_host)).await
}

#[tauri::command]
async fn delete_site(app: AppHandle, id: Uuid) -> AppResult<Snapshot> {
    work(app, move |manager| manager.delete(id)).await
}

#[tauri::command]
async fn preview_site(app: AppHandle, id: Uuid, settings: Settings) -> AppResult<String> {
    work(app, move |manager| manager.preview(id, settings)).await
}

#[tauri::command]
async fn save_site(app: AppHandle, id: Uuid, settings: Settings) -> AppResult<Snapshot> {
    work(app, move |manager| manager.save(id, settings)).await
}

#[tauri::command]
async fn open_site(app: AppHandle, id: Uuid) -> AppResult<()> {
    let address = work(app.clone(), move |manager| manager.url(id)).await?;
    app.opener().open_url(address, None::<&str>).map_err(server::display)
}

fn nginx_resources(app: &AppHandle) -> AppResult<PathBuf> {
    let mut resources = app.path().resolve("nginx", BaseDirectory::Resource).map_err(server::display)?;
    if cfg!(debug_assertions) && !resources.join(platform::NGINX).is_file() {
        resources = Path::new(env!("CARGO_MANIFEST_DIR")).join("vendor/nginx");
    }
    Ok(resources)
}

fn initialize(app: &AppHandle) -> AppResult<Manager> {
    let resources = nginx_resources(app)?;
    let local = app.path().app_local_data_dir().map_err(server::display)?;
    Manager::new(storage::initial_root(&local)?, &resources)
}

fn show(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

fn watch_network(app: AppHandle) {
    thread::spawn(move || loop {
        thread::sleep(LAN_REFRESH_INTERVAL);
        let network = lan::detect();
        let state = app.state::<Backend>();
        let changed = state.0.try_lock().is_ok_and(|mut backend| {
            backend.as_mut().is_ok_and(|manager| manager.refresh_lan(network))
        });
        if changed {
            let _ = app.emit(REFRESH, ());
        }
    });
}

fn tray_action(app: &AppHandle, action: &str) {
    match action {
        "show" => show(app),
        "toggle" => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let _ = app.emit(TRAY_BUSY, true);
                if let Err(error) = work(app.clone(), |manager| {
                    if manager.snapshot_running() { manager.stop() } else { manager.start() }
                }).await {
                    show(&app);
                    let _ = app.emit(TRAY_ERROR, error);
                }
                let _ = app.emit(REFRESH, ());
                let _ = app.emit(TRAY_BUSY, false);
            });
        }
        "quit" => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                match prepare_update(app.clone()).await {
                    Ok(()) => app.exit(0),
                    Err(error) => {
                        show(&app);
                        let _ = app.emit(TRAY_ERROR, error);
                    }
                }
            });
        }
        _ => {}
    }
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| show(app)))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(|app| {
            app.manage(Backend(Mutex::new(initialize(app.handle()))));
            let show_item = MenuItem::with_id(app, "show", "打开主窗口", true, None::<&str>)?;
            let toggle = MenuItem::with_id(app, "toggle", "启动 / 停止 Nginx", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "退出并停止 Nginx", true, None::<&str>)?;
            let separator = PredefinedMenuItem::separator(app)?;
            let menu = MenuBuilder::new(app).items(&[&show_item, &toggle, &separator, &quit]).build()?;
            let mut tray = TrayIconBuilder::with_id("main")
                .tooltip("LocalDevBridge")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| tray_action(app, event.id().as_ref()))
                .on_tray_icon_event(|tray, event| {
                    if matches!(event, TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    }) {
                        show(tray.app_handle());
                    }
                });
            if let Some(icon) = app.default_window_icon() {
                tray = tray.icon(icon.clone());
            }
            tray.build(app)?;
            watch_network(app.handle().clone());
            show(app.handle());
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            snapshot, set_service, inspect_folder, import_site, update_site,
            set_site_enabled, rename_site_host, delete_site, preview_site, save_site, open_site,
            get_data_directory, change_data_directory, prepare_update
        ])
        .run(tauri::generate_context!())
        .expect("cannot start LocalDevBridge");
}
