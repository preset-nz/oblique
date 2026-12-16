mod cook;
mod document;
// For the docs crate (docs/gen, `just docs`), which builds the registry without a window.
pub use document::{sidecar_catalogue, Catalogue, Oblique};
mod export;
mod fonts;
mod menu;
mod models;
mod preview;
mod render_dump;
mod sidecar;
mod text_cmd;

use preset_app_kit::platform::Platform;

// Learn more about Tauri commands at https://tauri.app/develop/calling-rust/
#[tauri::command]
fn greet(name: &str) -> String {
    format!("Hello, {}! You've been greeted from Rust!", name)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let dump = render_dump::plan();
    let mut builder = tauri::Builder::default();
    // The window comes back where it was, at the size it was (app-kit's). A render dump keeps the
    // saved window state out of it, neither read nor written.
    if dump.is_none() {
        builder = builder.plugin(preset_app_kit::window_state());
    }
    builder
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_fs::init())
        .manage(sidecar::SidecarState::default())
        .manage(export::ExportState::default())
        // The close guard: an unsaved document asks before the window goes (app-kit's).
        .on_window_event(preset_app_kit::on_window_event)
        .invoke_handler(tauri::generate_handler![
            greet,
            render_dump::render_dump_plan,
            render_dump::render_dump_write,
            render_dump::render_dump_exit,
            fonts::list_fonts,
            text_cmd::text_outlines,
            sidecar::sidecar_send,
            sidecar::sidecar_subscribe,
            cook::cook_subscribe,
            cook::cook_pending_put,
            cook::cook_layer_full,
            cook::cook_layer_bitmap,
            export::export_run,
            export::export_cancel,
            document::document_init,
            document::document_resave,
            document::document_log,
            rhizome_pom_tauri::commands::pom_status,
            rhizome_pom_tauri::commands::pom_view,
            rhizome_pom_tauri::commands::pom_commands,
            rhizome_pom_tauri::commands::pom_run,
            rhizome_pom_tauri::commands::pom_begin,
            rhizome_pom_tauri::commands::pom_end,
            rhizome_pom_tauri::commands::pom_cancel,
            // Not `pom_new`, `pom_open` or `pom_save_as`: app-kit replaces and saves the
            // document, and the webview hears of it through `document-opened` and
            // `document-saved`. A replacement made any other way would reach it unannounced.
            rhizome_pom_tauri::commands::pom_connect,
            preset_app_kit::app_kit_splash_painted,
            preset_app_kit::app_kit_splash_ready,
            preset_app_kit::app_kit_commands,
            preset_app_kit::app_kit_menu_state,
            preset_app_kit::app_kit_document,
            preset_app_kit::app_kit_history,
            preset_app_kit::app_kit_undo,
            preset_app_kit::app_kit_redo,
            preset_app_kit::app_kit_text_menu,
            preset_app_kit::app_kit_models_list,
            preset_app_kit::app_kit_models_download,
            preset_app_kit::app_kit_models_cancel,
            preset_app_kit::app_kit_models_remove,
            preset_app_kit::app_kit_models_path,
            // The webview asks it once and mounts no AI tool or panel when it is false.
            preset_app_kit::app_kit_platform_ai_available
        ])
        .setup(|app| {
            use tauri::Manager;
            // The host exists from launch (app-kit finds it with `app.state`); its document
            // arrives with `document_init`, once the sidecar's op catalogue is in.
            let document = document::DocumentHost::new();
            document.refresh_on_change(app.handle().clone());
            // The cook loop (Epic 29 story 5b): it reads the document through the host and
            // cooks nothing until the webview subscribes. Managed here, before the sidecar
            // starts, because `supervise` tells it each time a sidecar is up.
            let cook = cook::CookState::start(app.handle());
            cook.listen_to(&document);
            app.manage(document);
            app.manage(cook);
            // Dev only: the parity dump opens its document and keeps the window on screen.
            if let Some(dump) = render_dump::plan() {
                use preset_app_kit::Document as _;
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.set_size(tauri::LogicalSize::new(1280.0, 800.0));
                    let _ = w.set_position(tauri::LogicalPosition::new(40.0, 40.0));
                    let _ = w.show();
                    let _ = w.set_focus();
                }
                let host = app.state::<document::DocumentHost>();
                host.open(app.handle(), std::path::Path::new(&dump.document))
                    .map_err(|e| e.to_string())?;
            }
            // The menu bar, File, the close guard, relaunch restore and Finder opens are
            // app-kit's, with Oblique's commands on its table (`menu.rs`). `install` brings
            // the dialog plugin, so there is none above. Installing after the host is managed
            // matters: app-kit reads its document straight away. The host has no `Pom` yet;
            // an open asked for before the catalogue arrives is held (`document/host.rs`).
            let name = app.package_info().name.clone();
            // AI runs on macOS only: the platform is an input to what the app declares, not a
            // `cfg` (platform-support.md), so both sides are built and tested everywhere.
            let platform = Platform::current();
            preset_app_kit::AppKit::<tauri::Wry>::new(&name)
                .menu_config(menu::MENU_CONFIG)
                .file_type(&format!("{name} project"), document::EXTENSION)
                .commands(menu::commands(platform))
                .install::<document::DocumentHost>(app.handle())?;
            // The models folder, its downloads and the old-weights cleanup (Epic 17 story 2c).
            // In `setup`, not async code: the downloader is reqwest's blocking client.
            models::install(app.handle(), platform)?;
            // The launch splash, after window-state has placed the (hidden) main window.
            preset_app_kit::splash::open(app.handle())?;
            // After the splash exists, so its line under the name ("Starting the image engine…") has
            // somewhere to go. The webview takes seconds to load; the spawn is not what it waits on.
            sidecar::start(app.handle().clone());
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app, event| {
            // A document from the Finder or `open`, and the
            // close guard on quit: app-kit's.
            preset_app_kit::on_run_event(app, &event);
        });
}
