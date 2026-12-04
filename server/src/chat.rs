//! Беседы, сообщения и чтение.
//!
//! Все значения — из Docs/CONTRACT.md §5, §6, §8, §14 и Docs/SPEC-PROTOCOL.md
//! §5.11–§5.15. Запись сообщений идёт только через HTTP: WS — односторонний
//! канал событий.

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{delete, get, post},
    Json, Router,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use rand::{thread_rng, RngCore};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{FromRow, SqliteConnection, SqlitePool};
use std::{
    collections::{HashMap, HashSet},
    sync::{Mutex, OnceLock},
};
use ulid::{Generator, Ulid};

use crate::{
    audit,
    auth::AuthUser,
    error::{AppError, RequestId},
    files::{Attachment, AttachmentData, Storage},
    http::{ApiJson, AppState},
    push,
};

const MAX_TEXT_BODY: usize = 4096;
const MAX_REQUEST_BODY: usize = 64 * 1024;
const MAX_KIND_LEN: usize = 16;
const DEFAULT_LIMIT: i64 = 50;
const MAX_LIMIT: i64 = 100;
const MAX_EMAIL: usize = 254;
const ULID_LEN: usize = 26;

/// Маршруты чата: беседы, сообщения, чтение.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/conversations",
            get(list_conversations).post(create_conversation),
        )
        .route(
            "/api/v1/conversations/{id}/messages",
            get(list_messages).post(send_message),
        )
        .route("/api/v1/conversations/{id}", delete(hide_conversation))
        .route("/api/v1/conversations/{id}/read", post(mark_read))
        .route("/api/v1/messages/{id}", delete(delete_message))
}

/// Собеседник в публичной форме: без email, роли, флагов и дат регистрации.
#[derive(Debug, Serialize)]
pub struct Peer {
    pub id: String,
    pub display_name: String,
    pub username: Option<String>,
    pub avatar_url: Option<String>,
    pub online: bool,
    pub last_seen: Option<i64>,
}

/// Снимок сообщения, на которое отвечают (Docs/CONTRACT.md §5).
#[derive(Debug, Clone, Serialize)]
pub struct ReplyRef {
    pub id: String,
    pub sender_id: String,
    pub sender_name: String,
    pub kind: String,
    pub excerpt: String,
    pub has_attachment: bool,
    pub deleted: bool,
}

/// Автор пересланного сообщения в форме `user_public` (Docs/CONTRACT.md §6).
#[derive(Debug, Clone, Serialize)]
pub struct UserPublic {
    pub id: String,
    pub display_name: String,
    pub username: Option<String>,
    pub avatar_url: Option<String>,
    pub online: bool,
    pub last_seen: Option<i64>,
}

/// Сообщение в форме контракта §6.
///
/// `body` — `None` для удалённого «у всех» сообщения: текст остаётся в БД,
/// но клиенту не отдаётся.
#[derive(Debug, Clone, Serialize)]
pub struct Message {
    pub id: String,
    pub conversation_id: String,
    pub sender_id: String,
    pub kind: String,
    pub body: Option<String>,
    pub padding: Option<String>,
    pub client_id: String,
    pub status: &'static str,
    pub sent_at: i64,
    pub delivered_at: Option<i64>,
    pub read_at: Option<i64>,
    pub failed_at: Option<i64>,
    pub fail_reason: Option<String>,
    pub deleted: bool,
    pub attachment: Option<Attachment>,
    pub attachments: Vec<Attachment>,
    pub reply_to: Option<ReplyRef>,
    pub forwarded_from: Option<UserPublic>,
    pub forward_batch_id: Option<String>,
}

#[derive(Debug, FromRow)]
struct MessageRow {
    id: String,
    conversation_id: String,
    sender_id: String,
    kind: String,
    body: Vec<u8>,
    padding: Option<Vec<u8>>,
    client_id: String,
    sent_at: i64,
    delivered_at: Option<i64>,
    read_at: Option<i64>,
    failed_at: Option<i64>,
    fail_reason: Option<String>,
    deleted_at: Option<i64>,
    reply_to_id: Option<String>,
    forwarded_from: Option<String>,
    forward_batch_id: Option<String>,
}

impl Message {
    fn from_row(
        row: MessageRow,
        attachments: Vec<Attachment>,
        reply_to: Option<ReplyRef>,
        forwarded_from: Option<UserPublic>,
    ) -> Self {
        let status = if row.failed_at.is_some() {
            "failed"
        } else if row.read_at.is_some() {
            "read"
        } else if row.delivered_at.is_some() {
            "delivered"
        } else {
            "sent"
        };
        let deleted = row.deleted_at.is_some();
        let body = if deleted {
            None
        } else {
            Some(String::from_utf8_lossy(&row.body).into_owned())
        };
        let attachment = attachments.first().cloned();
        let padding = row.padding.as_deref().map(|bytes| STANDARD.encode(bytes));
        Self {
            id: row.id,
            conversation_id: row.conversation_id,
            sender_id: row.sender_id,
            kind: row.kind,
            body,
            padding,
            client_id: row.client_id,
            status,
            sent_at: row.sent_at,
            delivered_at: row.delivered_at,
            read_at: row.read_at,
            failed_at: row.failed_at,
            fail_reason: row.fail_reason,
            deleted,
            attachment,
            attachments,
            reply_to,
            forwarded_from,
            forward_batch_id: row.forward_batch_id,
        }
    }
}

/// Паддинг тела до кратности бакету: случайные байты длиной
/// `bucket - (body_len % bucket)`. Сумма `len(body) + len(padding)` всегда
/// кратна бакету и не меньше одного бакета. `0` отключает паддинг.
fn message_padding(bucket: usize, body_len: usize) -> Option<Vec<u8>> {
    if bucket == 0 {
        return None;
    }
    let len = bucket - body_len % bucket;
    let mut padding = vec![0u8; len];
    thread_rng().fill_bytes(&mut padding);
    Some(padding)
}

#[derive(Debug, Serialize)]
pub(crate) struct Conversation {
    id: String,
    kind: String,
    peer: Peer,
    last_message: Option<Message>,
    unread: i64,
    updated_at: i64,
}

#[derive(Debug, FromRow)]
pub(crate) struct ConversationRow {
    id: String,
    kind: String,
    updated_at: i64,
    peer_id: String,
    peer_display_name: String,
    peer_username: Option<String>,
    peer_avatar_updated_at: Option<i64>,
    peer_last_seen: Option<i64>,
}

impl ConversationRow {
    fn into_conversation(
        self,
        last_message: Option<Message>,
        unread: i64,
        online: bool,
    ) -> Conversation {
        let avatar_url = self
            .peer_avatar_updated_at
            .map(|_| format!("/api/v1/users/{}/avatar", self.peer_id));
        Conversation {
            id: self.id,
            kind: self.kind,
            peer: Peer {
                id: self.peer_id,
                display_name: self.peer_display_name,
                username: self.peer_username,
                avatar_url,
                online,
                last_seen: self.peer_last_seen,
            },
            last_message,
            unread,
            updated_at: self.updated_at,
        }
    }
}

const CONVERSATION_SELECT: &str = "SELECT c.id AS id, c.kind AS kind, c.updated_at AS updated_at, \
     u.id AS peer_id, u.display_name AS peer_display_name, u.username AS peer_username, \
     u.avatar_updated_at AS peer_avatar_updated_at, u.last_seen AS peer_last_seen \
     FROM conversations c \
     JOIN conversation_members other ON other.conversation_id = c.id \
      AND other.user_id = (SELECT MIN(m.user_id) FROM conversation_members m \
                           WHERE m.conversation_id = c.id AND m.user_id <> ?) \
     JOIN users u ON u.id = other.user_id";

