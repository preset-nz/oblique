mod cook;
mod document;
// For the docs crate (docs/gen, `just docs`), which builds the registry without a window.
pub use document::{sidecar_catalogue, Catalogue, Oblique};
mod export;
mod exr_import;
mod fonts;
mod menu;
mod models;
mod preview;
mod script_trust;
mod script_watch;
mod sidecar;
#[cfg(test)]
mod test_dir;
mod text_cmd;

use preset_app_kit::platform::Platform;

// Learn more about Tauri commands at https://tauri.app/develop/calling-rust/
#[tauri::command]
fn greet(name: &str) -> String {
    format!("Hello, {}! You've been greeted from Rust!", name)
}

/// Where the Open and Save panels start for a document with no file yet: the family projects
/// folder (guidance design/work-projects.md, 2026-12-26). It is not created here; without it,
/// macOS picks the folder.
fn projects_folder(app: &tauri::AppHandle) -> Option<std::path::PathBuf> {
    use tauri::Manager;
    let folder = app.path().document_dir().ok()?.join("preset.nz/Projects");
    folder.is_dir().then_some(folder)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // The window comes back where it was, at the size it was (app-kit's).
    tauri::Builder::default()
        .plugin(preset_app_kit::window_state())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_fs::init())
        .manage(sidecar::SidecarState::default())
        .manage(export::ExportState::default())
        // The close guard: an unsaved document asks before the window goes (app-kit's).
        .on_window_event(preset_app_kit::on_window_event)
        .invoke_handler(tauri::generate_handler![
            greet,
            fonts::list_fonts,
            text_cmd::text_outlines,
            sidecar::sidecar_send,
            sidecar::sidecar_subscribe,
            cook::cook_subscribe,
            cook::set_view_scale,
            cook::cook_pending_put,
            cook::cook_layer_full,
            cook::cook_layer_bitmap,
            script_trust::script_trust,
            script_trust::script_new,
            script_watch::script_status_all,
            export::export_run,
            export::export_cancel,
            exr_import::exr_split,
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
            // The list of scripts that may run, and the script layers' describe/watch/status
            // (sketchbook story 1): both before the loop, which asks the first and tells the second.
            let trusted = script_trust::load(app.handle());
            let scripts = script_watch::ScriptState::start(app.handle());
            scripts.listen_to(&document);
            let cook = cook::CookState::start(app.handle(), trusted.check());
            cook.listen_to(&document);
            app.manage(trusted);
            app.manage(scripts);
            app.manage(document);
            app.manage(cook);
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
                .documents_folder(projects_folder)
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
