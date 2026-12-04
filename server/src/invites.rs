//! Приглашения по ссылке (M8).
//!
//! `POST /api/v1/invites` создаёт одноразовый код на 7 дней, `GET
//! /api/v1/invites/{code}` отдаёт публичную карточку пригласившего без email.
//! Погашение кода и создание direct-беседы выполняются в регистрации
//! (`auth::register`), чтобы всё было в одной транзакции.

use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
    Extension, Json, Router,
};
use rand::{rngs::OsRng, RngCore};
use serde::Serialize;
use serde_json::json;
use sqlx::FromRow;

use crate::{
    audit,
    auth::{self, normalize_code, AuthUser},
    error::{AppError, RequestId},
    http::{AppState, ClientAddr},
    users,
};

/// Длина кода инвайта.
pub(crate) const INVITE_CODE_LEN: usize = 12;
/// Срок жизни инвайта: 7 дней.
pub(crate) const INVITE_TTL_MS: i64 = 604_800_000;
/// Сколько активных приглашений может держать один пользователь.
const MAX_ACTIVE_INVITES: i64 = 10;
/// Crockford base32: `normalize_code` сводит I/L→1 и O→0, поэтому 0 и 1
/// должны быть в алфавите — иначе часть кодов нельзя было бы погасить.
const INVITE_ALPHABET: &[u8] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// Публичные маршруты приглашений.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/invites", post(create_invite))
        .route("/api/v1/invites/{code}", get(invite_info))
}

/// Новый код Crockford base32.
pub(crate) fn new_invite_code() -> String {
    let mut rng = OsRng;
    (0..INVITE_CODE_LEN)
        .map(|_| {
            let index = (rng.next_u32() as usize) % INVITE_ALPHABET.len();
            char::from(INVITE_ALPHABET[index])
        })
        .collect()
}

/// `POST /api/v1/invites` — приглашение от имени текущего пользователя.
async fn create_invite(
    State(state): State<AppState>,
    auth: AuthUser,
) -> Result<Response, AppError> {
    let request_id = &auth.request_id;
    let now = now_ms();

    let active: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM invites WHERE created_by = ? AND used_by IS NULL \
         AND (expires_at IS NULL OR expires_at > ?)",
    )
    .bind(&auth.user.id)
    .bind(now)
    .fetch_one(&state.pool)
    .await
    .map_err(|err| db_error(err, request_id, "invite active count"))?;

    if active >= MAX_ACTIVE_INVITES {
        return Err(AppError::invite_limit(request_id.clone()));
    }

    let code = new_invite_code();
    let expires_at = now + INVITE_TTL_MS;

    sqlx::query(
        "INSERT INTO invites (code, created_by, created_at, expires_at) VALUES (?, ?, ?, ?)",
    )
    .bind(&code)
    .bind(&auth.user.id)
    .bind(now)
    .bind(expires_at)
    .execute(&state.pool)
    .await
    .map_err(|err| db_error(err, request_id, "invite insert"))?;

    audit::record(
        &state.pool,
        Some(&auth.user.id),
        "invite.created",
        "ok",
        Some(&code),
        Some(&auth.ip),
        now,
    )
    .await;

    let url = format!(
        "{}/invite/{}",
        state.config.public_url.trim_end_matches('/'),
        code
    );

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "invite": {
                "code": code,
                "url": url,
                "expires_at": expires_at,
            }
        })),
    )
        .into_response())
}

/// Карточка пригласившего: только публичные поля, без email.
#[derive(Debug, Serialize)]
struct InviterCard {
    id: String,
    display_name: String,
    username: Option<String>,
    avatar_url: Option<String>,
}

/// Строка `invites` для публичного lookup.
#[derive(Debug, FromRow)]
struct InviteRow {
    used_by: Option<String>,
    expires_at: Option<i64>,
    created_by: Option<String>,
}

/// Строка `users` для карточки пригласившего.
#[derive(Debug, FromRow)]
struct InviterRow {
    id: String,
    display_name: String,
    username: Option<String>,
}

/// `GET /api/v1/invites/{code}` — публичная проверка кода.
async fn invite_info(
    State(state): State<AppState>,
    Extension(request_id): Extension<RequestId>,
    addr: ClientAddr,
    headers: axum::http::HeaderMap,
    Path(code): Path<String>,
) -> Result<Json<serde_json::Value>, AppError> {
    let ip = auth::client_ip(&headers, addr.0, state.config.trust_proxy);
    state
        .invite_limiter
        .hit(&ip)
        .map_err(|retry_after| AppError::rate_limited(request_id.clone(), retry_after))?;

    let code = normalize_code(&code);
    if code.len() != INVITE_CODE_LEN {
        return Err(AppError::invite_missing(request_id));
    }

    let row: Option<InviteRow> =
        sqlx::query_as("SELECT used_by, expires_at, created_by FROM invites WHERE code = ?")
            .bind(&code)
            .fetch_optional(&state.pool)
            .await
            .map_err(|err| db_error(err, &request_id, "invite lookup"))?;

    let Some(row) = row else {
        return Err(AppError::invite_missing(request_id));
    };

    let now = now_ms();
    let used = row.used_by.is_some();
    let expired = row.expires_at.is_some_and(|at| at <= now);
    let valid = !used && !expired;

    // Карточку показываем и для использованного/истёкшего кода: клиенту
    // нужно объяснить, кто приглашал, но без email и прочих приватных полей.
    let inviter = match row.created_by.as_deref() {
        Some(created_by) => load_inviter(&state, created_by, &request_id).await?,
        None => None,
    };

    Ok(Json(json!({
        "valid": valid,
        "used": used,
        "expires_at": row.expires_at,
        "inviter": inviter,
    })))
}

async fn load_inviter(
    state: &AppState,
    user_id: &str,
    request_id: &RequestId,
) -> Result<Option<InviterCard>, AppError> {
    let row: Option<InviterRow> = sqlx::query_as(
        "SELECT id, display_name, username FROM users \
         WHERE id = ? AND deleted_at IS NULL AND disabled = 0",
    )
    .bind(user_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|err| db_error(err, request_id, "invite inviter lookup"))?;

    let Some(row) = row else {
        return Ok(None);
    };

    let avatar_url = users::avatar_url_for(state, &row.id).await;
    Ok(Some(InviterCard {
        id: row.id,
        display_name: row.display_name,
        username: row.username,
        avatar_url,
    }))
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis() as i64)
}

fn db_error(err: sqlx::Error, request_id: &RequestId, context: &'static str) -> AppError {
    tracing::error!(error = %err, context, "database error");
    AppError::internal(request_id.clone())
}
