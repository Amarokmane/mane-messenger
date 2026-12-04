//! Конфиденциальность и персональные исключения (M28).
//!
//! По умолчанию всё разрешено: пока пользователь не изменил настройки, все
//! правила равны `all`, а исключений нет. Контакт — пользователь, с которым
//! уже существует direct-беседа; это единственная связь, известная серверу
//! без отдельной адресной книги.

use std::collections::HashMap;

use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{delete, get},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, SqlitePool};

use crate::{
    auth::AuthUser,
    chat::db_error,
    error::{AppError, RequestId},
    http::{ApiJson, AppState},
};

/// Имена правил. Порядок совпадает с полями JSON и документацией.
pub const RULE_MESSAGES: &str = "messages";
pub const RULE_GROUPS: &str = "groups";
pub const RULE_PRESENCE: &str = "presence";
pub const RULE_INVITES: &str = "invites";
pub const RULE_FORWARD: &str = "forward";
pub const RULES: [&str; 5] = [
    RULE_MESSAGES,
    RULE_GROUPS,
    RULE_PRESENCE,
    RULE_INVITES,
    RULE_FORWARD,
];

/// Допустимые значения правила.
pub const RULE_VALUES: [&str; 3] = ["all", "contacts", "nobody"];
/// Значение по умолчанию — ограничений нет.
const DEFAULT_RULE: &str = "all";

/// Правила пользователя. Отсутствующие в БД поля читаются как `all`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Rules {
    #[serde(default = "default_rule")]
    pub messages: String,
    #[serde(default = "default_rule")]
    pub groups: String,
    #[serde(default = "default_rule")]
    pub presence: String,
    #[serde(default = "default_rule")]
    pub invites: String,
    #[serde(default = "default_rule")]
    pub forward: String,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            messages: default_rule(),
            groups: default_rule(),
            presence: default_rule(),
            invites: default_rule(),
            forward: default_rule(),
        }
    }
}

impl Rules {
    fn get(&self, rule: &str) -> &str {
        match rule {
            RULE_MESSAGES => &self.messages,
            RULE_GROUPS => &self.groups,
            RULE_PRESENCE => &self.presence,
            RULE_INVITES => &self.invites,
            RULE_FORWARD => &self.forward,
            _ => DEFAULT_RULE,
        }
    }
}

fn default_rule() -> String {
    DEFAULT_RULE.to_string()
}

/// `true` — известное имя правила.
pub fn valid_rule(rule: &str) -> bool {
    RULES.contains(&rule)
}

/// `true` — допустимое значение правила.
pub fn valid_rule_value(value: &str) -> bool {
    RULE_VALUES.contains(&value)
}

/// Загружает правила пользователя; нет строки — значения по умолчанию.
async fn load_rules(
    pool: &SqlitePool,
    user_id: &str,
    request_id: &RequestId,
) -> Result<Rules, AppError> {
    let stored: Option<String> =
        sqlx::query_scalar("SELECT rules FROM user_privacy WHERE user_id = ?")
            .bind(user_id)
            .fetch_optional(pool)
            .await
            .map_err(|err| db_error(err, request_id, "privacy rules load"))?;
    Ok(stored
        .and_then(|raw| serde_json::from_str::<Rules>(&raw).ok())
        .unwrap_or_default())
}

/// Персональное исключение для пары (владелец, субъект, правило):
/// `Some(true)` — `allow`, `Some(false)` — `deny`, `None` — не задано.
async fn load_exception(
    pool: &SqlitePool,
    owner_id: &str,
    subject_id: &str,
    rule: &str,
    request_id: &RequestId,
) -> Result<Option<bool>, AppError> {
    let effect: Option<String> = sqlx::query_scalar(
        "SELECT effect FROM privacy_exceptions \
         WHERE user_id = ? AND subject_id = ? AND rule = ?",
    )
    .bind(owner_id)
    .bind(subject_id)
    .bind(rule)
    .fetch_optional(pool)
    .await
    .map_err(|err| db_error(err, request_id, "privacy exception load"))?;
    Ok(effect.map(|value| value == "allow"))
}

/// «Контакт» — есть общая direct-беседа. Себя контактом считать не нужно:
/// проверка владельца и субъекта обрабатывается отдельно.
pub async fn is_contact(
    pool: &SqlitePool,
    a: &str,
    b: &str,
    request_id: &RequestId,
) -> Result<bool, AppError> {
    let found: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM conversations c \
         WHERE c.kind = 'direct' \
           AND EXISTS (SELECT 1 FROM conversation_members ma \
                       WHERE ma.conversation_id = c.id AND ma.user_id = ?) \
           AND EXISTS (SELECT 1 FROM conversation_members mb \
                       WHERE mb.conversation_id = c.id AND mb.user_id = ?) \
         LIMIT 1",
    )
    .bind(a)
    .bind(b)
    .fetch_optional(pool)
    .await
    .map_err(|err| db_error(err, request_id, "privacy contact lookup"))?;
    Ok(found.is_some())
}

