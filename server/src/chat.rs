//! Беседы, сообщения и чтение.
//!
//! Все значения — из Docs/CONTRACT.md §5, §6, §8, §14 и Docs/SPEC-PROTOCOL.md
//! §5.11–§5.15. Запись сообщений идёт только через HTTP: WS — односторонний
//! канал событий.

use axum::{
    body::{Body, Bytes},
    extract::{Path, Query, State},
    http::{
        header::{CACHE_CONTROL, CONTENT_TYPE, ETAG, IF_NONE_MATCH},
        HeaderMap, StatusCode,
    },
    response::{IntoResponse, Response},
    routing::{delete, get, patch, post},
    Extension, Json, Router,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use rand::{thread_rng, RngCore};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{FromRow, SqliteConnection, SqlitePool};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{Mutex, OnceLock},
};
use ulid::{Generator, Ulid};

use crate::{
    audit,
    auth::AuthUser,
    error::{AppError, RequestId},
    files::{Attachment, AttachmentData, Storage},
    http::{ApiJson, AppState},
    privacy, push, stickers,
    users::avatar_dir,
};

const MAX_TEXT_BODY: usize = 4096;
const MAX_REQUEST_BODY: usize = 64 * 1024;
const MAX_KIND_LEN: usize = 16;
const DEFAULT_LIMIT: i64 = 50;
const MAX_LIMIT: i64 = 100;
/// Поиск по истории: меньше выдача, запрос ограничен по длине.
const SEARCH_DEFAULT_LIMIT: i64 = 20;
const SEARCH_MAX_LIMIT: i64 = 50;
const SEARCH_MIN_QUERY_CHARS: usize = 2;
const SEARCH_MAX_QUERY_CHARS: usize = 100;
/// Сколько токенов показывать в сниппете вокруг совпадения.
const SEARCH_SNIPPET_TOKENS: usize = 12;
const MAX_EMAIL: usize = 254;
const ULID_LEN: usize = 26;
/// Предел группы: 50 участников включая создателя.
const MAX_GROUP_MEMBERS: i64 = 50;
/// 1–64 символа, как display_name.
const MAX_TITLE_CHARS: usize = 64;
/// Сколько участников можно пригласить при создании: 49 + создатель.
const MAX_GROUP_INVITES: usize = 49;
/// Предел тела аватара группы: 2 МиБ, как у пользовательского.
const GROUP_AVATAR_MAX_BYTES: usize = 2 * 1024 * 1024;
/// Кэш аватара группы: URL версионирован через `avatar_updated_at`.
const GROUP_AVATAR_CACHE_CONTROL: &str = "public, max-age=3600";
/// Предел JSON-объекта сообщения (M9).
const MAX_OBJECT_BODY: usize = 4096;
const MAX_OBJECT_TITLE: usize = 128;
const MAX_OBJECT_TEXT: usize = 512;
const MAX_POLL_OPTION: usize = 64;
const MIN_POLL_OPTIONS: usize = 2;
const MAX_POLL_OPTIONS: usize = 10;
/// Типы сообщений-объектов. `text`, медиа и `system` — как раньше.
const OBJECT_KINDS: [&str; 4] = ["event", "geo", "poll", "contact"];

fn is_object_kind(kind: &str) -> bool {
    OBJECT_KINDS.contains(&kind)
}

/// Маршруты чата: беседы, сообщения, чтение.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/conversations",
            get(list_conversations).post(create_conversation),
        )
        .route("/api/v1/conversations/self", post(open_saved))
        .route(
            "/api/v1/conversations/{id}/messages",
            get(list_messages).post(send_message),
        )
        .route(
            "/api/v1/conversations/{id}",
            get(get_conversation)
                .delete(hide_conversation)
                .patch(rename_conversation),
        )
        .route(
            "/api/v1/conversations/{id}/members",
            get(list_members).post(add_member),
        )
        .route(
            "/api/v1/conversations/{id}/members/{user_id}",
            delete(remove_member),
        )
        .route("/api/v1/conversations/{id}/read", post(mark_read))
        .route("/api/v1/conversations/{id}/mute", patch(mute_conversation))
        .route("/api/v1/conversations/{id}/pin", patch(pin_conversation))
        .route("/api/v1/groups", post(create_group))
        .route("/api/v1/messages/search", get(search_messages))
        .route(
            "/api/v1/messages/{id}",
            delete(delete_message).patch(edit_message),
        )
        .route("/api/v1/messages/{id}/vote", post(vote_poll))
}

