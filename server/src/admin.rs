//! Админ-API: пользователи, сессии, инвайты, статистика и журнал.
//!
//! Контракт: Docs/CONTRACT.md §5, §6, §8, §11; Docs/SPEC-ADMIN.md.
//! Все маршруты требуют `role='admin'`; мутации — ещё и заголовок
//! `X-Confirm-Password` с текущим паролем администратора.

use std::{
    fs,
    path::{Path as FsPath, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use argon2::{
    password_hash::{PasswordHash, PasswordVerifier},
    Algorithm, Argon2, Params, Version,
};
use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
    Json, Router,
};
use rand::{rngs::OsRng, RngCore};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{Connection, FromRow, SqlitePool};
use ulid::Ulid;

use crate::{
    audit,
    auth::{self, AuthUser},
    chat,
    error::{AppError, RequestId},
    files::{valid_sha, BLOB_TTL_MS},
    http::{ApiJson, AppState},
};

/// Предел страницы по умолчанию.
const DEFAULT_LIMIT: i64 = 50;
/// Максимальный предел страницы.
const MAX_LIMIT: i64 = 100;
/// Длина кода инвайта.
const INVITE_CODE_LEN: usize = 12;
/// Срок жизни инвайта: 7 дней.
const INVITE_TTL_MS: i64 = 604_800_000;
/// Срок жизни токена сброса: 15 минут.
const RESET_TTL_MS: i64 = 900_000;
/// Энтропия токена сброса.
/// Алфавит инвайта: Crockford-подобный без I, O, 0, 1.
const INVITE_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
/// Заголовок подтверждения пароля.
const CONFIRM_HEADER: &str = "x-confirm-password";

/// Маршруты админ-панели.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/admin/users", get(list_users))
        .route(
            "/api/v1/admin/users/{id}/conversations",
            get(user_conversations),
        )
        .route(
            "/api/v1/admin/conversations/{id}/messages",
            get(conversation_messages),
        )
        .route("/api/v1/admin/users/{id}/disable", post(disable_user))
        .route(
            "/api/v1/admin/users/{id}/reset-password",
            post(reset_user_password),
        )
        .route("/api/v1/admin/users/{id}", delete(delete_user))
        .route("/api/v1/admin/sessions", get(list_sessions))
        .route("/api/v1/admin/sessions/{id}", delete(revoke_session))
        .route(
            "/api/v1/admin/invites",
            get(list_invites).post(create_invite),
        )
        .route("/api/v1/admin/stats", get(stats))
        .route("/api/v1/admin/audit", get(list_audit))
        .route("/api/v1/admin/blobs", get(list_blobs))
        .route("/api/v1/admin/blobs/{sha}", delete(delete_blob))
        .route("/api/v1/admin/uploads", get(list_uploads))
        .route("/api/v1/admin/uploads/{id}", delete(cancel_upload))
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |delta| {
            i64::try_from(delta.as_millis()).unwrap_or(i64::MAX)
        })
}

fn normalize_email(email: &str) -> String {
    email.trim().to_lowercase()
}

fn error_response(
    status: StatusCode,
    code: &'static str,
    message: &'static str,
    request_id: &RequestId,
) -> Response {
    (
        status,
        Json(json!({
            "error": {
                "code": code,
                "message": message,
                "request_id": request_id.as_str(),
            }
        })),
    )
        .into_response()
}

fn confirm_required(request_id: &RequestId) -> Response {
    error_response(
        StatusCode::FORBIDDEN,
        "confirm_required",
        "password confirmation required",
        request_id,
    )
}

fn internal_error(err: sqlx::Error, request_id: &RequestId, context: &str) -> Response {
    tracing::error!(request_id = %request_id, error = %err, context, "admin query failed");
    AppError::internal(request_id.clone()).into_response()
}

/// Пропускает только администратора; иначе 403 `forbidden` и запись в журнал.
async fn require_admin(state: &AppState, auth: &AuthUser) -> Result<(), Response> {
    if auth.user.role != "admin" {
        audit::record(
            &state.pool,
            Some(&auth.user.id),
            "admin.forbidden",
            "denied",
            Some(&auth.user.id),
            Some(&auth.ip),
            now_ms(),
        )
        .await;
        return Err(AppError::forbidden(auth.request_id.clone()).into_response());
    }
    Ok(())
}

/// Проверяет `X-Confirm-Password` тем же Argon2id, что и вход.
async fn require_confirm(
    state: &AppState,
    auth: &AuthUser,
    headers: &HeaderMap,
) -> Result<(), Response> {
    let provided = headers
        .get(CONFIRM_HEADER)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();

    let valid = if provided.is_empty() {
        false
    } else {
        match password_matches(state, provided, &auth.user.pass_hash, &auth.request_id).await {
            Ok(valid) => valid,
            Err(response) => return Err(response),
        }
    };

    if !valid {
        audit::record(
            &state.pool,
            Some(&auth.user.id),
            "admin.confirm_failed",
            "failed",
            Some(&auth.user.id),
            Some(&auth.ip),
            now_ms(),
        )
        .await;
        return Err(confirm_required(&auth.request_id));
    }
    Ok(())
}

async fn password_matches(
    state: &AppState,
    password: &str,
    hash: &str,
    request_id: &RequestId,
) -> Result<bool, Response> {
    let permit = state
        .argon_semaphore
        .clone()
        .try_acquire_owned()
        .map_err(|_| AppError::busy(request_id.clone()).into_response())?;
    let password = password.to_string();
    let hash = hash.to_string();

    let result = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        verify_password_blocking(&password, &hash)
    })
    .await;

    match result {
        Ok(Ok(valid)) => Ok(valid),
        Ok(Err(err)) => {
            tracing::error!(error = %err, "password verification failed");
            Err(AppError::internal(request_id.clone()).into_response())
        }
        Err(err) => {
            tracing::error!(error = %err, "password verification task failed");
            Err(AppError::internal(request_id.clone()).into_response())
        }
    }
}

