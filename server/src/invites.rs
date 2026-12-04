//! Приглашения по ссылке (M8, M15).
//!
//! `POST /api/v1/invites` создаёт одноразовый direct-код на 7 дней, `GET
//! /api/v1/invites/{code}` отдаёт публичную карточку без email. `POST
//! /api/v1/conversations/{id}/invites` создаёт многоразовую ссылку в группу.
//!
//! Погашение direct-кода и создание беседы по-прежнему выполняются в
//! регистрации (`auth::register`), чтобы всё было в одной транзакции; для
//! существующего пользователя direct-код принимает `POST
//! /api/v1/invites/{code}/accept`.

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
    audit, auth,
    auth::{normalize_code, AuthUser},
    chat,
    error::{AppError, RequestId},
    http::{AppState, ClientAddr},
    privacy, users,
};

/// Длина кода инвайта.
pub(crate) const INVITE_CODE_LEN: usize = 12;
/// Срок жизни инвайта: 7 дней.
pub(crate) const INVITE_TTL_MS: i64 = 604_800_000;
/// Сколько активных приглашений может держать один пользователь или группа.
const MAX_ACTIVE_INVITES: i64 = 10;
/// Crockford base32: `normalize_code` сводит I/L→1 и O→0, поэтому 0 и 1
/// должны быть в алфавите — иначе часть кодов нельзя было бы погасить.
const INVITE_ALPHABET: &[u8] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// Публичные маршруты приглашений.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/invites", post(create_invite))
        .route("/api/v1/invites/{code}", get(invite_info))
        .route("/api/v1/invites/{code}/accept", post(accept_invite))
        .route(
            "/api/v1/conversations/{id}/invites",
            post(create_group_invite),
        )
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
         AND conversation_id IS NULL AND (expires_at IS NULL OR expires_at > ?)",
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

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "invite": {
                "code": code,
                "url": invite_url(&state, &code),
                "expires_at": expires_at,
            }
        })),
    )
        .into_response())
}

/// `POST /api/v1/conversations/{id}/invites` — многоразовая ссылка в группу.
///
/// Только группа и только `owner`/`admin`. Код живёт 7 дней; активных ссылок
/// на группу не больше 10. Ответ не содержит `conversation_id`: клиент и так
/// знает группу.
async fn create_group_invite(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(conversation_id): Path<String>,
) -> Result<Response, AppError> {
    let request_id = &auth.request_id;

    let membership: Option<(String, String)> = sqlx::query_as(
        "SELECT c.kind, cm.role FROM conversations c \
         JOIN conversation_members cm ON cm.conversation_id = c.id \
         WHERE c.id = ? AND cm.user_id = ?",
    )
    .bind(&conversation_id)
    .bind(&auth.user.id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|err| db_error(err, request_id, "group invite member lookup"))?;

    let Some((kind, role)) = membership else {
        return Err(AppError::not_found(request_id.clone()));
    };
    if kind != "group" {
        return Err(AppError::validation_failed(request_id.clone()));
    }
    if role != "owner" && role != "admin" {
        return Err(AppError::forbidden(request_id.clone()));
    }

    let now = now_ms();
    let active: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM invites WHERE conversation_id = ? \
         AND (expires_at IS NULL OR expires_at > ?)",
    )
    .bind(&conversation_id)
    .bind(now)
    .fetch_one(&state.pool)
    .await
    .map_err(|err| db_error(err, request_id, "group invite active count"))?;
    if active >= MAX_ACTIVE_INVITES {
        return Err(AppError::invite_limit(request_id.clone()));
    }

    let code = new_invite_code();
    let expires_at = now + INVITE_TTL_MS;

    sqlx::query(
        "INSERT INTO invites (code, created_by, conversation_id, created_at, expires_at) \
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(&code)
    .bind(&auth.user.id)
    .bind(&conversation_id)
    .bind(now)
    .bind(expires_at)
    .execute(&state.pool)
    .await
    .map_err(|err| db_error(err, request_id, "group invite insert"))?;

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

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "invite": {
                "code": code,
                "url": invite_url(&state, &code),
                "expires_at": expires_at,
            }
        })),
    )
        .into_response())
}

fn invite_url(state: &AppState, code: &str) -> String {
    format!(
        "{}/invite/{}",
        state.config.public_url.trim_end_matches('/'),
        code
    )
}

/// Карточка пригласившего: только публичные поля, без email.
#[derive(Debug, Serialize)]
struct InviterCard {
    id: String,
    display_name: String,
    username: Option<String>,
    avatar_url: Option<String>,
}

