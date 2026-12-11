use std::sync::Arc;
use tauri::State;
use crate::browser::cdp::BrowserTabInfo;
use crate::browser::cookies::{CookieExportResult, CookieImportResult, CookieSnapshotResponse};
use crate::models::{BulkCreateProfilesInput, CreateProfileInput, Profile, UpdateProfileInput};
use crate::services::ProfileService;

#[tauri::command]
pub async fn get_profiles(service: State<'_, Arc<ProfileService>>) -> Result<Vec<Profile>, String> {
    service.get_profiles().await
}

#[tauri::command]
pub async fn create_profile(
    input: CreateProfileInput,
    service: State<'_, Arc<ProfileService>>,
) -> Result<Profile, String> {
    service.create_profile(input).await
}

#[tauri::command]
pub async fn bulk_create_profiles(
    input: BulkCreateProfilesInput,
    service: State<'_, Arc<ProfileService>>,
) -> Result<Vec<Profile>, String> {
    service.bulk_create_profiles(input).await
}

#[tauri::command]
pub async fn update_profile(
    input: UpdateProfileInput,
    service: State<'_, Arc<ProfileService>>,
) -> Result<Profile, String> {
    service.update_profile(input).await
}

#[tauri::command]
pub async fn delete_profile(
    id: String,
    service: State<'_, Arc<ProfileService>>,
) -> Result<(), String> {
    service.delete_profile(&id).await
}

#[tauri::command]
pub async fn bulk_delete_profiles(
    ids: Vec<String>,
    service: State<'_, Arc<ProfileService>>,
) -> Result<(), String> {
    for id in ids {
        service.delete_profile(&id).await?;
    }
    Ok(())
}

#[tauri::command]
pub async fn start_profile(
    id: String,
    service: State<'_, Arc<ProfileService>>,
) -> Result<Profile, String> {
    service.start_profile(&id).await
}

#[tauri::command]
pub async fn stop_profile(
    id: String,
    service: State<'_, Arc<ProfileService>>,
) -> Result<Profile, String> {
    service.stop_profile(&id).await
}

#[tauri::command]
pub async fn toggle_favorite(
    id: String,
    service: State<'_, Arc<ProfileService>>,
) -> Result<Profile, String> {
    service.toggle_favorite(&id).await
}

#[tauri::command]
pub async fn toggle_pin(
    id: String,
    service: State<'_, Arc<ProfileService>>,
) -> Result<Profile, String> {
    service.toggle_pin(&id).await
}

#[tauri::command]
pub async fn move_profiles_to_group(
    ids: Vec<String>,
    group_id: Option<String>,
    group_name: Option<String>,
    service: State<'_, Arc<ProfileService>>,
) -> Result<(), String> {
    service.move_profiles_to_group(&ids, group_id, group_name).await
}

#[tauri::command]
pub async fn get_profile_cookies(
    id: String,
    service: State<'_, Arc<ProfileService>>,
) -> Result<CookieSnapshotResponse, String> {
    service.get_profile_cookies(&id).await
}

#[tauri::command]
pub async fn import_profile_cookies(
    id: String,
    raw: String,
    service: State<'_, Arc<ProfileService>>,
) -> Result<CookieImportResult, String> {
    service.import_profile_cookies(&id, &raw).await
}

#[tauri::command]
pub async fn clear_profile_cookies(
    id: String,
    service: State<'_, Arc<ProfileService>>,
) -> Result<(), String> {
    service.clear_profile_cookies(&id).await
}

#[tauri::command]
pub async fn export_profile_cookies(
    id: String,
    service: State<'_, Arc<ProfileService>>,
) -> Result<CookieExportResult, String> {
    service.export_profile_cookies(&id).await
}

#[tauri::command]
pub async fn get_profile_tabs(
    id: String,
    service: State<'_, Arc<ProfileService>>,
) -> Result<Vec<BrowserTabInfo>, String> {
    service.get_profile_tabs(&id).await
}

#[tauri::command]
pub async fn open_profile_url(
    id: String,
    url: String,
    service: State<'_, Arc<ProfileService>>,
) -> Result<String, String> {
    service.open_profile_url(&id, &url).await
}

#[tauri::command]
pub async fn activate_profile_tab(
    id: String,
    target_id: String,
    service: State<'_, Arc<ProfileService>>,
) -> Result<(), String> {
    service.activate_profile_tab(&id, &target_id).await
}

#[tauri::command]
pub async fn close_profile_tab(
    id: String,
    target_id: String,
    service: State<'_, Arc<ProfileService>>,
) -> Result<(), String> {
    service.close_profile_tab(&id, &target_id).await
}

#[tauri::command]
pub async fn bulk_open_url(
    ids: Vec<String>,
    url: String,
    service: State<'_, Arc<ProfileService>>,
) -> Result<usize, String> {
    service.bulk_open_url(&ids, &url).await
}
