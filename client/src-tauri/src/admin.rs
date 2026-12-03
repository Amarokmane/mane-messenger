//! IPC-команды админ-панели (SPEC-ADMIN §3–§7).
//!
//! HTTP делает `mm_api::Client`; UI получает JSON через `invoke`.
//! Каждая мутация несёт `X-Confirm-Password`: пароль приходит из модалки UI
//! и в ядре не хранится.

use mm_api::{
    AdminAuditPage, AdminBlobsPage, AdminStats, AdminUpload, AdminUsersPage, Conversation, Invite,
    MessagesPage, PasswordResetToken, SessionList,
};
use tauri::State;

use crate::api::{AdminMetricsResponse, Http};
use crate::auth::AppError;
use crate::commands::AppState;
use crate::model::Items;

/// `GET /api/v1/admin/users?q=&before=&limit=` → `{items,total}`.
#[tauri::command]
pub async fn admin_users(
    state: State<'_, AppState>,
    query: Option<String>,
    before: Option<String>,
    limit: Option<u32>,
) -> Result<AdminUsersPage, AppError> {
    let client = state.client();
    client
        .admin_users(query.as_deref(), before.as_deref(), limit)
        .await
        .map_err(AppError::from)
}

/// `POST /api/v1/admin/users/{id}/disable` → `null`.
#[tauri::command]
pub async fn admin_user_disable(
    state: State<'_, AppState>,
    user_id: String,
    disabled: bool,
    confirm_password: String,
) -> Result<(), AppError> {
    let client = state.client();
    client
        .admin_set_disabled(&user_id, disabled, &confirm_password)
        .await
        .map_err(AppError::from)
}

/// `POST /api/v1/admin/users/{id}/reset-password` → `{token,expires_at}`.
#[tauri::command]
pub async fn admin_user_reset_password(
    state: State<'_, AppState>,
    user_id: String,
    confirm_password: String,
) -> Result<PasswordResetToken, AppError> {
    let client = state.client();
    client
        .admin_reset_password(&user_id, &confirm_password)
        .await
        .map_err(AppError::from)
}

/// `DELETE /api/v1/admin/users/{id}` → `null`.
#[tauri::command]
pub async fn admin_user_delete(
    state: State<'_, AppState>,
    user_id: String,
    confirm_email: String,
    confirm_password: String,
) -> Result<(), AppError> {
    let client = state.client();
    client
        .admin_delete_user(&user_id, &confirm_email, &confirm_password)
        .await
        .map_err(AppError::from)
}

/// `GET /api/v1/admin/sessions` → `{items}`.
#[tauri::command]
pub async fn admin_sessions(state: State<'_, AppState>) -> Result<SessionList, AppError> {
    let client = state.client();
    client.admin_sessions().await.map_err(AppError::from)
}

/// `DELETE /api/v1/admin/sessions/{id}` → `null`.
#[tauri::command]
pub async fn admin_session_revoke(
    state: State<'_, AppState>,
    session_id: String,
    confirm_password: String,
) -> Result<(), AppError> {
    let client = state.client();
    client
        .admin_revoke_session(&session_id, &confirm_password)
        .await
        .map_err(AppError::from)
}

/// `GET /api/v1/admin/invites` → `{items}`.
#[tauri::command]
pub async fn admin_invites(state: State<'_, AppState>) -> Result<Items<Invite>, AppError> {
    let client = state.client();
    let items = client.admin_invites().await.map_err(AppError::from)?;
    Ok(Items { items })
}

/// `POST /api/v1/admin/invites` → `Invite`.
#[tauri::command]
pub async fn admin_invite_create(
    state: State<'_, AppState>,
    confirm_password: String,
) -> Result<Invite, AppError> {
    let client = state.client();
    client
        .admin_create_invite(&confirm_password)
        .await
        .map_err(AppError::from)
}

/// `GET /api/v1/admin/stats` → `AdminStats`.
#[tauri::command]
pub async fn admin_stats(state: State<'_, AppState>) -> Result<AdminStats, AppError> {
    let client = state.client();
    client.admin_stats().await.map_err(AppError::from)
}

/// `GET /api/v1/admin/metrics?minutes=` → `{step_sec,items}`.
#[tauri::command]
pub async fn admin_metrics(
    state: State<'_, AppState>,
    minutes: Option<u32>,
) -> Result<AdminMetricsResponse, AppError> {
    let client = state.client();
    Http::new().admin_metrics(&client, minutes).await
}

/// `GET /api/v1/admin/audit?before=&limit=` → `{items,has_more}`.
#[tauri::command]
pub async fn admin_audit(
    state: State<'_, AppState>,
    before: Option<String>,
    limit: Option<u32>,
) -> Result<AdminAuditPage, AppError> {
    let client = state.client();
    client
        .admin_audit(before.as_deref(), limit)
        .await
        .map_err(AppError::from)
}

/// `GET /api/v1/admin/users/{id}/conversations` → `{items}`.
#[tauri::command]
pub async fn admin_user_conversations(
    state: State<'_, AppState>,
    user_id: String,
) -> Result<Items<Conversation>, AppError> {
    let client = state.client();
    let items = client
        .admin_user_conversations(&user_id)
        .await
        .map_err(AppError::from)?;
    Ok(Items { items })
}

/// `GET /api/v1/admin/conversations/{id}/messages?before=&limit=`.
///
/// Включает удалённые сообщения: `deleted = true`, `body = null`.
#[tauri::command]
pub async fn admin_conversation_messages(
    state: State<'_, AppState>,
    conversation_id: String,
    before: Option<String>,
    limit: Option<u32>,
) -> Result<MessagesPage, AppError> {
    let client = state.client();
    client
        .admin_conversation_messages(&conversation_id, before.as_deref(), limit)
        .await
        .map_err(AppError::from)
}

/// `GET /api/v1/admin/blobs?before=<sha>&limit=` → `{items,has_more}`.
#[tauri::command]
pub async fn admin_blobs(
    state: State<'_, AppState>,
    before: Option<String>,
    limit: Option<u32>,
) -> Result<AdminBlobsPage, AppError> {
    let client = state.client();
    client
        .admin_blobs(before.as_deref(), limit)
        .await
        .map_err(AppError::from)
}

/// `DELETE /api/v1/admin/blobs/{sha}` → `null`.
#[tauri::command]
pub async fn admin_blob_delete(
    state: State<'_, AppState>,
    sha: String,
    confirm_password: String,
) -> Result<(), AppError> {
    let client = state.client();
    client
        .admin_blob_delete(&sha, &confirm_password)
        .await
        .map_err(AppError::from)
}

/// `GET /api/v1/admin/uploads` → `{items}`.
#[tauri::command]
pub async fn admin_uploads(state: State<'_, AppState>) -> Result<Items<AdminUpload>, AppError> {
    let client = state.client();
    let items = client.admin_uploads().await.map_err(AppError::from)?;
    Ok(Items { items })
}

/// `DELETE /api/v1/admin/uploads/{id}` → `null`.
#[tauri::command]
pub async fn admin_upload_cancel(
    state: State<'_, AppState>,
    id: String,
    confirm_password: String,
) -> Result<(), AppError> {
    let client = state.client();
    client
        .admin_upload_cancel(&id, &confirm_password)
        .await
        .map_err(AppError::from)
}