/// Аватары групп: тело до 2 МиБ, поэтому отдельный роутер с большим лимитом.
pub fn avatar_routes() -> Router<AppState> {
    Router::new().route(
        "/api/v1/conversations/{id}/avatar",
        get(group_avatar)
            .put(upload_group_avatar)
            .delete(delete_group_avatar),
    )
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

/// Агрегаты опроса. `total` — сумма голосов по всем вариантам (для
/// `multiple` это число выбранных вариантов, а не число людей).
#[derive(Debug, Clone, Serialize)]
pub struct PollState {
    pub votes: Vec<i64>,
    pub total: i64,
    pub my_vote: Vec<i64>,
}

/// M27: участие в событии. `count` — только `going`; `my_status` — голос
/// текущего зрителя или `null` (в broadcast-кадрах зрителя нет).
#[derive(Debug, Clone, Serialize)]
pub struct AttendanceState {
    pub count: i64,
    pub my_status: Option<String>,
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
    /// Распарсенный JSON-объект для `kind` из `event|geo|poll|contact`.
    pub payload: Option<Value>,
    /// Агрегаты голосования (только `kind='poll'`).
    pub poll: Option<PollState>,
    /// M27: участие (только `kind='event'`).
    pub attendance: Option<AttendanceState>,
    /// Короткая подпись: текст или типизированная строка объекта.
    pub excerpt: String,
    pub padding: Option<String>,
    pub client_id: String,
    pub status: &'static str,
    pub sent_at: i64,
    /// M20: время последнего редактирования, мс; `null` — не редактировалось.
    pub edited_at: Option<i64>,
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
    /// M28: может ли текущий зритель пересылать это сообщение. В
    /// широковещательных кадрах без зрителя — `true` (решает сервер).
    pub can_forward: bool,
    /// Публичный профиль автора: нужен для имён в группах и системных
    /// сообщений. У direct клиент может игнорировать.
    pub sender: Option<UserPublic>,
    /// Упомянутые участники группы; пусто у direct и сообщений без `@ник`.
    pub mentions: Vec<String>,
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
    edited_at: Option<i64>,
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
        sender: Option<UserPublic>,
        contact_name: Option<&str>,
        mentions: Vec<String>,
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
        // M24: у стикера payload собирается из вложения (blob_sha/url), а не
        // только из тела: после удаления стикера из набора картинка в чате
        // остаётся доступной.
        let payload = if row.kind == "sticker" {
            sticker_payload(&row.body, &attachments, deleted)
        } else {
            object_payload(&row.kind, &row.body, deleted)
        };
        let excerpt = message_excerpt(&row.kind, &row.body, deleted, contact_name);
        let body = if deleted || row.kind == "sticker" {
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
            payload,
            poll: None,
            attendance: None,
            excerpt,
            padding,
            client_id: row.client_id,
            status,
            sent_at: row.sent_at,
            edited_at: row.edited_at,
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
            can_forward: true,
            sender,
            mentions,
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
    /// Собеседник direct-беседы; у группы `null`.
    peer: Option<Peer>,
    /// Название группы; у direct `null`.
    title: Option<String>,
    /// Аватар группы с версией `?v=<avatar_updated_at>`; у direct `null`.
    avatar_url: Option<String>,
    /// Роль текущего пользователя: owner/admin/member.
    role: String,
    members_count: i64,
    last_message: Option<Message>,
    /// M20: id закреплённого сообщения; `null` — ничего не закреплено.
    pinned_message_id: Option<String>,
    /// M20: полное закреплённое сообщение для открытой беседы; в списке
    /// бесед поле отсутствует — там достаточно `pinned_message_id`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pinned_message: Option<Message>,
    unread: i64,
    /// M19: id первого непрочитанного сообщения от других участников после
    /// `conversation_members.last_read_id`; `null` — непрочитанных нет.
    first_unread_id: Option<String>,
    /// Web Push и клиентские уведомления выключены для текущего пользователя.
    muted: bool,
    /// M18: личная беседа «Избранное» — direct с самим собой.
    saved: bool,
    updated_at: i64,
}

#[derive(Debug, FromRow)]
pub(crate) struct ConversationRow {
    id: String,
    kind: String,
    title: Option<String>,
    avatar_updated_at: Option<i64>,
    updated_at: i64,
    role: String,
    muted: bool,
    saved: bool,
    members_count: i64,
    pinned_message_id: Option<String>,
    peer_id: Option<String>,
    peer_display_name: Option<String>,
    peer_username: Option<String>,
    peer_avatar_updated_at: Option<i64>,
    peer_last_seen: Option<i64>,
}

impl ConversationRow {
    fn into_conversation(
        self,
        last_message: Option<Message>,
        pinned_message: Option<Message>,
        unread: i64,
        first_unread_id: Option<String>,
        online: bool,
        presence_visible: bool,
    ) -> Conversation {
        let peer = match (self.kind.as_str(), self.peer_id) {
            ("direct", Some(peer_id)) => {
                let avatar_url = self
                    .peer_avatar_updated_at
                    .map(|_| format!("/api/v1/users/{peer_id}/avatar"));
                Some(Peer {
                    id: peer_id,
                    display_name: self.peer_display_name.unwrap_or_default(),
                    username: self.peer_username,
                    avatar_url,
                    online: presence_visible && online && !self.saved,
                    last_seen: if presence_visible {
                        self.peer_last_seen
                    } else {
                        None
                    },
                })
            }
            _ => None,
        };
        // У групп аватар свой; версия в query сбрасывает кэш `<img>` после смены.
        let avatar_url = if self.kind == "group" {
            self.avatar_updated_at
                .map(|version| format!("/api/v1/conversations/{}/avatar?v={version}", self.id))
        } else {
            None
        };
        let saved = self.saved;
        Conversation {
            id: self.id,
            kind: self.kind,
            peer,
            title: self.title,
            avatar_url,
            role: self.role,
            members_count: self.members_count,
            last_message,
            pinned_message_id: self.pinned_message_id,
            pinned_message,
            unread,
            first_unread_id,
            muted: self.muted,
            saved,
            updated_at: self.updated_at,
        }
    }
}

const CONVERSATION_SELECT: &str = "SELECT c.id AS id, c.kind AS kind, c.title AS title, \
     c.avatar_updated_at AS avatar_updated_at, c.updated_at AS updated_at, \
     me.role AS role, me.muted AS muted, \
     c.pinned_message_id AS pinned_message_id, \
     CASE WHEN c.kind = 'direct' AND (SELECT COUNT(*) FROM conversation_members sc \
       WHERE sc.conversation_id = c.id) = 1 THEN 1 ELSE 0 END AS saved, \
     (SELECT COUNT(*) FROM conversation_members mc \
      WHERE mc.conversation_id = c.id) AS members_count, \
     u.id AS peer_id, u.display_name AS peer_display_name, u.username AS peer_username, \
     u.avatar_updated_at AS peer_avatar_updated_at, u.last_seen AS peer_last_seen \
     FROM conversations c \
     JOIN conversation_members me ON me.conversation_id = c.id AND me.user_id = ? \
     LEFT JOIN conversation_members other ON c.kind = 'direct' \
      AND other.conversation_id = c.id AND other.user_id = \
      (SELECT MIN(m.user_id) FROM conversation_members m \
       WHERE m.conversation_id = c.id AND m.user_id <> me.user_id) \
     LEFT JOIN users u ON u.id = COALESCE(other.user_id, \
       CASE WHEN c.kind = 'direct' THEN me.user_id END)";

const MESSAGE_SELECT: &str = "SELECT messages.id AS id, \
     messages.conversation_id AS conversation_id, messages.sender_id AS sender_id, \
     messages.kind AS kind, messages.body AS body, messages.padding AS padding, \
     messages.client_id AS client_id, \
     messages.sent_at AS sent_at, messages.edited_at AS edited_at, \
     messages.delivered_at AS delivered_at, \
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
        let first_unread_id = first_unread_id(pool, &row.id, user_id, request_id).await?;
        let peer_online = row.peer_id.as_deref().is_some_and(&online);
        let presence_visible = match row.peer_id.as_deref() {
            Some(peer_id) => privacy::presence_visible(pool, peer_id, user_id, request_id).await?,
            None => true,
        };
        items.push(row.into_conversation(
            last_message,
            None,
            unread,
            first_unread_id,
            peer_online,
            presence_visible,
        ));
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

/// `POST /api/v1/conversations/self` (M18): идемпотентно открывает личную
/// беседу «Избранное» — direct-диалог пользователя с самим собой.
async fn open_saved(State(state): State<AppState>, auth: AuthUser) -> Result<Response, AppError> {
    let request_id = &auth.request_id;
    let now = now_ms();
    let mut tx = state
        .pool
        .begin()
        .await
        .map_err(|err| db_error(err, request_id, "saved conversation begin"))?;
    let (conversation_id, _created) =
        ensure_direct_conversation(&mut tx, &auth.user.id, &auth.user.id, now, request_id).await?;
    tx.commit()
        .await
        .map_err(|err| db_error(err, request_id, "saved conversation commit"))?;

    let online = |id: &str| state.hub.is_online(id);
    let conversation = conversation_for_user(
        &state.pool,
        &state.storage,
        &conversation_id,
        &auth.user.id,
        request_id,
        &online,
    )
    .await?
    .ok_or_else(|| AppError::internal(request_id.clone()))?;

    Ok((
        StatusCode::OK,
        Json(json!({ "conversation": conversation })),
    )
        .into_response())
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

    // M28: получатель может запретить первое сообщение от не-контакта.
    // Существующая переписка не блокируется — правило касается только
    // создания новой direct-беседы.
    let key = direct_key(&auth.user.id, &peer_id);
    let existing: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM conversations WHERE direct_key = ?")
            .bind(&key)
            .fetch_optional(&state.pool)
            .await
            .map_err(|err| db_error(err, request_id, "conversation existing lookup"))?;
    if existing.is_none()
        && !privacy::is_allowed(
            &state.pool,
            &peer_id,
            &auth.user.id,
            privacy::RULE_MESSAGES,
            request_id,
        )
        .await?
    {
        return Err(AppError::forbidden(request_id.clone()));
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

    let online = |id: &str| state.hub.is_online(id);
    let conversation = conversation_for_user(
        &state.pool,
        &state.storage,
        &conversation_id,
        &auth.user.id,
        request_id,
        &online,
    )
    .await?
    .ok_or_else(|| AppError::internal(request_id.clone()))?;

    let status = if created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((status, Json(json!({ "conversation": conversation }))).into_response())
}

/// Беседа глазами участника: `None`, если беседы нет или пользователь не
/// состоит в ней.
async fn conversation_for_user(
    pool: &SqlitePool,
    storage: &Storage,
    conversation_id: &str,
    user_id: &str,
    request_id: &RequestId,
    online: &(dyn Fn(&str) -> bool + Send + Sync),
) -> Result<Option<Conversation>, AppError> {
    let row: Option<ConversationRow> =
        sqlx::query_as(&format!("{CONVERSATION_SELECT} WHERE c.id = ?"))
            .bind(user_id)
            .bind(conversation_id)
            .fetch_optional(pool)
            .await
            .map_err(|err| db_error(err, request_id, "conversation load"))?;
    let Some(row) = row else {
        return Ok(None);
    };
    let last_message =
        fetch_last_message(pool, storage, &row.id, user_id, request_id, online).await?;
    let pinned_message = match row.pinned_message_id.as_deref() {
        Some(message_id) => {
            pinned_message_for(pool, storage, message_id, user_id, request_id, online).await?
        }
        None => None,
    };
    let unread = unread_count(pool, &row.id, user_id, request_id).await?;
    let first_unread_id = first_unread_id(pool, &row.id, user_id, request_id).await?;
    let is_online = row.peer_id.as_deref().is_some_and(online);
    let presence_visible = match row.peer_id.as_deref() {
        Some(peer_id) => privacy::presence_visible(pool, peer_id, user_id, request_id).await?,
        None => true,
    };
    Ok(Some(row.into_conversation(
        last_message,
        pinned_message,
        unread,
        first_unread_id,
        is_online,
        presence_visible,
    )))
}

#[derive(Debug, Deserialize)]
struct CreateGroupRequest {
    #[serde(default)]
    title: String,
    #[serde(default)]
    member_ids: Vec<String>,
}

/// Публичный профиль в списке участников группы (без online-статуса).
#[derive(Debug, Serialize)]
pub(crate) struct UserBrief {
    pub id: String,
    pub display_name: String,
    pub username: Option<String>,
    pub avatar_url: Option<String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct GroupMember {
    pub user: UserBrief,
    pub role: String,
}

#[derive(Debug, FromRow)]
struct MemberRow {
    id: String,
    display_name: String,
    username: Option<String>,
    avatar_updated_at: Option<i64>,
    role: String,
}

impl MemberRow {
    fn into_member(self) -> GroupMember {
        let avatar_url = self
            .avatar_updated_at
            .map(|_| format!("/api/v1/users/{}/avatar", self.id));
        GroupMember {
            user: UserBrief {
                id: self.id,
                display_name: self.display_name,
                username: self.username,
                avatar_url,
            },
            role: self.role,
        }
    }
}

/// `POST /api/v1/groups`
async fn create_group(
    State(state): State<AppState>,
    auth: AuthUser,
    ApiJson(request): ApiJson<CreateGroupRequest>,
) -> Result<Response, AppError> {
    let request_id = &auth.request_id;
    let title = request.title.trim();
    if title.is_empty() || title.chars().count() > MAX_TITLE_CHARS {
        return Err(AppError::validation_failed(request_id.clone()));
    }

    let member_ids: Vec<String> = unique_ids(
        request
            .member_ids
            .into_iter()
            .map(|id| id.trim().to_string())
            .filter(|id| !id.is_empty() && id != &auth.user.id),
    );
    if member_ids.is_empty() || member_ids.len() > MAX_GROUP_INVITES {
        return Err(AppError::validation_failed(request_id.clone()));
    }

    // Все приглашённые должны существовать и быть активными.
    for member_id in &member_ids {
        if !is_ulid(member_id) {
            return Err(AppError::validation_failed(request_id.clone()));
        }
        let exists: Option<i64> = sqlx::query_scalar(
            "SELECT 1 FROM users WHERE id = ? AND deleted_at IS NULL AND disabled = 0",
        )
        .bind(member_id)
        .fetch_optional(&state.pool)
        .await
        .map_err(|err| db_error(err, request_id, "group member lookup"))?;
        if exists.is_none() {
            return Err(AppError::validation_failed(request_id.clone()));
        }
        // M28: каждый приглашённый сам решает, кто может добавлять его в группы.
        if !privacy::is_allowed(
            &state.pool,
            member_id,
            &auth.user.id,
            privacy::RULE_GROUPS,
            request_id,
        )
        .await?
        {
            return Err(AppError::forbidden(request_id.clone()));
        }
    }

    let conversation_id = new_ulid();
    let system_id = new_ulid();
    let now = now_ms();
    let mut tx = state
        .pool
        .begin()
        .await
        .map_err(|err| db_error(err, request_id, "group begin"))?;

    sqlx::query(
        "INSERT INTO conversations (id, kind, title, created_at, updated_at) \
         VALUES (?, 'group', ?, ?, ?)",
    )
    .bind(&conversation_id)
    .bind(title)
    .bind(now)
    .bind(now)
    .execute(&mut *tx)
    .await
    .map_err(|err| db_error(err, request_id, "group insert"))?;

    sqlx::query(
        "INSERT INTO conversation_members (conversation_id, user_id, last_read_id, role) \
         VALUES (?, ?, ?, 'owner')",
    )
    .bind(&conversation_id)
    .bind(&auth.user.id)
    .bind(&system_id)
    .execute(&mut *tx)
    .await
    .map_err(|err| db_error(err, request_id, "group owner insert"))?;

    for member_id in &member_ids {
        sqlx::query(
            "INSERT INTO conversation_members (conversation_id, user_id, last_read_id, role) \
             VALUES (?, ?, ?, 'member')",
        )
        .bind(&conversation_id)
        .bind(member_id)
        .bind(&system_id)
        .execute(&mut *tx)
        .await
        .map_err(|err| db_error(err, request_id, "group member insert"))?;
    }

    let body = format!("{} создал группу", auth.user.display_name);
    insert_system_message(
        &mut tx,
        &system_id,
        &conversation_id,
        &auth.user.id,
        &body,
        now,
        request_id,
    )
    .await?;

    tx.commit()
        .await
        .map_err(|err| db_error(err, request_id, "group commit"))?;

    broadcast_message(&state, &system_id, request_id).await?;
    broadcast_conversation_updated(&state, &conversation_id, request_id).await?;

    let online = |id: &str| state.hub.is_online(id);
    let conversation = conversation_for_user(
        &state.pool,
        &state.storage,
        &conversation_id,
        &auth.user.id,
        request_id,
        &online,
    )
    .await?
    .ok_or_else(|| AppError::internal(request_id.clone()))?;

    Ok((
        StatusCode::CREATED,
        Json(json!({ "conversation": conversation })),
    )
        .into_response())
}

/// `GET /api/v1/conversations/{id}`
async fn get_conversation(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(conversation_id): Path<String>,
) -> Result<Json<Value>, AppError> {
    let request_id = &auth.request_id;
    ensure_member(&state.pool, &conversation_id, &auth.user.id, request_id).await?;
    let online = |id: &str| state.hub.is_online(id);
    let conversation = conversation_for_user(
        &state.pool,
        &state.storage,
        &conversation_id,
        &auth.user.id,
        request_id,
        &online,
    )
    .await?
    .ok_or_else(|| AppError::not_found(request_id.clone()))?;
    Ok(Json(json!({ "conversation": conversation })))
}

/// `GET /api/v1/conversations/{id}/members`
async fn list_members(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(conversation_id): Path<String>,
) -> Result<Json<Value>, AppError> {
    let request_id = &auth.request_id;
    ensure_member(&state.pool, &conversation_id, &auth.user.id, request_id).await?;
    let rows: Vec<MemberRow> = sqlx::query_as(
        "SELECT u.id AS id, u.display_name AS display_name, u.username AS username, \
         u.avatar_updated_at AS avatar_updated_at, cm.role AS role \
         FROM conversation_members cm JOIN users u ON u.id = cm.user_id \
         WHERE cm.conversation_id = ? \
         ORDER BY CASE cm.role WHEN 'owner' THEN 0 WHEN 'admin' THEN 1 ELSE 2 END, \
                  u.display_name, u.id",
    )
    .bind(&conversation_id)
    .fetch_all(&state.pool)
    .await
    .map_err(|err| db_error(err, request_id, "group members list"))?;
    let items: Vec<GroupMember> = rows.into_iter().map(MemberRow::into_member).collect();
    Ok(Json(json!({ "items": items })))
}

#[derive(Debug, Deserialize)]
struct AddMemberRequest {
    user_id: String,
}

/// `POST /api/v1/conversations/{id}/members`
async fn add_member(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(conversation_id): Path<String>,
    ApiJson(request): ApiJson<AddMemberRequest>,
) -> Result<Response, AppError> {
    let request_id = &auth.request_id;
    let user_id = request.user_id.trim().to_string();
    if user_id.is_empty() || !is_ulid(&user_id) {
        return Err(AppError::validation_failed(request_id.clone()));
    }
    ensure_group(&state.pool, &conversation_id, request_id).await?;
    let actor_role = member_role(&state.pool, &conversation_id, &auth.user.id, request_id).await?;
    if actor_role != "owner" && actor_role != "admin" {
        return Err(AppError::forbidden(request_id.clone()));
    }
    if user_id == auth.user.id {
        return Err(AppError::validation_failed(request_id.clone()));
    }

    let member: Option<MemberRow> = sqlx::query_as(
        "SELECT u.id AS id, u.display_name AS display_name, u.username AS username, \
         u.avatar_updated_at AS avatar_updated_at, 'member' AS role \
         FROM users u WHERE u.id = ? AND u.deleted_at IS NULL AND u.disabled = 0",
    )
    .bind(&user_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|err| db_error(err, request_id, "group add user"))?;
    let Some(member) = member else {
        return Err(AppError::validation_failed(request_id.clone()));
    };

    // M28: добавляемый может ограничить, кто имеет право добавлять его.
    if !privacy::is_allowed(
        &state.pool,
        &user_id,
        &auth.user.id,
        privacy::RULE_GROUPS,
        request_id,
    )
    .await?
    {
        return Err(AppError::forbidden(request_id.clone()));
    }

    let count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM conversation_members WHERE conversation_id = ?")
            .bind(&conversation_id)
            .fetch_one(&state.pool)
            .await
            .map_err(|err| db_error(err, request_id, "group member count"))?;
    if count >= MAX_GROUP_MEMBERS {
        return Err(AppError::validation_failed(request_id.clone()));
    }

    let already: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM conversation_members WHERE conversation_id = ? AND user_id = ?",
    )
    .bind(&conversation_id)
    .bind(&user_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|err| db_error(err, request_id, "group member exists"))?;
    if already.is_some() {
        return Err(AppError::validation_failed(request_id.clone()));
    }

    // Новый участник не получает ворох старых непрочитанных.
    let last_id: Option<String> =
        sqlx::query_scalar("SELECT MAX(id) FROM messages WHERE conversation_id = ?")
            .bind(&conversation_id)
            .fetch_optional(&state.pool)
            .await
            .map_err(|err| db_error(err, request_id, "group last message"))?
            .flatten();

    let system_id = new_ulid();
    let now = now_ms();
    let mut tx = state
        .pool
        .begin()
        .await
        .map_err(|err| db_error(err, request_id, "group add begin"))?;
    sqlx::query(
        "INSERT INTO conversation_members (conversation_id, user_id, last_read_id, role) \
         VALUES (?, ?, ?, 'member')",
    )
    .bind(&conversation_id)
    .bind(&user_id)
    .bind(last_id.as_deref())
    .execute(&mut *tx)
    .await
    .map_err(|err| db_error(err, request_id, "group member add"))?;
    sqlx::query("UPDATE conversations SET updated_at = ? WHERE id = ?")
        .bind(now)
        .bind(&conversation_id)
        .execute(&mut *tx)
        .await
        .map_err(|err| db_error(err, request_id, "group add touch"))?;
    let body = format!("{} добавил {}", auth.user.display_name, member.display_name);
    insert_system_message(
        &mut tx,
        &system_id,
        &conversation_id,
        &auth.user.id,
        &body,
        now,
        request_id,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|err| db_error(err, request_id, "group add commit"))?;

    broadcast_message(&state, &system_id, request_id).await?;
    broadcast_conversation_updated(&state, &conversation_id, request_id).await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "member": member.into_member() })),
    )
        .into_response())
}