fn verify_password_blocking(password: &str, hash: &str) -> Result<bool, String> {
    let parsed = PasswordHash::new(hash).map_err(|err| err.to_string())?;
    let params = Params::new(65_536, 3, 1, Some(32)).map_err(|err| err.to_string())?;
    let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    Ok(argon2.verify_password(password.as_bytes(), &parsed).is_ok())
}

/// Проверяет limit, сохраняя `request_id` ошибки.
fn parse_limit(limit: Option<i64>, request_id: &RequestId) -> Result<i64, Response> {
    let limit = limit.unwrap_or(DEFAULT_LIMIT);
    if !(1..=MAX_LIMIT).contains(&limit) {
        return Err(AppError::limit_out_of_range(request_id.clone()).into_response());
    }
    Ok(limit)
}

#[derive(Deserialize)]
struct UsersQuery {
    q: Option<String>,
    before: Option<String>,
    limit: Option<i64>,
}

/// Элемент списка пользователей: поля `users` плюс число отправленных сообщений.
#[derive(Debug, Serialize, FromRow)]
struct AdminUser {
    id: String,
    email: String,
    display_name: String,
    role: String,
    disabled: bool,
    deleted_at: Option<i64>,
    created_at: i64,
    last_seen: Option<i64>,
    messages_count: i64,
}

/// `GET /api/v1/admin/users`
async fn list_users(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(query): Query<UsersQuery>,
) -> Result<Response, Response> {
    require_admin(&state, &auth).await?;
    let limit = parse_limit(query.limit, &auth.request_id)?;

    let before = match query.before.as_deref().map(str::trim) {
        None | Some("") => String::new(),
        Some(value) => match Ulid::from_string(value) {
            Ok(ulid) => ulid.to_string(),
            Err(_) => {
                return Err(AppError::invalid_cursor(auth.request_id.clone()).into_response());
            }
        },
    };

    let pattern = query
        .q
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| format!("%{}%", escape_like(value)))
        .unwrap_or_default();

    let rows: Vec<AdminUser> = sqlx::query_as(
        "SELECT u.id, u.email, u.display_name, u.role, u.disabled, u.deleted_at, \
                u.created_at, u.last_seen, \
                (SELECT COUNT(*) FROM messages m WHERE m.sender_id = u.id) AS messages_count \
         FROM users u \
         WHERE (?1 = '' OR u.email LIKE ?1 ESCAPE '\\' OR u.display_name LIKE ?1 ESCAPE '\\') \
           AND (?2 = '' OR u.id < ?2) \
         ORDER BY u.id DESC LIMIT ?3",
    )
    .bind(&pattern)
    .bind(&before)
    .bind(limit)
    .fetch_all(&state.pool)
    .await
    .map_err(|err| internal_error(err, &auth.request_id, "admin users list"))?;

    let total: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM users u \
         WHERE (?1 = '' OR u.email LIKE ?1 ESCAPE '\\' OR u.display_name LIKE ?1 ESCAPE '\\')",
    )
    .bind(&pattern)
    .fetch_one(&state.pool)
    .await
    .map_err(|err| internal_error(err, &auth.request_id, "admin users total"))?;

    Ok(Json(json!({ "items": rows, "total": total })).into_response())
}

