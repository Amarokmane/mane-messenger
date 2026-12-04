//! Аутентификация, сессии, CSRF-помощники и CLI сброса пароля.

use std::{
    fmt::Write as _,
    net::SocketAddr,
    time::{SystemTime, UNIX_EPOCH},
};

use argon2::{
    password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Algorithm, Argon2, Params, Version,
};
use axum::{
    extract::{ConnectInfo, Extension, FromRequestParts, Path, State},
    http::{
        header::{COOKIE, SET_COOKIE, USER_AGENT},
        request::Parts,
        HeaderMap, HeaderValue, StatusCode,
    },
    response::{IntoResponse, Response},
    Json,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use rand::{rngs::OsRng, RngCore};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{FromRow, SqliteConnection, SqlitePool};
use ulid::Ulid;

use crate::{
    audit, chat,
    config::{Config, RegistrationMode},
    error::{AppError, RequestId},
    http::{ApiJson, AppState, ClientAddr},
    push,
};

pub const SESSION_COOKIE: &str = "mm_session";
const SESSION_TTL_MS: i64 = 2_592_000_000;
const SESSION_RENEW_AFTER_MS: i64 = 86_400_000;
const RESET_TTL_MS: i64 = 900_000;
const SESSION_TOKEN_BYTES: usize = 32;
const MAX_USER_AGENT_CHARS: usize = 256;
const MAX_EMAIL_CHARS: usize = 254;
const MAX_PASSWORD_CHARS: usize = 128;
/// Идентификатор устройства и его подпись приходят от клиента (M23).
const MAX_DEVICE_FIELD_CHARS: usize = 64;
const DEVICE_ID_HEADER: &str = "x-device-id";
const DEVICE_NAME_HEADER: &str = "x-device-name";
/// `users.last_seen` пишется не чаще раза в минуту на сессию.
const LAST_SEEN_THROTTLE_MS: i64 = 60_000;
/// `sessions.expires_at` продлевается не чаще, чем раз в 10 минут.
const SESSION_RENEW_THROTTLE_MS: i64 = 600_000;
pub(crate) const DUMMY_PASSWORD: &str = "mm-dummy-password-not-a-real-account";

/// Объект пользователя из контракта §6.
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct User {
    pub id: String,
    pub email: String,
    #[serde(skip)]
    pub pass_hash: String,
    pub display_name: String,
    /// Публичный ник; `None` — не задан.
    #[sqlx(default)]
    pub username: Option<String>,
    pub role: String,
    pub disabled: bool,
    pub deleted_at: Option<i64>,
    pub created_at: i64,
    pub last_seen: Option<i64>,
    /// Абсолютный URL аватара; заполняется в ответах, из БД не читается.
    #[sqlx(default)]
    pub avatar_url: Option<String>,
}

#[derive(Serialize)]
pub struct UserResponse {
    user: User,
}

#[derive(Serialize)]
pub struct ItemsResponse<T> {
    items: Vec<T>,
}

#[derive(Serialize)]
pub struct SessionItem {
    id: String,
    user_id: String,
    ua: Option<String>,
    ip: Option<String>,
    device_id: Option<String>,
    device_name: Option<String>,
    created_at: i64,
    expires_at: i64,
    current: bool,
}

#[derive(Deserialize)]
pub struct RegisterRequest {
    pub email: String,
    pub password: String,
    pub display_name: String,
    #[serde(default)]
    pub code: Option<String>,
    #[serde(default)]
    pub device_id: Option<String>,
    #[serde(default)]
    pub device_name: Option<String>,
}

#[derive(Deserialize)]
pub struct LoginRequest {
    pub email: String,
    pub password: String,
    #[serde(default)]
    pub device_id: Option<String>,
    #[serde(default)]
    pub device_name: Option<String>,
}

/// Устройство, с которого выполняется вход (M23). Поля необязательные:
/// сначала берём тело запроса, затем заголовки `X-Device-Id`/`X-Device-Name`.
#[derive(Debug, Default)]
struct DeviceInfo {
    id: Option<String>,
    name: Option<String>,
}

fn request_device(
    body_id: Option<&str>,
    body_name: Option<&str>,
    headers: &HeaderMap,
    request_id: &RequestId,
) -> Result<DeviceInfo, AppError> {
    let header = |name: &str| headers.get(name).and_then(|value| value.to_str().ok());
    Ok(DeviceInfo {
        id: device_field(body_id.or_else(|| header(DEVICE_ID_HEADER)), request_id)?,
        name: device_field(body_name.or_else(|| header(DEVICE_NAME_HEADER)), request_id)?,
    })
}

fn device_field(value: Option<&str>, request_id: &RequestId) -> Result<Option<String>, AppError> {
    let Some(value) = value else {
        return Ok(None);
    };
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    if value.chars().count() > MAX_DEVICE_FIELD_CHARS || value.chars().any(char::is_control) {
        return Err(AppError::validation_failed(request_id.clone()));
    }
    Ok(Some(value.to_string()))
}

#[derive(Deserialize)]
pub struct ChangePasswordRequest {
    pub current_password: String,
    pub new_password: String,
}

#[derive(Deserialize)]
pub struct ResetPasswordRequest {
    pub email: String,
    pub token: String,
    pub new_password: String,
}

/// Аутентифицированный пользователь и его текущая сессия.
#[derive(Debug, Clone)]
pub struct AuthUser {
    pub user: User,
    pub session_id: String,
    pub token_hash: Vec<u8>,
    pub request_id: RequestId,
    pub ip: String,
}

#[derive(FromRow)]
struct SessionRow {
    id: String,
    user_id: String,
    expires_at: i64,
    last_seen_at: i64,
}

#[derive(FromRow)]
struct SessionRowFull {
    id: String,
    user_id: String,
    ua: Option<String>,
    ip: Option<String>,
    device_id: Option<String>,
    device_name: Option<String>,
    created_at: i64,
    expires_at: i64,
    token_hash: Vec<u8>,
}

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let request_id = parts
            .extensions
            .get::<RequestId>()
            .cloned()
            .unwrap_or_default();

        let Some(token) = session_cookie_value(&parts.headers) else {
            return Err(AppError::unauthenticated(request_id));
        };
        let token_hash = Sha256::digest(token.as_bytes()).to_vec();

        let session: Option<SessionRow> = sqlx::query_as(
            "SELECT id, user_id, expires_at, last_seen_at FROM sessions WHERE token_hash = ?",
        )
        .bind(&token_hash)
        .fetch_optional(&state.pool)
        .await
        .map_err(|err| db_error(err, &request_id, "auth session lookup"))?;

        let Some(session) = session else {
            return Err(AppError::unauthenticated(request_id));
        };

        let now = now_ms();
        if session.expires_at <= now {
            let _ = sqlx::query("DELETE FROM sessions WHERE id = ?")
                .bind(&session.id)
                .execute(&state.pool)
                .await;
            return Err(AppError::unauthenticated(request_id));
        }

        let user: Option<User> = sqlx::query_as(
            "SELECT id, email, pass_hash, display_name, username, role, disabled, deleted_at, \
             created_at, last_seen FROM users WHERE id = ?",
        )
        .bind(&session.user_id)
        .fetch_optional(&state.pool)
        .await
        .map_err(|err| db_error(err, &request_id, "auth user lookup"))?;

        let Some(user) = user else {
            return Err(AppError::unauthenticated(request_id));
        };
        if user.disabled || user.deleted_at.is_some() {
            return Err(AppError::unauthenticated(request_id));
        }

        // Sliding-сессия: продлеваем, только если прошло не меньше 10 минут
        // с прошлого продления (обычно раз в сутки — при подходе к истечению).
        let last_renewed_at = session.expires_at.saturating_sub(SESSION_TTL_MS);
        let renew_at = session.expires_at - (SESSION_TTL_MS - SESSION_RENEW_AFTER_MS);
        let should_renew =
            now >= renew_at && now.saturating_sub(last_renewed_at) >= SESSION_RENEW_THROTTLE_MS;
        let should_touch = now.saturating_sub(session.last_seen_at) >= LAST_SEEN_THROTTLE_MS;

        if should_renew {
            if let Err(err) =
                sqlx::query("UPDATE sessions SET expires_at = ?, last_seen_at = ? WHERE id = ?")
                    .bind(now + SESSION_TTL_MS)
                    .bind(now)
                    .bind(&session.id)
                    .execute(&state.pool)
                    .await
            {
                tracing::warn!(error = %err, "failed to renew session");
            }
        } else if should_touch {
            if let Err(err) = sqlx::query("UPDATE sessions SET last_seen_at = ? WHERE id = ?")
                .bind(now)
                .bind(&session.id)
                .execute(&state.pool)
                .await
            {
                tracing::warn!(error = %err, "failed to touch session");
            }
        }

        if should_renew || should_touch {
            if let Err(err) = sqlx::query("UPDATE users SET last_seen = ? WHERE id = ?")
                .bind(now)
                .bind(&user.id)
                .execute(&state.pool)
                .await
            {
                tracing::warn!(error = %err, "failed to update last_seen");
            }
        }

        let ip = client_ip(
            &parts.headers,
            parts
                .extensions
                .get::<ConnectInfo<SocketAddr>>()
                .map(|info| info.0),
            state.config.trust_proxy,
        );

        Ok(Self {
            user,
            session_id: session.id,
            token_hash,
            request_id,
            ip,
        })
    }
}