/// `DELETE /api/v1/conversations/{id}/members/{user_id}`
async fn remove_member(
    State(state): State<AppState>,
    auth: AuthUser,
    Path((conversation_id, user_id)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    let request_id = &auth.request_id;
    ensure_group(&state.pool, &conversation_id, request_id).await?;
    let actor_role = member_role(&state.pool, &conversation_id, &auth.user.id, request_id).await?;
    let target: Option<(String, String)> = sqlx::query_as(
        "SELECT u.display_name, cm.role FROM conversation_members cm \
         JOIN users u ON u.id = cm.user_id \
         WHERE cm.conversation_id = ? AND cm.user_id = ?",
    )
    .bind(&conversation_id)
    .bind(&user_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|err| db_error(err, request_id, "group remove target"))?;
    let Some((target_name, target_role)) = target else {
        return Err(AppError::not_found(request_id.clone()));
    };

    let leaving = user_id == auth.user.id;
    if leaving {
        // Владелец уходит только из пустой группы: передача владения в MVP
        // не поддерживается. Последний участник удаляет группу целиком.
        if actor_role == "owner" {
            let others: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM conversation_members \
                 WHERE conversation_id = ? AND user_id <> ?",
            )
            .bind(&conversation_id)
            .bind(&auth.user.id)
            .fetch_one(&state.pool)
            .await
            .map_err(|err| db_error(err, request_id, "group leave count"))?;
            if others > 0 {
                return Err(AppError::owner_cannot_leave(request_id.clone()));
            }
        }
    } else {
        if actor_role != "owner" && actor_role != "admin" {
            return Err(AppError::forbidden(request_id.clone()));
        }
        // Админ снимает только member; owner и admin — прерогатива owner.
        if target_role == "owner" || (target_role == "admin" && actor_role != "owner") {
            return Err(AppError::forbidden(request_id.clone()));
        }
    }

    let system_id = new_ulid();
    let now = now_ms();
    let mut tx = state
        .pool
        .begin()
        .await
        .map_err(|err| db_error(err, request_id, "group remove begin"))?;
    sqlx::query("DELETE FROM conversation_members WHERE conversation_id = ? AND user_id = ?")
        .bind(&conversation_id)
        .bind(&user_id)
        .execute(&mut *tx)
        .await
        .map_err(|err| db_error(err, request_id, "group member delete"))?;
    let remaining: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM conversation_members WHERE conversation_id = ?")
            .bind(&conversation_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(|err| db_error(err, request_id, "group remaining"))?;

    let mut targets = conversation_member_ids_tx(&mut tx, &conversation_id, request_id).await?;
    targets.push(auth.user.id.clone());
    targets.push(user_id.clone());

    if remaining == 0 {
        // Последний участник ушёл — пустых групп не оставляем.
        sqlx::query("DELETE FROM conversations WHERE id = ?")
            .bind(&conversation_id)
            .execute(&mut *tx)
            .await
            .map_err(|err| db_error(err, request_id, "group delete"))?;
        tx.commit()
            .await
            .map_err(|err| db_error(err, request_id, "group delete commit"))?;
        broadcast_conversation_updated_to(&state, &conversation_id, &targets);
        return Ok(StatusCode::NO_CONTENT);
    }

    sqlx::query("UPDATE conversations SET updated_at = ? WHERE id = ?")
        .bind(now)
        .bind(&conversation_id)
        .execute(&mut *tx)
        .await
        .map_err(|err| db_error(err, request_id, "group remove touch"))?;
    let body = if leaving {
        format!("{} покинул группу", target_name)
    } else {
        format!("{} удалил {}", auth.user.display_name, target_name)
    };
    insert_system_message(
        &mut tx,
        &system_id,
        &conversation_id,
        &auth.user.id,
        &body,
        now,
        request_id,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|err| db_error(err, request_id, "group remove commit"))?;

    broadcast_message(&state, &system_id, request_id).await?;
    broadcast_conversation_updated_to(&state, &conversation_id, &targets);
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
struct RenameRequest {
    #[serde(default)]
    title: String,
}

/// `PATCH /api/v1/conversations/{id}`
async fn rename_conversation(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(conversation_id): Path<String>,
    ApiJson(request): ApiJson<RenameRequest>,
) -> Result<StatusCode, AppError> {
    let request_id = &auth.request_id;
    let title = request.title.trim();
    if title.is_empty() || title.chars().count() > MAX_TITLE_CHARS {
        return Err(AppError::validation_failed(request_id.clone()));
    }
    ensure_group(&state.pool, &conversation_id, request_id).await?;
    let role = member_role(&state.pool, &conversation_id, &auth.user.id, request_id).await?;
    if role != "owner" && role != "admin" {
        return Err(AppError::forbidden(request_id.clone()));
    }

    let system_id = new_ulid();
    let now = now_ms();
    let mut tx = state
        .pool
        .begin()
        .await
        .map_err(|err| db_error(err, request_id, "group rename begin"))?;
    sqlx::query("UPDATE conversations SET title = ?, updated_at = ? WHERE id = ?")
        .bind(title)
        .bind(now)
        .bind(&conversation_id)
        .execute(&mut *tx)
        .await
        .map_err(|err| db_error(err, request_id, "group rename"))?;
    let body = format!("{} сменил название", auth.user.display_name);
    insert_system_message(
        &mut tx,
        &system_id,
        &conversation_id,
        &auth.user.id,
        &body,
        now,
        request_id,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|err| db_error(err, request_id, "group rename commit"))?;

    broadcast_message(&state, &system_id, request_id).await?;
    broadcast_conversation_updated(&state, &conversation_id, request_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

// --- M14: аватар группы -----------------------------------------------------

/// Итог проверки файла аватара группы.
enum GroupAvatarError {
    TooLarge,
    Invalid,
}

/// Проверяет заголовок и магические байты; возвращает расширение файла.
/// Формат тот же, что у пользовательского аватара, плюс WebP.
fn check_group_avatar(content_type: &str, body: &[u8]) -> Result<&'static str, GroupAvatarError> {
    let declared = content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let expected = match declared.as_str() {
        "image/png" => "png",
        "image/jpeg" => "jpeg",
        "image/webp" => "webp",
        _ => return Err(GroupAvatarError::Invalid),
    };

    if body.len() > GROUP_AVATAR_MAX_BYTES {
        return Err(GroupAvatarError::TooLarge);
    }
    if body.is_empty() {
        return Err(GroupAvatarError::Invalid);
    }

    match detect_group_image(body) {
        Some(detected) if detected == expected => Ok(expected),
        _ => Err(GroupAvatarError::Invalid),
    }
}

/// Сигнатуры PNG, JPEG и WebP (`RIFF....WEBP`).
fn detect_group_image(body: &[u8]) -> Option<&'static str> {
    const PNG: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    if body.starts_with(&PNG) {
        Some("png")
    } else if body.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("jpeg")
    } else if body.len() >= 12 && &body[0..4] == b"RIFF" && &body[8..12] == b"WEBP" {
        Some("webp")
    } else {
        None
    }
}

/// Имя файла аватара группы: версия в имени, чтобы старые блобы перестали
/// использоваться, но не удалялись сразу (чистка — по TTL вручную).
fn group_avatar_path(state: &AppState, conversation_id: &str, version: i64, ext: &str) -> PathBuf {
    avatar_dir(state).join(format!("group-{conversation_id}-{version}.{ext}"))
}

fn group_avatar_io_error(
    err: std::io::Error,
    request_id: &RequestId,
    context: &'static str,
) -> AppError {
    tracing::error!(error = %err, context, "group avatar file error");
    AppError::internal(request_id.clone())
}

/// `PUT /api/v1/conversations/{id}/avatar` — сырые байты картинки.
///
/// Только группы и только owner/admin. Ответ — `{conversation}` с уже
/// обновлённым `avatar_url`; участникам уходит `conversation.updated`.
async fn upload_group_avatar(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(conversation_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, AppError> {
    let request_id = &auth.request_id;
    ensure_group(&state.pool, &conversation_id, request_id).await?;
    let role = member_role(&state.pool, &conversation_id, &auth.user.id, request_id).await?;
    if role != "owner" && role != "admin" {
        return Err(AppError::forbidden(request_id.clone()));
    }

    let content_type = headers
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();

    let ext = match check_group_avatar(content_type, &body) {
        Ok(ext) => ext,
        Err(GroupAvatarError::TooLarge) => {
            return Err(AppError::payload_too_large(request_id.clone()));
        }
        Err(GroupAvatarError::Invalid) => {
            return Err(AppError::validation_failed(request_id.clone()));
        }
    };

    let previous: Option<Option<i64>> =
        sqlx::query_scalar("SELECT avatar_updated_at FROM conversations WHERE id = ?")
            .bind(&conversation_id)
            .fetch_optional(&state.pool)
            .await
            .map_err(|err| db_error(err, request_id, "group avatar lookup"))?;
    // Версия должна меняться даже при двух загрузках в одну миллисекунду.
    let version = now_ms().max(previous.flatten().unwrap_or(0).saturating_add(1));

    let dir = avatar_dir(&state);
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|err| group_avatar_io_error(err, request_id, "group avatar dir"))?;

    let path = group_avatar_path(&state, &conversation_id, version, ext);
    let tmp = path.with_extension(format!("{ext}.tmp"));
    tokio::fs::write(&tmp, &body)
        .await
        .map_err(|err| group_avatar_io_error(err, request_id, "group avatar write"))?;
    tokio::fs::rename(&tmp, &path)
        .await
        .map_err(|err| group_avatar_io_error(err, request_id, "group avatar rename"))?;

    sqlx::query("UPDATE conversations SET avatar_updated_at = ? WHERE id = ?")
        .bind(version)
        .bind(&conversation_id)
        .execute(&state.pool)
        .await
        .map_err(|err| db_error(err, request_id, "group avatar update"))?;

    broadcast_conversation_updated(&state, &conversation_id, request_id).await?;

    let online = |id: &str| state.hub.is_online(id);
    let conversation = conversation_for_user(
        &state.pool,
        &state.storage,
        &conversation_id,
        &auth.user.id,
        request_id,
        &online,
    )
    .await?
    .ok_or_else(|| AppError::not_found(request_id.clone()))?;

    Ok(Json(json!({ "conversation": conversation })))
}

/// `DELETE /api/v1/conversations/{id}/avatar` — только owner/admin.
///
/// Сбрасывает `avatar_updated_at`; файл остаётся до TTL-чистки.
async fn delete_group_avatar(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(conversation_id): Path<String>,
) -> Result<StatusCode, AppError> {
    let request_id = &auth.request_id;
    ensure_group(&state.pool, &conversation_id, request_id).await?;
    let role = member_role(&state.pool, &conversation_id, &auth.user.id, request_id).await?;
    if role != "owner" && role != "admin" {
        return Err(AppError::forbidden(request_id.clone()));
    }

    sqlx::query("UPDATE conversations SET avatar_updated_at = NULL WHERE id = ?")
        .bind(&conversation_id)
        .execute(&state.pool)
        .await
        .map_err(|err| db_error(err, request_id, "group avatar delete"))?;

    broadcast_conversation_updated(&state, &conversation_id, request_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/v1/conversations/{id}/avatar` — картинка группы с кэшем.
///
/// Доступ публичный, как у аватаров пользователей: `<img>` в Tauri не несёт
/// cookie, а путь содержит ULID группы. Менять файл может только owner/admin.
async fn group_avatar(
    State(state): State<AppState>,
    Extension(request_id): Extension<RequestId>,
    Path(conversation_id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let row: Option<(String, Option<i64>)> =
        sqlx::query_as("SELECT kind, avatar_updated_at FROM conversations WHERE id = ?")
            .bind(&conversation_id)
            .fetch_optional(&state.pool)
            .await
            .map_err(|err| db_error(err, &request_id, "group avatar read lookup"))?;

    let Some((kind, Some(version))) = row else {
        return Err(AppError::not_found(request_id));
    };
    if kind != "group" {
        return Err(AppError::not_found(request_id));
    }

    let mut found: Option<(String, Vec<u8>)> = None;
    for (ext, mime) in [
        ("png", "image/png"),
        ("jpeg", "image/jpeg"),
        ("webp", "image/webp"),
    ] {
        let path = group_avatar_path(&state, &conversation_id, version, ext);
        match tokio::fs::read(&path).await {
            Ok(bytes) => {
                found = Some((mime.to_string(), bytes));
                break;
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(group_avatar_io_error(err, &request_id, "group avatar read")),
        }
    }

    let Some((mime, bytes)) = found else {
        return Err(AppError::not_found(request_id));
    };

    let etag = format!("\"{version}\"");
    if headers
        .get(IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.trim() == etag)
    {
        return Response::builder()
            .status(StatusCode::NOT_MODIFIED)
            .header(CACHE_CONTROL, GROUP_AVATAR_CACHE_CONTROL)
            .header(ETAG, etag)
            .body(Body::empty())
            .map_err(|err| {
                tracing::error!(error = %err, "group avatar response");
                AppError::internal(request_id.clone())
            });
    }

    Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, mime)
        .header(CACHE_CONTROL, GROUP_AVATAR_CACHE_CONTROL)
        .header(ETAG, etag)
        .body(Body::from(bytes))
        .map_err(|err| {
            tracing::error!(error = %err, "group avatar response");
            AppError::internal(request_id.clone())
        })
}

/// Групповые операции доступны только для `kind='group'`.
async fn ensure_group(
    pool: &SqlitePool,
    conversation_id: &str,
    request_id: &RequestId,
) -> Result<(), AppError> {
    if conversation_kind(pool, conversation_id, request_id).await? == "group" {
        Ok(())
    } else {
        Err(AppError::validation_failed(request_id.clone()))
    }
}

async fn member_role(
    pool: &SqlitePool,
    conversation_id: &str,
    user_id: &str,
    request_id: &RequestId,
) -> Result<String, AppError> {
    let role: Option<String> = sqlx::query_scalar(
        "SELECT role FROM conversation_members WHERE conversation_id = ? AND user_id = ?",
    )
    .bind(conversation_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
    .map_err(|err| db_error(err, request_id, "member role"))?;
    role.ok_or_else(|| AppError::not_found(request_id.clone()))
}

async fn conversation_member_ids_tx(
    conn: &mut SqliteConnection,
    conversation_id: &str,
    request_id: &RequestId,
) -> Result<Vec<String>, AppError> {
    sqlx::query_scalar("SELECT user_id FROM conversation_members WHERE conversation_id = ?")
        .bind(conversation_id)
        .fetch_all(conn)
        .await
        .map_err(|err| db_error(err, request_id, "conversation members"))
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
    let items = hydrate_messages(
        &state.pool,
        &state.storage,
        rows,
        Some(&auth.user.id),
        request_id,
        &online,
    )
    .await?;
    Ok(Json(json!({ "items": items, "has_more": has_more })))
}

#[derive(Debug, Deserialize)]
struct SearchQuery {
    #[serde(default)]
    q: Option<String>,
    #[serde(default)]
    conversation_id: Option<String>,
    #[serde(default)]
    before: Option<String>,
    #[serde(default)]
    limit: Option<String>,
}

#[derive(Debug, FromRow)]
struct SearchRow {
    id: String,
    conversation_id: String,
    sent_at: i64,
    sender_id: String,
    sender_name: String,
    body: Vec<u8>,
}

/// Фразовый запрос FTS5: кавычки внутри строки удваиваются. `None` — в
/// запросе нет ни одного токена (только пунктуация), искать нечего.
fn fts_phrase(raw: &str) -> Option<String> {
    if !raw.chars().any(char::is_alphanumeric) {
        return None;
    }
    Some(format!("\"{}\"", raw.replace('"', "\"\"")))
}

/// Байтовые границы слов: то же деление, что у токенизатора unicode61
/// (буквы и цифры — токен, остальное — разделитель).
fn word_ranges(text: &str) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut start = None;
    for (index, ch) in text.char_indices() {
        if ch.is_alphanumeric() {
            start.get_or_insert(index);
        } else if let Some(begin) = start.take() {
            ranges.push((begin, index));
        }
    }
    if let Some(begin) = start {
        ranges.push((begin, text.len()));
    }
    ranges
}

/// Аналог `snippet(messages_fts, ...)`: contentless-таблица не хранит текст,
/// поэтому окно вокруг совпадения собирается из `messages.body`.
fn search_snippet(body: &[u8], query: &str) -> String {
    let text = String::from_utf8_lossy(body);
    let ranges = word_ranges(&text);
    if ranges.is_empty() {
        return String::new();
    }
    let query_tokens: Vec<String> = word_ranges(query)
        .iter()
        .map(|(start, end)| query[*start..*end].to_lowercase())
        .collect();
    let lower: Vec<String> = ranges
        .iter()
        .map(|(start, end)| text[*start..*end].to_lowercase())
        .collect();
    let match_at = (0..ranges.len()).find(|&index| {
        index + query_tokens.len() <= ranges.len()
            && query_tokens
                .iter()
                .enumerate()
                .all(|(offset, token)| lower[index + offset] == *token)
    });

    let (start, end) = match match_at {
        Some(index) => {
            let mut start = index.saturating_sub(SEARCH_SNIPPET_TOKENS / 2);
            let mut end = (start + SEARCH_SNIPPET_TOKENS).min(ranges.len());
            if index + query_tokens.len() > end {
                end = (index + query_tokens.len()).min(ranges.len());
                start = end.saturating_sub(SEARCH_SNIPPET_TOKENS);
            }
            (start, end)
        }
        None => (0, ranges.len().min(SEARCH_SNIPPET_TOKENS)),
    };
    let (match_start, match_end) =
        match_at.map_or((0, 0), |index| (index, index + query_tokens.len()));

    let mut snippet = String::new();
    if start > 0 {
        snippet.push('…');
    }
    for (index, (word_start, word_end)) in ranges.iter().enumerate().take(end).skip(start) {
        if index > start {
            snippet.push(' ');
        }
        let word = &text[*word_start..*word_end];
        if index >= match_start && index < match_end {
            snippet.push('«');
            snippet.push_str(word);
            snippet.push('»');
        } else {
            snippet.push_str(word);
        }
    }
    if end < ranges.len() {
        snippet.push('…');
    }
    snippet
}

/// `GET /api/v1/messages/search`
///
/// Ищет только по беседам, где пользователь участник. Сообщения из чужой
/// беседы дают пустой результат, а не ошибку: поиск не подтверждает
/// существование чужих бесед.
async fn search_messages(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(query): Query<SearchQuery>,
) -> Result<Json<Value>, AppError> {
    let request_id = &auth.request_id;
    let raw = query.q.as_deref().unwrap_or_default().trim();
    if !(SEARCH_MIN_QUERY_CHARS..=SEARCH_MAX_QUERY_CHARS).contains(&raw.chars().count()) {
        return Err(AppError::validation_failed(request_id.clone()));
    }

    let limit = match query.limit.as_deref() {
        None => SEARCH_DEFAULT_LIMIT,
        Some(raw) => {
            let parsed = raw
                .parse::<i64>()
                .map_err(|_| AppError::limit_out_of_range(request_id.clone()))?;
            if !(1..=SEARCH_MAX_LIMIT).contains(&parsed) {
                return Err(AppError::limit_out_of_range(request_id.clone()));
            }
            parsed
        }
    };

    let conversation_id = query
        .conversation_id
        .as_deref()
        .map(|raw| {
            if is_ulid(raw) {
                Ok(raw.to_string())
            } else {
                Err(AppError::validation_failed(request_id.clone()))
            }
        })
        .transpose()?;
    let before = query
        .before
        .as_deref()
        .map(|raw| parse_cursor(raw, request_id))
        .transpose()?;

    let Some(fts) = fts_phrase(raw) else {
        return Ok(Json(json!({ "items": [], "has_more": false })));
    };

    let fetch = limit + 1;
    let mut rows: Vec<SearchRow> = sqlx::query_as(
        "SELECT m.id AS id, m.conversation_id AS conversation_id, \
         m.sent_at AS sent_at, m.sender_id AS sender_id, \
         u.display_name AS sender_name, m.body AS body \
         FROM messages_fts \
         JOIN messages m ON m.rowid = messages_fts.rowid \
         JOIN conversation_members cm ON cm.conversation_id = m.conversation_id \
         JOIN users u ON u.id = m.sender_id \
         WHERE messages_fts MATCH ? \
           AND cm.user_id = ? \
           AND m.kind NOT IN ('system', 'event', 'geo', 'poll', 'contact') \
           AND m.deleted_at IS NULL \
           AND NOT EXISTS (SELECT 1 FROM message_hidden h \
                           WHERE h.message_id = m.id AND h.user_id = ?) \
           AND (? IS NULL OR m.conversation_id = ?) \
           AND (? IS NULL OR m.id < ?) \
         ORDER BY m.id DESC LIMIT ?",
    )
    .bind(&fts)
    .bind(&auth.user.id)
    .bind(&auth.user.id)
    .bind(conversation_id.as_deref())
    .bind(conversation_id.as_deref())
    .bind(before.as_deref())
    .bind(before.as_deref())
    .bind(fetch)
    .fetch_all(&state.pool)
    .await
    .map_err(|err| db_error(err, request_id, "message search"))?;

    let has_more = rows.len() as i64 > limit;
    if has_more {
        rows.truncate(limit as usize);
    }
    let items: Vec<Value> = rows
        .into_iter()
        .map(|row| {
            json!({
                "id": row.id,
                "conversation_id": row.conversation_id,
                "sent_at": row.sent_at,
                "sender_id": row.sender_id,
                "sender_name": row.sender_name,
                "snippet": search_snippet(&row.body, raw),
            })
        })
        .collect();
    Ok(Json(json!({ "items": items, "has_more": has_more })))
}

#[derive(Debug, Deserialize)]
struct SendMessageRequest {
    client_id: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    kind: Option<String>,
    /// JSON-объект для `kind` из `event|geo|poll|contact`.
    #[serde(default)]
    payload: Option<Value>,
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

/// Непустая строка разумного размера: `title`, `question`, опция опроса.
fn required_text(
    value: Option<&Value>,
    max: usize,
    request_id: &RequestId,
) -> Result<String, AppError> {
    let raw = value
        .and_then(Value::as_str)
        .ok_or_else(|| AppError::validation_failed(request_id.clone()))?;
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().count() > max {
        return Err(AppError::validation_failed(request_id.clone()));
    }
    Ok(trimmed.to_string())
}

/// Необязательная строка: `null`/пустая → `None`, иначе предел `max`.
fn optional_text(
    value: Option<&Value>,
    max: usize,
    request_id: &RequestId,
) -> Result<Option<String>, AppError> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(raw)) => {
            let trimmed = raw.trim();
            if trimmed.chars().count() > max {
                return Err(AppError::validation_failed(request_id.clone()));
            }
            if trimmed.is_empty() {
                Ok(None)
            } else {
                Ok(Some(trimmed.to_string()))
            }
        }
        _ => Err(AppError::validation_failed(request_id.clone())),
    }
}

/// Проверяет payload по схеме типа и возвращает канонический JSON в байтах.
/// В БД попадают только поля схемы, лишние ключи отбрасываются.
async fn validate_object_payload(
    pool: &SqlitePool,
    kind: &str,
    payload: &Value,
    request_id: &RequestId,
) -> Result<Vec<u8>, AppError> {
    // Сырой payload тоже ограничен 4 КиБ: лишние ключи не дают обойти лимит.
    let raw =
        serde_json::to_vec(payload).map_err(|_| AppError::validation_failed(request_id.clone()))?;
    if raw.len() > MAX_OBJECT_BODY {
        return Err(AppError::validation_failed(request_id.clone()));
    }
    let object = payload
        .as_object()
        .ok_or_else(|| AppError::validation_failed(request_id.clone()))?;

    let value = match kind {
        "event" => {
            let title = required_text(object.get("title"), MAX_OBJECT_TITLE, request_id)?;
            let starts_at = object
                .get("starts_at")
                .and_then(Value::as_i64)
                .filter(|value| *value > 0)
                .ok_or_else(|| AppError::validation_failed(request_id.clone()))?;
            let ends_at = match object.get("ends_at") {
                None | Some(Value::Null) => None,
                Some(raw) => Some(
                    raw.as_i64()
                        .filter(|value| *value >= starts_at)
                        .ok_or_else(|| AppError::validation_failed(request_id.clone()))?,
                ),
            };
            let location = optional_text(object.get("location"), MAX_OBJECT_TEXT, request_id)?;
            let note = optional_text(object.get("note"), MAX_OBJECT_TEXT, request_id)?;
            json!({
                "title": title,
                "starts_at": starts_at,
                "ends_at": ends_at,
                "location": location,
                "note": note,
            })
        }
        "geo" => {
            let lat = object
                .get("lat")
                .and_then(Value::as_f64)
                .filter(|value| value.is_finite() && (-90.0..=90.0).contains(value))
                .ok_or_else(|| AppError::validation_failed(request_id.clone()))?;
            let lon = object
                .get("lon")
                .and_then(Value::as_f64)
                .filter(|value| value.is_finite() && (-180.0..=180.0).contains(value))
                .ok_or_else(|| AppError::validation_failed(request_id.clone()))?;
            let label = optional_text(object.get("label"), MAX_OBJECT_TEXT, request_id)?;
            json!({ "lat": lat, "lon": lon, "label": label })
        }
        "poll" => {
            let question = required_text(object.get("question"), MAX_OBJECT_TEXT, request_id)?;
            let options = object
                .get("options")
                .and_then(Value::as_array)
                .ok_or_else(|| AppError::validation_failed(request_id.clone()))?;
            if !(MIN_POLL_OPTIONS..=MAX_POLL_OPTIONS).contains(&options.len()) {
                return Err(AppError::validation_failed(request_id.clone()));
            }
            let mut seen = HashSet::new();
            let mut normalized = Vec::with_capacity(options.len());
            for option in options {
                let text = required_text(Some(option), MAX_POLL_OPTION, request_id)?;
                if !seen.insert(text.clone()) {
                    return Err(AppError::validation_failed(request_id.clone()));
                }
                normalized.push(text);
            }
            let multiple = match object.get("multiple") {
                None | Some(Value::Null) => false,
                Some(Value::Bool(value)) => *value,
                Some(_) => return Err(AppError::validation_failed(request_id.clone())),
            };
            json!({ "question": question, "options": normalized, "multiple": multiple })
        }
        "contact" => {
            let user_id = required_text(object.get("user_id"), 64, request_id)?;
            if !is_ulid(&user_id) {
                return Err(AppError::validation_failed(request_id.clone()));
            }
            let exists: Option<i64> =
                sqlx::query_scalar("SELECT 1 FROM users WHERE id = ? AND deleted_at IS NULL")
                    .bind(&user_id)
                    .fetch_optional(pool)
                    .await
                    .map_err(|err| db_error(err, request_id, "contact user"))?;
            if exists.is_none() {
                return Err(AppError::validation_failed(request_id.clone()));
            }
            json!({ "user_id": user_id })
        }
        _ => return Err(AppError::validation_failed(request_id.clone())),
    };

    let bytes = serde_json::to_vec(&value).map_err(|_| AppError::internal(request_id.clone()))?;
    if bytes.len() > MAX_OBJECT_BODY {
        return Err(AppError::validation_failed(request_id.clone()));
    }
    Ok(bytes)
}

const ATTACHMENT_LOOKUP_SELECT: &str = "SELECT a.id AS id, a.name AS name, a.mime AS mime, \
     a.size AS size, a.kind AS kind, a.width AS width, a.height AS height, \
     a.duration_ms AS duration_ms, a.waveform AS waveform, a.blob_sha AS blob_sha, \
     a.owner_id AS owner_id, a.message_id AS message_id, \
     b.sha256 AS blob_present, t.sha256 AS thumb_present \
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
    waveform: Option<String>,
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
                waveform: self
                    .waveform
                    .and_then(|raw| serde_json::from_str::<Vec<i64>>(&raw).ok()),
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
    waveform: Option<String>,
}

/// M24: публичная форма стикера в `payload`. `id` — исходный стикер (для
/// повторной отправки из истории), остальное — из привязанного вложения,
/// чтобы картинка пережила удаление стикера из набора.
fn sticker_payload(body: &[u8], attachments: &[Attachment], deleted: bool) -> Option<Value> {
    if deleted {
        return None;
    }
    let stored: Value = serde_json::from_slice(body).ok()?;
    let sticker_id = stored.get("sticker_id")?.as_str()?;
    let attachment = attachments.first()?;
    let sha = attachment.blob_sha();
    let (width, height) = attachment.dimensions();
    Some(json!({
        "sticker": {
            "id": sticker_id,
            "blob_sha": sha,
            "url": format!("/api/v1/blobs/{sha}"),
            "width": width,
            "height": height,
        }
    }))
}

/// Распарсенный объект для типизированных сообщений. У `text`, медиа и
/// `system` payload нет.
fn object_payload(kind: &str, body: &[u8], deleted: bool) -> Option<Value> {
    if deleted || !is_object_kind(kind) {
        return None;
    }
    serde_json::from_slice(body).ok()
}

/// Схлопывает пробелы и обрезает строку до 120 символов.
fn collapse_excerpt(text: &str) -> String {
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

/// Подпись объекта: «Событие: …», «Геоточка: …», «Опрос: …», «Контакт: …».
fn object_excerpt(kind: &str, payload: &Value, contact_name: Option<&str>) -> Option<String> {
    let excerpt = match kind {
        "event" => format!("Событие: {}", payload.get("title")?.as_str()?),
        "geo" => {
            let label = payload.get("label").and_then(Value::as_str);
            match label.filter(|value| !value.is_empty()) {
                Some(label) => format!("Геоточка: {label}"),
                None => {
                    let lat = payload.get("lat")?.as_f64()?;
                    let lon = payload.get("lon")?.as_f64()?;
                    format!("Геоточка: {lat}, {lon}")
                }
            }
        }
        "poll" => format!("Опрос: {}", payload.get("question")?.as_str()?),
        "contact" => {
            let user_id = payload.get("user_id")?.as_str()?;
            format!("Контакт: {}", contact_name.unwrap_or(user_id))
        }
        _ => return None,
    };
    Some(excerpt)
}

/// Подпись сообщения для DTO и цитаты ответа.
fn message_excerpt(kind: &str, body: &[u8], deleted: bool, contact_name: Option<&str>) -> String {
    if deleted {
        return String::new();
    }
    if kind == "sticker" {
        return "Стикер".to_string();
    }
    if let Some(payload) = object_payload(kind, body, false) {
        if let Some(excerpt) = object_excerpt(kind, &payload, contact_name) {
            return excerpt.chars().take(120).collect();
        }
    }
    collapse_excerpt(&String::from_utf8_lossy(body))
}

fn unique_ids(ids: impl Iterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    ids.filter(|id| seen.insert(id.clone())).collect()
}

/// Публичные имена пользователей по id: для подписи контакта и payload.
async fn display_names_for(
    pool: &SqlitePool,
    ids: &[String],
    request_id: &RequestId,
) -> Result<HashMap<String, String>, AppError> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let placeholders = vec!["?"; ids.len()].join(", ");
    let sql = format!("SELECT id, display_name FROM users WHERE id IN ({placeholders})");
    let mut query = sqlx::query_as::<_, (String, String)>(&sql);
    for id in ids {
        query = query.bind(id);
    }
    let rows = query
        .fetch_all(pool)
        .await
        .map_err(|err| db_error(err, request_id, "display names"))?;
    Ok(rows.into_iter().collect())
}

/// id контактов из набора тел сообщений: нужны для подписи «Контакт: имя».
fn contact_ids_for<'a>(items: impl Iterator<Item = (&'a str, &'a [u8], bool)>) -> Vec<String> {
    unique_ids(items.filter_map(|(kind, body, deleted)| {
        if deleted || kind != "contact" {
            return None;
        }
        let payload: Value = serde_json::from_slice(body).ok()?;
        payload
            .get("user_id")
            .and_then(Value::as_str)
            .map(str::to_string)
    }))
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
    let contact_ids = contact_ids_for(rows.iter().map(|row| {
        (
            row.kind.as_str(),
            row.body.as_slice(),
            row.deleted_at.is_some(),
        )
    }));
    let contact_names = display_names_for(pool, &contact_ids, request_id).await?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let deleted = row.deleted_at.is_some();
            let contact_name = row
                .kind
                .eq("contact")
                .then(|| {
                    object_payload("contact", &row.body, false)
                        .and_then(|payload| {
                            payload
                                .get("user_id")
                                .and_then(Value::as_str)
                                .map(str::to_string)
                        })
                        .and_then(|id| contact_names.get(&id).cloned())
                })
                .flatten();
            let excerpt = message_excerpt(&row.kind, &row.body, deleted, contact_name.as_deref());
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
/// `viewer_id` нужен для `poll.my_vote`; в широковещательных кадрах его нет.
async fn hydrate_messages(
    pool: &SqlitePool,
    storage: &Storage,
    rows: Vec<MessageRow>,
    viewer_id: Option<&str>,
    request_id: &RequestId,
    online: &(dyn Fn(&str) -> bool + Send + Sync),
) -> Result<Vec<Message>, AppError> {
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<String> = rows.iter().map(|row| row.id.clone()).collect();
    let mut attachments = attachments_for(pool, storage, &ids, request_id).await?;
    let reply_ids = unique_ids(rows.iter().filter_map(|row| row.reply_to_id.clone()));
    let mut user_ids: Vec<String> = rows.iter().map(|row| row.sender_id.clone()).collect();
    user_ids.extend(rows.iter().filter_map(|row| row.forwarded_from.clone()));
    let user_ids = unique_ids(user_ids.into_iter());
    let reply_refs = reply_refs_for(pool, &reply_ids, request_id).await?;
    let mut users = users_public_for(pool, &user_ids, request_id, online).await?;
    if let Some(viewer) = viewer_id {
        for (id, user) in users.iter_mut() {
            if !privacy::presence_visible(pool, id, viewer, request_id).await? {
                user.online = false;
                user.last_seen = None;
            }
        }
    }
    let contact_ids = contact_ids_for(rows.iter().map(|row| {
        (
            row.kind.as_str(),
            row.body.as_slice(),
            row.deleted_at.is_some(),
        )
    }));
    let contact_names = display_names_for(pool, &contact_ids, request_id).await?;
    let message_mentions = mentions_for_rows(pool, &rows, request_id).await?;

    let mut messages: Vec<Message> = rows
        .into_iter()
        .map(|row| {
            let row_attachments = attachments.remove(&row.id).unwrap_or_default();
            let mentions = message_mentions.get(&row.id).cloned().unwrap_or_default();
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
            let sender = users.get(&row.sender_id).cloned();
            let contact_name = row
                .kind
                .eq("contact")
                .then(|| {
                    object_payload("contact", &row.body, false)
                        .and_then(|payload| {
                            payload
                                .get("user_id")
                                .and_then(Value::as_str)
                                .map(str::to_string)
                        })
                        .and_then(|id| contact_names.get(&id).cloned())
                })
                .flatten();
            Message::from_row(
                row,
                row_attachments,
                reply_to,
                forwarded_from,
                sender,
                contact_name.as_deref(),
                mentions,
            )
        })
        .collect();
    attach_poll_states(pool, &mut messages, viewer_id, request_id).await?;
    attach_attendance_states(pool, &mut messages, viewer_id, request_id).await?;
    if let Some(viewer) = viewer_id {
        let mut cache = privacy::ForwardCache::new(viewer);
        for message in &mut messages {
            let author = message
                .forwarded_from
                .as_ref()
                .map(|user| user.id.as_str())
                .unwrap_or(message.sender_id.as_str());
            let allowed = if author == viewer {
                true
            } else {
                cache.check(pool, author, request_id).await?
            };
            message.can_forward = allowed;
        }
    }
    Ok(messages)
}

/// Минимальная и максимальная длина публичного ника (`[a-z0-9_]`).
const MENTION_MIN_LEN: usize = 3;
const MENTION_MAX_LEN: usize = 24;

/// Ники из `@упоминаний`: только после пробела или в начале строки.
///
/// Это отсекает `email@example.com` (перед `@` буква) и `@` внутри ссылок
/// (`https://host/@user` — перед `@` слэш). Ники приводятся к нижнему регистру
/// и дедуплицируются.
fn mention_handles(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    let mut prev: Option<char> = None;
    let mut chars = text.char_indices().peekable();

    while let Some((_, ch)) = chars.next() {
        let after_space = prev.is_none_or(char::is_whitespace);
        let mut last = ch;

        if ch == '@' && after_space {
            let mut handle = String::new();
            let mut too_long = false;
            while let Some(&(_, next)) = chars.peek() {
                let allowed = next.is_ascii_alphanumeric() || next == '_';
                if !allowed {
                    break;
                }
                chars.next();
                last = next;
                if handle.len() < MENTION_MAX_LEN {
                    handle.push(next.to_ascii_lowercase());
                } else {
                    too_long = true;
                }
            }
            if !too_long && handle.len() >= MENTION_MIN_LEN && seen.insert(handle.clone()) {
                found.push(handle);
            }
        }

        prev = Some(last);
    }

    found
}

/// `mentions` для страницы сообщений: только группы и текстовые сообщения.
/// Возвращает id упомянутых участников; неизвестные ники пропускаются.
async fn mentions_for_rows(
    pool: &SqlitePool,
    rows: &[MessageRow],
    request_id: &RequestId,
) -> Result<HashMap<String, Vec<String>>, AppError> {
    let mut result = HashMap::new();
    let conversation_ids = unique_ids(rows.iter().map(|row| row.conversation_id.clone()));
    if conversation_ids.is_empty() {
        return Ok(result);
    }

    let placeholders = vec!["?"; conversation_ids.len()].join(", ");
    let sql =
        format!("SELECT id FROM conversations WHERE kind = 'group' AND id IN ({placeholders})");
    let mut query = sqlx::query_scalar::<_, String>(&sql);
    for id in &conversation_ids {
        query = query.bind(id);
    }
    let group_ids: HashSet<String> = query
        .fetch_all(pool)
        .await
        .map_err(|err| db_error(err, request_id, "mention conversations"))?
        .into_iter()
        .collect();
    if group_ids.is_empty() {
        return Ok(result);
    }

    for conversation_id in group_ids {
        let usernames: Vec<(String, String)> = sqlx::query_as(
            "SELECT u.id AS id, u.username AS username FROM conversation_members cm \
             JOIN users u ON u.id = cm.user_id \
             WHERE cm.conversation_id = ? AND u.username IS NOT NULL AND u.username <> ''",
        )
        .bind(&conversation_id)
        .fetch_all(pool)
        .await
        .map_err(|err| db_error(err, request_id, "mention members"))?;
        if usernames.is_empty() {
            continue;
        }

        let by_username: HashMap<String, String> = usernames
            .into_iter()
            .map(|(id, username)| (username.to_ascii_lowercase(), id))
            .collect();

        for row in rows.iter().filter(|row| {
            row.conversation_id == conversation_id && row.kind == "text" && row.deleted_at.is_none()
        }) {
            let text = String::from_utf8_lossy(&row.body);
            let ids: Vec<String> = mention_handles(&text)
                .into_iter()
                .filter_map(|handle| by_username.get(&handle).cloned())
                .collect();
            if !ids.is_empty() {
                result.insert(row.id.clone(), ids);
            }
        }
    }

    Ok(result)
}

/// Дополняет опросы счётчиками и голосом текущего пользователя.
async fn attach_poll_states(
    pool: &SqlitePool,
    messages: &mut [Message],
    viewer_id: Option<&str>,
    request_id: &RequestId,
) -> Result<(), AppError> {
    let poll_ids: Vec<String> = messages
        .iter()
        .filter(|message| message.kind == "poll" && message.payload.is_some())
        .map(|message| message.id.clone())
        .collect();
    if poll_ids.is_empty() {
        return Ok(());
    }
    let placeholders = vec!["?"; poll_ids.len()].join(", ");

    let counts_sql = format!(
        "SELECT message_id, option_index, COUNT(*) FROM poll_votes \
         WHERE message_id IN ({placeholders}) GROUP BY message_id, option_index"
    );
    let mut query = sqlx::query_as::<_, (String, i64, i64)>(&counts_sql);
    for id in &poll_ids {
        query = query.bind(id);
    }
    let counts = query
        .fetch_all(pool)
        .await
        .map_err(|err| db_error(err, request_id, "poll counts"))?;

    let mut my_votes: HashMap<String, Vec<i64>> = HashMap::new();
    if let Some(viewer_id) = viewer_id {
        let sql = format!(
            "SELECT message_id, option_index FROM poll_votes \
             WHERE user_id = ? AND message_id IN ({placeholders}) \
             ORDER BY option_index"
        );
        let mut query = sqlx::query_as::<_, (String, i64)>(&sql).bind(viewer_id);
        for id in &poll_ids {
            query = query.bind(id);
        }
        let rows = query
            .fetch_all(pool)
            .await
            .map_err(|err| db_error(err, request_id, "poll my votes"))?;
        for (message_id, option_index) in rows {
            my_votes.entry(message_id).or_default().push(option_index);
        }
    }

    let mut by_message: HashMap<String, Vec<(i64, i64)>> = HashMap::new();
    for (message_id, option_index, count) in counts {
        by_message
            .entry(message_id)
            .or_default()
            .push((option_index, count));
    }

    for message in messages.iter_mut().filter(|message| message.kind == "poll") {
        let Some(options) = message
            .payload
            .as_ref()
            .and_then(|payload| payload.get("options"))
            .and_then(Value::as_array)
        else {
            continue;
        };
        let mut votes = vec![0i64; options.len()];
        if let Some(rows) = by_message.get(&message.id) {
            for (option_index, count) in rows {
                if let Some(slot) = votes.get_mut(*option_index as usize) {
                    *slot = *count;
                }
            }
        }
        let total = votes.iter().sum();
        let my_vote = my_votes.remove(&message.id).unwrap_or_default();
        message.poll = Some(PollState {
            votes,
            total,
            my_vote,
        });
    }
    Ok(())
}

/// M27: счётчик участия и голос зрителя для `kind='event'`.
async fn attach_attendance_states(
    pool: &SqlitePool,
    messages: &mut [Message],
    viewer_id: Option<&str>,
    request_id: &RequestId,
) -> Result<(), AppError> {
    let event_ids: Vec<String> = messages
        .iter()
        .filter(|message| message.kind == "event")
        .map(|message| message.id.clone())
        .collect();
    if event_ids.is_empty() {
        return Ok(());
    }
    let placeholders = vec!["?"; event_ids.len()].join(", ");

    let counts_sql = format!(
        "SELECT message_id, COUNT(*) FROM event_attendees \
         WHERE status = 'going' AND message_id IN ({placeholders}) \
         GROUP BY message_id"
    );
    let mut query = sqlx::query_as::<_, (String, i64)>(&counts_sql);
    for id in &event_ids {
        query = query.bind(id);
    }
    let counts: HashMap<String, i64> = query
        .fetch_all(pool)
        .await
        .map_err(|err| db_error(err, request_id, "event attendance counts"))?
        .into_iter()
        .collect();

    let mut my_status: HashMap<String, String> = HashMap::new();
    if let Some(viewer_id) = viewer_id {
        let sql = format!(
            "SELECT message_id, status FROM event_attendees \
             WHERE user_id = ? AND message_id IN ({placeholders})"
        );
        let mut query = sqlx::query_as::<_, (String, String)>(&sql).bind(viewer_id);
        for id in &event_ids {
            query = query.bind(id);
        }
        my_status = query
            .fetch_all(pool)
            .await
            .map_err(|err| db_error(err, request_id, "event my attendance"))?
            .into_iter()
            .collect();
    }

    for message in messages
        .iter_mut()
        .filter(|message| message.kind == "event")
    {
        message.attendance = Some(AttendanceState {
            count: counts.get(&message.id).copied().unwrap_or(0),
            my_status: my_status.get(&message.id).cloned(),
        });
    }
    Ok(())
}

/// Собирает сообщение с полным набором вложений (для одной строки).
async fn message_from_row(
    pool: &SqlitePool,
    storage: &Storage,
    row: MessageRow,
    viewer_id: Option<&str>,
    request_id: &RequestId,
    online: &(dyn Fn(&str) -> bool + Send + Sync),
) -> Result<Message, AppError> {
    let mut messages =
        hydrate_messages(pool, storage, vec![row], viewer_id, request_id, online).await?;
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
            if trimmed.is_empty() || trimmed.len() > MAX_KIND_LEN || trimmed == "system" {
                return Err(AppError::validation_failed(request_id.clone()));
            }
            Some(trimmed)
        }
    };
    // payload допустим только вместе с одним из типов-объектов или стикером.
    let object_kind = explicit_kind.filter(|kind| is_object_kind(kind));
    let sticker_asset = if explicit_kind == Some("sticker") {
        if request.attachment_id.is_some() || !request.attachment_ids.is_empty() {
            return Err(AppError::validation_failed(request_id.clone()));
        }
        let sticker_id = request
            .payload
            .as_ref()
            .and_then(|payload| payload.get("sticker_id"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| AppError::validation_failed(request_id.clone()))?;
        Some(stickers::sticker_for_send(&state.pool, &auth.user.id, &sticker_id, request_id).await?)
    } else {
        None
    };
    let object_body = if let Some(kind) = object_kind {
        let payload = request
            .payload
            .as_ref()
            .ok_or_else(|| AppError::validation_failed(request_id.clone()))?;
        Some(validate_object_payload(&state.pool, kind, payload, request_id).await?)
    } else {
        if request.payload.is_some() && sticker_asset.is_none() {
            return Err(AppError::validation_failed(request_id.clone()));
        }
        None
    };

    if let Some(existing) = find_by_client_id(&state.pool, &request.client_id, request_id).await? {
        if existing.conversation_id != conversation_id {
            return Err(AppError::validation_failed(request_id.clone()));
        }
        let online = |id: &str| state.hub.is_online(id);
        let message = message_from_row(
            &state.pool,
            &state.storage,
            existing,
            Some(&auth.user.id),
            request_id,
            &online,
        )
        .await?;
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

    let kind = if let Some(kind) = object_kind {
        kind.to_string()
    } else if sticker_asset.is_some() {
        "sticker".to_string()
    } else if !attachments.is_empty() {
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
        } else if attachments
            .iter()
            .all(|attachment| attachment.kind() == "audio")
        {
            "audio"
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

    let body_bytes = if let Some(bytes) = object_body {
        // Объект: payload уже проверен и сериализован, подпись не хранится.
        bytes
    } else if let Some(asset) = &sticker_asset {
        // Стикер: подпись не нужна, храним только id для повторной отправки.
        serde_json::to_vec(&json!({ "sticker_id": asset.sticker_id }))
            .map_err(|_| AppError::validation_failed(request_id.clone()))?
    } else if !attachments.is_empty() {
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

    let conversation_kind = conversation_kind(&state.pool, &conversation_id, request_id).await?;
    let is_group = conversation_kind == "group";
    let is_saved = !is_group
        && is_saved_conversation(&state.pool, &conversation_id, &auth.user.id, request_id).await?;
    // У группы получателей много и статус доставки общий: failed не ставим.
    // У direct сохраняем прежнюю семантику одного собеседника.
    // M18: в «Избранном» получатель — сам отправитель, failed не нужен.
    let (recipient_id, fail_reason) = if is_group || is_saved {
        (None, None)
    } else {
        let recipient: Option<(String, Option<i64>, bool)> = sqlx::query_as(
            "SELECT cm.user_id, u.deleted_at, u.disabled FROM conversation_members cm \
             JOIN users u ON u.id = cm.user_id \
             WHERE cm.conversation_id = ? AND cm.user_id <> ? LIMIT 1",
        )
        .bind(&conversation_id)
        .bind(&auth.user.id)
        .fetch_optional(&state.pool)
        .await
        .map_err(|err| db_error(err, request_id, "message recipient"))?;
        let Some((recipient_id, recipient_deleted, recipient_disabled)) = recipient else {
            return Err(AppError::not_found(request_id.clone()));
        };
        let fail_reason = if recipient_deleted.is_some() {
            Some("recipient_deleted")
        } else if recipient_disabled {
            Some("recipient_disabled")
        } else {
            None
        };
        (Some(recipient_id), fail_reason)
    };

    let message_id = new_ulid();
    let now = now_ms();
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
            // Новое сообщение возвращает беседу в список всем участникам,
            // даже если кто-то из них её скрывал.
            sqlx::query(
                "DELETE FROM conversation_hidden WHERE conversation_id = ? \
                 AND user_id IN (SELECT user_id FROM conversation_members \
                                 WHERE conversation_id = ?)",
            )
            .bind(&conversation_id)
            .bind(&conversation_id)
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
            // M24: вложение с kind='image' привязывает блоб стикера к
            // сообщению. Этого достаточно, чтобы ACL вложений открыл картинку
            // всем участникам беседы (direct и группа).
            if let Some(asset) = &sticker_asset {
                let name = if asset.mime == "image/webp" {
                    "sticker.webp"
                } else {
                    "sticker.png"
                };
                sqlx::query(
                    "INSERT INTO attachments (id, message_id, owner_id, blob_sha, name, mime, size, \
                     kind, width, height, duration_ms, waveform, created_at) \
                     VALUES (?, ?, ?, ?, ?, ?, ?, 'image', ?, ?, NULL, NULL, ?)",
                )
                .bind(new_ulid())
                .bind(&message_id)
                .bind(&auth.user.id)
                .bind(&asset.blob_sha)
                .bind(name)
                .bind(&asset.mime)
                .bind(asset.size)
                .bind(asset.width)
                .bind(asset.height)
                .bind(now)
                .execute(&mut *tx)
                .await
                .map_err(|err| db_error(err, request_id, "sticker attachment insert"))?;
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
            let message = message_from_row(
                &state.pool,
                &state.storage,
                existing,
                Some(&auth.user.id),
                request_id,
                &online,
            )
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
    let mut targets: Vec<String> = if is_group {
        conversation_member_ids(&state.pool, &conversation_id, request_id).await?
    } else {
        vec![auth.user.id.clone()]
    };
    if let Some(recipient_id) = recipient_id.as_deref() {
        targets.push(recipient_id.to_string());
    }
    let mut seen = HashSet::new();
    for target in targets {
        if seen.insert(target.clone()) {
            state.hub.send_to(&target, &frame);
        }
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
            message.mentions.clone(),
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
    message_from_row(pool, storage, row, None, request_id, online).await
}

/// Закреплённое сообщение глазами участника: `None`, если строки нет или
/// сообщение удалено «у всех» (в закрепе оно не показывается).
async fn pinned_message_for(
    pool: &SqlitePool,
    storage: &Storage,
    id: &str,
    viewer_id: &str,
    request_id: &RequestId,
    online: &(dyn Fn(&str) -> bool + Send + Sync),
) -> Result<Option<Message>, AppError> {
    let row: Option<MessageRow> =
        sqlx::query_as(&format!("{MESSAGE_SELECT} WHERE messages.id = ?"))
            .bind(id)
            .fetch_optional(pool)
            .await
            .map_err(|err| db_error(err, request_id, "pinned message load"))?;
    let Some(row) = row else {
        return Ok(None);
    };
    if row.deleted_at.is_some() {
        return Ok(None);
    }
    let message = message_from_row(pool, storage, row, Some(viewer_id), request_id, online).await?;
    Ok(Some(message))
}

/// Вставляет системное сообщение от имени действующего пользователя.
/// `client_id` равен `id`: ULID уникален, ретраи сюда не попадают.
async fn insert_system_message(
    conn: &mut SqliteConnection,
    id: &str,
    conversation_id: &str,
    sender_id: &str,
    body: &str,
    now: i64,
    request_id: &RequestId,
) -> Result<(), AppError> {
    sqlx::query(
        "INSERT INTO messages (id, conversation_id, sender_id, kind, body, client_id, sent_at) \
         VALUES (?, ?, ?, 'system', ?, ?, ?)",
    )
    .bind(id)
    .bind(conversation_id)
    .bind(sender_id)
    .bind(body.as_bytes())
    .bind(id)
    .bind(now)
    .execute(conn)
    .await
    .map_err(|err| db_error(err, request_id, "system message insert"))?;
    Ok(())
}

/// Рассылает `message.new` всем участникам беседы (системные сообщения —
/// обычным кадром).
pub(crate) async fn broadcast_message(
    state: &AppState,
    message_id: &str,
    request_id: &RequestId,
) -> Result<(), AppError> {
    let online = |id: &str| state.hub.is_online(id);
    let message =
        message_by_id(&state.pool, &state.storage, message_id, request_id, &online).await?;
    let frame = json!({ "t": "message.new", "message": message }).to_string();
    for target in conversation_member_ids(&state.pool, &message.conversation_id, request_id).await?
    {
        state.hub.send_to(&target, &frame);
    }
    Ok(())
}

/// `conversation.updated` всем текущим участникам: клиент перезапросит
/// беседу и список участников.
pub(crate) async fn broadcast_conversation_updated(
    state: &AppState,
    conversation_id: &str,
    request_id: &RequestId,
) -> Result<(), AppError> {
    let targets = conversation_member_ids(&state.pool, conversation_id, request_id).await?;
    broadcast_conversation_updated_to(state, conversation_id, &targets);
    Ok(())
}

/// Вариант для удаления: получатели известны до/после изменения состава и
/// могут уже не быть участниками.
fn broadcast_conversation_updated_to(state: &AppState, conversation_id: &str, targets: &[String]) {
    let frame = json!({ "t": "conversation.updated", "id": conversation_id }).to_string();
    let mut seen = HashSet::new();
    for target in targets {
        if seen.insert(target.clone()) {
            state.hub.send_to(target, &frame);
        }
    }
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
    // У группы статус доставки общий: отдельного получателя и failed нет.
    if conversation_kind(pool, conversation_id, request_id).await? == "group" {
        return Ok((None, None));
    }
    // M18: в «Избранном» собеседник — сам отправитель.
    if is_saved_conversation(pool, conversation_id, sender_id, request_id).await? {
        return Ok((None, None));
    }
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
    viewer_id: Option<&str>,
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
    let messages = hydrate_messages(pool, storage, rows, viewer_id, request_id, online).await?;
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
        Some(&auth.user.id),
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
         AND m.kind <> 'system' \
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

    // M28: автор каждого исходного сообщения может запретить пересылку
    // именно этому пользователю. Повторная пересылка проверяет первого автора.
    for source in &sources {
        let author_id = source
            .forwarded_from
            .as_deref()
            .unwrap_or(source.sender_id.as_str());
        if !privacy::can_forward(&state.pool, author_id, &auth.user.id, request_id).await? {
            return Err(AppError::forward_denied(request_id.clone()));
        }
    }

    let mut attachments: HashMap<String, Vec<AttachmentCopyRow>> = HashMap::new();
    if !sources.is_empty() {
        let source_ids: Vec<String> = sources.iter().map(|source| source.id.clone()).collect();
        let placeholders = vec!["?"; source_ids.len()].join(", ");
        let sql = format!(
            "SELECT message_id AS message_id, owner_id AS owner_id, blob_sha AS blob_sha, \
             name AS name, mime AS mime, size AS size, kind AS kind, width AS width, \
             height AS height, duration_ms AS duration_ms, waveform AS waveform \
             FROM attachments \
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
                Some(&auth.user.id),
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

    sqlx::query(
        "DELETE FROM conversation_hidden WHERE conversation_id = ? \
         AND user_id IN (SELECT user_id FROM conversation_members \
                         WHERE conversation_id = ?)",
    )
    .bind(conversation_id)
    .bind(conversation_id)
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
        Some(&auth.user.id),
        request_id,
        &online,
    )
    .await?
    .ok_or_else(|| AppError::internal(request_id.clone()))?;

    let is_group = recipient_id.is_none();
    for message in &messages {
        let frame = json!({ "t": "message.new", "message": message }).to_string();
        let mut targets: Vec<String> = if is_group {
            conversation_member_ids(&state.pool, conversation_id, request_id).await?
        } else {
            vec![auth.user.id.clone()]
        };
        if let Some(recipient_id) = recipient_id.as_deref() {
            targets.push(recipient_id.to_string());
        }
        let mut seen = HashSet::new();
        for target in targets {
            if seen.insert(target.clone()) {
                state.hub.send_to(&target, &frame);
            }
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
                message.mentions.clone(),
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
                     kind, width, height, duration_ms, waveform, created_at) \
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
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
                .bind(row.waveform.as_deref())
                .bind(now)
                .execute(&mut **tx)
                .await?;
            }
        }
    }
    Ok(())
}

#[derive(Debug, Deserialize)]
struct MuteRequest {
    muted: bool,
}

/// `PATCH /api/v1/conversations/{id}/mute`
async fn mute_conversation(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(conversation_id): Path<String>,
    ApiJson(request): ApiJson<MuteRequest>,
) -> Result<StatusCode, AppError> {
    let request_id = &auth.request_id;
    ensure_member(&state.pool, &conversation_id, &auth.user.id, request_id).await?;

    let updated = sqlx::query(
        "UPDATE conversation_members SET muted = ? \
         WHERE conversation_id = ? AND user_id = ?",
    )
    .bind(i64::from(request.muted))
    .bind(&conversation_id)
    .bind(&auth.user.id)
    .execute(&state.pool)
    .await
    .map_err(|err| db_error(err, request_id, "mute conversation"))?
    .rows_affected();
    if updated != 1 {
        return Err(AppError::not_found(request_id.clone()));
    }

    // Синхронизирует состояние на других устройствах этого пользователя.
    let frame = json!({ "t": "conversation.updated", "id": conversation_id }).to_string();
    state.hub.send_to(&auth.user.id, &frame);
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
struct PinRequest {
    /// `null` — открепить; иначе id сообщения этой беседы.
    #[serde(default)]
    message_id: Option<String>,
}

/// `PATCH /api/v1/conversations/{id}/pin` (M20).
///
/// Direct — любой участник, группа — только `owner`/`admin`. Закрепить можно
/// только неудалённое сообщение этой беседы. `message_id: null` открепляет.
async fn pin_conversation(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(conversation_id): Path<String>,
    ApiJson(request): ApiJson<PinRequest>,
) -> Result<Json<Value>, AppError> {
    let request_id = &auth.request_id;
    ensure_member(&state.pool, &conversation_id, &auth.user.id, request_id).await?;

    if conversation_kind(&state.pool, &conversation_id, request_id).await? == "group" {
        let role = member_role(&state.pool, &conversation_id, &auth.user.id, request_id).await?;
        if role != "owner" && role != "admin" {
            return Err(AppError::forbidden(request_id.clone()));
        }
    }

    if let Some(message_id) = request.message_id.as_deref() {
        let row: Option<(String, Option<i64>)> =
            sqlx::query_as("SELECT conversation_id, deleted_at FROM messages WHERE id = ?")
                .bind(message_id)
                .fetch_optional(&state.pool)
                .await
                .map_err(|err| db_error(err, request_id, "pin message lookup"))?;
        let Some((message_conversation_id, deleted_at)) = row else {
            return Err(AppError::validation_failed(request_id.clone()));
        };
        if message_conversation_id != conversation_id || deleted_at.is_some() {
            return Err(AppError::validation_failed(request_id.clone()));
        }
    }

    sqlx::query("UPDATE conversations SET pinned_message_id = ? WHERE id = ?")
        .bind(request.message_id.as_deref())
        .bind(&conversation_id)
        .execute(&state.pool)
        .await
        .map_err(|err| db_error(err, request_id, "pin conversation"))?;

    broadcast_conversation_updated(&state, &conversation_id, request_id).await?;

    let online = |id: &str| state.hub.is_online(id);
    let pinned_message = match request.message_id.as_deref() {
        Some(message_id) => {
            pinned_message_for(
                &state.pool,
                &state.storage,
                message_id,
                &auth.user.id,
                request_id,
                &online,
            )
            .await?
        }
        None => None,
    };
    Ok(Json(json!({ "pinned_message": pinned_message })))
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
    let is_group = conversation_kind(&state.pool, &conversation_id, request_id).await? == "group";
    let mut tx = state
        .pool
        .begin()
        .await
        .map_err(|err| db_error(err, request_id, "read begin"))?;

    // У группы отметка чтения живёт только в last_read_id участника;
    // read_at не трогаем, иначе один участник «прочитал» бы всем.
    if !is_group {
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
    }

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

    // У direct «прочитано» видно собеседнику; в группе отметка личная,
    // кадр message.read не рассылаем.
    if advanced > 0 && !is_group {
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
struct VoteRequest {
    #[serde(default)]
    options: Option<Vec<i64>>,
    #[serde(default)]
    option_index: Option<i64>,
}

/// `POST /api/v1/messages/{id}/vote`
///
/// Голосовать может только участник беседы и только в опросе. Повторный
/// голос заменяет прежний набор: для `multiple=false` — один вариант,
/// для `multiple=true` — любое непустое подмножество.
async fn vote_poll(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(message_id): Path<String>,
    ApiJson(request): ApiJson<VoteRequest>,
) -> Result<Json<Value>, AppError> {
    let request_id = &auth.request_id;
    let row: Option<(String, String, Vec<u8>, Option<i64>)> =
        sqlx::query_as("SELECT conversation_id, kind, body, deleted_at FROM messages WHERE id = ?")
            .bind(&message_id)
            .fetch_optional(&state.pool)
            .await
            .map_err(|err| db_error(err, request_id, "poll lookup"))?;
    let Some((conversation_id, kind, body, deleted_at)) = row else {
        return Err(AppError::not_found(request_id.clone()));
    };
    ensure_member(&state.pool, &conversation_id, &auth.user.id, request_id).await?;
    if kind != "poll" || deleted_at.is_some() {
        return Err(AppError::validation_failed(request_id.clone()));
    }

    let payload: Value = serde_json::from_slice(&body)
        .map_err(|_| AppError::validation_failed(request_id.clone()))?;
    let options = payload
        .get("options")
        .and_then(Value::as_array)
        .ok_or_else(|| AppError::validation_failed(request_id.clone()))?;
    let multiple = payload
        .get("multiple")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let mut selected = match (request.options, request.option_index) {
        (Some(options), None) => options,
        (None, Some(index)) => vec![index],
        _ => return Err(AppError::validation_failed(request_id.clone())),
    };
    if selected.is_empty() || (!multiple && selected.len() != 1) {
        return Err(AppError::validation_failed(request_id.clone()));
    }
    let mut seen = HashSet::new();
    for index in &selected {
        if !seen.insert(*index) || *index < 0 || *index as usize >= options.len() {
            return Err(AppError::validation_failed(request_id.clone()));
        }
    }
    selected.sort_unstable();

    let now = now_ms();
    let mut tx = state
        .pool
        .begin()
        .await
        .map_err(|err| db_error(err, request_id, "poll vote begin"))?;
    sqlx::query("DELETE FROM poll_votes WHERE message_id = ? AND user_id = ?")
        .bind(&message_id)
        .bind(&auth.user.id)
        .execute(&mut *tx)
        .await
        .map_err(|err| db_error(err, request_id, "poll vote clear"))?;
    for index in &selected {
        sqlx::query(
            "INSERT INTO poll_votes (message_id, user_id, option_index, created_at) \
             VALUES (?, ?, ?, ?)",
        )
        .bind(&message_id)
        .bind(&auth.user.id)
        .bind(index)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(|err| db_error(err, request_id, "poll vote insert"))?;
    }
    tx.commit()
        .await
        .map_err(|err| db_error(err, request_id, "poll vote commit"))?;

    let rows: Vec<(String, i64)> = sqlx::query_as(
        "SELECT user_id, option_index FROM poll_votes WHERE message_id = ? ORDER BY option_index",
    )
    .bind(&message_id)
    .fetch_all(&state.pool)
    .await
    .map_err(|err| db_error(err, request_id, "poll votes"))?;
    let mut votes = vec![0i64; options.len()];
    let mut by_user: HashMap<String, Vec<i64>> = HashMap::new();
    for (user_id, option_index) in rows {
        if let Some(slot) = votes.get_mut(option_index as usize) {
            *slot += 1;
        }
        by_user.entry(user_id).or_default().push(option_index);
    }
    let total: i64 = votes.iter().sum();
    let poll_for = |user_id: &str| -> Value {
        json!({
            "votes": votes.clone(),
            "total": total,
            "my_vote": by_user.get(user_id).cloned().unwrap_or_default(),
        })
    };

    // Счётчики обновляются у всех участников; my_vote у каждого свой.
    for target in conversation_member_ids(&state.pool, &conversation_id, request_id).await? {
        let frame = json!({
            "t": "message.poll",
            "id": message_id,
            "poll": poll_for(&target),
        })
        .to_string();
        state.hub.send_to(&target, &frame);
    }

    Ok(Json(json!({ "poll": poll_for(&auth.user.id) })))
}

#[derive(Debug, Deserialize)]
struct EditMessageRequest {
    #[serde(default)]
    body: Option<String>,
}

/// `PATCH /api/v1/messages/{id}` (M20): автор меняет текст сообщения.
///
/// Разрешено только `kind='text'`, не системное и не удалённое «у всех».
/// Вложения не меняются, FTS обновляется триггером на `UPDATE OF body`.
async fn edit_message(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(message_id): Path<String>,
    ApiJson(request): ApiJson<EditMessageRequest>,
) -> Result<Json<Value>, AppError> {
    let request_id = &auth.request_id;
    let body = request.body.unwrap_or_default();
    if body.trim().is_empty() || body.len() > MAX_TEXT_BODY {
        return Err(AppError::validation_failed(request_id.clone()));
    }

    let row: Option<(String, String, String, Option<i64>)> = sqlx::query_as(
        "SELECT conversation_id, sender_id, kind, deleted_at FROM messages WHERE id = ?",
    )
    .bind(&message_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|err| db_error(err, request_id, "message edit lookup"))?;
    let Some((conversation_id, sender_id, kind, deleted_at)) = row else {
        return Err(AppError::not_found(request_id.clone()));
    };
    ensure_member(&state.pool, &conversation_id, &auth.user.id, request_id).await?;
    if sender_id != auth.user.id {
        return Err(AppError::forbidden(request_id.clone()));
    }
    if kind != "text" || deleted_at.is_some() {
        return Err(AppError::validation_failed(request_id.clone()));
    }

    let now = now_ms();
    sqlx::query("UPDATE messages SET body = ?, edited_at = ? WHERE id = ?")
        .bind(body.as_bytes())
        .bind(now)
        .bind(&message_id)
        .execute(&state.pool)
        .await
        .map_err(|err| db_error(err, request_id, "message edit"))?;

    let online = |id: &str| state.hub.is_online(id);
    let message = message_by_id(
        &state.pool,
        &state.storage,
        &message_id,
        request_id,
        &online,
    )
    .await?;

    audit::record(
        &state.pool,
        Some(&auth.user.id),
        "message.edited",
        "ok",
        Some(&message_id),
        Some(&auth.ip),
        now,
    )
    .await;

    let frame = json!({ "t": "message.edited", "message": message }).to_string();
    for target in conversation_member_ids(&state.pool, &conversation_id, request_id).await? {
        state.hub.send_to(&target, &frame);
    }

    Ok(Json(json!({ "message": message })))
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

    let row: Option<(String, String, String, Option<i64>)> = sqlx::query_as(
        "SELECT conversation_id, sender_id, kind, deleted_at FROM messages WHERE id = ?",
    )
    .bind(&message_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|err| db_error(err, request_id, "message lookup"))?;

    let Some((conversation_id, sender_id, kind, deleted_at)) = row else {
        return Err(AppError::not_found(request_id.clone()));
    };
    // Системные сообщения создаёт сервер; пользователь их не удаляет.
    if kind == "system" {
        return Err(AppError::validation_failed(request_id.clone()));
    }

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
                // Удалённое «у всех» больше нельзя держать в закрепе.
                sqlx::query(
                    "UPDATE conversations SET pinned_message_id = NULL \
                     WHERE id = ? AND pinned_message_id = ?",
                )
                .bind(&conversation_id)
                .bind(&message_id)
                .execute(&state.pool)
                .await
                .map_err(|err| db_error(err, request_id, "pinned message clear"))?;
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

    if scope == DeleteScope::All {
        broadcast_conversation_updated(&state, &conversation_id, request_id).await?;
    }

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
            message_from_row(pool, storage, row, Some(user_id), request_id, online).await?,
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
    let kind = conversation_kind(pool, conversation_id, request_id).await?;
    if kind == "group" {
        // Групповой unread — по курсору участника; системные сообщения
        // не считаются.
        return sqlx::query_scalar(
            "SELECT COUNT(*) FROM messages \
             JOIN conversation_members cm ON cm.conversation_id = messages.conversation_id \
              AND cm.user_id = ? \
             WHERE messages.conversation_id = ? \
             AND (cm.last_read_id IS NULL OR messages.id > cm.last_read_id) \
             AND messages.sender_id <> ? AND messages.kind <> 'system' \
             AND messages.deleted_at IS NULL \
             AND NOT EXISTS (SELECT 1 FROM message_hidden h \
                             WHERE h.message_id = messages.id AND h.user_id = ?)",
        )
        .bind(user_id)
        .bind(conversation_id)
        .bind(user_id)
        .bind(user_id)
        .fetch_one(pool)
        .await
        .map_err(|err| db_error(err, request_id, "unread count"));
    }
    // M18: в «Избранном» непрочитанных не бывает — собеседник ты сам.
    if is_saved_conversation(pool, conversation_id, user_id, request_id).await? {
        return Ok(0);
    }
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

/// M19: id первого непрочитанного сообщения от других участников после
/// `conversation_members.last_read_id`. Системные и собственные сообщения,
/// удалённые и скрытые текущим пользователем не учитываются. Для «Избранного»
/// всегда `None`.
pub(crate) async fn first_unread_id(
    pool: &SqlitePool,
    conversation_id: &str,
    user_id: &str,
    request_id: &RequestId,
) -> Result<Option<String>, AppError> {
    if is_saved_conversation(pool, conversation_id, user_id, request_id).await? {
        return Ok(None);
    }
    sqlx::query_scalar(
        "SELECT messages.id FROM messages \
         JOIN conversation_members cm ON cm.conversation_id = messages.conversation_id \
          AND cm.user_id = ? \
         WHERE messages.conversation_id = ? \
         AND (cm.last_read_id IS NULL OR messages.id > cm.last_read_id) \
         AND messages.sender_id <> ? AND messages.kind <> 'system' \
         AND messages.deleted_at IS NULL \
         AND NOT EXISTS (SELECT 1 FROM message_hidden h \
                         WHERE h.message_id = messages.id AND h.user_id = ?) \
         ORDER BY messages.id ASC LIMIT 1",
    )
    .bind(user_id)
    .bind(conversation_id)
    .bind(user_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
    .map_err(|err| db_error(err, request_id, "first unread"))
}

/// `direct` или `group`; отсутствующая беседа — 404.
async fn conversation_kind(
    pool: &SqlitePool,
    conversation_id: &str,
    request_id: &RequestId,
) -> Result<String, AppError> {
    sqlx::query_scalar("SELECT kind FROM conversations WHERE id = ?")
        .bind(conversation_id)
        .fetch_optional(pool)
        .await
        .map_err(|err| db_error(err, request_id, "conversation kind"))?
        .ok_or_else(|| AppError::not_found(request_id.clone()))
}

/// Все участники беседы — адресаты `message.new` и `conversation.updated`.
async fn conversation_member_ids(
    pool: &SqlitePool,
    conversation_id: &str,
    request_id: &RequestId,
) -> Result<Vec<String>, AppError> {
    sqlx::query_scalar("SELECT user_id FROM conversation_members WHERE conversation_id = ?")
        .bind(conversation_id)
        .fetch_all(pool)
        .await
        .map_err(|err| db_error(err, request_id, "conversation members"))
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

/// Добавляет участника в группу по приглашению: роль `member`, курсор
/// прочтения на последнее сообщение (старая история не попадает в unread)
/// и системное сообщение «X вступил по ссылке».
///
/// Возвращает id системного сообщения или `None`, если пользователь уже
/// участник (идемпотентный повтор). Лимит группы проверяется здесь же,
/// чтобы регистрация и `accept` не дублировали правило.
pub(crate) async fn add_group_member_by_invite(
    conn: &mut SqliteConnection,
    conversation_id: &str,
    user_id: &str,
    display_name: &str,
    now: i64,
    request_id: &RequestId,
) -> Result<Option<String>, AppError> {
    let already: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM conversation_members WHERE conversation_id = ? AND user_id = ?",
    )
    .bind(conversation_id)
    .bind(user_id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(|err| db_error(err, request_id, "invite member lookup"))?;
    if already.is_some() {
        return Ok(None);
    }

    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM conversation_members WHERE conversation_id = ?")
            .bind(conversation_id)
            .fetch_one(&mut *conn)
            .await
            .map_err(|err| db_error(err, request_id, "invite member count"))?;
    if count >= MAX_GROUP_MEMBERS {
        return Err(AppError::group_full(request_id.clone()));
    }

    let last_read_id: Option<String> = sqlx::query_scalar(
        "SELECT id FROM messages WHERE conversation_id = ? ORDER BY id DESC LIMIT 1",
    )
    .bind(conversation_id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(|err| db_error(err, request_id, "invite last message"))?;

    sqlx::query(
        "INSERT INTO conversation_members (conversation_id, user_id, last_read_id, role) \
         VALUES (?, ?, ?, 'member')",
    )
    .bind(conversation_id)
    .bind(user_id)
    .bind(&last_read_id)
    .execute(&mut *conn)
    .await
    .map_err(|err| db_error(err, request_id, "invite member insert"))?;

    let system_id = new_ulid();
    insert_system_message(
        &mut *conn,
        &system_id,
        conversation_id,
        user_id,
        &format!("{display_name} вступил по ссылке"),
        now,
        request_id,
    )
    .await?;

    sqlx::query("UPDATE conversations SET updated_at = ? WHERE id = ?")
        .bind(now)
        .bind(conversation_id)
        .execute(&mut *conn)
        .await
        .map_err(|err| db_error(err, request_id, "invite group touch"))?;

    Ok(Some(system_id))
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

/// M18: личная беседа «Избранное» — direct с ключом `id:id`.
pub(crate) async fn is_saved_conversation(
    pool: &SqlitePool,
    conversation_id: &str,
    user_id: &str,
    request_id: &RequestId,
) -> Result<bool, AppError> {
    let found: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM conversations c \
         WHERE c.id = ? AND c.kind = 'direct' AND c.direct_key = ?",
    )
    .bind(conversation_id)
    .bind(direct_key(user_id, user_id))
    .fetch_optional(pool)
    .await
    .map_err(|err| db_error(err, request_id, "saved conversation check"))?;
    Ok(found.is_some())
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

#[cfg(test)]
mod mention_tests {
    use super::mention_handles;

    #[test]
    fn finds_space_prefixed_handles_case_insensitively() {
        assert_eq!(
            mention_handles("Привет @anya и @Bob_2, @EVGENY!"),
            vec!["anya", "bob_2", "evgeny"]
        );
        assert_eq!(mention_handles("@start"), vec!["start"]);
    }

    #[test]
    fn ignores_emails_urls_short_and_long_handles() {
        assert!(mention_handles("mail me@example.com").is_empty());
        assert!(mention_handles("https://example.com/@user").is_empty());
        assert!(mention_handles("https://example.com/?u=@user").is_empty());
        assert!(mention_handles("@ab").is_empty());
        assert!(mention_handles(&format!("@{}", "a".repeat(25))).is_empty());
    }

    #[test]
    fn deduplicates_repeated_mentions() {
        assert_eq!(mention_handles("@anya @anya @ANYA"), vec!["anya"]);
    }
}