fn escape_like(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

#[derive(Deserialize)]
struct DisableRequest {
    disabled: bool,
}

#[derive(FromRow)]
struct TargetUser {
    id: String,
    role: String,
    disabled: bool,
    deleted_at: Option<i64>,
}

/// `POST /api/v1/admin/users/{id}/disable`
async fn disable_user(
    State(state): State<AppState>,
    auth: AuthUser,
    headers: HeaderMap,
    Path(id): Path<String>,
    ApiJson(request): ApiJson<DisableRequest>,
) -> Result<Response, Response> {
    require_admin(&state, &auth).await?;
    require_confirm(&state, &auth, &headers).await?;

    let action = if request.disabled {
        "user.disabled"
    } else {
        "user.enabled"
    };
    let now = now_ms();

    let target: Option<TargetUser> =
        sqlx::query_as("SELECT id, role, disabled, deleted_at FROM users WHERE id = ?")
            .bind(&id)
            .fetch_optional(&state.pool)
            .await
            .map_err(|err| internal_error(err, &auth.request_id, "admin disable lookup"))?;

    let Some(target) = target.filter(|user| user.deleted_at.is_none()) else {
        audit::record(
            &state.pool,
            Some(&auth.user.id),
            action,
            "failed",
            Some(&id),
            Some(&auth.ip),
            now,
        )
        .await;
        return Err(AppError::not_found(auth.request_id.clone()).into_response());
    };

    if request.disabled && target.id == auth.user.id {
        audit::record(
            &state.pool,
            Some(&auth.user.id),
            action,
            "denied",
            Some(&id),
            Some(&auth.ip),
            now,
        )
        .await;
        return Err(AppError::validation_failed(auth.request_id.clone()).into_response());
    }

    if request.disabled && target.role == "admin" && !target.disabled {
        let active_admins: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM users \
             WHERE role = 'admin' AND disabled = 0 AND deleted_at IS NULL",
        )
        .fetch_one(&state.pool)
        .await
        .map_err(|err| internal_error(err, &auth.request_id, "admin count"))?;

        if active_admins <= 1 {
            audit::record(
                &state.pool,
                Some(&auth.user.id),
                action,
                "denied",
                Some(&id),
                Some(&auth.ip),
                now,
            )
            .await;
            return Err(AppError::validation_failed(auth.request_id.clone()).into_response());
        }
    }

    sqlx::query("UPDATE users SET disabled = ? WHERE id = ?")
        .bind(request.disabled)
        .bind(&target.id)
        .execute(&state.pool)
        .await
        .map_err(|err| internal_error(err, &auth.request_id, "admin disable update"))?;

    audit::record(
        &state.pool,
        Some(&auth.user.id),
        action,
        "ok",
        Some(&id),
        Some(&auth.ip),
        now,
    )
    .await;

    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `POST /api/v1/admin/users/{id}/reset-password`
async fn reset_user_password(
    State(state): State<AppState>,
    auth: AuthUser,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, Response> {
    require_admin(&state, &auth).await?;
    require_confirm(&state, &auth, &headers).await?;

    let now = now_ms();
    let target: Option<(String, Option<i64>)> =
        sqlx::query_as("SELECT id, deleted_at FROM users WHERE id = ?")
            .bind(&id)
            .fetch_optional(&state.pool)
            .await
            .map_err(|err| internal_error(err, &auth.request_id, "admin reset lookup"))?;

    let Some((user_id, _)) = target.filter(|(_, deleted_at)| deleted_at.is_none()) else {
        audit::record(
            &state.pool,
            Some(&auth.user.id),
            "auth.reset_requested",
            "failed",
            Some(&id),
            Some(&auth.ip),
            now,
        )
        .await;
        return Err(AppError::not_found(auth.request_id.clone()).into_response());
    };

    let (token, expires_at) = new_reset_token();
    let token_hash = auth::sha256_hex(&token);

    let mut tx = state
        .pool
        .begin()
        .await
        .map_err(|err| internal_error(err, &auth.request_id, "admin reset begin"))?;

    sqlx::query("UPDATE users SET reset_token_hash = ?, reset_expires_at = ? WHERE id = ?")
        .bind(&token_hash)
        .bind(expires_at)
        .bind(&user_id)
        .execute(&mut *tx)
        .await
        .map_err(|err| internal_error(err, &auth.request_id, "admin reset update"))?;

    sqlx::query("DELETE FROM sessions WHERE user_id = ?")
        .bind(&user_id)
        .execute(&mut *tx)
        .await
        .map_err(|err| internal_error(err, &auth.request_id, "admin reset revoke"))?;

    tx.commit()
        .await
        .map_err(|err| internal_error(err, &auth.request_id, "admin reset commit"))?;

    audit::record(
        &state.pool,
        Some(&auth.user.id),
        "auth.reset_requested",
        "ok",
        Some(&user_id),
        Some(&auth.ip),
        now,
    )
    .await;

    Ok(Json(json!({ "token": token, "expires_at": expires_at })).into_response())
}

fn new_reset_token() -> (String, i64) {
    (crate::auth::new_reset_code(), now_ms() + RESET_TTL_MS)
}

#[derive(Deserialize)]
struct DeleteUserRequest {
    confirm_email: String,
}

/// `DELETE /api/v1/admin/users/{id}`
async fn delete_user(
    State(state): State<AppState>,
    auth: AuthUser,
    headers: HeaderMap,
    Path(id): Path<String>,
    ApiJson(request): ApiJson<DeleteUserRequest>,
) -> Result<Response, Response> {
    require_admin(&state, &auth).await?;
    require_confirm(&state, &auth, &headers).await?;

    let now = now_ms();
    let target: Option<(String, Option<i64>)> =
        sqlx::query_as("SELECT email, deleted_at FROM users WHERE id = ?")
            .bind(&id)
            .fetch_optional(&state.pool)
            .await
            .map_err(|err| internal_error(err, &auth.request_id, "admin delete lookup"))?;

    let Some((email, deleted_at)) = target else {
        audit::record(
            &state.pool,
            Some(&auth.user.id),
            "user.deleted",
            "failed",
            Some(&id),
            Some(&auth.ip),
            now,
        )
        .await;
        return Err(AppError::not_found(auth.request_id.clone()).into_response());
    };

    if deleted_at.is_some() {
        audit::record(
            &state.pool,
            Some(&auth.user.id),
            "user.deleted",
            "failed",
            Some(&id),
            Some(&auth.ip),
            now,
        )
        .await;
        return Err(AppError::not_found(auth.request_id.clone()).into_response());
    }

    if normalize_email(&request.confirm_email) != normalize_email(&email) {
        audit::record(
            &state.pool,
            Some(&auth.user.id),
            "user.deleted",
            "failed",
            Some(&id),
            Some(&auth.ip),
            now,
        )
        .await;
        return Err(AppError::validation_failed(auth.request_id.clone()).into_response());
    }

    let mut tx = state
        .pool
        .begin()
        .await
        .map_err(|err| internal_error(err, &auth.request_id, "admin delete begin"))?;

    let updated =
        sqlx::query("UPDATE users SET deleted_at = ? WHERE id = ? AND deleted_at IS NULL")
            .bind(now)
            .bind(&id)
            .execute(&mut *tx)
            .await
            .map_err(|err| internal_error(err, &auth.request_id, "admin delete update"))?;

    if updated.rows_affected() != 1 {
        let _ = tx.rollback().await;
        return Err(AppError::not_found(auth.request_id.clone()).into_response());
    }

    sqlx::query("DELETE FROM sessions WHERE user_id = ?")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(|err| internal_error(err, &auth.request_id, "admin delete revoke"))?;

    tx.commit()
        .await
        .map_err(|err| internal_error(err, &auth.request_id, "admin delete commit"))?;

    audit::record(
        &state.pool,
        Some(&auth.user.id),
        "user.deleted",
        "ok",
        Some(&id),
        Some(&auth.ip),
        now,
    )
    .await;

    Ok(StatusCode::NO_CONTENT.into_response())
}

#[derive(Debug, Serialize, FromRow)]
struct AdminSession {
    id: String,
    user_id: String,
    ua: Option<String>,
    ip: Option<String>,
    created_at: i64,
    expires_at: i64,
    current: bool,
}

/// `GET /api/v1/admin/sessions`
async fn list_sessions(
    State(state): State<AppState>,
    auth: AuthUser,
) -> Result<Response, Response> {
    require_admin(&state, &auth).await?;

    let rows: Vec<AdminSession> = sqlx::query_as(
        "SELECT id, user_id, ua, ip, created_at, expires_at, 0 AS current \
         FROM sessions WHERE expires_at > ? ORDER BY created_at DESC",
    )
    .bind(now_ms())
    .fetch_all(&state.pool)
    .await
    .map_err(|err| internal_error(err, &auth.request_id, "admin sessions list"))?;

    Ok(Json(json!({ "items": rows })).into_response())
}

/// `DELETE /api/v1/admin/sessions/{id}`
async fn revoke_session(
    State(state): State<AppState>,
    auth: AuthUser,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, Response> {
    require_admin(&state, &auth).await?;
    require_confirm(&state, &auth, &headers).await?;

    let now = now_ms();
    let deleted = sqlx::query("DELETE FROM sessions WHERE id = ?")
        .bind(&id)
        .execute(&state.pool)
        .await
        .map_err(|err| internal_error(err, &auth.request_id, "admin session delete"))?;

    if deleted.rows_affected() == 0 {
        audit::record(
            &state.pool,
            Some(&auth.user.id),
            "session.revoked",
            "failed",
            Some(&id),
            Some(&auth.ip),
            now,
        )
        .await;
        return Err(AppError::not_found(auth.request_id.clone()).into_response());
    }

    audit::record(
        &state.pool,
        Some(&auth.user.id),
        "session.revoked",
        "ok",
        Some(&id),
        Some(&auth.ip),
        now,
    )
    .await;

    Ok(StatusCode::NO_CONTENT.into_response())
}

#[derive(Debug, Serialize, FromRow)]
struct AdminInvite {
    code: String,
    created_by: Option<String>,
    created_at: i64,
    expires_at: Option<i64>,
    used_by: Option<String>,
    used_at: Option<i64>,
}

/// `GET /api/v1/admin/invites`
async fn list_invites(State(state): State<AppState>, auth: AuthUser) -> Result<Response, Response> {
    require_admin(&state, &auth).await?;

    let rows: Vec<AdminInvite> = sqlx::query_as(
        "SELECT code, created_by, created_at, expires_at, used_by, used_at \
         FROM invites ORDER BY created_at DESC",
    )
    .fetch_all(&state.pool)
    .await
    .map_err(|err| internal_error(err, &auth.request_id, "admin invites list"))?;

    Ok(Json(json!({ "items": rows })).into_response())
}

/// `POST /api/v1/admin/invites`
async fn create_invite(
    State(state): State<AppState>,
    auth: AuthUser,
    headers: HeaderMap,
) -> Result<Response, Response> {
    require_admin(&state, &auth).await?;
    require_confirm(&state, &auth, &headers).await?;

    let now = now_ms();
    let invite = AdminInvite {
        code: new_invite_code(),
        created_by: Some(auth.user.id.clone()),
        created_at: now,
        expires_at: Some(now + INVITE_TTL_MS),
        used_by: None,
        used_at: None,
    };

    sqlx::query(
        "INSERT INTO invites (code, created_by, created_at, expires_at) VALUES (?, ?, ?, ?)",
    )
    .bind(&invite.code)
    .bind(&invite.created_by)
    .bind(invite.created_at)
    .bind(invite.expires_at)
    .execute(&state.pool)
    .await
    .map_err(|err| internal_error(err, &auth.request_id, "admin invite insert"))?;

    audit::record(
        &state.pool,
        Some(&auth.user.id),
        "invite.created",
        "ok",
        Some(&invite.code),
        Some(&auth.ip),
        now,
    )
    .await;

    Ok((StatusCode::CREATED, Json(json!({ "invite": invite }))).into_response())
}

fn new_invite_code() -> String {
    let mut rng = OsRng;
    (0..INVITE_CODE_LEN)
        .map(|_| {
            let index = (rng.next_u32() as usize) % INVITE_ALPHABET.len();
            char::from(INVITE_ALPHABET[index])
        })
        .collect()
}

/// `GET /api/v1/admin/stats`
async fn stats(State(state): State<AppState>, auth: AuthUser) -> Result<Response, Response> {
    require_admin(&state, &auth).await?;

    let page_count: i64 = sqlx::query_scalar("PRAGMA page_count")
        .fetch_one(&state.pool)
        .await
        .map_err(|err| internal_error(err, &auth.request_id, "stats page_count"))?;
    let page_size: i64 = sqlx::query_scalar("PRAGMA page_size")
        .fetch_one(&state.pool)
        .await
        .map_err(|err| internal_error(err, &auth.request_id, "stats page_size"))?;
    let messages_total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM messages")
        .fetch_one(&state.pool)
        .await
        .map_err(|err| internal_error(err, &auth.request_id, "stats messages"))?;
    let users_total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
        .fetch_one(&state.pool)
        .await
        .map_err(|err| internal_error(err, &auth.request_id, "stats users"))?;
    let conversations_total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM conversations")
        .fetch_one(&state.pool)
        .await
        .map_err(|err| internal_error(err, &auth.request_id, "stats conversations"))?;
    let blobs_total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM blobs")
        .fetch_one(&state.pool)
        .await
        .map_err(|err| internal_error(err, &auth.request_id, "stats blobs"))?;

    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64);
    let since_ms = now_ms - 86_400_000;
    let messages_24h: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM messages WHERE sent_at >= ?1")
        .bind(since_ms)
        .fetch_one(&state.pool)
        .await
        .map_err(|err| internal_error(err, &auth.request_id, "stats messages_24h"))?;
    let users_24h: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE created_at >= ?1")
        .bind(since_ms)
        .fetch_one(&state.pool)
        .await
        .map_err(|err| internal_error(err, &auth.request_id, "stats users_24h"))?;

    // Обход каталогов и опрос дисков/ЦП — блокирующая работа: уводим её
    // с async-рантайма одним заданием.
    let data_root = data_root(&state.config.db_path);
    let db_path = state.config.db_path.clone();
    let host = tokio::task::spawn_blocking(move || host_metrics(&data_root, &db_path))
        .await
        .unwrap_or_default();

    let db_size_bytes = page_count * page_size;
    let storage_bytes = db_size_bytes as u64
        + host.media_bytes
        + host.thumbs_bytes
        + host.avatars_bytes
        + host.uploads_bytes;

    let stats = json!({
        "uptime_sec": state.started_at.elapsed().as_secs(),
        "db_size_bytes": db_size_bytes,
        "ws_connections": state.hub.count(),
        "users_online": state.hub.users_online(),
        "messages_total": messages_total,
        "messages_24h": messages_24h,
        "users_total": users_total,
        "users_24h": users_24h,
        "conversations_total": conversations_total,
        "blobs_total": blobs_total,
        "media_bytes": host.media_bytes,
        "thumbs_bytes": host.thumbs_bytes,
        "avatars_bytes": host.avatars_bytes,
        "uploads_bytes": host.uploads_bytes,
        "storage_bytes": storage_bytes,
        "disk_total_bytes": host.disk_total_bytes,
        "disk_free_bytes": host.disk_free_bytes,
        "cpu_percent": host.cpu_percent,
        "mem_total_bytes": host.mem_total_bytes,
        "mem_used_bytes": host.mem_used_bytes,
        "rss_bytes": rss_bytes(),
    });

    Ok(Json(json!({ "stats": stats })).into_response())
}

/// Каталог данных рядом с файлом базы.
fn data_root(db_path: &FsPath) -> PathBuf {
    db_path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map_or_else(|| PathBuf::from("."), FsPath::to_path_buf)
}

/// Фактический размер каталога с рекурсией; отсутствующий каталог — 0.
fn dir_size(path: &FsPath) -> u64 {
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    let mut total = 0;
    for entry in entries.flatten() {
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if metadata.is_dir() {
            total += dir_size(&entry.path());
        } else if metadata.is_file() {
            total += metadata.len();
        }
    }
    total
}

/// Метрики хоста для `admin.stats`: каталоги данных, диск, ЦП и память.
fn host_metrics(root: &FsPath, db_path: &FsPath) -> HostMetrics {
    let (disk_total_bytes, disk_free_bytes) = disk_usage(db_path);
    let (mem_total_bytes, mem_used_bytes) = memory_usage();
    HostMetrics {
        media_bytes: dir_size(&root.join("blobs")),
        thumbs_bytes: dir_size(&root.join("thumbs")),
        avatars_bytes: dir_size(&root.join("avatars")),
        uploads_bytes: dir_size(&root.join("uploads")),
        disk_total_bytes,
        disk_free_bytes,
        cpu_percent: cpu_percent(),
        mem_total_bytes,
        mem_used_bytes,
    }
}

#[derive(Debug, Default)]
struct HostMetrics {
    media_bytes: u64,
    thumbs_bytes: u64,
    avatars_bytes: u64,
    uploads_bytes: u64,
    disk_total_bytes: u64,
    disk_free_bytes: u64,
    cpu_percent: f64,
    mem_total_bytes: u64,
    mem_used_bytes: u64,
}

/// Объём и свободное место файловой системы с данными.
fn disk_usage(db_path: &FsPath) -> (u64, u64) {
    let disks = sysinfo::Disks::new_with_refreshed_list();
    let mut target = db_path
        .canonicalize()
        .unwrap_or_else(|_| db_path.to_path_buf())
        .to_string_lossy()
        .to_lowercase();
    // Windows canonicalize возвращает verbatim-путь `\\?\C:\…`.
    if let Some(stripped) = target.strip_prefix(r"\\?\") {
        target = stripped.to_string();
    }
    let mount = |disk: &&sysinfo::Disk| disk.mount_point().to_string_lossy().to_lowercase();
    let disk = disks
        .list()
        .iter()
        .filter(|disk| target.starts_with(&mount(disk)))
        .max_by_key(|disk| disk.mount_point().as_os_str().len())
        .or_else(|| {
            disks
                .list()
                .iter()
                .find(|disk| disk.mount_point() == FsPath::new("/"))
        })
        .or_else(|| disks.list().iter().max_by_key(|disk| disk.total_space()));
    disk.map_or((0, 0), |disk| (disk.total_space(), disk.available_space()))
}

/// Загрузка ЦП в процентах. Linux — дельта `/proc/stat` между вызовами;
/// первая выборка и другие ОС — 0.
fn cpu_percent() -> f64 {
    #[cfg(target_os = "linux")]
    {
        static PREV: std::sync::Mutex<Option<(u64, u64)>> = std::sync::Mutex::new(None);
        let Some((total, idle)) = read_proc_stat() else {
            return 0.0;
        };
        let mut prev = PREV.lock().unwrap_or_else(|err| err.into_inner());
        let Some((prev_total, prev_idle)) = *prev else {
            *prev = Some((total, idle));
            return 0.0;
        };
        *prev = Some((total, idle));
        let total_delta = total.saturating_sub(prev_total);
        let idle_delta = idle.saturating_sub(prev_idle);
        if total_delta == 0 {
            return 0.0;
        }
        let busy = total_delta.saturating_sub(idle_delta);
        busy as f64 * 100.0 / total_delta as f64
    }
    #[cfg(not(target_os = "linux"))]
    {
        0.0
    }
}

/// Первая строка `/proc/stat`: (всего тиков, тиков простоя).
#[cfg(target_os = "linux")]
fn read_proc_stat() -> Option<(u64, u64)> {
    let content = fs::read_to_string("/proc/stat").ok()?;
    let line = content.lines().next()?;
    let mut fields = line.split_whitespace();
    if fields.next()? != "cpu" {
        return None;
    }
    let ticks: Vec<u64> = fields.filter_map(|field| field.parse().ok()).collect();
    // user nice system idle iowait irq softirq steal ...; гость входит в user/nice.
    if ticks.len() < 4 {
        return None;
    }
    let total: u64 = ticks.iter().take(8).sum();
    let idle = ticks[3] + ticks.get(4).copied().unwrap_or(0);
    Some((total, idle))
}

/// Память: Linux — `/proc/meminfo` (`MemTotal`, `MemAvailable`),
/// иначе — `sysinfo`.
fn memory_usage() -> (u64, u64) {
    #[cfg(target_os = "linux")]
    if let Some(usage) = read_proc_meminfo() {
        return usage;
    }
    let mut system = sysinfo::System::new();
    system.refresh_memory();
    (system.total_memory(), system.used_memory())
}

#[cfg(target_os = "linux")]
fn read_proc_meminfo() -> Option<(u64, u64)> {
    let content = fs::read_to_string("/proc/meminfo").ok()?;
    let mut total_kib = None;
    let mut available_kib = None;
    for line in content.lines() {
        let mut parts = line.split_whitespace();
        let Some(key) = parts.next() else {
            continue;
        };
        match key {
            "MemTotal:" => {
                total_kib = parts.next().and_then(|value| value.parse::<u64>().ok());
            }
            "MemAvailable:" => {
                available_kib = parts.next().and_then(|value| value.parse::<u64>().ok());
            }
            _ => {}
        }
    }
    let total_kib = total_kib?;
    let available_kib = available_kib.unwrap_or(0).min(total_kib);
    let total = total_kib * 1024;
    let used = (total_kib - available_kib) * 1024;
    Some((total, used))
}

fn rss_bytes() -> u64 {
    let mut system = sysinfo::System::new();
    system.refresh_processes();
    system
        .process(sysinfo::Pid::from_u32(std::process::id()))
        .map_or(0, sysinfo::Process::memory)
}

#[derive(Deserialize)]
struct AuditQuery {
    before: Option<String>,
    limit: Option<i64>,
}

#[derive(Debug, Serialize, FromRow)]
struct AuditEntry {
    id: i64,
    actor_id: Option<String>,
    action: String,
    result: String,
    target: Option<String>,
    ip: Option<String>,
    at: i64,
}

/// `GET /api/v1/admin/audit`
async fn list_audit(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(query): Query<AuditQuery>,
) -> Result<Response, Response> {
    require_admin(&state, &auth).await?;
    let limit = parse_limit(query.limit, &auth.request_id)?;

    let before = match query.before.as_deref().map(str::trim) {
        None | Some("") => 0,
        Some(value) => match value.parse::<i64>() {
            Ok(id) if id > 0 => id,
            _ => {
                return Err(AppError::invalid_cursor(auth.request_id.clone()).into_response());
            }
        },
    };

    let mut rows: Vec<AuditEntry> = sqlx::query_as(
        "SELECT id, actor_id, action, result, target, ip, at FROM audit_log \
         WHERE (?1 = 0 OR id < ?1) ORDER BY id DESC LIMIT ?2",
    )
    .bind(before)
    .bind(limit + 1)
    .fetch_all(&state.pool)
    .await
    .map_err(|err| internal_error(err, &auth.request_id, "admin audit list"))?;

    let has_more = rows.len() as i64 > limit;
    rows.truncate(usize::try_from(limit).unwrap_or(0));

    Ok(Json(json!({ "items": rows, "has_more": has_more })).into_response())
}

/// `GET /api/v1/admin/users/{id}/conversations`
///
/// Все беседы пользователя с `peer`, `unread`, `updated_at` и `last_message`.
/// `unread` и `last_message` считаются так же, как в клиенте: скрытые этим
/// пользователем сообщения не учитываются.
async fn user_conversations(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(user_id): Path<String>,
) -> Result<Response, Response> {
    require_admin(&state, &auth).await?;

    let exists: Option<i64> = sqlx::query_scalar("SELECT 1 FROM users WHERE id = ?")
        .bind(&user_id)
        .fetch_optional(&state.pool)
        .await
        .map_err(|err| internal_error(err, &auth.request_id, "admin user conversations user"))?;
    if exists.is_none() {
        return Err(AppError::not_found(auth.request_id.clone()).into_response());
    }

    let items = chat::conversations_for_user(
        &state.pool,
        &state.storage,
        &user_id,
        &auth.request_id,
        |id| state.hub.is_online(id),
        false,
    )
    .await
    .map_err(IntoResponse::into_response)?;

    Ok(Json(json!({ "items": items })).into_response())
}

#[derive(Deserialize)]
struct AdminMessagesQuery {
    before: Option<String>,
    limit: Option<i64>,
}

#[derive(Debug, FromRow)]
struct AdminMessageRow {
    id: String,
    conversation_id: String,
    sender_id: String,
    kind: String,
    body: Vec<u8>,
    client_id: String,
    sent_at: i64,
    delivered_at: Option<i64>,
    read_at: Option<i64>,
    failed_at: Option<i64>,
    fail_reason: Option<String>,
    deleted_at: Option<i64>,
    deleted_by: Option<String>,
}

/// Сообщение в админской выдаче: всегда полный текст плюс следы удаления.
#[derive(Debug, Serialize)]
struct AdminMessage {
    id: String,
    conversation_id: String,
    sender_id: String,
    kind: String,
    body: String,
    client_id: String,
    status: &'static str,
    sent_at: i64,
    delivered_at: Option<i64>,
    read_at: Option<i64>,
    failed_at: Option<i64>,
    fail_reason: Option<String>,
    deleted: bool,
    deleted_by: Option<String>,
    hidden_for: Vec<String>,
    attachment: Option<crate::files::Attachment>,
}

/// `GET /api/v1/admin/conversations/{id}/messages`
///
/// В отличие от клиентского списка отдаёт и удалённые «для всех», и скрытые
/// «у себя» сообщения, всегда с полным текстом.
async fn conversation_messages(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(conversation_id): Path<String>,
    Query(query): Query<AdminMessagesQuery>,
) -> Result<Response, Response> {
    require_admin(&state, &auth).await?;
    let limit = parse_limit(query.limit, &auth.request_id)?;

    let before = match query.before.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(value) => match Ulid::from_string(value) {
            Ok(ulid) => Some(ulid.to_string()),
            Err(_) => {
                return Err(AppError::invalid_cursor(auth.request_id.clone()).into_response());
            }
        },
    };

    let exists: Option<i64> = sqlx::query_scalar("SELECT 1 FROM conversations WHERE id = ?")
        .bind(&conversation_id)
        .fetch_optional(&state.pool)
        .await
        .map_err(|err| internal_error(err, &auth.request_id, "admin conversation lookup"))?;
    if exists.is_none() {
        return Err(AppError::not_found(auth.request_id.clone()).into_response());
    }

    let mut rows: Vec<AdminMessageRow> = sqlx::query_as(
        "SELECT id, conversation_id, sender_id, kind, body, client_id, sent_at, \
         delivered_at, read_at, failed_at, fail_reason, deleted_at, deleted_by \
         FROM messages WHERE conversation_id = ?1 AND (?2 IS NULL OR id < ?2) \
         ORDER BY id DESC LIMIT ?3",
    )
    .bind(&conversation_id)
    .bind(before.as_deref())
    .bind(limit + 1)
    .fetch_all(&state.pool)
    .await
    .map_err(|err| internal_error(err, &auth.request_id, "admin messages list"))?;

    let has_more = rows.len() as i64 > limit;
    rows.truncate(usize::try_from(limit).unwrap_or(0));

    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        let hidden_for: Vec<String> = sqlx::query_scalar(
            "SELECT user_id FROM message_hidden WHERE message_id = ? ORDER BY user_id",
        )
        .bind(&row.id)
        .fetch_all(&state.pool)
        .await
        .map_err(|err| internal_error(err, &auth.request_id, "admin message hidden"))?;

        let attachment = chat::attachment_for_message(&state.pool, &state.storage, &row.id)
            .await
            .map_err(|err| internal_error(err, &auth.request_id, "admin message attachment"))?;

        let status = if row.failed_at.is_some() {
            "failed"
        } else if row.read_at.is_some() {
            "read"
        } else if row.delivered_at.is_some() {
            "delivered"
        } else {
            "sent"
        };

        items.push(AdminMessage {
            id: row.id,
            conversation_id: row.conversation_id,
            sender_id: row.sender_id,
            kind: row.kind,
            body: String::from_utf8_lossy(&row.body).into_owned(),
            client_id: row.client_id,
            status,
            sent_at: row.sent_at,
            delivered_at: row.delivered_at,
            read_at: row.read_at,
            failed_at: row.failed_at,
            fail_reason: row.fail_reason,
            deleted: row.deleted_at.is_some(),
            deleted_by: row.deleted_by,
            hidden_for,
            attachment,
        });
    }

    items.reverse();

    Ok(Json(json!({ "items": items, "has_more": has_more })).into_response())
}