/// `GET /api/v1/auth/config`
pub async fn auth_config(
    State(state): State<AppState>,
    Extension(request_id): Extension<RequestId>,
) -> Result<Json<serde_json::Value>, AppError> {
    let users: i64 = sqlx::query_scalar("SELECT count(*) FROM users")
        .fetch_one(&state.pool)
        .await
        .map_err(|err| db_error(err, &request_id, "auth config"))?;

    Ok(Json(serde_json::json!({
        "registration": state.config.registration.to_string(),
        "signup_code_required": state.config.signup_code.is_some(),
        "bootstrap_required": users == 0,
    })))
}

/// `POST /api/v1/auth/register`
pub async fn register(
    State(state): State<AppState>,
    Extension(request_id): Extension<RequestId>,
    addr: ClientAddr,
    headers: HeaderMap,
    ApiJson(request): ApiJson<RegisterRequest>,
) -> Result<impl IntoResponse, AppError> {
    if state.config.registration == RegistrationMode::Closed {
        return Err(AppError::registration_closed(request_id));
    }

    // M23: поля устройства принимаются и валидируются, но регистрация не
    // создаёт сессию (клиент входит отдельно через /auth/login).
    let _device = request_device(
        request.device_id.as_deref(),
        request.device_name.as_deref(),
        &headers,
        &request_id,
    )?;

    let ip = client_ip(&headers, addr.0, state.config.trust_proxy);
    if let Err(retry_after) = state.register_limiter.check(&ip) {
        return Err(AppError::rate_limited(request_id, retry_after));
    }

    let result = register_inner(&state, &request_id, request).await;
    if result.is_err() {
        state.register_limiter.record(&ip);
    }
    let user = result?;

    let now = now_ms();
    audit::record(
        &state.pool,
        Some(&user.id),
        "user.registered",
        "ok",
        Some(&user.id),
        Some(&ip),
        now,
    )
    .await;

    Ok((StatusCode::CREATED, Json(UserResponse { user })))
}

