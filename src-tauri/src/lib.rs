pub mod commands;
pub mod state;

use tauri::Manager;
use tracing_subscriber::EnvFilter;

use crate::state::{resolve_resource_root, AppState};

pub fn run() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .try_init();

    if std::env::var_os("WEBVIEW2_USER_DATA_FOLDER").is_none() {
        let udd = dirs::data_local_dir()
            .unwrap_or_else(|| std::env::temp_dir())
            .join("TraceMemo-RS")
            .join("webview2-data");
        let _ = std::fs::create_dir_all(&udd);
        std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", udd);
    }
    if std::env::var_os("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS").is_none() {
        std::env::set_var(
            "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
            "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,Translate --renderer-process-limit=1 --js-flags=--lite-mode",
        );
    }

    tauri::Builder::default()
        .setup(|app| {
            let res_dir = app.path().resource_dir().ok();
            let resource_root = resolve_resource_root(res_dir);
            let app_data_dir = app
                .path()
                .app_data_dir()
                .unwrap_or_else(|_| {
                    dirs::data_local_dir()
                        .unwrap_or_else(|| std::path::PathBuf::from("."))
                        .join("TraceMemo-RS")
                });

            let state = AppState::initialize(resource_root, app_data_dir)?;
            app.manage(state);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::scan_wechat_accounts,
            commands::extract_wechat_key,
            commands::connect_wechat_account,
            commands::activate_demo_mode,
            commands::list_sessions,
            commands::get_session_messages,
            commands::index_sessions_for_memory,
            commands::search_chat_archive,
            commands::get_magpie_status,
            commands::wake_magpie_gateway,
            commands::ask_wechat_ai,
            commands::get_memory_dashboard,
            commands::update_ram_budget,
            commands::trim_ram_cache,
            commands::toggle_pin_fact,
            commands::delete_memory_fact,
            commands::clear_working_memory,
        ])
        .run(tauri::generate_context!())
        .expect("启动 TraceMemo-RS Tauri 应用失败");
}