#[derive(Deserialize)]
struct BlobsQuery {
    before: Option<String>,
    limit: Option<i64>,
}

/// Элемент списка блобов (Docs/CONTRACT.md §6, `admin_blob`).
#[derive(Debug, Serialize)]
struct AdminBlob {
    sha256: String,
    size: i64,
    mime: String,
    created_at: i64,
    last_access_at: i64,
    expires_at: i64,
    attachments: Vec<AdminBlobAttachment>,
}

/// Вложение, ссылающееся на блоб; `conversation_id` — из связанного сообщения.
#[derive(Debug, Serialize, FromRow)]
struct AdminBlobAttachment {
    id: String,
    name: String,
    conversation_id: Option<String>,
    message_id: Option<String>,
}

#[derive(Debug, FromRow)]
struct BlobRow {
    sha256: String,
    size: i64,
    mime: String,
    created_at: i64,
    last_access_at: i64,
}

/// `GET /api/v1/admin/blobs`
///
/// Только чтение: подтверждение пароля не нужно. Курсор `before` — sha блоба,
/// позиция восстанавливается по его `created_at`; сортировка
/// `created_at DESC, sha256 DESC`.
async fn list_blobs(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(query): Query<BlobsQuery>,
) -> Result<Response, Response> {
    require_admin(&state, &auth).await?;
    let limit = parse_limit(query.limit, &auth.request_id)?;

    let before = match query.before.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(value) if valid_sha(value) => {
            let created_at: Option<i64> =
                sqlx::query_scalar("SELECT created_at FROM blobs WHERE sha256 = ?")
                    .bind(value)
                    .fetch_optional(&state.pool)
                    .await
                    .map_err(|err| internal_error(err, &auth.request_id, "admin blobs cursor"))?;
            let Some(created_at) = created_at else {
                return Err(AppError::invalid_cursor(auth.request_id.clone()).into_response());
            };
            Some((created_at, value.to_string()))
        }
        Some(_) => return Err(AppError::invalid_cursor(auth.request_id.clone()).into_response()),
    };

    let (cursor_at, cursor_sha) = before.unwrap_or((0, String::new()));
    let has_cursor = i64::from(!cursor_sha.is_empty());

    let rows: Vec<BlobRow> = sqlx::query_as(
        "SELECT sha256, size, mime, created_at, last_access_at FROM blobs \
         WHERE ?1 = 0 OR created_at < ?2 OR (created_at = ?2 AND sha256 < ?3) \
         ORDER BY created_at DESC, sha256 DESC LIMIT ?4",
    )
    .bind(has_cursor)
    .bind(cursor_at)
    .bind(&cursor_sha)
    .bind(limit + 1)
    .fetch_all(&state.pool)
    .await
    .map_err(|err| internal_error(err, &auth.request_id, "admin blobs list"))?;

    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        let attachments: Vec<AdminBlobAttachment> = sqlx::query_as(
            "SELECT a.id, a.name, m.conversation_id, a.message_id \
             FROM attachments a LEFT JOIN messages m ON m.id = a.message_id \
             WHERE a.blob_sha = ? ORDER BY a.created_at DESC, a.id DESC",
        )
        .bind(&row.sha256)
        .fetch_all(&state.pool)
        .await
        .map_err(|err| internal_error(err, &auth.request_id, "admin blobs attachments"))?;

        items.push(AdminBlob {
            sha256: row.sha256,
            size: row.size,
            mime: row.mime,
            created_at: row.created_at,
            last_access_at: row.last_access_at,
            expires_at: row.last_access_at + BLOB_TTL_MS,
            attachments,
        });
    }

    let has_more = items.len() > usize::try_from(limit).unwrap_or(0);
    items.truncate(usize::try_from(limit).unwrap_or(0));

    Ok(Json(json!({ "items": items, "has_more": has_more })).into_response())
}