async fn register_inner(
    state: &AppState,
    request_id: &RequestId,
    request: RegisterRequest,
) -> Result<User, AppError> {
    let email = normalize_email(&request.email);
    let display_name = request.display_name.trim().to_string();
    if email.chars().count() > MAX_EMAIL_CHARS
        || request.password.chars().count() > MAX_PASSWORD_CHARS
        || !valid_email(&email)
        || !valid_password(&request.password)
        || !valid_display_name(&display_name)
    {
        return Err(AppError::validation_failed(request_id.clone()));
    }

    // Argon2 — до BEGIN IMMEDIATE: транзакция не должна ждать хеширование.
    let pass_hash = hash_password(state, &request.password, request_id).await?;

    let mut conn = state
        .pool
        .acquire()
        .await
        .map_err(|err| db_error(err, request_id, "register acquire"))?;
    sqlx::query("BEGIN IMMEDIATE")
        .execute(&mut *conn)
        .await
        .map_err(|err| db_error(err, request_id, "register begin"))?;

    match register_in_tx(
        &mut conn,
        state,
        request_id,
        request,
        email,
        display_name,
        pass_hash,
    )
    .await
    {
        Ok((user, group_join)) => {
            sqlx::query("COMMIT")
                .execute(&mut *conn)
                .await
                .map_err(|err| db_error(err, request_id, "register commit"))?;
            // Регистрация уже зафиксирована: сбой рассылки не должен
            // превращать успешный аккаунт в ошибку для клиента.
            if let Some((conversation_id, message_id)) = group_join {
                if let Err(err) = chat::broadcast_message(state, &message_id, request_id).await {
                    tracing::warn!(error = %err, "register group message broadcast failed");
                }
                if let Err(err) =
                    chat::broadcast_conversation_updated(state, &conversation_id, request_id).await
                {
                    tracing::warn!(error = %err, "register group update broadcast failed");
                }
            }
            Ok(user)
        }
        Err(err) => {
            if let Err(rollback_err) = sqlx::query("ROLLBACK").execute(&mut *conn).await {
                tracing::error!(error = %rollback_err, "register rollback failed");
            }
            Err(err)
        }
    }
}