const MESSAGE_SELECT: &str = "SELECT messages.id AS id, \
     messages.conversation_id AS conversation_id, messages.sender_id AS sender_id, \
     messages.kind AS kind, messages.body AS body, messages.padding AS padding, \
     messages.client_id AS client_id, \
     messages.sent_at AS sent_at, messages.delivered_at AS delivered_at, \
     messages.read_at AS read_at, messages.failed_at AS failed_at, \
     messages.fail_reason AS fail_reason, messages.deleted_at AS deleted_at, \
     messages.reply_to_id AS reply_to_id, messages.forwarded_from AS forwarded_from, \
     messages.forward_batch_id AS forward_batch_id \
     FROM messages";

/// `GET /api/v1/conversations`
async fn list_conversations(
    State(state): State<AppState>,
    auth: AuthUser,
) -> Result<Json<Value>, AppError> {
    let items = conversations_for_user(
        &state.pool,
        &state.storage,
        &auth.user.id,
        &auth.request_id,
        |id| state.hub.is_online(id),
        true,
    )
    .await?;
    Ok(Json(json!({ "items": items })))
}

/// Все беседы пользователя с `peer`, `unread` и `last_message`.
///
/// Скрытые этим пользователем сообщения не попадают ни в `last_message`,
/// ни в `unread`. При `respect_hidden` скрытые через
/// `DELETE /api/v1/conversations/{id}` беседы не попадают в список; админ
/// вызывает с `false` и видит всё. Используется в `GET /api/v1/conversations`
/// и в админском `GET /api/v1/admin/users/{id}/conversations`.
pub(crate) async fn conversations_for_user(
    pool: &SqlitePool,
    storage: &Storage,
    user_id: &str,
    request_id: &RequestId,
    online: impl Fn(&str) -> bool + Send + Sync,
    respect_hidden: bool,
) -> Result<Vec<Conversation>, AppError> {
    let hidden_filter = if respect_hidden {
        " AND NOT EXISTS (SELECT 1 FROM conversation_hidden h \
          WHERE h.conversation_id = c.id AND h.user_id = ?)"
    } else {
        ""
    };
    let sql = format!(
        "{CONVERSATION_SELECT} \
         WHERE EXISTS (SELECT 1 FROM conversation_members me \
                       WHERE me.conversation_id = c.id AND me.user_id = ?){hidden_filter} \
         ORDER BY c.updated_at DESC, c.id DESC"
    );
    let mut query = sqlx::query_as::<_, ConversationRow>(&sql)
        .bind(user_id)
        .bind(user_id);
    if respect_hidden {
        query = query.bind(user_id);
    }
    let rows: Vec<ConversationRow> = query
        .fetch_all(pool)
        .await
        .map_err(|err| db_error(err, request_id, "list conversations"))?;

    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        let last_message =
            fetch_last_message(pool, storage, &row.id, user_id, request_id, &online).await?;
        let unread = unread_count(pool, &row.id, user_id, request_id).await?;
        let online = online(&row.peer_id);
        items.push(row.into_conversation(last_message, unread, online));
    }
    Ok(items)
}

#[derive(Debug, Deserialize)]
struct CreateConversationRequest {
    #[serde(default)]
    peer_id: Option<String>,
    #[serde(default)]
    peer_email: Option<String>,
}

/// `POST /api/v1/conversations`
async fn create_conversation(
    State(state): State<AppState>,
    auth: AuthUser,
    ApiJson(request): ApiJson<CreateConversationRequest>,
) -> Result<Response, AppError> {
    let request_id = &auth.request_id;
    let peer_id = request
        .peer_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let peer_email = request
        .peer_email
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());

    let peer = if let Some(peer_id) = peer_id {
        sqlx::query_scalar::<_, String>("SELECT id FROM users WHERE id = ?")
            .bind(peer_id)
            .fetch_optional(&state.pool)
            .await
            .map_err(|err| db_error(err, request_id, "conversation peer by id"))?
    } else if let Some(peer_email) = peer_email {
        let email = peer_email.to_lowercase();
        if !(3..=MAX_EMAIL).contains(&email.len()) {
            return Err(AppError::validation_failed(request_id.clone()));
        }
        sqlx::query_scalar::<_, String>("SELECT id FROM users WHERE email = ?")
            .bind(&email)
            .fetch_optional(&state.pool)
            .await
            .map_err(|err| db_error(err, request_id, "conversation peer by email"))?
    } else {
        return Err(AppError::validation_failed(request_id.clone()));
    };

    let Some(peer_id) = peer else {
        return Err(AppError::not_found(request_id.clone()));
    };
    if peer_id == auth.user.id {
        return Err(AppError::validation_failed(request_id.clone()));
    }

    let now = now_ms();

    let mut tx = state
        .pool
        .begin()
        .await
        .map_err(|err| db_error(err, request_id, "conversation begin"))?;

    let (conversation_id, created) =
        ensure_direct_conversation(&mut tx, &auth.user.id, &peer_id, now, request_id).await?;

    tx.commit()
        .await
        .map_err(|err| db_error(err, request_id, "conversation commit"))?;

    let row: Option<ConversationRow> = sqlx::query_as(&format!(
        "{CONVERSATION_SELECT} WHERE c.id = ? AND EXISTS (SELECT 1 FROM conversation_members me \
         WHERE me.conversation_id = c.id AND me.user_id = ?)"
    ))
    .bind(&auth.user.id)
    .bind(&conversation_id)
    .bind(&auth.user.id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|err| db_error(err, request_id, "conversation load"))?;

    let Some(row) = row else {
        return Err(AppError::internal(request_id.clone()));
    };
    let last_message = fetch_last_message(
        &state.pool,
        &state.storage,
        &row.id,
        &auth.user.id,
        request_id,
        &|id: &str| state.hub.is_online(id),
    )
    .await?;
    let unread = unread_count(&state.pool, &row.id, &auth.user.id, request_id).await?;
    let online = state.hub.is_online(&row.peer_id);
    let conversation = row.into_conversation(last_message, unread, online);

    let status = if created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((status, Json(json!({ "conversation": conversation }))).into_response())
}

#[derive(Debug, Deserialize)]
struct MessagesQuery {
    #[serde(default)]
    before: Option<String>,
    #[serde(default)]
    after: Option<String>,
    #[serde(default)]
    limit: Option<String>,
}

/// `GET /api/v1/conversations/{id}/messages`
async fn list_messages(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(conversation_id): Path<String>,
    Query(query): Query<MessagesQuery>,
) -> Result<Json<Value>, AppError> {
    let request_id = &auth.request_id;
    let limit = match query.limit.as_deref() {
        None => DEFAULT_LIMIT,
        Some(raw) => {
            let parsed = raw
                .parse::<i64>()
                .map_err(|_| AppError::limit_out_of_range(request_id.clone()))?;
            if !(1..=MAX_LIMIT).contains(&parsed) {
                return Err(AppError::limit_out_of_range(request_id.clone()));
            }
            parsed
        }
    };

    if query.before.is_some() && query.after.is_some() {
        return Err(AppError::invalid_cursor(request_id.clone()));
    }
    let before = query
        .before
        .as_deref()
        .map(|raw| parse_cursor(raw, request_id))
        .transpose()?;
    let after = query
        .after
        .as_deref()
        .map(|raw| parse_cursor(raw, request_id))
        .transpose()?;

    ensure_member(&state.pool, &conversation_id, &auth.user.id, request_id).await?;

    let fetch = limit + 1;
    let mut rows: Vec<MessageRow> = match (before.as_deref(), after.as_deref()) {
        (Some(cursor), None) => sqlx::query_as(&format!(
            "{MESSAGE_SELECT} WHERE messages.conversation_id = ? AND messages.id < ? \
             AND NOT EXISTS (SELECT 1 FROM message_hidden h \
                             WHERE h.message_id = messages.id AND h.user_id = ?) \
             ORDER BY messages.id DESC LIMIT ?"
        ))
        .bind(&conversation_id)
        .bind(cursor)
        .bind(&auth.user.id)
        .bind(fetch)
        .fetch_all(&state.pool)
        .await
        .map_err(|err| db_error(err, request_id, "messages before"))?,
        (None, Some(cursor)) => sqlx::query_as(&format!(
            "{MESSAGE_SELECT} WHERE messages.conversation_id = ? AND messages.id > ? \
             AND NOT EXISTS (SELECT 1 FROM message_hidden h \
                             WHERE h.message_id = messages.id AND h.user_id = ?) \
             ORDER BY messages.id ASC LIMIT ?"
        ))
        .bind(&conversation_id)
        .bind(cursor)
        .bind(&auth.user.id)
        .bind(fetch)
        .fetch_all(&state.pool)
        .await
        .map_err(|err| db_error(err, request_id, "messages after"))?,
        _ => sqlx::query_as(&format!(
            "{MESSAGE_SELECT} WHERE messages.conversation_id = ? \
             AND NOT EXISTS (SELECT 1 FROM message_hidden h \
                             WHERE h.message_id = messages.id AND h.user_id = ?) \
             ORDER BY messages.id DESC LIMIT ?"
        ))
        .bind(&conversation_id)
        .bind(&auth.user.id)
        .bind(fetch)
        .fetch_all(&state.pool)
        .await
        .map_err(|err| db_error(err, request_id, "messages latest"))?,
    };

    let has_more = rows.len() as i64 > limit;
    if has_more {
        rows.truncate(limit as usize);
    }
    if after.is_none() {
        rows.reverse();
    }

    let online = |id: &str| state.hub.is_online(id);
    let items = hydrate_messages(&state.pool, &state.storage, rows, request_id, &online).await?;
    Ok(Json(json!({ "items": items, "has_more": has_more })))
}

