//! Пользователи: публичный ник, поиск, коды приглашения, аватары.
//!
//! Контракт: Docs/CONTRACT.md §3 (личности), §5 (эндпоинты M2), §11 (ошибки).

use std::{
    path::PathBuf,
    sync::OnceLock,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use axum::{
    body::{Body, Bytes},
    extract::{Path as PathParam, Query, State},
    http::{
        header::{CACHE_CONTROL, CONTENT_TYPE, ETAG, IF_NONE_MATCH},
        HeaderMap, StatusCode,
    },
    response::{IntoResponse, Response},
    routing::{get, patch, post},
    Extension, Json, Router,
};
use rand::Rng;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::FromRow;

use crate::{
    auth::{self, AuthUser},
    error::{AppError, RequestId},
    http::{ApiJson, AppState, ClientAddr},
    privacy,
    ratelimit::RateLimiter,
};

/// Минимальная длина публичного ника.
const USERNAME_MIN: usize = 3;
/// Максимальная длина публичного ника.
const USERNAME_MAX: usize = 24;
/// Максимальная длина отображаемого имени.
const DISPLAY_NAME_MAX: usize = 64;
/// Минимум символов в поисковом запросе.
const SEARCH_MIN_CHARS: usize = 2;
/// Сколько пользователей отдаёт поиск.
const SEARCH_LIMIT: i64 = 10;
/// Предел тела аватара: 2 МиБ.
const AVATAR_MAX_BYTES: usize = 2 * 1024 * 1024;
/// Срок жизни кода приглашения: 24 часа.
const CONTACT_CODE_TTL_MS: i64 = 86_400_000;
/// Алфавит Crockford base32 без I, L, O, U.
const CROCKFORD: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
/// Кэширование аватара.
const AVATAR_CACHE_CONTROL: &str = "public, max-age=3600";
/// Предел сериализованной настройки внешнего вида.
const APPEARANCE_MAX_BYTES: usize = 4096;
/// Ровно эти цвета обязана содержать палитра.
const APPEARANCE_COLORS: [&str; 9] = [
    "bg",
    "surface",
    "surface2",
    "text",
    "muted",
    "accent",
    "accentText",
    "bubbleOwn",
    "bubblePeer",
];

static SEARCH_LIMITER: OnceLock<RateLimiter> = OnceLock::new();
static RESOLVE_LIMITER: OnceLock<RateLimiter> = OnceLock::new();

fn search_limiter() -> &'static RateLimiter {
    SEARCH_LIMITER.get_or_init(|| RateLimiter::new(10, Duration::from_secs(60 * 60)))
}

fn resolve_limiter() -> &'static RateLimiter {
    RESOLVE_LIMITER.get_or_init(|| RateLimiter::new(10, Duration::from_secs(60 * 60)))
}

/// Публичные поля пользователя: email сюда не попадает никогда.
#[derive(Debug, Clone, Serialize)]
pub struct PublicUser {
    pub id: String,
    pub username: Option<String>,
    pub display_name: String,
    pub avatar_url: Option<String>,
    pub online: bool,
    /// Время последней активности в ms; `null` — ни разу не был в сети.
    pub last_seen: Option<i64>,
}

#[derive(Serialize)]
struct ItemsResponse<T> {
    items: Vec<T>,
}

#[derive(Serialize)]
struct MeResponse {
    user: MeUser,
}

/// Свой профиль: полный набор полей из §6 плюс ник и аватар.
#[derive(Serialize)]
struct MeUser {
    id: String,
    email: String,
    display_name: String,
    username: Option<String>,
    role: String,
    disabled: bool,
    deleted_at: Option<i64>,
    created_at: i64,
    last_seen: Option<i64>,
    avatar_url: Option<String>,
}

#[derive(Serialize)]
struct ContactCodeResponse {
    code: String,
    expires_at: i64,
}

#[derive(Serialize)]
struct AvatarResponse {
    avatar_url: String,
    avatar_updated_at: i64,
}

#[derive(Deserialize)]
struct SetAppearanceRequest {
    appearance: Value,
}

#[derive(Serialize)]
struct AppearanceResponse {
    appearance: Value,
    updated_at: i64,
}

#[derive(Deserialize)]
struct UpdateMeRequest {
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    username: Option<String>,
}

#[derive(Deserialize)]
struct SearchQuery {
    #[serde(default)]
    q: Option<String>,
}

#[derive(FromRow)]
struct MeRow {
    id: String,
    email: String,
    display_name: String,
    username: Option<String>,
    role: String,
    disabled: bool,
    deleted_at: Option<i64>,
    created_at: i64,
    last_seen: Option<i64>,
    avatar_updated_at: Option<i64>,
}

#[derive(FromRow)]
struct PublicRow {
    id: String,
    username: Option<String>,
    display_name: String,
    avatar_updated_at: Option<i64>,
    last_seen: Option<i64>,
}

/// Ошибка эндпоинтов пользователей: общая ошибка API или 409 на занятый ник.
pub enum UserError {
    Api(AppError),
    UsernameTaken(RequestId),
}

impl From<AppError> for UserError {
    fn from(err: AppError) -> Self {
        Self::Api(err)
    }
}