async fn register_in_tx(
    conn: &mut SqliteConnection,
    state: &AppState,
    request_id: &RequestId,
    request: RegisterRequest,
    email: String,
    display_name: String,
    pass_hash: String,
) -> Result<(User, Option<(String, String)>), AppError> {
    let now = now_ms();
    let users: i64 = sqlx::query_scalar("SELECT count(*) FROM users")
        .fetch_one(&mut *conn)
        .await
        .map_err(|err| db_error(err, request_id, "register count"))?;

    let code = request
        .code
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());

    // Погашенный код, пригласивший и группа нужны после вставки пользователя.
    let mut redeemed_code: Option<String> = None;
    let mut inviter_id: Option<String> = None;
    let mut invite_conversation_id: Option<String> = None;

    if users == 0 {
        if !code_matches(&state.config.invite, code.unwrap_or_default()) {
            return Err(AppError::invalid_invite(request_id.clone()));
        }
    } else {
        if let Some(expected) = state.config.signup_code.as_deref() {
            if !code_matches(expected, code.unwrap_or_default()) {
                return Err(AppError::invalid_signup_code(request_id.clone()));
            }
        }

        // В режиме `open` код необязателен, но переданный код обязан быть
        // валидным: молча игнорировать опечатку нельзя. Если задан
        // `MM_SIGNUP_CODE`, поле `code` принадлежит ему и инвайт не ищем.
        let invite_code_expected = state.config.registration == RegistrationMode::Invite
            || (state.config.signup_code.is_none() && code.is_some());
        if invite_code_expected {
            let Some(normalized) = code.map(normalize_code) else {
                return Err(AppError::invalid_invite(request_id.clone()));
            };
            let invite: Option<(Option<String>, Option<String>)> = sqlx::query_as(
                "SELECT i.created_by, i.conversation_id FROM invites i \
                 LEFT JOIN users u ON u.id = i.created_by \
                 WHERE i.code = ? AND i.used_by IS NULL \
                   AND (i.expires_at IS NULL OR i.expires_at > ?) \
                   AND (i.created_by IS NULL OR (u.deleted_at IS NULL AND u.disabled = 0))",
            )
            .bind(&normalized)
            .bind(now)
            .fetch_optional(&mut *conn)
            .await
            .map_err(|err| db_error(err, request_id, "register invite lookup"))?;

            let Some((created_by, conversation_id)) = invite else {
                return Err(AppError::invalid_invite(request_id.clone()));
            };
            redeemed_code = Some(normalized);
            inviter_id = created_by;
            invite_conversation_id = conversation_id;
        }
    }

    let taken: Option<i64> = sqlx::query_scalar("SELECT 1 FROM users WHERE email = ? LIMIT 1")
        .bind(&email)
        .fetch_optional(&mut *conn)
        .await
        .map_err(|err| db_error(err, request_id, "register email lookup"))?;
    if taken.is_some() {
        return Err(AppError::email_taken(request_id.clone()));
    }

    let role = if users == 0 { "admin" } else { "user" };
    let id = Ulid::new().to_string();

    let inserted = sqlx::query(
        "INSERT INTO users (id, email, pass_hash, display_name, role, created_at, last_seen) \
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&email)
    .bind(&pass_hash)
    .bind(&display_name)
    .bind(role)
    .bind(now)
    .bind(now)
    .execute(&mut *conn)
    .await;

    if let Err(err) = inserted {
        if let sqlx::Error::Database(db) = &err {
            if db.is_unique_violation() {
                return Err(AppError::email_taken(request_id.clone()));
            }
        }
        return Err(db_error(err, request_id, "register insert"));
    }

    if users == 0 {
        let invite = normalize_code(code.unwrap_or_default());
        if let Err(err) = sqlx::query(
            "UPDATE invites SET used_by = ?, used_at = ? \
             WHERE code = ? AND used_by IS NULL",
        )
        .bind(&id)
        .bind(now)
        .bind(&invite)
        .execute(&mut *conn)
        .await
        {
            tracing::warn!(error = %err, "bootstrap invite redemption failed");
        }
    }

    let mut group_join: Option<(String, String)> = None;
    if let Some(redeemed) = redeemed_code.as_deref() {
        if let Some(conversation_id) = invite_conversation_id.as_deref() {
            // Групповой код многоразовый: used_by/used_at не трогаем, а
            // пользователя добавляем сразу, без direct-беседы.
            let kind: Option<String> =
                sqlx::query_scalar("SELECT kind FROM conversations WHERE id = ?")
                    .bind(conversation_id)
                    .fetch_optional(&mut *conn)
                    .await
                    .map_err(|err| db_error(err, request_id, "register group lookup"))?;
            if kind.as_deref() != Some("group") {
                return Err(AppError::invalid_invite(request_id.clone()));
            }
            if let Some(system_id) = chat::add_group_member_by_invite(
                conn,
                conversation_id,
                &id,
                &display_name,
                now,
                request_id,
            )
            .await?
            {
                group_join = Some((conversation_id.to_string(), system_id));
            }
        } else {
            let updated = sqlx::query(
                "UPDATE invites SET used_by = ?, used_at = ? \
                 WHERE code = ? AND used_by IS NULL AND (expires_at IS NULL OR expires_at > ?)",
            )
            .bind(&id)
            .bind(now)
            .bind(redeemed)
            .bind(now)
            .execute(&mut *conn)
            .await
            .map_err(|err| db_error(err, request_id, "register invite update"))?;
            if updated.rows_affected() != 1 {
                return Err(AppError::invalid_invite(request_id.clone()));
            }

            // Direct-беседа создаётся в той же транзакции: после COMMIT она
            // уже видна обоим участникам в `GET /conversations`.
            if let Some(inviter_id) = inviter_id.as_deref() {
                if inviter_id != id {
                    chat::ensure_direct_conversation(conn, inviter_id, &id, now, request_id)
                        .await?;
                }
            }
        }
    }

    Ok((
        User {
            id,
            email,
            pass_hash,
            display_name,
            username: None,
            role: role.to_string(),
            disabled: false,
            deleted_at: None,
            created_at: now,
            last_seen: Some(now),
            avatar_url: None,
        },
        group_join,
    ))
}