#[derive(Debug, Deserialize)]
struct SendMessageRequest {
    client_id: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    attachment_id: Option<String>,
    #[serde(default)]
    attachment_ids: Vec<String>,
    #[serde(default)]
    reply_to_id: Option<String>,
    #[serde(default)]
    forward_ids: Vec<String>,
}

const MAX_FORWARD: usize = 20;

const ATTACHMENT_LOOKUP_SELECT: &str = "SELECT a.id AS id, a.name AS name, a.mime AS mime, \
     a.size AS size, a.kind AS kind, a.width AS width, a.height AS height, \
     a.duration_ms AS duration_ms, a.blob_sha AS blob_sha, a.owner_id AS owner_id, \
     a.message_id AS message_id, b.sha256 AS blob_present, t.sha256 AS thumb_present \
     FROM attachments a \
     LEFT JOIN blobs b ON b.sha256 = a.blob_sha \
     LEFT JOIN thumbs t ON t.sha256 = a.blob_sha";

/// Вложение, выбранное для привязки к новому сообщению.
#[derive(Debug, FromRow)]
struct AttachmentLookup {
    id: String,
    name: String,
    mime: String,
    size: i64,
    kind: String,
    width: Option<i64>,
    height: Option<i64>,
    duration_ms: Option<i64>,
    blob_sha: String,
    owner_id: String,
    message_id: Option<String>,
    blob_present: Option<String>,
    thumb_present: Option<String>,
}

impl AttachmentLookup {
    async fn into_attachment(self, storage: &Storage) -> Attachment {
        let file_exists = storage.blob_exists(&self.blob_sha).await;
        Attachment::from_parts(
            AttachmentData {
                id: self.id,
                name: self.name,
                mime: self.mime,
                size: self.size,
                kind: self.kind,
                width: self.width,
                height: self.height,
                duration_ms: self.duration_ms,
                blob_sha: self.blob_sha,
            },
            self.blob_present.is_some(),
            self.thumb_present.is_some(),
            file_exists,
        )
    }
}

/// Вложения для набора сообщений одним запросом: `WHERE message_id IN (...)`.
async fn attachments_for(
    pool: &SqlitePool,
    storage: &Storage,
    message_ids: &[String],
    request_id: &RequestId,
) -> Result<HashMap<String, Vec<Attachment>>, AppError> {
    if message_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let placeholders = vec!["?"; message_ids.len()].join(", ");
    let sql = format!(
        "{ATTACHMENT_LOOKUP_SELECT} WHERE a.message_id IN ({placeholders}) \
         ORDER BY a.message_id, a.id"
    );
    let mut query = sqlx::query_as::<_, AttachmentLookup>(&sql);
    for id in message_ids {
        query = query.bind(id);
    }
    let rows: Vec<AttachmentLookup> = query
        .fetch_all(pool)
        .await
        .map_err(|err| db_error(err, request_id, "message attachments"))?;

    let mut by_message: HashMap<String, Vec<Attachment>> = HashMap::new();
    for row in rows {
        let Some(message_id) = row.message_id.clone() else {
            continue;
        };
        let attachment = row.into_attachment(storage).await;
        by_message.entry(message_id).or_default().push(attachment);
    }
    Ok(by_message)
}

#[derive(Debug, FromRow)]
struct ReplyLookup {
    id: String,
    sender_id: String,
    sender_name: String,
    kind: String,
    body: Vec<u8>,
    deleted_at: Option<i64>,
    has_attachment: bool,
}

#[derive(Debug, FromRow)]
struct UserPublicRow {
    id: String,
    display_name: String,
    username: Option<String>,
    avatar_updated_at: Option<i64>,
    last_seen: Option<i64>,
}

/// Строка-источник пересылки: тело, `kind` и первый автор.
#[derive(Debug, Clone, FromRow)]
struct ForwardSourceRow {
    id: String,
    sender_id: String,
    kind: String,
    body: Vec<u8>,
    forwarded_from: Option<String>,
}

/// Вложение источника, которое копируется на новое сообщение.
#[derive(Debug, FromRow)]
struct AttachmentCopyRow {
    message_id: String,
    owner_id: String,
    blob_sha: String,
    name: String,
    mime: String,
    size: i64,
    kind: String,
    width: Option<i64>,
    height: Option<i64>,
    duration_ms: Option<i64>,
}

/// Схлопывает пробелы и обрезает цитату ответа до 120 символов.
fn reply_excerpt(body: &[u8], deleted: bool) -> String {
    if deleted {
        return String::new();
    }
    let text = String::from_utf8_lossy(body);
    let mut collapsed = String::new();
    let mut pending_space = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !collapsed.is_empty() {
                pending_space = true;
            }
        } else {
            if pending_space {
                collapsed.push(' ');
                pending_space = false;
            }
            collapsed.push(ch);
        }
    }
    collapsed
        .chars()
        .take(120)
        .collect::<String>()
        .trim_end()
        .to_string()
}

fn unique_ids(ids: impl Iterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    ids.filter(|id| seen.insert(id.clone())).collect()
}

/// Снимки `reply_to` для набора сообщений одним запросом.
async fn reply_refs_for(
    pool: &SqlitePool,
    ids: &[String],
    request_id: &RequestId,
) -> Result<HashMap<String, ReplyRef>, AppError> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let placeholders = vec!["?"; ids.len()].join(", ");
    let sql = format!(
        "SELECT m.id AS id, m.sender_id AS sender_id, u.display_name AS sender_name, \
         m.kind AS kind, m.body AS body, m.deleted_at AS deleted_at, \
         EXISTS (SELECT 1 FROM attachments a WHERE a.message_id = m.id) AS has_attachment \
         FROM messages m JOIN users u ON u.id = m.sender_id WHERE m.id IN ({placeholders})"
    );
    let mut query = sqlx::query_as::<_, ReplyLookup>(&sql);
    for id in ids {
        query = query.bind(id);
    }
    let rows: Vec<ReplyLookup> = query
        .fetch_all(pool)
        .await
        .map_err(|err| db_error(err, request_id, "reply refs"))?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let deleted = row.deleted_at.is_some();
            let excerpt = reply_excerpt(&row.body, deleted);
            (
                row.id.clone(),
                ReplyRef {
                    id: row.id,
                    sender_id: row.sender_id,
                    sender_name: row.sender_name,
                    kind: row.kind,
                    excerpt,
                    has_attachment: row.has_attachment,
                    deleted,
                },
            )
        })
        .collect())
}