impl IntoResponse for UserError {
    fn into_response(self) -> Response {
        match self {
            Self::Api(err) => err.into_response(),
            Self::UsernameTaken(request_id) => (
                StatusCode::CONFLICT,
                Json(serde_json::json!({
                    "error": {
                        "code": "username_taken",
                        "message": "username taken",
                        "request_id": request_id.as_str(),
                    }
                })),
            )
                .into_response(),
        }
    }
}

/// Маршруты пользователей.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/me", patch(update_me))
        .route(
            "/api/v1/me/appearance",
            get(get_appearance).put(put_appearance),
        )
        .route("/api/v1/me/avatar", post(upload_avatar))
        .route("/api/v1/users/search", get(search_users))
        .route("/api/v1/users/{id}/avatar", get(user_avatar))
        .route("/api/v1/contact-codes", post(create_contact_code))
        .route(
            "/api/v1/contact-codes/{code}/resolve",
            post(resolve_contact_code),
        )
}

/// `PATCH /api/v1/me` — сменить отображаемое имя и/или ник.
async fn update_me(
    State(state): State<AppState>,
    Extension(request_id): Extension<RequestId>,
    auth: AuthUser,
    ApiJson(request): ApiJson<UpdateMeRequest>,
) -> Result<Json<MeResponse>, UserError> {
    let display_name = request.display_name.map(|value| value.trim().to_string());
    let username = request.username.map(|value| value.trim().to_lowercase());

    if display_name.is_none() && username.is_none() {
        return Err(AppError::validation_failed(request_id).into());
    }
    if let Some(name) = &display_name {
        if name.is_empty() || name.chars().count() > DISPLAY_NAME_MAX {
            return Err(AppError::validation_failed(request_id).into());
        }
    }
    if let Some(name) = &username {
        if !valid_username(name) {
            return Err(AppError::validation_failed(request_id).into());
        }
    }

    let mut tx = state
        .pool
        .begin()
        .await
        .map_err(|err| db_error(err, &request_id, "update me begin"))?;

    if let Some(name) = &username {
        let taken: Option<String> =
            sqlx::query_scalar("SELECT id FROM users WHERE username = ? AND id <> ?")
                .bind(name)
                .bind(&auth.user.id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(|err| db_error(err, &request_id, "update me username lookup"))?;
        if taken.is_some() {
            return Err(UserError::UsernameTaken(request_id));
        }
    }

    if let Some(name) = &display_name {
        sqlx::query("UPDATE users SET display_name = ? WHERE id = ?")
            .bind(name)
            .bind(&auth.user.id)
            .execute(&mut *tx)
            .await
            .map_err(|err| db_error(err, &request_id, "update me display name"))?;
    }

    if let Some(name) = &username {
        sqlx::query("UPDATE users SET username = ? WHERE id = ?")
            .bind(name)
            .bind(&auth.user.id)
            .execute(&mut *tx)
            .await
            .map_err(|err| {
                if is_unique_violation(&err) {
                    UserError::UsernameTaken(request_id.clone())
                } else {
                    UserError::Api(db_error(err, &request_id, "update me username"))
                }
            })?;
    }

    let row: MeRow = sqlx::query_as(
        "SELECT id, email, display_name, username, role, disabled, deleted_at, \
         created_at, last_seen, avatar_updated_at FROM users WHERE id = ?",
    )
    .bind(&auth.user.id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|err| db_error(err, &request_id, "update me fetch"))?;

    tx.commit()
        .await
        .map_err(|err| db_error(err, &request_id, "update me commit"))?;

    let avatar_url = avatar_url(&state, &row.id, row.avatar_updated_at).await;

    Ok(Json(MeResponse {
        user: MeUser {
            avatar_url,
            id: row.id,
            email: row.email,
            display_name: row.display_name,
            username: row.username,
            role: row.role,
            disabled: row.disabled,
            deleted_at: row.deleted_at,
            created_at: row.created_at,
            last_seen: row.last_seen,
        },
    }))
}

/// `GET /api/v1/me/appearance` — настройка внешнего вида текущего пользователя.
async fn get_appearance(
    State(state): State<AppState>,
    Extension(request_id): Extension<RequestId>,
    auth: AuthUser,
) -> Result<Json<AppearanceResponse>, AppError> {
    let row: Option<(String, i64)> =
        sqlx::query_as("SELECT appearance, updated_at FROM user_settings WHERE user_id = ?")
            .bind(&auth.user.id)
            .fetch_optional(&state.pool)
            .await
            .map_err(|err| db_error(err, &request_id, "appearance lookup"))?;

    let Some((stored, updated_at)) = row else {
        return Ok(Json(AppearanceResponse {
            appearance: Value::Null,
            updated_at: 0,
        }));
    };

    let appearance: Value = serde_json::from_str(&stored).map_err(|err| {
        tracing::error!(error = %err, "stored appearance is not valid JSON");
        AppError::internal(request_id.clone())
    })?;

    Ok(Json(AppearanceResponse {
        appearance,
        updated_at,
    }))
}

/// `PUT /api/v1/me/appearance` — проверка и upsert настройки внешнего вида.
async fn put_appearance(
    State(state): State<AppState>,
    Extension(request_id): Extension<RequestId>,
    auth: AuthUser,
    body: Bytes,
) -> Result<Json<AppearanceResponse>, AppError> {
    let request: SetAppearanceRequest = serde_json::from_slice(&body)
        .map_err(|_| AppError::validation_failed(request_id.clone()))?;

    if !validate_appearance(&request.appearance) {
        return Err(AppError::validation_failed(request_id));
    }

    let serialized = serde_json::to_string(&request.appearance).map_err(|err| {
        tracing::error!(error = %err, "appearance serialization failed");
        AppError::internal(request_id.clone())
    })?;

    let mut tx = state
        .pool
        .begin()
        .await
        .map_err(|err| db_error(err, &request_id, "appearance begin"))?;

    let previous: Option<i64> =
        sqlx::query_scalar("SELECT updated_at FROM user_settings WHERE user_id = ?")
            .bind(&auth.user.id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|err| db_error(err, &request_id, "appearance previous"))?;

    // Монотонность: два PUT подряд не должны дать одинаковый updated_at.
    let updated_at = now_ms().max(previous.map_or(0, |value| value.saturating_add(1)));

    sqlx::query(
        "INSERT INTO user_settings (user_id, appearance, updated_at) VALUES (?, ?, ?) \
         ON CONFLICT(user_id) DO UPDATE SET \
         appearance = excluded.appearance, updated_at = excluded.updated_at",
    )
    .bind(&auth.user.id)
    .bind(&serialized)
    .bind(updated_at)
    .execute(&mut *tx)
    .await
    .map_err(|err| db_error(err, &request_id, "appearance upsert"))?;

    tx.commit()
        .await
        .map_err(|err| db_error(err, &request_id, "appearance commit"))?;

    Ok(Json(AppearanceResponse {
        appearance: request.appearance,
        updated_at,
    }))
}

/// Проверяет форму `appearance` из §5 контракта.
fn validate_appearance(value: &Value) -> bool {
    let Some(object) = value.as_object() else {
        return false;
    };

    let Ok(serialized) = serde_json::to_string(value) else {
        return false;
    };
    if serialized.len() > APPEARANCE_MAX_BYTES {
        return false;
    }

    if object.get("version").and_then(Value::as_i64) != Some(1) {
        return false;
    }
    if !matches!(
        object.get("theme").and_then(Value::as_str),
        Some("dark" | "light" | "custom")
    ) {
        return false;
    }
    if !matches!(
        object.get("density").and_then(Value::as_str),
        Some("cozy" | "compact")
    ) {
        return false;
    }
    if !int_in_range(object, "radius", 0, 24) {
        return false;
    }

    let Some(colors) = object.get("colors").and_then(Value::as_object) else {
        return false;
    };
    if colors.len() != APPEARANCE_COLORS.len() {
        return false;
    }
    for key in APPEARANCE_COLORS {
        if !colors
            .get(key)
            .and_then(Value::as_str)
            .is_some_and(is_hex_color)
        {
            return false;
        }
    }

    let Some(background) = object.get("background").and_then(Value::as_object) else {
        return false;
    };
    if !matches!(
        background.get("kind").and_then(Value::as_str),
        Some("preset" | "custom" | "none")
    ) {
        return false;
    }
    if let Some(preset_id) = background.get("presetId") {
        if !preset_id.as_str().is_some_and(|value| value.len() <= 64) {
            return false;
        }
    }
    if !int_in_range(background, "blur", 0, 40)
        || !int_in_range(background, "dim", 0, 100)
        || !int_in_range(background, "opacity", 0, 100)
    {
        return false;
    }
    if !matches!(
        background.get("fit").and_then(Value::as_str),
        Some("cover" | "contain" | "tile")
    ) {
        return false;
    }

    let Some(font) = object.get("font").and_then(Value::as_object) else {
        return false;
    };
    if !int_in_range(font, "size", 12, 20) {
        return false;
    }
    match font.get("family") {
        Some(Value::Null) => {}
        Some(Value::String(family)) if family.len() <= 64 => {}
        _ => return false,
    }

    true
}

fn int_in_range(object: &serde_json::Map<String, Value>, key: &str, min: i64, max: i64) -> bool {
    object
        .get(key)
        .and_then(Value::as_i64)
        .is_some_and(|value| (min..=max).contains(&value))
}

fn is_hex_color(value: &str) -> bool {
    value.len() == 7
        && value.starts_with('#')
        && value[1..].bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// `GET /api/v1/users/search?q=@ник` — поиск по публичному нику.
async fn search_users(
    State(state): State<AppState>,
    Extension(request_id): Extension<RequestId>,
    addr: ClientAddr,
    headers: HeaderMap,
    Query(query): Query<SearchQuery>,
    auth: AuthUser,
) -> Result<Json<ItemsResponse<PublicUser>>, AppError> {
    let term = query
        .q
        .unwrap_or_default()
        .trim()
        .trim_start_matches('@')
        .trim()
        .to_lowercase();
    if term.chars().count() < SEARCH_MIN_CHARS {
        return Err(AppError::validation_failed(request_id));
    }

    let ip = auth::client_ip(&headers, addr.0, state.config.trust_proxy);
    search_limiter()
        .hit(&ip)
        .map_err(|retry_after| AppError::rate_limited(request_id.clone(), retry_after))?;

    let escaped = escape_like(&term);
    let pattern = format!("%{escaped}%");
    let prefix = format!("{escaped}%");

    let rows: Vec<PublicRow> = sqlx::query_as(
        "SELECT id, username, display_name, avatar_updated_at, last_seen FROM users \
         WHERE username IS NOT NULL AND deleted_at IS NULL AND disabled = 0 \
           AND LOWER(username) LIKE ? ESCAPE '\\' \
         ORDER BY CASE WHEN LOWER(username) = ? THEN 0 \
                       WHEN LOWER(username) LIKE ? ESCAPE '\\' THEN 1 ELSE 2 END, \
                  LOWER(username) \
         LIMIT ?",
    )
    .bind(&pattern)
    .bind(&term)
    .bind(&prefix)
    .bind(SEARCH_LIMIT)
    .fetch_all(&state.pool)
    .await
    .map_err(|err| db_error(err, &request_id, "user search"))?;

    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        let avatar_url = avatar_url(&state, &row.id, row.avatar_updated_at).await;
        let presence =
            privacy::presence_visible(&state.pool, &row.id, &auth.user.id, &request_id).await?;
        items.push(PublicUser {
            online: presence && state.hub.is_online(&row.id),
            avatar_url,
            id: row.id,
            username: row.username,
            display_name: row.display_name,
            last_seen: if presence { row.last_seen } else { None },
        });
    }

    Ok(Json(ItemsResponse { items }))
}

/// `POST /api/v1/contact-codes` — выдать новый код приглашения на 24 часа.
async fn create_contact_code(
    State(state): State<AppState>,
    Extension(request_id): Extension<RequestId>,
    auth: AuthUser,
) -> Result<(StatusCode, Json<ContactCodeResponse>), AppError> {
    let now = now_ms();
    let expires_at = now + CONTACT_CODE_TTL_MS;
    let mut conflict: Option<sqlx::Error> = None;

    for _ in 0..8 {
        let code = random_contact_code();

        let result = sqlx::query(
            "INSERT INTO contact_codes (code, user_id, created_at, expires_at) \
             VALUES (?, ?, ?, ?)",
        )
        .bind(&code)
        .bind(&auth.user.id)
        .bind(now)
        .bind(expires_at)
        .execute(&state.pool)
        .await;

        match result {
            Ok(_) => {
                return Ok((
                    StatusCode::CREATED,
                    Json(ContactCodeResponse { code, expires_at }),
                ));
            }
            Err(err) if is_unique_violation(&err) => conflict = Some(err),
            Err(err) => return Err(db_error(err, &request_id, "contact code insert")),
        }
    }

    Err(db_error(
        conflict.expect("collision stored"),
        &request_id,
        "contact code insert",
    ))
}

/// `POST /api/v1/contact-codes/{code}/resolve` — кто стоит за кодом.
async fn resolve_contact_code(
    State(state): State<AppState>,
    Extension(request_id): Extension<RequestId>,
    addr: ClientAddr,
    headers: HeaderMap,
    PathParam(code): PathParam<String>,
    auth: AuthUser,
) -> Result<Json<PublicUser>, AppError> {
    let ip = auth::client_ip(&headers, addr.0, state.config.trust_proxy);
    resolve_limiter()
        .hit(&ip)
        .map_err(|retry_after| AppError::rate_limited(request_id.clone(), retry_after))?;

    let code = normalize_contact_code(&code);
    if code.len() != 6 {
        return Err(AppError::not_found(request_id));
    }

    let row: Option<PublicRow> = sqlx::query_as(
        "SELECT u.id, u.username, u.display_name, u.avatar_updated_at, u.last_seen \
         FROM contact_codes c JOIN users u ON u.id = c.user_id \
         WHERE c.code = ? AND c.expires_at > ? \
           AND u.deleted_at IS NULL AND u.disabled = 0",
    )
    .bind(&code)
    .bind(now_ms())
    .fetch_optional(&state.pool)
    .await
    .map_err(|err| db_error(err, &request_id, "contact code resolve"))?;

    let Some(row) = row else {
        return Err(AppError::not_found(request_id));
    };

    let avatar_url = avatar_url(&state, &row.id, row.avatar_updated_at).await;
    let presence =
        privacy::presence_visible(&state.pool, &row.id, &auth.user.id, &request_id).await?;
    Ok(Json(PublicUser {
        online: presence && state.hub.is_online(&row.id),
        avatar_url,
        id: row.id,
        username: row.username,
        display_name: row.display_name,
        last_seen: if presence { row.last_seen } else { None },
    }))
}

/// `POST /api/v1/me/avatar` — загрузка аватара сырыми байтами.
async fn upload_avatar(
    State(state): State<AppState>,
    Extension(request_id): Extension<RequestId>,
    auth: AuthUser,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<AvatarResponse>, AppError> {
    let content_type = headers
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();

    let ext = match check_avatar(content_type, &body) {
        Ok(ext) => ext,
        Err(AvatarError::TooLarge) => return Err(AppError::payload_too_large(request_id)),
        Err(AvatarError::Invalid) => return Err(AppError::validation_failed(request_id)),
    };

    let dir = avatar_dir(&state);
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|err| io_error(err, &request_id, "avatar dir"))?;

    let path = dir.join(format!("{}.{ext}", auth.user.id));
    let tmp = dir.join(format!("{}.{ext}.tmp", auth.user.id));
    tokio::fs::write(&tmp, &body)
        .await
        .map_err(|err| io_error(err, &request_id, "avatar write"))?;
    tokio::fs::rename(&tmp, &path)
        .await
        .map_err(|err| io_error(err, &request_id, "avatar rename"))?;

    let stale_ext = if ext == "png" { "jpeg" } else { "png" };
    let _ = tokio::fs::remove_file(dir.join(format!("{}.{stale_ext}", auth.user.id))).await;

    let now = now_ms();
    sqlx::query("UPDATE users SET avatar_updated_at = ? WHERE id = ?")
        .bind(now)
        .bind(&auth.user.id)
        .execute(&state.pool)
        .await
        .map_err(|err| db_error(err, &request_id, "avatar update"))?;

    Ok(Json(AvatarResponse {
        avatar_url: format!("/api/v1/users/{}/avatar", auth.user.id),
        avatar_updated_at: now,
    }))
}

/// `GET /api/v1/users/{id}/avatar` — отдача аватара с кэшем.
async fn user_avatar(
    State(state): State<AppState>,
    Extension(request_id): Extension<RequestId>,
    PathParam(id): PathParam<String>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let updated_at: Option<Option<i64>> =
        sqlx::query_scalar("SELECT avatar_updated_at FROM users WHERE id = ?")
            .bind(&id)
            .fetch_optional(&state.pool)
            .await
            .map_err(|err| db_error(err, &request_id, "avatar lookup"))?;

    let Some(Some(updated_at)) = updated_at else {
        return Err(AppError::not_found(request_id));
    };

    let dir = avatar_dir(&state);
    let mut found: Option<(String, Vec<u8>)> = None;
    for (ext, mime) in [("png", "image/png"), ("jpeg", "image/jpeg")] {
        match tokio::fs::read(dir.join(format!("{id}.{ext}"))).await {
            Ok(bytes) => {
                found = Some((mime.to_string(), bytes));
                break;
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(io_error(err, &request_id, "avatar read")),
        }
    }

    let Some((mime, bytes)) = found else {
        return Err(AppError::not_found(request_id));
    };

    let etag = format!("\"{updated_at}\"");
    if headers
        .get(IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.trim() == etag)
    {
        return Response::builder()
            .status(StatusCode::NOT_MODIFIED)
            .header(CACHE_CONTROL, AVATAR_CACHE_CONTROL)
            .header(ETAG, etag)
            .body(Body::empty())
            .map_err(|_| AppError::internal(request_id));
    }

    Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, mime)
        .header(CACHE_CONTROL, AVATAR_CACHE_CONTROL)
        .header(ETAG, etag)
        .body(Body::from(bytes))
        .map_err(|_| AppError::internal(request_id))
}

/// Итог проверки загружаемого файла.
enum AvatarError {
    TooLarge,
    Invalid,
}

/// Проверяет заголовок и магические байты, возвращает расширение файла.
fn check_avatar(content_type: &str, body: &[u8]) -> Result<&'static str, AvatarError> {
    let declared = content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let expected = match declared.as_str() {
        "image/png" => "png",
        "image/jpeg" => "jpeg",
        _ => return Err(AvatarError::Invalid),
    };

    if body.len() > AVATAR_MAX_BYTES {
        return Err(AvatarError::TooLarge);
    }
    if body.is_empty() {
        return Err(AvatarError::Invalid);
    }

    match detect_image(body) {
        Some(detected) if detected == expected => Ok(expected),
        _ => Err(AvatarError::Invalid),
    }
}