/// `POST /api/v1/auth/login`
pub async fn login(
    State(state): State<AppState>,
    Extension(request_id): Extension<RequestId>,
    addr: ClientAddr,
    headers: HeaderMap,
    ApiJson(request): ApiJson<LoginRequest>,
) -> Result<Response, AppError> {
    let ip = client_ip(&headers, addr.0, state.config.trust_proxy);
    let email = normalize_email(&request.email);
    let key = format!("{ip}|{email}");

    if let Err(retry_after) = state.login_limiter.check(&key) {
        return Err(AppError::too_many_attempts(request_id, retry_after));
    }

    // Длинные email/пароль отсекаем до Argon2, чтобы не платить за хеширование.
    if email.chars().count() > MAX_EMAIL_CHARS
        || request.password.chars().count() > MAX_PASSWORD_CHARS
    {
        return Err(AppError::validation_failed(request_id));
    }

    let device = request_device(
        request.device_id.as_deref(),
        request.device_name.as_deref(),
        &headers,
        &request_id,
    )?;

    let user: Option<User> = sqlx::query_as(
        "SELECT id, email, pass_hash, display_name, username, role, disabled, deleted_at, \
         created_at, last_seen FROM users WHERE email = ?",
    )
    .bind(&email)
    .fetch_optional(&state.pool)
    .await
    .map_err(|err| db_error(err, &request_id, "login lookup"))?;

    let hash = user
        .as_ref()
        .map_or_else(|| state.dummy_hash.to_string(), |u| u.pass_hash.clone());
    let valid = verify_password(&state, &request.password, &hash, &request_id).await?;

    if !valid || user.is_none() {
        state.login_limiter.record(&key);
        let now = now_ms();
        audit::record(
            &state.pool,
            user.as_ref().map(|u| u.id.as_str()),
            "auth.login_failed",
            "failed",
            Some(&email),
            Some(&ip),
            now,
        )
        .await;
        return Err(AppError::invalid_credentials(request_id));
    }

    let Some(mut user) = user else {
        state.login_limiter.record(&key);
        return Err(AppError::invalid_credentials(request_id));
    };

    state.login_limiter.clear(&key);
    let now = now_ms();

    if user.disabled {
        audit::record(
            &state.pool,
            Some(&user.id),
            "auth.login_failed",
            "failed",
            Some(&email),
            Some(&ip),
            now,
        )
        .await;
        return Err(AppError::account_disabled(request_id));
    }
    if user.deleted_at.is_some() {
        audit::record(
            &state.pool,
            Some(&user.id),
            "auth.login_failed",
            "failed",
            Some(&email),
            Some(&ip),
            now,
        )
        .await;
        return Err(AppError::account_deleted(request_id));
    }

    let (token, token_hash) = new_session_token();
    let session_id = Ulid::new().to_string();
    let ua = user_agent(&headers);
    let mut tx = state
        .pool
        .begin()
        .await
        .map_err(|err| db_error(err, &request_id, "login begin"))?;

    sqlx::query(
        "INSERT INTO sessions \
         (id, token_hash, user_id, created_at, expires_at, ua, ip, device_id, device_name) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&session_id)
    .bind(&token_hash)
    .bind(&user.id)
    .bind(now)
    .bind(now + SESSION_TTL_MS)
    .bind(&ua)
    .bind(&ip)
    .bind(&device.id)
    .bind(&device.name)
    .execute(&mut *tx)
    .await
    .map_err(|err| db_error(err, &request_id, "login session insert"))?;

    sqlx::query("UPDATE users SET last_seen = ? WHERE id = ?")
        .bind(now)
        .bind(&user.id)
        .execute(&mut *tx)
        .await
        .map_err(|err| db_error(err, &request_id, "login last_seen"))?;

    tx.commit()
        .await
        .map_err(|err| db_error(err, &request_id, "login commit"))?;

    user.last_seen = Some(now);

    audit::record(
        &state.pool,
        Some(&user.id),
        "auth.login_succeeded",
        "ok",
        Some(&user.id),
        Some(&ip),
        now,
    )
    .await;

    // M23: уведомляем другие устройства, не задерживая вход. Ошибки push
    // логируются внутри notify_login и не влияют на успешный ответ.
    let push_state = state.clone();
    let push_user_id = user.id.clone();
    let push_session_id = session_id.clone();
    let push_ip = ip.clone();
    let push_device_id = device.id.clone();
    let push_device_name = device.name.clone();
    tokio::spawn(async move {
        push::notify_login(
            &push_state,
            &push_user_id,
            &push_session_id,
            push_device_id.as_deref(),
            push_device_name.as_deref(),
            &push_ip,
        )
        .await;
    });

    user.avatar_url = crate::users::avatar_url_for(&state, &user.id).await;
    let mut response = Json(UserResponse { user }).into_response();
    attach_cookie(
        &mut response,
        session_cookie(&token, &state.config),
        &request_id,
    )?;
    Ok(response)
}

/// `POST /api/v1/auth/logout`
pub async fn logout(State(state): State<AppState>, auth: AuthUser) -> Result<Response, AppError> {
    let request_id = auth.request_id.clone();
    let deleted = sqlx::query("DELETE FROM sessions WHERE id = ?")
        .bind(&auth.session_id)
        .execute(&state.pool)
        .await
        .map_err(|err| db_error(err, &request_id, "logout delete"))?;

    if deleted.rows_affected() > 0 {
        audit::record(
            &state.pool,
            Some(&auth.user.id),
            "session.revoked",
            "ok",
            Some(&auth.session_id),
            Some(&auth.ip),
            now_ms(),
        )
        .await;
    }

    let mut response = StatusCode::NO_CONTENT.into_response();
    attach_cookie(&mut response, clear_cookie(&state.config), &request_id)?;
    Ok(response)
}

/// `GET /api/v1/me`
pub async fn me(State(state): State<AppState>, auth: AuthUser) -> Json<UserResponse> {
    let mut user = auth.user;
    user.avatar_url = crate::users::avatar_url_for(&state, &user.id).await;
    Json(UserResponse { user })
}

/// `POST /api/v1/auth/password`
pub async fn change_password(
    State(state): State<AppState>,
    auth: AuthUser,
    ApiJson(request): ApiJson<ChangePasswordRequest>,
) -> Result<StatusCode, AppError> {
    let request_id = auth.request_id.clone();

    if !valid_password(&request.new_password) || request.current_password.is_empty() {
        return Err(AppError::validation_failed(request_id));
    }

    let valid = verify_password(
        &state,
        &request.current_password,
        &auth.user.pass_hash,
        &request_id,
    )
    .await?;

    if !valid {
        audit::record(
            &state.pool,
            Some(&auth.user.id),
            "user.password_reset",
            "failed",
            Some(&auth.user.id),
            Some(&auth.ip),
            now_ms(),
        )
        .await;
        return Err(AppError::invalid_password(request_id));
    }

    let new_hash = hash_password(&state, &request.new_password, &request_id).await?;
    let mut tx = state
        .pool
        .begin()
        .await
        .map_err(|err| db_error(err, &request_id, "password begin"))?;

    sqlx::query("UPDATE users SET pass_hash = ? WHERE id = ?")
        .bind(&new_hash)
        .bind(&auth.user.id)
        .execute(&mut *tx)
        .await
        .map_err(|err| db_error(err, &request_id, "password update"))?;

    sqlx::query("DELETE FROM sessions WHERE user_id = ? AND id <> ?")
        .bind(&auth.user.id)
        .bind(&auth.session_id)
        .execute(&mut *tx)
        .await
        .map_err(|err| db_error(err, &request_id, "password revoke sessions"))?;

    tx.commit()
        .await
        .map_err(|err| db_error(err, &request_id, "password commit"))?;

    audit::record(
        &state.pool,
        Some(&auth.user.id),
        "user.password_reset",
        "ok",
        Some(&auth.user.id),
        Some(&auth.ip),
        now_ms(),
    )
    .await;

    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/v1/auth/sessions`
pub async fn sessions(
    State(state): State<AppState>,
    auth: AuthUser,
) -> Result<Json<ItemsResponse<SessionItem>>, AppError> {
    let now = now_ms();
    let rows: Vec<SessionRowFull> = sqlx::query_as(
        "SELECT id, user_id, ua, ip, device_id, device_name, created_at, expires_at, token_hash \
         FROM sessions WHERE user_id = ? AND expires_at > ? \
         ORDER BY created_at DESC",
    )
    .bind(&auth.user.id)
    .bind(now)
    .fetch_all(&state.pool)
    .await
    .map_err(|err| db_error(err, &auth.request_id, "sessions list"))?;

    let items = rows
        .into_iter()
        .map(|row| SessionItem {
            current: row.token_hash == auth.token_hash,
            id: row.id,
            user_id: row.user_id,
            ua: row.ua,
            ip: row.ip,
            device_id: row.device_id,
            device_name: row.device_name,
            created_at: row.created_at,
            expires_at: row.expires_at,
        })
        .collect();

    Ok(Json(ItemsResponse { items }))
}

/// `DELETE /api/v1/auth/sessions/{id}`
pub async fn delete_session(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(session_id): Path<String>,
) -> Result<StatusCode, AppError> {
    let deleted = sqlx::query("DELETE FROM sessions WHERE id = ? AND user_id = ?")
        .bind(&session_id)
        .bind(&auth.user.id)
        .execute(&state.pool)
        .await
        .map_err(|err| db_error(err, &auth.request_id, "session delete"))?;

    if deleted.rows_affected() == 0 {
        return Err(AppError::not_found(auth.request_id));
    }

    audit::record(
        &state.pool,
        Some(&auth.user.id),
        "session.revoked",
        "ok",
        Some(&session_id),
        Some(&auth.ip),
        now_ms(),
    )
    .await;

    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/v1/auth/reset-password`
pub async fn reset_password(
    State(state): State<AppState>,
    Extension(request_id): Extension<RequestId>,
    addr: ClientAddr,
    headers: HeaderMap,
    ApiJson(request): ApiJson<ResetPasswordRequest>,
) -> Result<StatusCode, AppError> {
    let ip = client_ip(&headers, addr.0, state.config.trust_proxy);
    if let Err(retry_after) = state.reset_limiter.hit(&ip) {
        return Err(AppError::rate_limited(request_id, retry_after));
    }

    if request.email.chars().count() > MAX_EMAIL_CHARS
        || request.new_password.chars().count() > MAX_PASSWORD_CHARS
    {
        return Err(AppError::validation_failed(request_id));
    }
    if !valid_password(&request.new_password) {
        return Err(AppError::validation_failed(request_id));
    }

    let email = normalize_email(&request.email);
    let token_hash = sha256_hex(request.token.trim());
    let now = now_ms();

    let user_id: Option<String> = sqlx::query_scalar(
        "SELECT id FROM users WHERE email = ? AND reset_token_hash = ? \
         AND reset_expires_at > ?",
    )
    .bind(&email)
    .bind(&token_hash)
    .bind(now)
    .fetch_optional(&state.pool)
    .await
    .map_err(|err| db_error(err, &request_id, "reset lookup"))?;

    let Some(user_id) = user_id else {
        return Err(AppError::invalid_token(request_id));
    };

    let new_hash = hash_password(&state, &request.new_password, &request_id).await?;
    let mut tx = state
        .pool
        .begin()
        .await
        .map_err(|err| db_error(err, &request_id, "reset begin"))?;

    let updated = sqlx::query(
        "UPDATE users SET pass_hash = ?, reset_token_hash = NULL, reset_expires_at = NULL \
         WHERE id = ? AND reset_token_hash = ? AND reset_expires_at > ?",
    )
    .bind(&new_hash)
    .bind(&user_id)
    .bind(&token_hash)
    .bind(now)
    .execute(&mut *tx)
    .await
    .map_err(|err| db_error(err, &request_id, "reset update"))?;

    if updated.rows_affected() != 1 {
        let _ = tx.rollback().await;
        return Err(AppError::invalid_token(request_id));
    }

    sqlx::query("DELETE FROM sessions WHERE user_id = ?")
        .bind(&user_id)
        .execute(&mut *tx)
        .await
        .map_err(|err| db_error(err, &request_id, "reset revoke sessions"))?;

    tx.commit()
        .await
        .map_err(|err| db_error(err, &request_id, "reset commit"))?;

    audit::record(
        &state.pool,
        Some(&user_id),
        "auth.reset_completed",
        "ok",
        Some(&user_id),
        Some(&ip),
        now,
    )
    .await;
    audit::record(
        &state.pool,
        Some(&user_id),
        "user.password_reset",
        "ok",
        Some(&user_id),
        Some(&ip),
        now,
    )
    .await;

    Ok(StatusCode::NO_CONTENT)
}

/// CLI: выдать одноразовый reset-токен и отозвать сессии.
pub async fn cli_reset_password(
    pool: &SqlitePool,
    email: &str,
) -> Result<String, Box<dyn std::error::Error>> {
    let email = normalize_email(email);
    let user_id: Option<String> = sqlx::query_scalar("SELECT id FROM users WHERE email = ?")
        .bind(&email)
        .fetch_optional(pool)
        .await?;

    let Some(user_id) = user_id else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("user not found: {email}"),
        )
        .into());
    };

    let token = new_reset_code();
    let token_hash = sha256_hex(&token);
    let now = now_ms();
    let expires_at = now + RESET_TTL_MS;

    let mut tx = pool.begin().await?;
    sqlx::query("UPDATE users SET reset_token_hash = ?, reset_expires_at = ? WHERE id = ?")
        .bind(&token_hash)
        .bind(expires_at)
        .bind(&user_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM sessions WHERE user_id = ?")
        .bind(&user_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;

    audit::record(
        pool,
        None,
        "auth.reset_requested",
        "ok",
        Some(&user_id),
        None,
        now,
    )
    .await;

    Ok(token)
}

/// Хеширование пароля без async-обёртки — для старта приложения.
pub fn hash_password_blocking(password: &str) -> Result<String, String> {
    let mut salt_bytes = [0_u8; 16];
    OsRng.fill_bytes(&mut salt_bytes);
    let salt = SaltString::encode_b64(&salt_bytes).map_err(|err| err.to_string())?;
    let hash = argon2()?
        .hash_password(password.as_bytes(), &salt)
        .map_err(|err| err.to_string())?;
    Ok(hash.to_string())
}

fn verify_password_blocking(password: &str, hash: &str) -> Result<bool, String> {
    let parsed = PasswordHash::new(hash).map_err(|err| err.to_string())?;
    Ok(argon2()?
        .verify_password(password.as_bytes(), &parsed)
        .is_ok())
}

fn argon2() -> Result<Argon2<'static>, String> {
    let params = Params::new(65_536, 3, 1, Some(32)).map_err(|err| err.to_string())?;
    Ok(Argon2::new(Algorithm::Argon2id, Version::V0x13, params))
}