/// Разрешает ли `owner_id` действие `rule` для `subject_id`.
///
/// Себе разрешено всё. Исключение перекрывает правило; иначе `all` —
/// разрешено, `nobody` — запрещено, `contacts` — только при общей
/// direct-беседе.
pub async fn is_allowed(
    pool: &SqlitePool,
    owner_id: &str,
    subject_id: &str,
    rule: &str,
    request_id: &RequestId,
) -> Result<bool, AppError> {
    if owner_id == subject_id {
        return Ok(true);
    }
    if let Some(effect) = load_exception(pool, owner_id, subject_id, rule, request_id).await? {
        return Ok(effect);
    }
    let rules = load_rules(pool, owner_id, request_id).await?;
    match rules.get(rule) {
        "nobody" => Ok(false),
        "contacts" => is_contact(pool, owner_id, subject_id, request_id).await,
        _ => Ok(true),
    }
}

/// Виден ли `subject_id` в присутствии `owner_id` (`online`/`last_seen`).
pub async fn presence_visible(
    pool: &SqlitePool,
    owner_id: &str,
    viewer_id: &str,
    request_id: &RequestId,
) -> Result<bool, AppError> {
    is_allowed(pool, owner_id, viewer_id, RULE_PRESENCE, request_id).await
}

/// Можно ли `viewer_id` пересылать сообщение автора `author_id`.
pub async fn can_forward(
    pool: &SqlitePool,
    author_id: &str,
    viewer_id: &str,
    request_id: &RequestId,
) -> Result<bool, AppError> {
    is_allowed(pool, author_id, viewer_id, RULE_FORWARD, request_id).await
}

/// Маршруты раздела «Конфиденциальность».
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/me/privacy", get(get_privacy).patch(patch_privacy))
        .route(
            "/api/v1/me/privacy/exceptions/{subject_id}",
            axum::routing::put(put_exception),
        )
        .route(
            "/api/v1/me/privacy/exceptions/{subject_id}/{rule}",
            delete(delete_exception),
        )
}

#[derive(Serialize)]
struct ExceptionsResponse {
    subject_id: String,
    display_name: String,
    username: Option<String>,
    rule: String,
    effect: String,
}

#[derive(FromRow)]
struct ExceptionRow {
    subject_id: String,
    display_name: String,
    username: Option<String>,
    rule: String,
    effect: String,
}

impl From<ExceptionRow> for ExceptionsResponse {
    fn from(row: ExceptionRow) -> Self {
        Self {
            subject_id: row.subject_id,
            display_name: row.display_name,
            username: row.username,
            rule: row.rule,
            effect: row.effect,
        }
    }
}