/// Сигнатуры PNG и JPEG.
fn detect_image(body: &[u8]) -> Option<&'static str> {
    const PNG: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    if body.starts_with(&PNG) {
        Some("png")
    } else if body.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("jpeg")
    } else {
        None
    }
}

/// Каталог аватаров: `avatars/` рядом с файлом базы.
pub(crate) fn avatar_dir(state: &AppState) -> PathBuf {
    state
        .config
        .db_path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map_or_else(|| PathBuf::from("."), std::path::Path::to_path_buf)
        .join("avatars")
}

/// Ссылка на аватар по одному id: сам находит `avatar_updated_at` и проверяет файл.
pub(crate) async fn avatar_url_for(state: &AppState, user_id: &str) -> Option<String> {
    let updated: Option<Option<i64>> =
        sqlx::query_scalar("SELECT avatar_updated_at FROM users WHERE id = ?")
            .bind(user_id)
            .fetch_optional(&state.pool)
            .await
            .ok();
    avatar_url(state, user_id, updated.flatten()).await
}

/// Ссылка на аватар: только если файл действительно есть на диске.
async fn avatar_url(
    state: &AppState,
    user_id: &str,
    avatar_updated_at: Option<i64>,
) -> Option<String> {
    avatar_updated_at?;
    let dir = avatar_dir(state);
    for ext in ["png", "jpeg"] {
        if tokio::fs::metadata(dir.join(format!("{user_id}.{ext}")))
            .await
            .is_ok()
        {
            return Some(format!("/api/v1/users/{user_id}/avatar"));
        }
    }
    None
}
fn valid_username(name: &str) -> bool {
    let len = name.chars().count();
    (USERNAME_MIN..=USERNAME_MAX).contains(&len)
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

/// Экранирует спецсимволы `LIKE` обратным слэшем.
fn escape_like(term: &str) -> String {
    let mut escaped = String::with_capacity(term.len());
    for ch in term.chars() {
        if matches!(ch, '%' | '_' | '\\') {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped
}

/// Шесть символов Crockford base32 из CSPRNG.
fn random_contact_code() -> String {
    let mut rng = rand::thread_rng();
    (0..6)
        .map(|_| char::from(CROCKFORD[rng.gen_range(0..CROCKFORD.len())]))
        .collect()
}

fn normalize_contact_code(raw: &str) -> String {
    raw.trim()
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .map(|ch| ch.to_ascii_uppercase())
        .map(|ch| match ch {
            'I' | 'L' => '1',
            'O' => '0',
            other => other,
        })
        .collect()
}

fn is_unique_violation(err: &sqlx::Error) -> bool {
    matches!(err, sqlx::Error::Database(db) if db.is_unique_violation())
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}

fn db_error(err: sqlx::Error, request_id: &RequestId, context: &'static str) -> AppError {
    tracing::error!(error = %err, context, "database error");
    AppError::internal(request_id.clone())
}

fn io_error(err: std::io::Error, request_id: &RequestId, context: &'static str) -> AppError {
    tracing::error!(error = %err, context, "avatar file error");
    AppError::internal(request_id.clone())
}

#[cfg(test)]
mod tests {
    use axum::{
        body::{to_bytes, Body},
        http::{
            header::{CACHE_CONTROL, CONTENT_TYPE, COOKIE, ETAG, IF_NONE_MATCH, SET_COOKIE},
            HeaderMap, Method, Request, StatusCode,
        },
        Router,
    };
    use serde_json::{json, Value};
    use sqlx::SqlitePool;
    use tempfile::TempDir;
    use tower::ServiceExt;

    use super::*;
    use crate::{
        config::{Config, LogFormat, RegistrationMode},
        db, http,
    };

    const INVITE: &str = "7K3M9QX2AB4C";
    const PASSWORD: &str = "0123456789";
    const PNG: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x01, 0x02,
    ];
    const JPEG: &[u8] = &[0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x01, 0x02];

    struct TestServer {
        app: Router,
        pool: SqlitePool,
        dir: TempDir,
    }

    async fn setup() -> TestServer {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("mm.db");
        let pool = db::init(&db_path).await.expect("database init");
        let config = Config {
            db_path,
            bind: "127.0.0.1:0".parse().expect("bind address"),
            public_url: "http://localhost:8081".to_string(),
            invite: INVITE.to_string(),
            log: "info".to_string(),
            log_format: LogFormat::Pretty,
            cookie_secure: false,
            trust_proxy: false,
            registration: RegistrationMode::Open,
            signup_code: None,
            giphy_api_key: None,
            vapid_public_key: None,
            vapid_private_key: None,
            vapid_subject: "mailto:admin@localhost".to_string(),
            pad_bucket: 4096,
        };
        let app = http::router(pool.clone(), config).await.expect("router");
        TestServer { app, pool, dir }
    }

    fn json_request(
        method: Method,
        uri: &str,
        body: Option<Value>,
        cookie: Option<&str>,
    ) -> Request<Body> {
        let mut builder = Request::builder()
            .method(method)
            .uri(uri)
            .header("x-requested-with", "mm");
        if let Some(cookie) = cookie {
            builder = builder.header(COOKIE, cookie);
        }
        match body {
            Some(value) => builder
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(value.to_string()))
                .expect("request"),
            None => builder.body(Body::empty()).expect("request"),
        }
    }

    fn avatar_request(uri: &str, content_type: &str, body: Vec<u8>, cookie: &str) -> Request<Body> {
        let len = body.len().to_string();
        Request::builder()
            .method(Method::POST)
            .uri(uri)
            .header("x-requested-with", "mm")
            .header(COOKIE, cookie)
            .header(CONTENT_TYPE, content_type)
            .header("content-length", len)
            .body(Body::from(body))
            .expect("request")
    }

    async fn send(app: &Router, request: Request<Body>) -> (StatusCode, HeaderMap, Vec<u8>) {
        let response = app.clone().oneshot(request).await.expect("response");
        let status = response.status();
        let headers = response.headers().clone();
        let body = to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body");
        (status, headers, body.to_vec())
    }

    fn parse(bytes: &[u8]) -> Value {
        serde_json::from_slice(bytes).unwrap_or(Value::Null)
    }

    fn session_cookie(headers: &HeaderMap) -> String {
        headers
            .get_all(SET_COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .find_map(|value| {
                value
                    .split(';')
                    .next()
                    .filter(|pair| pair.starts_with("mm_session="))
            })
            .map(str::to_string)
            .expect("session cookie")
    }

    async fn login(server: &TestServer, email: &str) -> String {
        let body = json!({ "email": email, "password": PASSWORD });
        let (status, headers, _) = send(
            &server.app,
            json_request(Method::POST, "/api/v1/auth/login", Some(body), None),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        session_cookie(&headers)
    }

    async fn register(server: &TestServer, email: &str) -> (String, String) {
        // Первый аккаунт — bootstrap по MM_INVITE, дальше режим `open` без кода.
        let users: i64 = sqlx::query_scalar("SELECT count(*) FROM users")
            .fetch_one(&server.pool)
            .await
            .expect("user count");
        let body = json!({
            "email": email,
            "password": PASSWORD,
            "display_name": "Test",
            "code": if users == 0 { Some(INVITE) } else { None },
        });
        let (status, _, bytes) = send(
            &server.app,
            json_request(Method::POST, "/api/v1/auth/register", Some(body), None),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let id = parse(&bytes)["user"]["id"]
            .as_str()
            .expect("user id")
            .to_string();
        let cookie = login(server, email).await;
        (cookie, id)
    }

    async fn set_username(app: &Router, cookie: &str, username: &str) -> (StatusCode, Value) {
        let body = json!({ "username": username });
        let (status, _, bytes) = send(
            app,
            json_request(Method::PATCH, "/api/v1/me", Some(body), Some(cookie)),
        )
        .await;
        (status, parse(&bytes))
    }

    #[tokio::test]
    async fn username_conflict_is_409() {
        let server = setup().await;
        let (cookie_a, id_a) = register(&server, "a@example.com").await;
        let (cookie_b, _) = register(&server, "b@example.com").await;

        let (status, body) = set_username(&server.app, &cookie_a, "Alice").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["user"]["username"].as_str(), Some("alice"));
        assert_eq!(body["user"]["id"].as_str(), Some(id_a.as_str()));
        assert!(body["user"].get("pass_hash").is_none());

        let (status, body) = set_username(&server.app, &cookie_b, "alice").await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(body["error"]["code"].as_str(), Some("username_taken"));

        let (status, body) = set_username(&server.app, &cookie_b, "ab").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["error"]["code"].as_str(), Some("validation_failed"));

        let (status, body) = set_username(&server.app, &cookie_b, "bad name").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["error"]["code"].as_str(), Some("validation_failed"));
    }

    #[tokio::test]
    async fn search_finds_username_without_email() {
        let server = setup().await;
        let (cookie_a, id_a) = register(&server, "alice@example.com").await;
        let (cookie_b, _) = register(&server, "bob@example.com").await;
        let (status, _) = set_username(&server.app, &cookie_a, "alice").await;
        assert_eq!(status, StatusCode::OK);

        let (status, _, bytes) = send(
            &server.app,
            json_request(
                Method::GET,
                "/api/v1/users/search?q=@ali",
                None,
                Some(&cookie_b),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let body = parse(&bytes);
        let items = body["items"].as_array().expect("items");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["id"].as_str(), Some(id_a.as_str()));
        assert_eq!(items[0]["username"].as_str(), Some("alice"));
        assert!(items[0].get("email").is_none());
        assert_eq!(items[0]["online"], false);
        assert!(items[0]["avatar_url"].is_null());

        // Без `@` и в другом регистре.
        let (status, _, bytes) = send(
            &server.app,
            json_request(
                Method::GET,
                "/api/v1/users/search?q=ALI",
                None,
                Some(&cookie_b),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(parse(&bytes)["items"].as_array().map(Vec::len), Some(1));

        // Минимум два символа.
        let (status, _, bytes) = send(
            &server.app,
            json_request(
                Method::GET,
                "/api/v1/users/search?q=a",
                None,
                Some(&cookie_b),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(
            parse(&bytes)["error"]["code"].as_str(),
            Some("validation_failed")
        );
    }

    #[tokio::test]
    async fn contact_code_created_resolved_and_expired() {
        let server = setup().await;
        let (cookie, id) = register(&server, "code@example.com").await;

        let (status, _, bytes) = send(
            &server.app,
            json_request(Method::POST, "/api/v1/contact-codes", None, Some(&cookie)),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let body = parse(&bytes);
        let code = body["code"].as_str().expect("code").to_string();
        assert_eq!(code.len(), 6);
        assert!(code.bytes().all(|byte| CROCKFORD.contains(&byte)));
        let expires_at = body["expires_at"].as_i64().expect("expires_at");
        assert!(expires_at > now_ms());
        assert!(expires_at <= now_ms() + CONTACT_CODE_TTL_MS);

        let uri = format!("/api/v1/contact-codes/{code}/resolve");
        let (status, _, bytes) = send(
            &server.app,
            json_request(Method::POST, &uri, None, Some(&cookie)),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let body = parse(&bytes);
        assert_eq!(body["id"].as_str(), Some(id.as_str()));
        assert!(body.get("email").is_none());

        sqlx::query("UPDATE contact_codes SET expires_at = created_at + 1 WHERE code = ?")
            .bind(&code)
            .execute(&server.pool)
            .await
            .expect("expire code");

        let (status, _, bytes) = send(
            &server.app,
            json_request(Method::POST, &uri, None, Some(&cookie)),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(parse(&bytes)["error"]["code"].as_str(), Some("not_found"));

        let (status, _, bytes) = send(
            &server.app,
            json_request(
                Method::POST,
                "/api/v1/contact-codes/ZZZZZZ/resolve",
                None,
                Some(&cookie),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(parse(&bytes)["error"]["code"].as_str(), Some("not_found"));
    }

    #[tokio::test]
    async fn avatar_upload_serve_and_replace() {
        let server = setup().await;
        let (cookie, id) = register(&server, "avatar@example.com").await;
        let avatars = server.dir.path().join("avatars");

        let (status, _, bytes) = send(
            &server.app,
            avatar_request("/api/v1/me/avatar", "image/png", PNG.to_vec(), &cookie),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::OK,
            "{}",
            String::from_utf8_lossy(&bytes)
        );
        let body = parse(&bytes);
        let expected = format!("/api/v1/users/{id}/avatar");
        assert_eq!(body["avatar_url"].as_str(), Some(expected.as_str()));
        assert!(avatars.join(format!("{id}.png")).exists());

        let uri = format!("/api/v1/users/{id}/avatar");
        let (status, headers, bytes) =
            send(&server.app, json_request(Method::GET, &uri, None, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            headers
                .get(CONTENT_TYPE)
                .and_then(|value| value.to_str().ok()),
            Some("image/png")
        );
        assert_eq!(
            headers
                .get(CACHE_CONTROL)
                .and_then(|value| value.to_str().ok()),
            Some("public, max-age=3600")
        );
        let etag = headers
            .get(ETAG)
            .and_then(|value| value.to_str().ok())
            .expect("etag")
            .to_string();
        assert_eq!(bytes, PNG);

        let conditional = Request::builder()
            .method(Method::GET)
            .uri(&uri)
            .header(IF_NONE_MATCH, etag)
            .body(Body::empty())
            .expect("request");
        let (status, _, _) = send(&server.app, conditional).await;
        assert_eq!(status, StatusCode::NOT_MODIFIED);

        // Новый файл заменяет старый: прежний png удалён.
        let (status, _, _) = send(
            &server.app,
            avatar_request("/api/v1/me/avatar", "image/jpeg", JPEG.to_vec(), &cookie),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(!avatars.join(format!("{id}.png")).exists());
        assert!(avatars.join(format!("{id}.jpeg")).exists());

        let (status, headers, bytes) =
            send(&server.app, json_request(Method::GET, &uri, None, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            headers
                .get(CONTENT_TYPE)
                .and_then(|value| value.to_str().ok()),
            Some("image/jpeg")
        );
        assert_eq!(bytes, JPEG);
    }

    #[tokio::test]
    async fn avatar_rejects_non_image() {
        let server = setup().await;
        let (cookie, _) = register(&server, "bad@example.com").await;

        let (status, _, bytes) = send(
            &server.app,
            avatar_request(
                "/api/v1/me/avatar",
                "image/png",
                b"definitely not a png".to_vec(),
                &cookie,
            ),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(
            parse(&bytes)["error"]["code"].as_str(),
            Some("validation_failed")
        );

        let (status, _, _) = send(
            &server.app,
            avatar_request("/api/v1/me/avatar", "image/gif", PNG.to_vec(), &cookie),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        // Заголовок врёт: png-байты под image/jpeg.
        let (status, _, _) = send(
            &server.app,
            avatar_request("/api/v1/me/avatar", "image/jpeg", PNG.to_vec(), &cookie),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        let (status, _, _) = send(
            &server.app,
            json_request(Method::GET, "/api/v1/users/nobody/avatar", None, None),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn avatar_rejects_oversized_body() {
        let server = setup().await;
        let (cookie, _) = register(&server, "big@example.com").await;

        let mut big = PNG.to_vec();
        big.resize(3 * 1024 * 1024, 0);
        let (status, _, _) = send(
            &server.app,
            avatar_request("/api/v1/me/avatar", "image/png", big, &cookie),
        )
        .await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    }

    #[test]
    fn avatar_guard_checks_type_and_size() {
        assert!(matches!(check_avatar("image/png", PNG), Ok("png")));
        assert!(matches!(
            check_avatar("image/jpeg; charset=binary", JPEG),
            Ok("jpeg")
        ));
        assert!(matches!(
            check_avatar("image/png", JPEG),
            Err(AvatarError::Invalid)
        ));
        assert!(matches!(
            check_avatar("text/plain", PNG),
            Err(AvatarError::Invalid)
        ));
        assert!(matches!(
            check_avatar("image/png", b""),
            Err(AvatarError::Invalid)
        ));

        let mut big = PNG.to_vec();
        big.resize(AVATAR_MAX_BYTES + 1, 0);
        assert!(matches!(
            check_avatar("image/png", &big),
            Err(AvatarError::TooLarge)
        ));
    }
}