/// Авторы пересланных сообщений (`user_public`) одним запросом.
async fn users_public_for(
    pool: &SqlitePool,
    ids: &[String],
    request_id: &RequestId,
    online: &(dyn Fn(&str) -> bool + Send + Sync),
) -> Result<HashMap<String, UserPublic>, AppError> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let placeholders = vec!["?"; ids.len()].join(", ");
    let sql = format!(
        "SELECT id AS id, display_name AS display_name, username AS username, \
         avatar_updated_at AS avatar_updated_at, last_seen AS last_seen \
         FROM users WHERE id IN ({placeholders})"
    );
    let mut query = sqlx::query_as::<_, UserPublicRow>(&sql);
    for id in ids {
        query = query.bind(id);
    }
    let rows: Vec<UserPublicRow> = query
        .fetch_all(pool)
        .await
        .map_err(|err| db_error(err, request_id, "forwarded users"))?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let avatar_url = row
                .avatar_updated_at
                .map(|_| format!("/api/v1/users/{}/avatar", row.id));
            let is_online = online(&row.id);
            (
                row.id.clone(),
                UserPublic {
                    id: row.id,
                    display_name: row.display_name,
                    username: row.username,
                    avatar_url,
                    online: is_online,
                    last_seen: row.last_seen,
                },
            )
        })
        .collect())
}

/// Собирает сообщения со вложениями, `reply_to` и `forwarded_from` без N+1.
async fn hydrate_messages(
    pool: &SqlitePool,
    storage: &Storage,
    rows: Vec<MessageRow>,
    request_id: &RequestId,
    online: &(dyn Fn(&str) -> bool + Send + Sync),
) -> Result<Vec<Message>, AppError> {
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<String> = rows.iter().map(|row| row.id.clone()).collect();
    let mut attachments = attachments_for(pool, storage, &ids, request_id).await?;
    let reply_ids = unique_ids(rows.iter().filter_map(|row| row.reply_to_id.clone()));
    let forward_ids = unique_ids(rows.iter().filter_map(|row| row.forwarded_from.clone()));
    let reply_refs = reply_refs_for(pool, &reply_ids, request_id).await?;
    let users = users_public_for(pool, &forward_ids, request_id, online).await?;

    Ok(rows
        .into_iter()
        .map(|row| {
            let row_attachments = attachments.remove(&row.id).unwrap_or_default();
            let reply_to = row
                .reply_to_id
                .as_deref()
                .and_then(|id| reply_refs.get(id))
                .cloned();
            let forwarded_from = row
                .forwarded_from
                .as_deref()
                .and_then(|id| users.get(id))
                .cloned();
            Message::from_row(row, row_attachments, reply_to, forwarded_from)
        })
        .collect())
}

/// Собирает сообщение с полным набором вложений (для одной строки).
async fn message_from_row(
    pool: &SqlitePool,
    storage: &Storage,
    row: MessageRow,
    request_id: &RequestId,
    online: &(dyn Fn(&str) -> bool + Send + Sync),
) -> Result<Message, AppError> {
    let mut messages = hydrate_messages(pool, storage, vec![row], request_id, online).await?;
    Ok(messages.pop().expect("one message"))
}