async fn hash_password(
    state: &AppState,
    password: &str,
    request_id: &RequestId,
) -> Result<String, AppError> {
    let permit = state
        .argon_semaphore
        .clone()
        .try_acquire_owned()
        .map_err(|_| AppError::busy(request_id.clone()))?;
    let password = password.to_string();

    let result = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        hash_password_blocking(&password)
    })
    .await;

    match result {
        Ok(Ok(hash)) => Ok(hash),
        Ok(Err(err)) => {
            tracing::error!(error = %err, "password hashing failed");
            Err(AppError::internal(request_id.clone()))
        }
        Err(err) => {
            tracing::error!(error = %err, "password hashing task failed");
            Err(AppError::internal(request_id.clone()))
        }
    }
}

async fn verify_password(
    state: &AppState,
    password: &str,
    hash: &str,
    request_id: &RequestId,
) -> Result<bool, AppError> {
    let permit = state
        .argon_semaphore
        .clone()
        .try_acquire_owned()
        .map_err(|_| AppError::busy(request_id.clone()))?;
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
            Err(AppError::internal(request_id.clone()))
        }
        Err(err) => {
            tracing::error!(error = %err, "password verification task failed");
            Err(AppError::internal(request_id.clone()))
        }
    }
}

/// Код сброса пароля: 8 цифр. Такой удобно продиктовать или ввести с телефона,
/// а лимит попыток на `/auth/reset-password` не даёт его перебрать.
pub(crate) fn new_reset_code() -> String {
    use rand::Rng;
    let mut rng = rand::thread_rng();
    (0..8)
        .map(|_| char::from(b'0' + rng.gen_range(0..10_u8)))
        .collect()
}

