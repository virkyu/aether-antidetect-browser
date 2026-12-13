pub mod browser;
pub mod commands;
pub mod database;
pub mod models;
pub mod services;

#[cfg(test)]
mod tests;

use std::sync::Arc;
use tauri::Emitter;
use browser::{guardian::GuardianService, ProcessManager};
use database::init_db;
use services::ProfileService;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let mut log_dir = dirs::home_dir().unwrap_or_else(|| std::path::PathBuf::from("."));
    log_dir.push(".aether");
    let _ = std::fs::create_dir_all(&log_dir);
    let log_file = log_dir.join("app.log");

    if let Ok(file) = std::fs::File::create(&log_file) {
        tracing_subscriber::fmt()
            .with_writer(file)
            .with_max_level(tracing::Level::DEBUG)
            .init();
    } else {
        tracing_subscriber::fmt().init();
    }

    tracing::info!("Initializing Aether Browser engine and storage...");

    let pool = tauri::async_runtime::block_on(async {
        init_db().await.expect("Failed to initialize SQLite database")
    });

    let guardian = tauri::async_runtime::block_on(async {
        GuardianService::start(pool.clone())
            .await
            .expect("Failed to start Aether IP & Fraud Guardian server")
    });

    let process_mgr = ProcessManager::new(Some(Arc::clone(&guardian)));
    let profile_service = Arc::new(ProfileService::new(pool, process_mgr));
    let svc_for_watcher = Arc::clone(&profile_service);

    tauri::Builder::default()
        .manage(profile_service)
        .manage(guardian)
        .invoke_handler(tauri::generate_handler![
            commands::get_profiles,
            commands::create_profile,
            commands::bulk_create_profiles,
            commands::update_profile,
            commands::delete_profile,
            commands::bulk_delete_profiles,
            commands::start_profile,
            commands::stop_profile,
            commands::toggle_favorite,
            commands::toggle_pin,
            commands::move_profiles_to_group,
            commands::get_profile_cookies,
            commands::import_profile_cookies,
            commands::clear_profile_cookies,
            commands::export_profile_cookies,
            commands::get_profile_tabs,
            commands::open_profile_url,
            commands::activate_profile_tab,
            commands::close_profile_tab,
            commands::bulk_open_url,
            commands::get_proxies,
            commands::create_proxy,
            commands::bulk_import_proxies,
            commands::delete_proxy,
            commands::check_proxy,
            commands::check_for_updates,
            commands::open_external_url,
            commands::get_guardian_settings,
            commands::update_guardian_settings,
            commands::get_activity_logs,
            commands::clear_activity_logs,
        ])
        .setup(move |app| {
            let app_handle = app.handle().clone();
            let svc = Arc::clone(&svc_for_watcher);
            tauri::async_runtime::spawn(async move {
                svc.cleanup_stale_running_profiles().await;
                let mut ticker = tokio::time::interval(std::time::Duration::from_millis(650));
                loop {
                    ticker.tick().await;
                    if let Ok(closed_profiles) = svc.sync_exited_profiles().await {
                        if !closed_profiles.is_empty() {
                            let _ = app_handle.emit("profiles-updated", closed_profiles);
                        }
                    }
                }
            });
            tracing::info!("Aether Browser desktop workspace initialized.");
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