/// `POST /api/v1/conversations/{id}/messages`
async fn send_message(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(conversation_id): Path<String>,
    ApiJson(request): ApiJson<SendMessageRequest>,
) -> Result<Response, AppError> {
    let request_id = &auth.request_id;

    if !is_ulid(&request.client_id) {
        return Err(AppError::validation_failed(request_id.clone()));
    }

    ensure_member(&state.pool, &conversation_id, &auth.user.id, request_id).await?;

    if !request.forward_ids.is_empty() {
        return forward_messages(&state, &auth, &conversation_id, &request).await;
    }

    if request.body.len() > MAX_REQUEST_BODY {
        return Err(AppError::payload_too_large(request_id.clone()));
    }
    let explicit_kind = match request.kind.as_deref() {
        None => None,
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() || trimmed.len() > MAX_KIND_LEN {
                return Err(AppError::validation_failed(request_id.clone()));
            }
            Some(trimmed)
        }
    };

    if let Some(existing) = find_by_client_id(&state.pool, &request.client_id, request_id).await? {
        if existing.conversation_id != conversation_id {
            return Err(AppError::validation_failed(request_id.clone()));
        }
        let online = |id: &str| state.hub.is_online(id);
        let message =
            message_from_row(&state.pool, &state.storage, existing, request_id, &online).await?;
        let messages = [message.clone()];
        return Ok((
            StatusCode::OK,
            Json(json!({ "message": message, "messages": messages })),
        )
            .into_response());
    }

    if let Some(reply_to_id) = request.reply_to_id.as_deref() {
        ensure_reply_target(
            &state.pool,
            &conversation_id,
            reply_to_id,
            &auth.user.id,
            request_id,
        )
        .await?;
    }

    let mut selected_ids: Vec<String> = request.attachment_ids.clone();
    if let Some(single) = request.attachment_id.as_deref() {
        if !selected_ids.iter().any(|id| id == single) {
            selected_ids.push(single.to_string());
        }
    }

    let mut seen = HashSet::new();
    let mut attachments: Vec<Attachment> = Vec::with_capacity(selected_ids.len());
    for attachment_id in &selected_ids {
        if !seen.insert(attachment_id.as_str()) {
            return Err(AppError::validation_failed(request_id.clone()));
        }
        let row: Option<AttachmentLookup> =
            sqlx::query_as(&format!("{ATTACHMENT_LOOKUP_SELECT} WHERE a.id = ?"))
                .bind(attachment_id)
                .fetch_optional(&state.pool)
                .await
                .map_err(|err| db_error(err, request_id, "message attachment"))?;
        let Some(row) = row else {
            return Err(AppError::validation_failed(request_id.clone()));
        };
        if row.owner_id != auth.user.id || row.message_id.is_some() {
            return Err(AppError::validation_failed(request_id.clone()));
        }
        attachments.push(row.into_attachment(&state.storage).await);
    }

    let kind = if !attachments.is_empty() {
        if attachments
            .iter()
            .all(|attachment| attachment.kind() == "image")
        {
            "image"
        } else if attachments
            .iter()
            .all(|attachment| attachment.kind() == "video")
        {
            "video"
        } else {
            "file"
        }
        .to_string()
    } else {
        match explicit_kind {
            Some(kind) if kind != "text" => kind.to_string(),
            _ => "text".to_string(),
        }
    };

    let body_bytes = if !attachments.is_empty() {
        // Подпись к вложению: обычный текст, может быть пустой.
        if request.body.len() > MAX_TEXT_BODY {
            return Err(AppError::validation_failed(request_id.clone()));
        }
        request.body.as_bytes().to_vec()
    } else if kind == "text" {
        if request.body.is_empty() || request.body.len() > MAX_TEXT_BODY {
            return Err(AppError::validation_failed(request_id.clone()));
        }
        request.body.as_bytes().to_vec()
    } else {
        if request.body.is_empty() {
            return Err(AppError::validation_failed(request_id.clone()));
        }
        STANDARD
            .decode(&request.body)
            .map_err(|_| AppError::validation_failed(request_id.clone()))?
    };

    let recipient: Option<(Option<i64>, bool)> = sqlx::query_as(
        "SELECT u.deleted_at, u.disabled FROM conversation_members cm \
         JOIN users u ON u.id = cm.user_id \
         WHERE cm.conversation_id = ? AND cm.user_id <> ? LIMIT 1",
    )
    .bind(&conversation_id)
    .bind(&auth.user.id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|err| db_error(err, request_id, "message recipient"))?;

    let Some((recipient_deleted, recipient_disabled)) = recipient else {
        return Err(AppError::not_found(request_id.clone()));
    };
    let recipient_id: Option<String> = sqlx::query_scalar(
        "SELECT user_id FROM conversation_members WHERE conversation_id = ? AND user_id <> ? LIMIT 1",
    )
    .bind(&conversation_id)
    .bind(&auth.user.id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|err| db_error(err, request_id, "message recipient id"))?;

    let now = now_ms();
    let fail_reason = if recipient_deleted.is_some() {
        Some("recipient_deleted")
    } else if recipient_disabled {
        Some("recipient_disabled")
    } else {
        None
    };

    let message_id = new_ulid();
    let padding = message_padding(state.config.pad_bucket, body_bytes.len());
    let mut tx = state
        .pool
        .begin()
        .await
        .map_err(|err| db_error(err, request_id, "message begin"))?;

    let inserted = sqlx::query(
        "INSERT INTO messages (id, conversation_id, sender_id, kind, body, client_id, sent_at, \
         failed_at, fail_reason, padding, reply_to_id) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&message_id)
    .bind(&conversation_id)
    .bind(&auth.user.id)
    .bind(&kind)
    .bind(&body_bytes)
    .bind(&request.client_id)
    .bind(now)
    .bind(fail_reason.map(|_| now))
    .bind(fail_reason)
    .bind(padding.as_deref())
    .bind(request.reply_to_id.as_deref())
    .execute(&mut *tx)
    .await;

    let online = |id: &str| state.hub.is_online(id);
    let message = match inserted {
        Ok(_) => {
            // Новое сообщение возвращает беседу в список и отправителю, и
            // получателю, даже если кто-то из них её скрывал.
            sqlx::query(
                "DELETE FROM conversation_hidden \
                 WHERE conversation_id = ? AND user_id IN (?, ?)",
            )
            .bind(&conversation_id)
            .bind(&auth.user.id)
            .bind(recipient_id.as_deref())
            .execute(&mut *tx)
            .await
            .map_err(|err| db_error(err, request_id, "conversation unhide"))?;

            for attachment in &attachments {
                let bound = sqlx::query(
                    "UPDATE attachments SET message_id = ? \
                     WHERE id = ? AND message_id IS NULL AND owner_id = ?",
                )
                .bind(&message_id)
                .bind(attachment.id())
                .bind(&auth.user.id)
                .execute(&mut *tx)
                .await
                .map_err(|err| db_error(err, request_id, "message attachment bind"))?
                .rows_affected();
                if bound != 1 {
                    tx.rollback()
                        .await
                        .map_err(|err| db_error(err, request_id, "message attachment rollback"))?;
                    return Err(AppError::validation_failed(request_id.clone()));
                }
            }
            sqlx::query("UPDATE conversations SET updated_at = ? WHERE id = ?")
                .bind(now)
                .bind(&conversation_id)
                .execute(&mut *tx)
                .await
                .map_err(|err| db_error(err, request_id, "message conversation touch"))?;
            tx.commit()
                .await
                .map_err(|err| db_error(err, request_id, "message commit"))?;
            message_by_id(
                &state.pool,
                &state.storage,
                &message_id,
                request_id,
                &online,
            )
            .await?
        }
        Err(err) if is_unique_violation(&err) => {
            tx.rollback()
                .await
                .map_err(|err| db_error(err, request_id, "message rollback"))?;
            let Some(existing) =
                find_by_client_id(&state.pool, &request.client_id, request_id).await?
            else {
                return Err(AppError::internal(request_id.clone()));
            };
            if existing.conversation_id != conversation_id {
                return Err(AppError::validation_failed(request_id.clone()));
            }
            let message =
                message_from_row(&state.pool, &state.storage, existing, request_id, &online)
                    .await?;
            let messages = [message.clone()];
            return Ok((
                StatusCode::OK,
                Json(json!({ "message": message, "messages": messages })),
            )
                .into_response());
        }
        Err(err) => return Err(db_error(err, request_id, "message insert")),
    };

    let frame = json!({ "t": "message.new", "message": message }).to_string();
    state.hub.send_to(&auth.user.id, &frame);
    if let Some(recipient_id) = recipient_id.as_deref() {
        state.hub.send_to(recipient_id, &frame);
    }
    if let Some(reason) = message.fail_reason.as_deref() {
        let failed = json!({
            "t": "message.failed",
            "conversation_id": message.conversation_id,
            "id": message.id,
            "reason": reason,
        })
        .to_string();
        state.hub.send_to(&auth.user.id, &failed);
    }

    if state.push.is_some() && message.failed_at.is_none() {
        let body = push::preview(
            &message.kind,
            message.body.as_deref().unwrap_or(""),
            message.forwarded_from.is_some(),
        );
        tokio::spawn(push::notify_conversation(
            state.clone(),
            message.conversation_id.clone(),
            auth.user.id.clone(),
            auth.user.display_name.clone(),
            body,
            message.id.clone(),
        ));
    }

    let messages = [message.clone()];
    Ok((
        StatusCode::CREATED,
        Json(json!({ "message": message, "messages": messages })),
    )
        .into_response())
}

/// Загружает одно сообщение по id (после вставки).
async fn message_by_id(
    pool: &SqlitePool,
    storage: &Storage,
    id: &str,
    request_id: &RequestId,
    online: &(dyn Fn(&str) -> bool + Send + Sync),
) -> Result<Message, AppError> {
    let row: MessageRow = sqlx::query_as(&format!("{MESSAGE_SELECT} WHERE messages.id = ?"))
        .bind(id)
        .fetch_one(pool)
        .await
        .map_err(|err| db_error(err, request_id, "message load"))?;
    message_from_row(pool, storage, row, request_id, online).await
}

/// Цель ответа: сообщение этой же беседы, не удалённое для всех и не скрытое у автора.
async fn ensure_reply_target(
    pool: &SqlitePool,
    conversation_id: &str,
    reply_to_id: &str,
    user_id: &str,
    request_id: &RequestId,
) -> Result<(), AppError> {
    let found: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM messages WHERE id = ? AND conversation_id = ? AND deleted_at IS NULL \
         AND NOT EXISTS (SELECT 1 FROM message_hidden h \
                         WHERE h.message_id = messages.id AND h.user_id = ?)",
    )
    .bind(reply_to_id)
    .bind(conversation_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
    .map_err(|err| db_error(err, request_id, "reply target"))?;
    if found.is_none() {
        return Err(AppError::reply_not_found(request_id.clone()));
    }
    Ok(())
}

/// Получатель и причина `failed` для беседы: первый участник кроме отправителя.
async fn recipient_and_failure(
    pool: &SqlitePool,
    conversation_id: &str,
    sender_id: &str,
    request_id: &RequestId,
) -> Result<(Option<String>, Option<&'static str>), AppError> {
    let row: Option<(String, Option<i64>, bool)> = sqlx::query_as(
        "SELECT cm.user_id, u.deleted_at, u.disabled FROM conversation_members cm \
         JOIN users u ON u.id = cm.user_id \
         WHERE cm.conversation_id = ? AND cm.user_id <> ? LIMIT 1",
    )
    .bind(conversation_id)
    .bind(sender_id)
    .fetch_optional(pool)
    .await
    .map_err(|err| db_error(err, request_id, "message recipient"))?;
    let Some((recipient_id, deleted_at, disabled)) = row else {
        return Err(AppError::not_found(request_id.clone()));
    };
    let fail_reason = if deleted_at.is_some() {
        Some("recipient_deleted")
    } else if disabled {
        Some("recipient_disabled")
    } else {
        None
    };
    Ok((Some(recipient_id), fail_reason))
}

fn forward_client_ids(base: &str, len: usize) -> Vec<String> {
    (0..len).map(|index| format!("{base}#{index}")).collect()
}