fn new_session_token() -> (String, Vec<u8>) {
    let mut bytes = [0_u8; SESSION_TOKEN_BYTES];
    OsRng.fill_bytes(&mut bytes);
    let token = URL_SAFE_NO_PAD.encode(bytes);
    let hash = Sha256::digest(token.as_bytes()).to_vec();
    (token, hash)
}

pub fn sha256_hex(value: &str) -> String {
    hex(&Sha256::digest(value.as_bytes()))
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn session_cookie(token: &str, config: &Config) -> String {
    format!(
        "{SESSION_COOKIE}={token}; HttpOnly; SameSite=Lax; Path=/; Max-Age=2592000{}",
        secure_suffix(config)
    )
}

fn clear_cookie(config: &Config) -> String {
    format!(
        "{SESSION_COOKIE}=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0{}",
        secure_suffix(config)
    )
}

fn secure_suffix(config: &Config) -> &'static str {
    if config.cookie_secure {
        "; Secure"
    } else {
        ""
    }
}

fn attach_cookie(
    response: &mut Response,
    cookie: String,
    request_id: &RequestId,
) -> Result<(), AppError> {
    let value =
        HeaderValue::from_str(&cookie).map_err(|_| AppError::internal(request_id.clone()))?;
    response.headers_mut().append(SET_COOKIE, value);
    Ok(())
}