/// Публичная карточка группы: без участников и прочих приватных данных.
#[derive(Debug, Serialize)]
struct ConversationCard {
    id: String,
    title: Option<String>,
    members_count: i64,
    avatar_url: Option<String>,
}

/// Строка `invites` для публичного lookup и приёма.
#[derive(Debug, FromRow)]
struct InviteRow {
    used_by: Option<String>,
    expires_at: Option<i64>,
    created_by: Option<String>,
    conversation_id: Option<String>,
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

    let row: Option<InviteRow> = sqlx::query_as(
        "SELECT used_by, expires_at, created_by, conversation_id FROM invites WHERE code = ?",
    )
    .bind(&code)
    .fetch_optional(&state.pool)
    .await
    .map_err(|err| db_error(err, &request_id, "invite lookup"))?;

    let Some(row) = row else {
        return Err(AppError::invite_missing(request_id));
    };

    let now = now_ms();
    let expired = row.expires_at.is_some_and(|at| at <= now);
    // Direct-код одноразовый, групповой — многоразовый до истечения срока.
    let used = row.conversation_id.is_none() && row.used_by.is_some();
    let valid = !used && !expired;

    // Карточку показываем и для использованного/истёкшего кода: клиенту
    // нужно объяснить, кто приглашал, но без email и прочих приватных полей.
    let inviter = match row.created_by.as_deref() {
        Some(created_by) => load_inviter(&state, created_by, &request_id).await?,
        None => None,
    };
    let conversation = match row.conversation_id.as_deref() {
        Some(conversation_id) => {
            load_invite_conversation(&state, conversation_id, &request_id).await?
        }
        None => None,
    };

    Ok(Json(json!({
        "valid": valid,
        "used": used,
        "expires_at": row.expires_at,
        "inviter": inviter,
        "conversation": conversation,
    })))
}

/// `POST /api/v1/invites/{code}/accept` — принять приглашение существующим
/// пользователем. Идемпотентно: повторный вызов возвращает ту же беседу.
async fn accept_invite(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(code): Path<String>,
) -> Result<(StatusCode, Json<serde_json::Value>), AppError> {
    let request_id = &auth.request_id;
    let code = normalize_code(&code);
    if code.len() != INVITE_CODE_LEN {
        return Err(AppError::invite_missing(request_id.clone()));
    }

    let row: Option<InviteRow> = sqlx::query_as(
        "SELECT used_by, expires_at, created_by, conversation_id FROM invites WHERE code = ?",
    )
    .bind(&code)
    .fetch_optional(&state.pool)
    .await
    .map_err(|err| db_error(err, request_id, "accept invite lookup"))?;

    let Some(row) = row else {
        return Err(AppError::invite_missing(request_id.clone()));
    };
    let now = now_ms();
    if row.expires_at.is_some_and(|at| at <= now) {
        return Err(AppError::invalid_invite(request_id.clone()));
    }

    let conversation_id = match row.conversation_id.as_deref() {
        Some(conversation_id) => {
            accept_group_invite(
                &state,
                &auth,
                conversation_id,
                row.created_by.as_deref(),
                now,
            )
            .await?
        }
        None => {
            accept_direct_invite(
                &state,
                &auth,
                &code,
                row.created_by.clone(),
                row.used_by,
                now,
            )
            .await?
        }
    };

    Ok((
        StatusCode::OK,
        Json(json!({ "conversation_id": conversation_id })),
    ))
}