async fn exceptions_for(
    pool: &SqlitePool,
    user_id: &str,
    request_id: &RequestId,
) -> Result<Vec<ExceptionsResponse>, AppError> {
    let rows: Vec<ExceptionRow> = sqlx::query_as(
        "SELECT e.subject_id AS subject_id, u.display_name AS display_name, \
         u.username AS username, e.rule AS rule, e.effect AS effect \
         FROM privacy_exceptions e JOIN users u ON u.id = e.subject_id \
         WHERE e.user_id = ? \
         ORDER BY u.display_name COLLATE NOCASE, u.username, e.rule",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
    .map_err(|err| db_error(err, request_id, "privacy exceptions list"))?;
    Ok(rows.into_iter().map(ExceptionsResponse::from).collect())
}

/// `GET /api/v1/me/privacy` — правила и исключения текущего пользователя.
async fn get_privacy(
    State(state): State<AppState>,
    auth: AuthUser,
) -> Result<Json<serde_json::Value>, AppError> {
    let request_id = &auth.request_id;
    let rules = load_rules(&state.pool, &auth.user.id, request_id).await?;
    let exceptions = exceptions_for(&state.pool, &auth.user.id, request_id).await?;
    Ok(Json(json!({ "rules": rules, "exceptions": exceptions })))
}

#[derive(Default, Deserialize)]
struct PatchRules {
    #[serde(default)]
    messages: Option<String>,
    #[serde(default)]
    groups: Option<String>,
    #[serde(default)]
    presence: Option<String>,
    #[serde(default)]
    invites: Option<String>,
    #[serde(default)]
    forward: Option<String>,
}

#[derive(Deserialize)]
struct PatchPrivacyRequest {
    rules: PatchRules,
}

/// `PATCH /api/v1/me/privacy` — частичное обновление правил.
async fn patch_privacy(
    State(state): State<AppState>,
    auth: AuthUser,
    ApiJson(request): ApiJson<PatchPrivacyRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let request_id = &auth.request_id;
    let values = [
        (RULE_MESSAGES, request.rules.messages),
        (RULE_GROUPS, request.rules.groups),
        (RULE_PRESENCE, request.rules.presence),
        (RULE_INVITES, request.rules.invites),
        (RULE_FORWARD, request.rules.forward),
    ];
    if values.iter().all(|(_, value)| value.is_none()) {
        return Err(AppError::validation_failed(request_id.clone()));
    }
    if values
        .iter()
        .filter_map(|(_, value)| value.as_deref())
        .any(|value| !valid_rule_value(value))
    {
        return Err(AppError::validation_failed(request_id.clone()));
    }

    let mut rules = load_rules(&state.pool, &auth.user.id, request_id).await?;
    for (rule, value) in values {
        let Some(value) = value else { continue };
        match rule {
            RULE_MESSAGES => rules.messages = value,
            RULE_GROUPS => rules.groups = value,
            RULE_PRESENCE => rules.presence = value,
            RULE_INVITES => rules.invites = value,
            RULE_FORWARD => rules.forward = value,
            _ => {}
        }
    }

    let raw = serde_json::to_string(&rules).map_err(|_| AppError::internal(request_id.clone()))?;
    sqlx::query(
        "INSERT INTO user_privacy (user_id, rules, updated_at) VALUES (?, ?, ?) \
         ON CONFLICT(user_id) DO UPDATE SET rules = excluded.rules, \
                                            updated_at = excluded.updated_at",
    )
    .bind(&auth.user.id)
    .bind(raw)
    .bind(now_ms())
    .execute(&state.pool)
    .await
    .map_err(|err| db_error(err, request_id, "privacy rules save"))?;

    Ok(Json(json!({ "rules": rules })))
}

#[derive(Deserialize)]
struct ExceptionRequest {
    rule: String,
    effect: String,
}

/// `PUT /api/v1/me/privacy/exceptions/{subject_id}` — upsert исключения.
async fn put_exception(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(subject_id): Path<String>,
    ApiJson(request): ApiJson<ExceptionRequest>,
) -> Result<Response, AppError> {
    let request_id = &auth.request_id;
    let subject_id = subject_id.trim().to_string();
    if subject_id.is_empty() || subject_id == auth.user.id {
        return Err(AppError::validation_failed(request_id.clone()));
    }
    if !valid_rule(&request.rule) || !matches!(request.effect.as_str(), "allow" | "deny") {
        return Err(AppError::validation_failed(request_id.clone()));
    }

    let subject: Option<(String, Option<String>)> =
        sqlx::query_as("SELECT display_name, username FROM users WHERE id = ?")
            .bind(&subject_id)
            .fetch_optional(&state.pool)
            .await
            .map_err(|err| db_error(err, request_id, "privacy exception subject"))?;
    let Some((display_name, username)) = subject else {
        return Err(AppError::not_found(request_id.clone()));
    };

    sqlx::query(
        "INSERT INTO privacy_exceptions (user_id, subject_id, rule, effect) VALUES (?, ?, ?, ?) \
         ON CONFLICT(user_id, subject_id, rule) DO UPDATE SET effect = excluded.effect",
    )
    .bind(&auth.user.id)
    .bind(&subject_id)
    .bind(&request.rule)
    .bind(&request.effect)
    .execute(&state.pool)
    .await
    .map_err(|err| db_error(err, request_id, "privacy exception upsert"))?;

    Ok(Json(json!({
        "exception": {
            "subject_id": subject_id,
            "display_name": display_name,
            "username": username,
            "rule": request.rule,
            "effect": request.effect,
        }
    }))
    .into_response())
}

/// `DELETE /api/v1/me/privacy/exceptions/{subject_id}/{rule}` — 204,
/// идемпотентно; удаляет только собственное исключение.
async fn delete_exception(
    State(state): State<AppState>,
    auth: AuthUser,
    Path((subject_id, rule)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    let request_id = &auth.request_id;
    if !valid_rule(&rule) {
        return Err(AppError::validation_failed(request_id.clone()));
    }
    sqlx::query("DELETE FROM privacy_exceptions WHERE user_id = ? AND subject_id = ? AND rule = ?")
        .bind(&auth.user.id)
        .bind(subject_id.trim())
        .bind(&rule)
        .execute(&state.pool)
        .await
        .map_err(|err| db_error(err, request_id, "privacy exception delete"))?;
    Ok(StatusCode::NO_CONTENT)
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

/// Кэш «можно ли пересылать сообщения автора этому зрителю» для пачки
/// сообщений: одна проверка на уникального автора вместо запроса на строку.
pub(crate) struct ForwardCache {
    viewer_id: String,
    allowed: HashMap<String, bool>,
}

impl ForwardCache {
    pub(crate) fn new(viewer_id: &str) -> Self {
        Self {
            viewer_id: viewer_id.to_string(),
            allowed: HashMap::new(),
        }
    }

    pub(crate) async fn check(
        &mut self,
        pool: &SqlitePool,
        author_id: &str,
        request_id: &RequestId,
    ) -> Result<bool, AppError> {
        if let Some(value) = self.allowed.get(author_id) {
            return Ok(*value);
        }
        let value = can_forward(pool, author_id, &self.viewer_id, request_id).await?;
        self.allowed.insert(author_id.to_string(), value);
        Ok(value)
    }
}