/// `DELETE /api/v1/admin/blobs/{sha}`
///
/// Убирает файл и превью с диска, строки `blobs` и `thumbs`. `attachments`
/// остаются, поэтому у сообщений вложение станет `expired: true`.
async fn delete_blob(
    State(state): State<AppState>,
    auth: AuthUser,
    headers: HeaderMap,
    Path(sha): Path<String>,
) -> Result<Response, Response> {
    require_admin(&state, &auth).await?;
    require_confirm(&state, &auth, &headers).await?;

    let now = now_ms();
    let known = valid_sha(&sha)
        && sqlx::query_scalar::<_, i64>("SELECT 1 FROM blobs WHERE sha256 = ?")
            .bind(&sha)
            .fetch_optional(&state.pool)
            .await
            .map_err(|err| internal_error(err, &auth.request_id, "admin blob lookup"))?
            .is_some();

    if !known {
        audit::record(
            &state.pool,
            Some(&auth.user.id),
            "blob.deleted",
            "failed",
            Some(&sha),
            Some(&auth.ip),
            now,
        )
        .await;
        return Err(AppError::not_found(auth.request_id.clone()).into_response());
    }

    delete_blob_rows(&state.pool, &sha)
        .await
        .map_err(|err| internal_error(err, &auth.request_id, "admin blob delete"))?;
    state.storage.remove_blob_files(&sha).await;

    audit::record(
        &state.pool,
        Some(&auth.user.id),
        "blob.deleted",
        "ok",
        Some(&sha),
        Some(&auth.ip),
        now,
    )
    .await;

    Ok(StatusCode::NO_CONTENT.into_response())
}