pub fn session_cookie_value(headers: &HeaderMap) -> Option<&str> {
    cookie_value(headers, SESSION_COOKIE)
}

/// Похож ли токен на сессионный: 32 байта base64url без паддинга.
/// Нужен общему лимитеру, чтобы не заводить ключ по произвольной cookie.
pub fn valid_session_token(token: &str) -> bool {
    URL_SAFE_NO_PAD
        .decode(token)
        .is_ok_and(|bytes| bytes.len() == SESSION_TOKEN_BYTES)
}

fn cookie_value<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|part| {
            let (key, value) = part.trim().split_once('=')?;
            (key == name).then_some(value)
        })
        .next()
}

pub fn client_ip(headers: &HeaderMap, addr: Option<SocketAddr>, trust_proxy: bool) -> String {
    if trust_proxy {
        if let Some(value) = headers
            .get("x-forwarded-for")
            .and_then(|value| value.to_str().ok())
        {
            if let Some(first) = value.split(',').next() {
                let first = first.trim();
                if !first.is_empty() {
                    return first.to_string();
                }
            }
        }
    }
    addr.map_or_else(|| "unknown".to_string(), |addr| addr.ip().to_string())
}

fn user_agent(headers: &HeaderMap) -> Option<String> {
    headers
        .get(USER_AGENT)
        .and_then(|value| value.to_str().ok())
        .map(|value| value.chars().take(MAX_USER_AGENT_CHARS).collect())
}

fn normalize_email(raw: &str) -> String {
    raw.trim().to_lowercase()
}

pub(crate) fn normalize_code(raw: &str) -> String {
    raw.trim()
        .to_ascii_uppercase()
        .chars()
        .map(|ch| match ch {
            'I' | 'L' => '1',
            'O' => '0',
            other => other,
        })
        .collect()
}

fn code_matches(expected: &str, provided: &str) -> bool {
    !provided.trim().is_empty() && normalize_code(expected) == normalize_code(provided)
}

fn valid_email(email: &str) -> bool {
    let len = email.chars().count();
    (3..=254).contains(&len) && email.contains('@')
}

fn valid_password(password: &str) -> bool {
    let len = password.chars().count();
    (10..=128).contains(&len)
}

fn valid_display_name(name: &str) -> bool {
    let len = name.chars().count();
    (1..=64).contains(&len)
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis() as i64)
}

fn db_error(err: sqlx::Error, request_id: &RequestId, context: &'static str) -> AppError {
    tracing::error!(error = %err, context, "database error");
    AppError::internal(request_id.clone())
}