/// Уже созданные сообщения пачки по её `client_id#index` (повтор запроса).
async fn messages_for_forward(
    pool: &SqlitePool,
    storage: &Storage,
    client_ids: &[String],
    conversation_id: &str,
    request_id: &RequestId,
    online: &(dyn Fn(&str) -> bool + Send + Sync),
) -> Result<Option<Vec<Message>>, AppError> {
    if client_ids.is_empty() {
        return Ok(None);
    }
    let placeholders = vec!["?"; client_ids.len()].join(", ");
    let sql = format!(
        "{MESSAGE_SELECT} WHERE messages.conversation_id = ? \
         AND messages.client_id IN ({placeholders})"
    );
    let mut query = sqlx::query_as::<_, MessageRow>(&sql).bind(conversation_id);
    for id in client_ids {
        query = query.bind(id);
    }
    let rows: Vec<MessageRow> = query
        .fetch_all(pool)
        .await
        .map_err(|err| db_error(err, request_id, "forward replay"))?;
    if rows.len() != client_ids.len() {
        return Ok(None);
    }
    let messages = hydrate_messages(pool, storage, rows, request_id, online).await?;
    let mut by_client: HashMap<String, Message> = messages
        .into_iter()
        .map(|message| (message.client_id.clone(), message))
        .collect();
    let ordered: Vec<Message> = client_ids
        .iter()
        .filter_map(|id| by_client.remove(id))
        .collect();
    if ordered.len() != client_ids.len() {
        return Ok(None);
    }
    Ok(Some(ordered))
}

/// `POST /api/v1/conversations/{id}/messages` с непустым `forward_ids`.
async fn forward_messages(
    state: &AppState,
    auth: &AuthUser,
    conversation_id: &str,
    request: &SendMessageRequest,
) -> Result<Response, AppError> {
    let request_id = &auth.request_id;

    if request.reply_to_id.is_some() {
        return Err(AppError::reply_not_allowed(request_id.clone()));
    }
    if request.forward_ids.len() > MAX_FORWARD {
        return Err(AppError::forward_limit(request_id.clone()));
    }

    let online = |id: &str| state.hub.is_online(id);
    let client_ids = forward_client_ids(&request.client_id, request.forward_ids.len());
    if let Some(messages) = messages_for_forward(
        &state.pool,
        &state.storage,
        &client_ids,
        conversation_id,
        request_id,
        &online,
    )
    .await?
    {
        let message = messages[0].clone();
        return Ok((
            StatusCode::OK,
            Json(json!({ "message": message, "messages": messages })),
        )
            .into_response());
    }

    // Источники: доступны отправителю (участник беседы, не скрыто у него),
    // не удалены для всех. Проверяем все id до вставки.
    let placeholders = vec!["?"; request.forward_ids.len()].join(", ");
    let sources_sql = format!(
        "SELECT m.id AS id, m.sender_id AS sender_id, m.kind AS kind, m.body AS body, \
         m.forwarded_from AS forwarded_from FROM messages m \
         WHERE m.id IN ({placeholders}) AND m.deleted_at IS NULL \
         AND EXISTS (SELECT 1 FROM conversation_members cm \
                     WHERE cm.conversation_id = m.conversation_id AND cm.user_id = ?) \
         AND NOT EXISTS (SELECT 1 FROM message_hidden h \
                         WHERE h.message_id = m.id AND h.user_id = ?)"
    );
    let mut query = sqlx::query_as::<_, ForwardSourceRow>(&sources_sql);
    for id in &request.forward_ids {
        query = query.bind(id);
    }
    let found: Vec<ForwardSourceRow> = query
        .bind(&auth.user.id)
        .bind(&auth.user.id)
        .fetch_all(&state.pool)
        .await
        .map_err(|err| db_error(err, request_id, "forward sources"))?;
    let mut by_id: HashMap<String, ForwardSourceRow> =
        found.into_iter().map(|row| (row.id.clone(), row)).collect();
    let mut sources = Vec::with_capacity(request.forward_ids.len());
    for id in &request.forward_ids {
        let Some(source) = by_id.remove(id) else {
            return Err(AppError::forward_not_found(request_id.clone()));
        };
        sources.push(source);
    }

    let mut attachments: HashMap<String, Vec<AttachmentCopyRow>> = HashMap::new();
    if !sources.is_empty() {
        let source_ids: Vec<String> = sources.iter().map(|source| source.id.clone()).collect();
        let placeholders = vec!["?"; source_ids.len()].join(", ");
        let sql = format!(
            "SELECT message_id AS message_id, owner_id AS owner_id, blob_sha AS blob_sha, \
             name AS name, mime AS mime, size AS size, kind AS kind, width AS width, \
             height AS height, duration_ms AS duration_ms FROM attachments \
             WHERE message_id IN ({placeholders}) ORDER BY message_id, id"
        );
        let mut query = sqlx::query_as::<_, AttachmentCopyRow>(&sql);
        for id in &source_ids {
            query = query.bind(id);
        }
        let rows: Vec<AttachmentCopyRow> = query
            .fetch_all(&state.pool)
            .await
            .map_err(|err| db_error(err, request_id, "forward attachments"))?;
        for row in rows {
            attachments
                .entry(row.message_id.clone())
                .or_default()
                .push(row);
        }
    }

    let (recipient_id, fail_reason) =
        recipient_and_failure(&state.pool, conversation_id, &auth.user.id, request_id).await?;
    let now = now_ms();
    let batch_id = new_ulid();
    let mut tx = state
        .pool
        .begin()
        .await
        .map_err(|err| db_error(err, request_id, "forward begin"))?;

    let insert = insert_forward_batch(
        &mut tx,
        conversation_id,
        &auth.user.id,
        &request.client_id,
        &batch_id,
        now,
        fail_reason,
        state.config.pad_bucket,
        &sources,
        &attachments,
    )
    .await;
    if let Err(err) = insert {
        tx.rollback()
            .await
            .map_err(|err| db_error(err, request_id, "forward rollback"))?;
        if is_unique_violation(&err) {
            if let Some(messages) = messages_for_forward(
                &state.pool,
                &state.storage,
                &client_ids,
                conversation_id,
                request_id,
                &online,
            )
            .await?
            {
                let message = messages[0].clone();
                return Ok((
                    StatusCode::OK,
                    Json(json!({ "message": message, "messages": messages })),
                )
                    .into_response());
            }
        }
        return Err(db_error(err, request_id, "forward insert"));
    }

    sqlx::query("DELETE FROM conversation_hidden WHERE conversation_id = ? AND user_id IN (?, ?)")
        .bind(conversation_id)
        .bind(&auth.user.id)
        .bind(recipient_id.as_deref())
        .execute(&mut *tx)
        .await
        .map_err(|err| db_error(err, request_id, "forward unhide"))?;
    sqlx::query("UPDATE conversations SET updated_at = ? WHERE id = ?")
        .bind(now)
        .bind(conversation_id)
        .execute(&mut *tx)
        .await
        .map_err(|err| db_error(err, request_id, "forward conversation touch"))?;
    tx.commit()
        .await
        .map_err(|err| db_error(err, request_id, "forward commit"))?;

    let messages = messages_for_forward(
        &state.pool,
        &state.storage,
        &client_ids,
        conversation_id,
        request_id,
        &online,
    )
    .await?
    .ok_or_else(|| AppError::internal(request_id.clone()))?;

    for message in &messages {
        let frame = json!({ "t": "message.new", "message": message }).to_string();
        state.hub.send_to(&auth.user.id, &frame);
        if let Some(recipient_id) = recipient_id.as_deref() {
            state.hub.send_to(recipient_id, &frame);
        }
        if let Some(reason) = message.fail_reason.as_deref() {
            let failed = json!({
                "t": "message.failed",
                "conversation_id": message.conversation_id,
                "id": message.id,
                "reason": reason,
            })
            .to_string();
            state.hub.send_to(&auth.user.id, &failed);
        }
        if state.push.is_some() && message.failed_at.is_none() {
            let body = push::preview(
                &message.kind,
                message.body.as_deref().unwrap_or(""),
                message.forwarded_from.is_some(),
            );
            tokio::spawn(push::notify_conversation(
                state.clone(),
                message.conversation_id.clone(),
                auth.user.id.clone(),
                auth.user.display_name.clone(),
                body,
                message.id.clone(),
            ));
        }
    }

    let message = messages[0].clone();
    Ok((
        StatusCode::CREATED,
        Json(json!({ "message": message, "messages": messages })),
    )
        .into_response())
}