/// Удаляет строки блоба и превью. `attachments` по контракту остаются, поэтому
/// на время удаления отключается внешний ключ `attachments.blob_sha`: иначе
/// SQLite не даст удалить строку, на которую ссылаются вложения.
async fn delete_blob_rows(pool: &SqlitePool, sha: &str) -> Result<(), sqlx::Error> {
    let mut conn = pool.acquire().await?;
    // `PRAGMA foreign_keys` действует только вне транзакции.
    sqlx::query("PRAGMA foreign_keys = OFF")
        .execute(&mut *conn)
        .await?;
    let result = async {
        let mut tx = conn.begin().await?;
        sqlx::query("DELETE FROM thumbs WHERE sha256 = ?")
            .bind(sha)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM blobs WHERE sha256 = ?")
            .bind(sha)
            .execute(&mut *tx)
            .await?;
        tx.commit().await
    }
    .await;
    if let Err(err) = sqlx::query("PRAGMA foreign_keys = ON")
        .execute(&mut *conn)
        .await
    {
        tracing::error!(error = %err, "cannot re-enable foreign keys");
    }
    result
}

/// Строка незавершённой загрузки (Docs/CONTRACT.md §6, `admin_upload`).
#[derive(Debug, Serialize, FromRow)]
struct AdminUpload {
    id: String,
    user_id: String,
    user_email: String,
    name: String,
    mime: String,
    size: i64,
    received: i64,
    created_at: i64,
}