/// Одноразовый direct-код: создаёт/находит беседу и отмечает `used_by`.
async fn accept_direct_invite(
    state: &AppState,
    auth: &AuthUser,
    code: &str,
    created_by: Option<String>,
    used_by: Option<String>,
    now: i64,
) -> Result<String, AppError> {
    let request_id = &auth.request_id;
    let Some(inviter_id) = created_by else {
        return Err(AppError::invalid_invite(request_id.clone()));
    };
    if let Some(used_by) = used_by.as_deref() {
        // Код уже погашен: свой — отдаём беседу идемпотентно, чужой — ошибка.
        if used_by != auth.user.id {
            return Err(AppError::invalid_invite(request_id.clone()));
        }
    }

    // M28: создатель ссылки может ограничить, кто ей может пользоваться.
    // Уже погашенный своим же пользователем код не перепроверяется.
    if used_by.as_deref() != Some(auth.user.id.as_str())
        && !privacy::is_allowed(
            &state.pool,
            &inviter_id,
            &auth.user.id,
            privacy::RULE_INVITES,
            request_id,
        )
        .await?
    {
        return Err(AppError::forbidden(request_id.clone()));
    }

    let inviter_active: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM users WHERE id = ? AND deleted_at IS NULL AND disabled = 0",
    )
    .bind(&inviter_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|err| db_error(err, request_id, "accept invite inviter lookup"))?;
    if inviter_active.is_none() {
        return Err(AppError::invalid_invite(request_id.clone()));
    }

    let mut tx = state
        .pool
        .begin()
        .await
        .map_err(|err| db_error(err, request_id, "accept direct begin"))?;

    if used_by.is_none() {
        let updated = sqlx::query(
            "UPDATE invites SET used_by = ?, used_at = ? \
             WHERE code = ? AND used_by IS NULL AND (expires_at IS NULL OR expires_at > ?)",
        )
        .bind(&auth.user.id)
        .bind(now)
        .bind(code)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(|err| db_error(err, request_id, "accept direct mark used"))?;
        if updated.rows_affected() != 1 {
            // Гонка: код успел забрать другой пользователь.
            return Err(AppError::invalid_invite(request_id.clone()));
        }
    }

    let (conversation_id, _) =
        chat::ensure_direct_conversation(&mut tx, &inviter_id, &auth.user.id, now, request_id)
            .await?;
    tx.commit()
        .await
        .map_err(|err| db_error(err, request_id, "accept direct commit"))?;

    Ok(conversation_id)
}

/// Многоразовый групповой код: добавляет пользователя, если его ещё нет.
async fn accept_group_invite(
    state: &AppState,
    auth: &AuthUser,
    conversation_id: &str,
    creator: Option<&str>,
    now: i64,
) -> Result<String, AppError> {
    let request_id = &auth.request_id;

    let kind: Option<String> = sqlx::query_scalar("SELECT kind FROM conversations WHERE id = ?")
        .bind(conversation_id)
        .fetch_optional(&state.pool)
        .await
        .map_err(|err| db_error(err, request_id, "accept group lookup"))?;
    if kind.as_deref() != Some("group") {
        return Err(AppError::invalid_invite(request_id.clone()));
    }

    let member: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM conversation_members WHERE conversation_id = ? AND user_id = ?",
    )
    .bind(conversation_id)
    .bind(&auth.user.id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|err| db_error(err, request_id, "accept group member lookup"))?;
    if member.is_some() {
        return Ok(conversation_id.to_string());
    }

    // M28: создатель ссылки может ограничить, кто ей может пользоваться.
    if let Some(creator) = creator {
        if !privacy::is_allowed(
            &state.pool,
            creator,
            &auth.user.id,
            privacy::RULE_INVITES,
            request_id,
        )
        .await?
        {
            return Err(AppError::forbidden(request_id.clone()));
        }
    }

    let mut tx = state
        .pool
        .begin()
        .await
        .map_err(|err| db_error(err, request_id, "accept group begin"))?;
    let system_id = chat::add_group_member_by_invite(
        &mut tx,
        conversation_id,
        &auth.user.id,
        &auth.user.display_name,
        now,
        request_id,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|err| db_error(err, request_id, "accept group commit"))?;

    if let Some(system_id) = system_id {
        chat::broadcast_message(state, &system_id, request_id).await?;
        chat::broadcast_conversation_updated(state, conversation_id, request_id).await?;
    }

    Ok(conversation_id.to_string())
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

/// Публичная карточка группы для приглашения: только id, название, размер и
/// версионированный URL аватара.
async fn load_invite_conversation(
    state: &AppState,
    conversation_id: &str,
    request_id: &RequestId,
) -> Result<Option<ConversationCard>, AppError> {
    let row: Option<(String, Option<String>, Option<i64>, i64)> = sqlx::query_as(
        "SELECT c.id, c.title, c.avatar_updated_at, \
         (SELECT COUNT(*) FROM conversation_members m WHERE m.conversation_id = c.id) \
         FROM conversations c WHERE c.id = ? AND c.kind = 'group'",
    )
    .bind(conversation_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|err| db_error(err, request_id, "invite conversation lookup"))?;

    Ok(row.map(|(id, title, avatar_updated_at, members_count)| {
        let avatar_url = avatar_updated_at
            .map(|version| format!("/api/v1/conversations/{id}/avatar?v={version}"));
        ConversationCard {
            id,
            title,
            members_count,
            avatar_url,
        }
    }))
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis() as i64)
}

fn db_error(err: sqlx::Error, request_id: &RequestId, context: &'static str) -> AppError {
    tracing::error!(error = %err, context, "invite db error");
    AppError::internal(request_id.clone())
}