#[allow(clippy::too_many_arguments)]
async fn insert_forward_batch(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    conversation_id: &str,
    sender_id: &str,
    client_base: &str,
    batch_id: &str,
    now: i64,
    fail_reason: Option<&'static str>,
    pad_bucket: usize,
    sources: &[ForwardSourceRow],
    attachments: &HashMap<String, Vec<AttachmentCopyRow>>,
) -> Result<(), sqlx::Error> {
    for (index, source) in sources.iter().enumerate() {
        let message_id = new_ulid();
        let client_id = format!("{client_base}#{index}");
        let padding = message_padding(pad_bucket, source.body.len());
        let forwarded_from = source
            .forwarded_from
            .as_deref()
            .unwrap_or(&source.sender_id);
        sqlx::query(
            "INSERT INTO messages (id, conversation_id, sender_id, kind, body, client_id, sent_at, \
             failed_at, fail_reason, padding, reply_to_id, forwarded_from, forward_batch_id) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, NULL, ?, ?)",
        )
        .bind(&message_id)
        .bind(conversation_id)
        .bind(sender_id)
        .bind(&source.kind)
        .bind(&source.body)
        .bind(&client_id)
        .bind(now)
        .bind(fail_reason.map(|_| now))
        .bind(fail_reason)
        .bind(padding.as_deref())
        .bind(forwarded_from)
        .bind(batch_id)
        .execute(&mut **tx)
        .await?;

        if let Some(rows) = attachments.get(&source.id) {
            for row in rows {
                sqlx::query(
                    "INSERT INTO attachments (id, message_id, owner_id, blob_sha, name, mime, size, \
                     kind, width, height, duration_ms, created_at) \
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                )
                .bind(new_ulid())
                .bind(&message_id)
                .bind(&row.owner_id)
                .bind(&row.blob_sha)
                .bind(&row.name)
                .bind(&row.mime)
                .bind(row.size)
                .bind(&row.kind)
                .bind(row.width)
                .bind(row.height)
                .bind(row.duration_ms)
                .bind(now)
                .execute(&mut **tx)
                .await?;
            }
        }
    }
    Ok(())
}

#[derive(Debug, Deserialize)]
struct ReadRequest {
    up_to: String,
}

/// `POST /api/v1/conversations/{id}/read`
async fn mark_read(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(conversation_id): Path<String>,
    ApiJson(request): ApiJson<ReadRequest>,
) -> Result<Response, AppError> {
    let request_id = &auth.request_id;
    let up_to = parse_cursor(&request.up_to, request_id)?;

    ensure_member(&state.pool, &conversation_id, &auth.user.id, request_id).await?;

    let exists: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM messages WHERE id = ? AND conversation_id = ?")
            .bind(&up_to)
            .bind(&conversation_id)
            .fetch_optional(&state.pool)
            .await
            .map_err(|err| db_error(err, request_id, "read message lookup"))?;
    if exists.is_none() {
        return Err(AppError::validation_failed(request_id.clone()));
    }

    let now = now_ms();
    let mut tx = state
        .pool
        .begin()
        .await
        .map_err(|err| db_error(err, request_id, "read begin"))?;

    sqlx::query(
        "UPDATE messages SET read_at = ? \
         WHERE conversation_id = ? AND sender_id <> ? AND id <= ? AND read_at IS NULL",
    )
    .bind(now)
    .bind(&conversation_id)
    .bind(&auth.user.id)
    .bind(&up_to)
    .execute(&mut *tx)
    .await
    .map_err(|err| db_error(err, request_id, "read messages"))?;

    let advanced = sqlx::query(
        "UPDATE conversation_members SET last_read_id = ? \
         WHERE conversation_id = ? AND user_id = ? \
         AND (last_read_id IS NULL OR last_read_id < ?)",
    )
    .bind(&up_to)
    .bind(&conversation_id)
    .bind(&auth.user.id)
    .bind(&up_to)
    .execute(&mut *tx)
    .await
    .map_err(|err| db_error(err, request_id, "read member"))?
    .rows_affected();

    tx.commit()
        .await
        .map_err(|err| db_error(err, request_id, "read commit"))?;

    if advanced > 0 {
        let frame = json!({
            "t": "message.read",
            "conversation_id": conversation_id,
            "up_to": up_to,
        })
        .to_string();
        let peers: Vec<String> = sqlx::query_scalar(
            "SELECT user_id FROM conversation_members WHERE conversation_id = ? AND user_id <> ?",
        )
        .bind(&conversation_id)
        .bind(&auth.user.id)
        .fetch_all(&state.pool)
        .await
        .map_err(|err| db_error(err, request_id, "read peers"))?;
        for peer in peers {
            state.hub.send_to(&peer, &frame);
        }
    }

    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `DELETE /api/v1/conversations/{id}`
///
/// Скрывает беседу только у текущего пользователя: идемпотентная строка в
/// `conversation_hidden`. Членство и сообщения не трогаются. Не участник
/// получает 404.
async fn hide_conversation(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(conversation_id): Path<String>,
) -> Result<StatusCode, AppError> {
    let request_id = &auth.request_id;
    ensure_member(&state.pool, &conversation_id, &auth.user.id, request_id).await?;

    let now = now_ms();
    sqlx::query(
        "INSERT OR IGNORE INTO conversation_hidden (conversation_id, user_id, hidden_at) \
         VALUES (?, ?, ?)",
    )
    .bind(&conversation_id)
    .bind(&auth.user.id)
    .bind(now)
    .execute(&state.pool)
    .await
    .map_err(|err| db_error(err, request_id, "conversation hide"))?;

    audit::record(
        &state.pool,
        Some(&auth.user.id),
        "conversation.hidden",
        "ok",
        Some(&conversation_id),
        Some(&auth.ip),
        now,
    )
    .await;

    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeleteScope {
    Me,
    All,
}

#[derive(Debug, Deserialize)]
struct DeleteMessageRequest {
    scope: String,
}

/// `DELETE /api/v1/messages/{id}`
///
/// `me` — скрыть сообщение только у себя (идемпотентная строка в
/// `message_hidden`). `all` — пометить удалённым для всех; текст в БД
/// остаётся, меняются только `deleted_at` и `deleted_by`. Повторный вызов
/// тоже отдаёт 204.
async fn delete_message(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(message_id): Path<String>,
    ApiJson(request): ApiJson<DeleteMessageRequest>,
) -> Result<StatusCode, AppError> {
    let request_id = &auth.request_id;
    let scope = match request.scope.as_str() {
        "me" => DeleteScope::Me,
        "all" => DeleteScope::All,
        _ => return Err(AppError::validation_failed(request_id.clone())),
    };

    let row: Option<(String, String, Option<i64>)> =
        sqlx::query_as("SELECT conversation_id, sender_id, deleted_at FROM messages WHERE id = ?")
            .bind(&message_id)
            .fetch_optional(&state.pool)
            .await
            .map_err(|err| db_error(err, request_id, "message lookup"))?;

    let Some((conversation_id, sender_id, deleted_at)) = row else {
        return Err(AppError::not_found(request_id.clone()));
    };

    let is_admin = auth.user.role == "admin";
    let membership: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM conversation_members WHERE conversation_id = ? AND user_id = ?",
    )
    .bind(&conversation_id)
    .bind(&auth.user.id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|err| db_error(err, request_id, "message membership"))?;
    let is_member = membership.is_some();

    // Админ может удалить чужое сообщение «для всех» без членства в беседе;
    // во всех остальных случаях посторонний получает 404.
    if !is_member && !(is_admin && scope == DeleteScope::All) {
        return Err(AppError::not_found(request_id.clone()));
    }

    let now = now_ms();
    match scope {
        DeleteScope::Me => {
            sqlx::query(
                "INSERT OR IGNORE INTO message_hidden (message_id, user_id, hidden_at) \
                 VALUES (?, ?, ?)",
            )
            .bind(&message_id)
            .bind(&auth.user.id)
            .bind(now)
            .execute(&state.pool)
            .await
            .map_err(|err| db_error(err, request_id, "message hide"))?;
        }
        DeleteScope::All => {
            if !is_admin && sender_id != auth.user.id {
                return Err(AppError::forbidden(request_id.clone()));
            }
            if deleted_at.is_none() {
                sqlx::query(
                    "UPDATE messages SET deleted_at = ?, deleted_by = ? \
                     WHERE id = ? AND deleted_at IS NULL",
                )
                .bind(now)
                .bind(&auth.user.id)
                .bind(&message_id)
                .execute(&state.pool)
                .await
                .map_err(|err| db_error(err, request_id, "message delete"))?;
            }
        }
    }

    audit::record(
        &state.pool,
        Some(&auth.user.id),
        "message.deleted",
        "ok",
        Some(&message_id),
        Some(&auth.ip),
        now,
    )
    .await;

    Ok(StatusCode::NO_CONTENT)
}

async fn ensure_member(
    pool: &SqlitePool,
    conversation_id: &str,
    user_id: &str,
    request_id: &RequestId,
) -> Result<(), AppError> {
    let member: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM conversation_members WHERE conversation_id = ? AND user_id = ?",
    )
    .bind(conversation_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
    .map_err(|err| db_error(err, request_id, "membership lookup"))?;
    if member.is_none() {
        return Err(AppError::not_found(request_id.clone()));
    }
    Ok(())
}

async fn fetch_last_message(
    pool: &SqlitePool,
    storage: &Storage,
    conversation_id: &str,
    user_id: &str,
    request_id: &RequestId,
    online: &(dyn Fn(&str) -> bool + Send + Sync),
) -> Result<Option<Message>, AppError> {
    let row: Option<MessageRow> = sqlx::query_as(&format!(
        "{MESSAGE_SELECT} WHERE messages.conversation_id = ? \
         AND NOT EXISTS (SELECT 1 FROM message_hidden h \
                         WHERE h.message_id = messages.id AND h.user_id = ?) \
         ORDER BY messages.id DESC LIMIT 1"
    ))
    .bind(conversation_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
    .map_err(|err| db_error(err, request_id, "last message"))?;
    match row {
        Some(row) => Ok(Some(
            message_from_row(pool, storage, row, request_id, online).await?,
        )),
        None => Ok(None),
    }
}

pub(crate) async fn unread_count(
    pool: &SqlitePool,
    conversation_id: &str,
    user_id: &str,
    request_id: &RequestId,
) -> Result<i64, AppError> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM messages \
         WHERE conversation_id = ? AND sender_id <> ? AND read_at IS NULL \
         AND deleted_at IS NULL \
         AND NOT EXISTS (SELECT 1 FROM message_hidden h \
                         WHERE h.message_id = messages.id AND h.user_id = ?)",
    )
    .bind(conversation_id)
    .bind(user_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
    .map_err(|err| db_error(err, request_id, "unread count"))
}

/// Вложение сообщения для админской выдачи.
pub(crate) async fn attachment_for_message(
    pool: &SqlitePool,
    storage: &Storage,
    message_id: &str,
) -> Result<Option<Attachment>, sqlx::Error> {
    let row: Option<AttachmentLookup> = sqlx::query_as(&format!(
        "{ATTACHMENT_LOOKUP_SELECT} WHERE a.message_id = ? ORDER BY a.id LIMIT 1"
    ))
    .bind(message_id)
    .fetch_optional(pool)
    .await?;
    match row {
        Some(row) => Ok(Some(row.into_attachment(storage).await)),
        None => Ok(None),
    }
}

async fn find_by_client_id(
    pool: &SqlitePool,
    client_id: &str,
    request_id: &RequestId,
) -> Result<Option<MessageRow>, AppError> {
    sqlx::query_as(&format!("{MESSAGE_SELECT} WHERE messages.client_id = ?"))
        .bind(client_id)
        .fetch_optional(pool)
        .await
        .map_err(|err| db_error(err, request_id, "message by client id"))
}

/// Находит или создаёт direct-беседу пары в текущем соединении.
///
/// Возвращает `(id, created)`. `ON CONFLICT` не даёт гонке двух запросов
/// создать вторую беседу; состав участников задаётся только при вставке.
pub(crate) async fn ensure_direct_conversation(
    conn: &mut SqliteConnection,
    a: &str,
    b: &str,
    now: i64,
    request_id: &RequestId,
) -> Result<(String, bool), AppError> {
    let key = direct_key(a, b);
    let new_id = new_ulid();

    let inserted = sqlx::query(
        "INSERT INTO conversations (id, kind, direct_key, created_at, updated_at) \
         VALUES (?, 'direct', ?, ?, ?) ON CONFLICT(direct_key) DO NOTHING",
    )
    .bind(&new_id)
    .bind(&key)
    .bind(now)
    .bind(now)
    .execute(&mut *conn)
    .await
    .map_err(|err| db_error(err, request_id, "conversation insert"))?;

    if inserted.rows_affected() == 1 {
        for member in [a, b] {
            sqlx::query(
                "INSERT OR IGNORE INTO conversation_members (conversation_id, user_id) \
                 VALUES (?, ?)",
            )
            .bind(&new_id)
            .bind(member)
            .execute(&mut *conn)
            .await
            .map_err(|err| db_error(err, request_id, "conversation member insert"))?;
        }
        return Ok((new_id, true));
    }

    let existing: Option<String> =
        sqlx::query_scalar("SELECT id FROM conversations WHERE direct_key = ?")
            .bind(&key)
            .fetch_optional(&mut *conn)
            .await
            .map_err(|err| db_error(err, request_id, "conversation existing"))?;

    existing
        .map(|id| (id, false))
        .ok_or_else(|| AppError::internal(request_id.clone()))
}

fn direct_key(a: &str, b: &str) -> String {
    if a <= b {
        format!("{a}:{b}")
    } else {
        format!("{b}:{a}")
    }
}

fn parse_cursor(raw: &str, request_id: &RequestId) -> Result<String, AppError> {
    if is_ulid(raw) {
        Ok(raw.to_string())
    } else {
        Err(AppError::invalid_cursor(request_id.clone()))
    }
}

fn is_ulid(value: &str) -> bool {
    value.len() == ULID_LEN && Ulid::from_string(value).is_ok()
}

/// Монотонный ULID: `id` — курсор пагинации, порядок строк обязан совпадать
/// с порядком вставки даже внутри одной миллисекунды.
fn new_ulid() -> String {
    static GENERATOR: OnceLock<Mutex<Generator>> = OnceLock::new();
    let mutex = GENERATOR.get_or_init(|| Mutex::new(Generator::new()));
    let mut generator = mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    generator
        .generate()
        .map_or_else(|_| Ulid::new().to_string(), |ulid| ulid.to_string())
}

fn is_unique_violation(err: &sqlx::Error) -> bool {
    matches!(err, sqlx::Error::Database(db) if db.is_unique_violation())
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis() as i64)
}

pub(crate) fn db_error(
    err: sqlx::Error,
    request_id: &RequestId,
    context: &'static str,
) -> AppError {
    tracing::error!(error = %err, context, "database error");
    AppError::internal(request_id.clone())
}