/// `GET /api/v1/admin/uploads`
async fn list_uploads(State(state): State<AppState>, auth: AuthUser) -> Result<Response, Response> {
    require_admin(&state, &auth).await?;

    let items: Vec<AdminUpload> = sqlx::query_as(
        "SELECT u.id, u.user_id, us.email AS user_email, u.name, u.mime, u.size, \
                u.received, u.created_at \
         FROM uploads u JOIN users us ON us.id = u.user_id \
         ORDER BY u.created_at DESC, u.id DESC",
    )
    .fetch_all(&state.pool)
    .await
    .map_err(|err| internal_error(err, &auth.request_id, "admin uploads list"))?;

    Ok(Json(json!({ "items": items })).into_response())
}

/// `DELETE /api/v1/admin/uploads/{id}`
async fn cancel_upload(
    State(state): State<AppState>,
    auth: AuthUser,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, Response> {
    require_admin(&state, &auth).await?;
    require_confirm(&state, &auth, &headers).await?;

    let now = now_ms();
    let deleted = sqlx::query("DELETE FROM uploads WHERE id = ?")
        .bind(&id)
        .execute(&state.pool)
        .await
        .map_err(|err| internal_error(err, &auth.request_id, "admin upload delete"))?
        .rows_affected();

    if deleted == 0 {
        audit::record(
            &state.pool,
            Some(&auth.user.id),
            "upload.cancelled",
            "failed",
            Some(&id),
            Some(&auth.ip),
            now,
        )
        .await;
        return Err(AppError::not_found(auth.request_id.clone()).into_response());
    }

    state.storage.remove_upload_part(&id).await;

    audit::record(
        &state.pool,
        Some(&auth.user.id),
        "upload.cancelled",
        "ok",
        Some(&id),
        Some(&auth.ip),
        now,
    )
    .await;

    Ok(StatusCode::NO_CONTENT.into_response())
}
