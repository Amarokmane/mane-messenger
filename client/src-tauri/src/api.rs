//! HTTP-слой M2: беседы, сообщения, поиск, коды контактов.
//!
//! `mm-api` пока не знает про эти эндпоинты (их добавляет параллельная
//! ветка), поэтому вызовы собраны здесь через `reqwest`. Как только методы
//! появятся в `mm_api::Client`, этот модуль можно свести к тонкой обёртке —
//! IPC-команды от этого не меняются.
//!
//! Cookie `mm_session` берётся из `mm_api::Client::token()` при каждом
//! запросе: токен живёт в ядре и в UI не попадает.

use std::net::IpAddr;
use std::time::Duration;

use base64::Engine as _;
use mm_api::{Client, SESSION_COOKIE};
use reqwest::{Method, StatusCode};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::auth::AppError;
use crate::model::{
    Attachment, Attendance, ContactCode, Conversation, ConversationKind, CreatedInvite,
    GroupMember, InviteInfo, Items, Message, MessagePage, PollState, PublicUserEnvelope,
    SearchPage, Session, Sticker, StickerPack, UserPublic,
};

/// Таймаут одного запроса: UI не должен ждать дольше.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(8);
/// Таймаут установки соединения.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
/// Контракт §5: превью GIF сервер отдаёт не больше 2 МиБ.
const GIF_PREVIEW_LIMIT: usize = 4 * 1024 * 1024;
/// Ограничение на скачивание `og:image` для карточки ссылки в webview.
const LINK_IMAGE_LIMIT: usize = 2 * 1024 * 1024;

/// Ответ отправки: `{message, messages}`. Наружу отдаём всю пачку.
#[derive(Deserialize)]
struct MessageEnvelope {
    #[serde(default)]
    message: Option<Message>,
    #[serde(default)]
    messages: Vec<Message>,
}

impl MessageEnvelope {
    fn into_messages(self) -> Result<Vec<Message>, AppError> {
        if !self.messages.is_empty() {
            return Ok(self.messages);
        }

        match self.message {
            Some(message) => Ok(vec![message]),
            None => Err(AppError::internal(
                "Некорректный ответ сервера: нет отправленного сообщения",
            )),
        }
    }
}

/// GIF из поиска Giphy (контракт §5 «GIF»).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GifDto {
    pub id: String,
    #[serde(default)]
    pub title: String,
    pub preview_url: String,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
}

/// `POST /api/v1/gifs` → `{attachment}`.
#[derive(Deserialize)]
struct AttachmentEnvelope {
    attachment: Attachment,
}

/// Превью внешней ссылки (контракт §5 «Превью ссылок»).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LinkPreviewDto {
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub site_name: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub image_url: Option<String>,
}

/// `GET /api/v1/push/config` (контракт §5 «Web Push»).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PushConfig {
    pub enabled: bool,
    #[serde(default)]
    pub public_key: Option<String>,
}

/// Один сэмпл истории нагрузки (`GET /api/v1/admin/metrics`).
#[derive(Debug, Clone, Deserialize, serde::Serialize)]
pub struct AdminMetricSample {
    pub ts: i64,
    pub cpu_percent: f64,
    pub mem_used_bytes: u64,
    pub mem_total_bytes: u64,
    pub disk_free_bytes: u64,
    pub disk_total_bytes: u64,
    pub rss_bytes: u64,
}

/// Ответ истории нагрузки: шаг между сэмплами и сами сэмплы.
#[derive(Debug, Clone, Deserialize, serde::Serialize)]
pub struct AdminMetricsResponse {
    #[serde(default)]
    pub step_sec: u64,
    #[serde(default)]
    pub items: Vec<AdminMetricSample>,
}

/// Общий `reqwest`-клиент с ограниченными таймаутами.
pub struct Http {
    http: reqwest::Client,
}

impl Http {
    pub fn new() -> Self {
        let http = reqwest::Client::builder()
            .timeout(REQUEST_TIMEOUT)
            .connect_timeout(CONNECT_TIMEOUT)
            .build()
            .unwrap_or_else(|err| {
                log::error!("reqwest builder failed: {err}");
                reqwest::Client::new()
            });

        Self { http }
    }

    async fn send(
        &self,
        client: &Client,
        method: Method,
        path: &str,
        query: &[(&str, String)],
        body: Option<Value>,
    ) -> Result<Value, AppError> {
        let url = format!("{}{}", client.base_url(), path);
        let needs_csrf = method == Method::POST
            || method == Method::PATCH
            || method == Method::PUT
            || method == Method::DELETE;
        let mut request = self.http.request(method, url).query(query);

        if needs_csrf {
            request = request.header("X-Requested-With", "mm");
        }

        if let Some(token) = client.token() {
            request = request.header(reqwest::header::COOKIE, format!("{SESSION_COOKIE}={token}"));
        }

        if let Some(body) = body {
            request = request.json(&body);
        }

        let response = request.send().await.map_err(|err| {
            if err.is_timeout() {
                AppError::network("Сервер не ответил вовремя")
            } else {
                AppError::network(format!("Нет соединения с сервером: {err}"))
            }
        })?;

        let status = response.status();
        let bytes = response
            .bytes()
            .await
            .map_err(|err| AppError::network(format!("Не удалось прочитать ответ: {err}")))?;

        if !status.is_success() {
            return Err(decode_error(status, &bytes));
        }

        if bytes.is_empty() {
            return Ok(Value::Null);
        }

        serde_json::from_slice(&bytes)
            .map_err(|err| AppError::internal(format!("Некорректный ответ сервера: {err}")))
    }

    async fn get_json<T: DeserializeOwned>(
        &self,
        client: &Client,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<T, AppError> {
        let value = self.send(client, Method::GET, path, query, None).await?;
        decode_value(value)
    }

    async fn post_json<T: DeserializeOwned>(
        &self,
        client: &Client,
        path: &str,
        body: Option<Value>,
    ) -> Result<T, AppError> {
        let value = self.send(client, Method::POST, path, &[], body).await?;
        decode_value(value)
    }

    async fn post_empty(
        &self,
        client: &Client,
        path: &str,
        body: Option<Value>,
    ) -> Result<(), AppError> {
        self.send(client, Method::POST, path, &[], body).await?;
        Ok(())
    }

    async fn patch_json<T: DeserializeOwned>(
        &self,
        client: &Client,
        path: &str,
        body: Option<Value>,
    ) -> Result<T, AppError> {
        let value = self.send(client, Method::PATCH, path, &[], body).await?;
        decode_value(value)
    }

    async fn put_json<T: DeserializeOwned>(
        &self,
        client: &Client,
        path: &str,
        body: Option<Value>,
    ) -> Result<T, AppError> {
        let value = self.send(client, Method::PUT, path, &[], body).await?;
        decode_value(value)
    }

    async fn delete_empty(&self, client: &Client, path: &str) -> Result<(), AppError> {
        self.send(client, Method::DELETE, path, &[], None).await?;
        Ok(())
    }

    /// `PUT` сырых байтов (аватар группы): без JSON, с `Content-Type`.
    async fn put_bytes_json<T: DeserializeOwned>(
        &self,
        client: &Client,
        path: &str,
        bytes: Vec<u8>,
        content_type: &str,
    ) -> Result<T, AppError> {
        let url = format!("{}{}", client.base_url(), path);
        let mut request = self
            .http
            .put(url)
            .header("X-Requested-With", "mm")
            .header(reqwest::header::CONTENT_TYPE, content_type)
            .body(bytes);

        if let Some(token) = client.token() {
            request = request.header(reqwest::header::COOKIE, format!("{SESSION_COOKIE}={token}"));
        }

        let response = request.send().await.map_err(|err| {
            if err.is_timeout() {
                AppError::network("Сервер не ответил вовремя")
            } else {
                AppError::network(format!("Нет соединения с сервером: {err}"))
            }
        })?;

        let status = response.status();
        let bytes = response
            .bytes()
            .await
            .map_err(|err| AppError::network(format!("Не удалось прочитать ответ: {err}")))?;

        if !status.is_success() {
            return Err(decode_error(status, &bytes));
        }

        serde_json::from_slice(&bytes)
            .map_err(|err| AppError::internal(format!("Некорректный ответ сервера: {err}")))
    }

    async fn patch_empty(
        &self,
        client: &Client,
        path: &str,
        body: Option<Value>,
    ) -> Result<(), AppError> {
        self.send(client, Method::PATCH, path, &[], body).await?;
        Ok(())
    }

    // --- беседы -------------------------------------------------------------

    pub async fn conversations_list(&self, client: &Client) -> Result<Vec<Conversation>, AppError> {
        let page: Items<Conversation> = self.get_json(client, "/api/v1/conversations", &[]).await?;
        let base = client.base_url().to_string();
        let items = page
            .items
            .into_iter()
            .map(|conversation| absolute_conversation(&base, conversation))
            .collect();
        Ok(items)
    }

    /// Открывает диалог с `peer`: `@ник`, ULID или email.
    pub async fn conversation_open(
        &self,
        client: &Client,
        peer: &str,
    ) -> Result<Conversation, AppError> {
        let peer = peer.trim();

        if peer.is_empty() {
            return Err(AppError::validation("Укажите собеседника"));
        }

        let body = if peer.starts_with('@') {
            let user = self.resolve_username(client, peer).await?;
            json!({ "peer_id": user.id })
        } else if is_ulid(peer) {
            json!({ "peer_id": peer })
        } else if peer.contains('@') {
            json!({ "peer_email": peer })
        } else {
            let user = self.resolve_username(client, &format!("@{peer}")).await?;
            json!({ "peer_id": user.id })
        };

        #[derive(serde::Deserialize)]
        struct ConversationEnvelope {
            conversation: Conversation,
        }

        let envelope: ConversationEnvelope = self
            .post_json(client, "/api/v1/conversations", Some(body))
            .await?;
        let mut conversation = envelope.conversation;
        if let Some(peer) = conversation.peer.as_mut() {
            peer.avatar_url = absolute_avatar(client.base_url(), peer.avatar_url.take());
        }
        if conversation.kind == ConversationKind::Group {
            conversation.avatar_url =
                absolute_avatar(client.base_url(), conversation.avatar_url.take());
        }
        Ok(conversation)
    }

    /// M18: `POST /api/v1/conversations/self` — личная беседа «Избранное».
    pub async fn conversation_self(&self, client: &Client) -> Result<Conversation, AppError> {
        #[derive(serde::Deserialize)]
        struct ConversationEnvelope {
            conversation: Conversation,
        }

        let envelope: ConversationEnvelope = self
            .post_json(client, "/api/v1/conversations/self", None)
            .await?;
        Ok(absolute_conversation(
            client.base_url(),
            envelope.conversation,
        ))
    }

    /// `POST /api/v1/groups`: создатель становится owner.
    pub async fn group_create(
        &self,
        client: &Client,
        title: &str,
        member_ids: &[String],
    ) -> Result<Conversation, AppError> {
        let title = title.trim();
        if title.is_empty() {
            return Err(AppError::validation("Введите название группы"));
        }

        if member_ids.is_empty() {
            return Err(AppError::validation("Выберите хотя бы одного участника"));
        }

        #[derive(serde::Deserialize)]
        struct ConversationEnvelope {
            conversation: Conversation,
        }

        let envelope: ConversationEnvelope = self
            .post_json(
                client,
                "/api/v1/groups",
                Some(json!({ "title": title, "member_ids": member_ids })),
            )
            .await?;

        let mut conversation = envelope.conversation;
        conversation.avatar_url =
            absolute_avatar(client.base_url(), conversation.avatar_url.take());
        Ok(conversation)
    }

    pub async fn conversation_get(
        &self,
        client: &Client,
        conversation_id: &str,
    ) -> Result<Conversation, AppError> {
        #[derive(serde::Deserialize)]
        struct ConversationEnvelope {
            conversation: Conversation,
        }

        let path = format!("/api/v1/conversations/{}", encode_segment(conversation_id));
        let envelope: ConversationEnvelope = self.get_json(client, &path, &[]).await?;
        Ok(absolute_conversation(
            client.base_url(),
            envelope.conversation,
        ))
    }

    /// `PATCH /api/v1/conversations/{id}/mute`, затем свежая беседа.
    pub async fn conversation_mute(
        &self,
        client: &Client,
        conversation_id: &str,
        muted: bool,
    ) -> Result<Conversation, AppError> {
        let path = format!(
            "/api/v1/conversations/{}/mute",
            encode_segment(conversation_id)
        );
        self.patch_empty(client, &path, Some(json!({ "muted": muted })))
            .await?;
        self.conversation_get(client, conversation_id).await
    }

    pub async fn group_members(
        &self,
        client: &Client,
        conversation_id: &str,
    ) -> Result<Vec<GroupMember>, AppError> {
        let path = format!(
            "/api/v1/conversations/{}/members",
            encode_segment(conversation_id)
        );
        let page: Items<GroupMember> = self.get_json(client, &path, &[]).await?;
        let base = client.base_url().to_string();

        Ok(page
            .items
            .into_iter()
            .map(|mut member| {
                member.user.avatar_url = absolute_avatar(&base, member.user.avatar_url.take());
                member
            })
            .collect())
    }

    pub async fn group_member_add(
        &self,
        client: &Client,
        conversation_id: &str,
        user_id: &str,
    ) -> Result<GroupMember, AppError> {
        #[derive(serde::Deserialize)]
        struct MemberEnvelope {
            member: GroupMember,
        }

        let path = format!(
            "/api/v1/conversations/{}/members",
            encode_segment(conversation_id)
        );
        let envelope: MemberEnvelope = self
            .post_json(client, &path, Some(json!({ "user_id": user_id })))
            .await?;
        let mut member = envelope.member;
        member.user.avatar_url = absolute_avatar(client.base_url(), member.user.avatar_url.take());
        Ok(member)
    }

    pub async fn group_member_remove(
        &self,
        client: &Client,
        conversation_id: &str,
        user_id: &str,
    ) -> Result<(), AppError> {
        let path = format!(
            "/api/v1/conversations/{}/members/{}",
            encode_segment(conversation_id),
            encode_segment(user_id)
        );
        self.delete_empty(client, &path).await
    }

    pub async fn group_rename(
        &self,
        client: &Client,
        conversation_id: &str,
        title: &str,
    ) -> Result<(), AppError> {
        let title = title.trim();
        if title.is_empty() {
            return Err(AppError::validation("Введите название группы"));
        }

        let path = format!("/api/v1/conversations/{}", encode_segment(conversation_id));
        self.patch_empty(client, &path, Some(json!({ "title": title })))
            .await
    }

    /// `PUT /api/v1/conversations/{id}/avatar`: сырые байты, owner/admin.
    pub async fn group_avatar_set(
        &self,
        client: &Client,
        conversation_id: &str,
        bytes: Vec<u8>,
        content_type: &str,
    ) -> Result<Conversation, AppError> {
        #[derive(serde::Deserialize)]
        struct ConversationEnvelope {
            conversation: Conversation,
        }

        let path = format!(
            "/api/v1/conversations/{}/avatar",
            encode_segment(conversation_id)
        );
        let envelope: ConversationEnvelope = self
            .put_bytes_json(client, &path, bytes, content_type)
            .await?;
        let mut conversation = envelope.conversation;
        conversation.avatar_url =
            absolute_avatar(client.base_url(), conversation.avatar_url.take());
        Ok(conversation)
    }

    /// `DELETE /api/v1/conversations/{id}/avatar`: только owner/admin.
    pub async fn group_avatar_remove(
        &self,
        client: &Client,
        conversation_id: &str,
    ) -> Result<(), AppError> {
        let path = format!(
            "/api/v1/conversations/{}/avatar",
            encode_segment(conversation_id)
        );
        self.delete_empty(client, &path).await
    }

    async fn resolve_username(&self, client: &Client, query: &str) -> Result<UserPublic, AppError> {
        let items = self.users_search(client, query).await?;

        items
            .into_iter()
            .next()
            .ok_or_else(|| AppError::new("not_found", "Пользователь не найден"))
    }

    // --- сообщения ----------------------------------------------------------

    pub async fn messages_page(
        &self,
        client: &Client,
        conversation_id: &str,
        before: Option<&str>,
        after: Option<&str>,
        limit: u32,
    ) -> Result<MessagePage, AppError> {
        if before.is_some() && after.is_some() {
            return Err(AppError::new(
                "invalid_cursor",
                "before и after взаимоисключающи",
            ));
        }

        let mut query = vec![("limit", limit.to_string())];
        if let Some(before) = before {
            query.push(("before", before.to_string()));
        }
        if let Some(after) = after {
            query.push(("after", after.to_string()));
        }

        let path = format!(
            "/api/v1/conversations/{}/messages",
            encode_segment(conversation_id)
        );
        let mut page: MessagePage = self.get_json(client, &path, &query).await?;
        let base = client.base_url().to_string();
        for message in &mut page.items {
            if let Some(sender) = message.sender.as_mut() {
                sender.avatar_url = absolute_avatar(&base, sender.avatar_url.take());
            }
        }
        Ok(page)
    }

    /// `GET /api/v1/messages/search` (контракт v10, M16).
    pub async fn messages_search(
        &self,
        client: &Client,
        query: &str,
        conversation_id: Option<&str>,
        before: Option<&str>,
        limit: u32,
    ) -> Result<SearchPage, AppError> {
        let mut params = vec![("q", query.to_string()), ("limit", limit.to_string())];
        if let Some(conversation_id) = conversation_id {
            params.push(("conversation_id", conversation_id.to_string()));
        }
        if let Some(before) = before {
            params.push(("before", before.to_string()));
        }

        self.get_json(client, "/api/v1/messages/search", &params)
            .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn message_send(
        &self,
        client: &Client,
        conversation_id: &str,
        client_id: &str,
        text: &str,
        attachment_ids: &[String],
        reply_to_id: Option<&str>,
        forward_ids: &[String],
        kind: &str,
        payload: Option<&Value>,
    ) -> Result<Vec<Message>, AppError> {
        let path = format!(
            "/api/v1/conversations/{}/messages",
            encode_segment(conversation_id)
        );
        let body = json!({
            "client_id": client_id,
            "body": text,
            "kind": kind,
            "payload": payload,
            "attachment_ids": attachment_ids,
            "reply_to_id": reply_to_id,
            "forward_ids": forward_ids,
        });
        let envelope: MessageEnvelope = self.post_json(client, &path, Some(body)).await?;
        envelope.into_messages()
    }

    /// `PATCH /api/v1/messages/{id}` (M20).
    pub async fn message_edit(
        &self,
        client: &Client,
        message_id: &str,
        body: &str,
    ) -> Result<Message, AppError> {
        #[derive(serde::Deserialize)]
        struct Envelope {
            message: Message,
        }

        let path = format!("/api/v1/messages/{}", encode_segment(message_id));
        let mut envelope: Envelope = self
            .patch_json(client, &path, Some(json!({ "body": body })))
            .await?;
        if let Some(sender) = envelope.message.sender.as_mut() {
            sender.avatar_url = absolute_avatar(client.base_url(), sender.avatar_url.take());
        }
        Ok(envelope.message)
    }

    /// `PATCH /api/v1/conversations/{id}/pin` (M20): `None` открепляет.
    pub async fn conversation_pin(
        &self,
        client: &Client,
        conversation_id: &str,
        message_id: Option<&str>,
    ) -> Result<Option<Message>, AppError> {
        #[derive(serde::Deserialize)]
        struct Envelope {
            #[serde(default)]
            pinned_message: Option<Message>,
        }

        let path = format!(
            "/api/v1/conversations/{}/pin",
            encode_segment(conversation_id)
        );
        let mut envelope: Envelope = self
            .patch_json(client, &path, Some(json!({ "message_id": message_id })))
            .await?;
        if let Some(message) = envelope.pinned_message.as_mut() {
            if let Some(sender) = message.sender.as_mut() {
                sender.avatar_url = absolute_avatar(client.base_url(), sender.avatar_url.take());
            }
        }
        Ok(envelope.pinned_message)
    }

    /// `POST /api/v1/messages/{id}/vote`: голос за индексы вариантов.
    pub async fn poll_vote(
        &self,
        client: &Client,
        message_id: &str,
        options: &[i64],
    ) -> Result<PollState, AppError> {
        let path = format!("/api/v1/messages/{}/vote", encode_segment(message_id));
        let body = json!({ "options": options });
        #[derive(Deserialize)]
        struct VoteResponse {
            poll: PollState,
        }
        let response: VoteResponse = self.post_json(client, &path, Some(body)).await?;
        Ok(response.poll)
    }

    /// M27: `POST /api/v1/messages/{id}/attend`.
    pub async fn message_attend(
        &self,
        client: &Client,
        message_id: &str,
        status: &str,
    ) -> Result<Attendance, AppError> {
        let path = format!("/api/v1/messages/{}/attend", encode_segment(message_id));
        let body = json!({ "status": status });
        #[derive(Deserialize)]
        struct AttendResponse {
            attendance: Attendance,
        }
        let response: AttendResponse = self.post_json(client, &path, Some(body)).await?;
        Ok(response.attendance)
    }

    pub async fn conversation_read(
        &self,
        client: &Client,
        conversation_id: &str,
        up_to: &str,
    ) -> Result<(), AppError> {
        let path = format!(
            "/api/v1/conversations/{}/read",
            encode_segment(conversation_id)
        );
        self.post_empty(client, &path, Some(json!({ "up_to": up_to })))
            .await
    }

    // --- аккаунт ------------------------------------------------------------

    pub async fn password_change(
        &self,
        client: &Client,
        current_password: &str,
        new_password: &str,
    ) -> Result<(), AppError> {
        let body = json!({
            "current_password": current_password,
            "new_password": new_password,
        });
        self.post_empty(client, "/api/v1/auth/password", Some(body))
            .await
    }

    pub async fn sessions_list(&self, client: &Client) -> Result<Vec<Session>, AppError> {
        let page: Items<Session> = self.get_json(client, "/api/v1/auth/sessions", &[]).await?;
        Ok(page.items)
    }

    pub async fn session_revoke(&self, client: &Client, session_id: &str) -> Result<(), AppError> {
        let path = format!("/api/v1/auth/sessions/{}", encode_segment(session_id));
        self.delete_empty(client, &path).await
    }

    // --- контакты -----------------------------------------------------------

    pub async fn users_search(
        &self,
        client: &Client,
        query: &str,
    ) -> Result<Vec<UserPublic>, AppError> {
        let query = query.trim();
        let query = if query.starts_with('@') {
            query.to_string()
        } else {
            format!("@{query}")
        };

        let page: Items<UserPublic> = self
            .get_json(client, "/api/v1/users/search", &[("q", query)])
            .await?;
        let base = client.base_url().to_string();
        let items = page
            .items
            .into_iter()
            .map(|mut user| {
                user.avatar_url = absolute_avatar(&base, user.avatar_url.take());
                user
            })
            .collect();
        Ok(items)
    }

    pub async fn contact_code_create(&self, client: &Client) -> Result<ContactCode, AppError> {
        self.post_json(client, "/api/v1/contact-codes", None).await
    }

    pub async fn contact_code_resolve(
        &self,
        client: &Client,
        code: &str,
    ) -> Result<UserPublic, AppError> {
        let code = code.trim().to_ascii_uppercase();

        if code.is_empty() {
            return Err(AppError::validation("Введите код"));
        }

        let path = format!("/api/v1/contact-codes/{}/resolve", encode_segment(&code));
        let envelope: PublicUserEnvelope = self.post_json(client, &path, None).await?;
        let mut user = envelope.user;
        user.avatar_url = absolute_avatar(client.base_url(), user.avatar_url.take());
        Ok(user)
    }

    /// Создаёт приглашение по ссылке (M8). Ответ сервера — `{invite}`.
    pub async fn invite_create(&self, client: &Client) -> Result<CreatedInvite, AppError> {
        #[derive(Deserialize)]
        struct Envelope {
            invite: CreatedInvite,
        }

        let envelope: Envelope = self.post_json(client, "/api/v1/invites", None).await?;
        Ok(envelope.invite)
    }

    /// Публичная карточка пригласившего; аватар делаем абсолютным для webview.
    pub async fn invite_info(&self, client: &Client, code: &str) -> Result<InviteInfo, AppError> {
        let code = code.trim();
        if code.is_empty() {
            return Err(AppError::validation("Введите код приглашения"));
        }

        let path = format!("/api/v1/invites/{}", encode_segment(code));
        let mut info: InviteInfo = self.get_json(client, &path, &[]).await?;
        if let Some(inviter) = info.inviter.as_mut() {
            inviter.avatar_url = absolute_avatar(client.base_url(), inviter.avatar_url.take());
        }
        if let Some(conversation) = info.conversation.as_mut() {
            conversation.avatar_url =
                absolute_avatar(client.base_url(), conversation.avatar_url.take());
        }
        Ok(info)
    }

    /// `POST /invites/{code}/accept` → `{conversation_id}` (M15).
    pub async fn invite_accept(&self, client: &Client, code: &str) -> Result<String, AppError> {
        let code = code.trim();
        if code.is_empty() {
            return Err(AppError::validation("Введите код приглашения"));
        }

        #[derive(Deserialize)]
        struct Envelope {
            conversation_id: String,
        }

        let path = format!("/api/v1/invites/{}/accept", encode_segment(code));
        let envelope: Envelope = self.post_json(client, &path, None).await?;
        Ok(envelope.conversation_id)
    }

    /// `POST /conversations/{id}/invites` — многоразовая ссылка в группу (M15).
    pub async fn group_invite_create(
        &self,
        client: &Client,
        conversation_id: &str,
    ) -> Result<CreatedInvite, AppError> {
        let conversation_id = conversation_id.trim();
        if conversation_id.is_empty() {
            return Err(AppError::validation("Не выбрана группа"));
        }

        #[derive(Deserialize)]
        struct Envelope {
            invite: CreatedInvite,
        }

        let path = format!(
            "/api/v1/conversations/{}/invites",
            encode_segment(conversation_id)
        );
        let envelope: Envelope = self.post_json(client, &path, None).await?;
        Ok(envelope.invite)
    }
}

/// Внешний вид (контракт §5): личные настройки и каталог фонов.
///
/// Форма `appearance` принадлежит клиенту, поэтому JSON передаётся как есть —
/// Rust не дублирует поля и не ломается при добавлении новых.
impl Http {
    pub async fn appearance_get(&self, client: &Client) -> Result<Value, AppError> {
        self.get_json(client, "/api/v1/me/appearance", &[]).await
    }

    pub async fn appearance_put(
        &self,
        client: &Client,
        appearance: Value,
    ) -> Result<Value, AppError> {
        self.send(
            client,
            Method::PUT,
            "/api/v1/me/appearance",
            &[],
            Some(json!({ "appearance": appearance })),
        )
        .await
    }

    pub async fn backgrounds_list(&self, client: &Client) -> Result<Value, AppError> {
        self.get_json(client, "/api/v1/appearance/backgrounds", &[])
            .await
    }

    /// Байты SVG/картинки → `data:` URL, чтобы webview Tauri не ходил в сеть сам.
    pub async fn background_url(&self, client: &Client, id: &str) -> Result<String, AppError> {
        let path = format!("/api/v1/appearance/backgrounds/{}", encode_segment(id));
        let (content_type, bytes) = self.get_raw(client, &path).await?;
        let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
        Ok(format!("data:{content_type};base64,{encoded}"))
    }

    // --- Конфиденциальность (контракт §5 «Конфиденциальность») --------------

    pub async fn privacy_get(&self, client: &Client) -> Result<Value, AppError> {
        self.get_json(client, "/api/v1/me/privacy", &[]).await
    }

    pub async fn privacy_update(&self, client: &Client, rules: Value) -> Result<Value, AppError> {
        self.patch_json(client, "/api/v1/me/privacy", Some(json!({ "rules": rules })))
            .await
    }

    pub async fn privacy_set_exception(
        &self,
        client: &Client,
        subject_id: &str,
        rule: &str,
        effect: &str,
    ) -> Result<Value, AppError> {
        let path = format!(
            "/api/v1/me/privacy/exceptions/{}",
            encode_segment(subject_id)
        );
        self.put_json(
            client,
            &path,
            Some(json!({ "rule": rule, "effect": effect })),
        )
        .await
    }

    pub async fn privacy_delete_exception(
        &self,
        client: &Client,
        subject_id: &str,
        rule: &str,
    ) -> Result<(), AppError> {
        let path = format!(
            "/api/v1/me/privacy/exceptions/{}/{}",
            encode_segment(subject_id),
            encode_segment(rule)
        );
        self.delete_empty(client, &path).await
    }

    // --- Web Push (контракт §5 «Web Push») ---------------------------------

    pub async fn push_config(&self, client: &Client) -> Result<PushConfig, AppError> {
        self.get_json(client, "/api/v1/push/config", &[]).await
    }

    pub async fn push_subscribe(
        &self,
        client: &Client,
        endpoint: &str,
        p256dh: &str,
        auth: &str,
        ua: Option<&str>,
    ) -> Result<(), AppError> {
        let mut body = json!({
            "endpoint": endpoint,
            "p256dh": p256dh,
            "auth": auth,
        });

        if let Some(ua) = ua.filter(|value| !value.is_empty()) {
            body["ua"] = json!(ua);
        }

        self.post_empty(client, "/api/v1/push/subscribe", Some(body))
            .await
    }

    pub async fn push_unsubscribe(&self, client: &Client, endpoint: &str) -> Result<(), AppError> {
        self.post_empty(
            client,
            "/api/v1/push/unsubscribe",
            Some(json!({ "endpoint": endpoint })),
        )
        .await
    }

    pub async fn push_test(&self, client: &Client) -> Result<(), AppError> {
        self.post_empty(client, "/api/v1/push/test", None).await
    }

    // --- GIF (контракт §5 «GIF») --------------------------------------------

    /// `GET /api/v1/gifs/search?q=&limit=` → `{items:[gif]}`.
    pub async fn gifs_search(
        &self,
        client: &Client,
        query: &str,
        limit: Option<u32>,
    ) -> Result<Vec<GifDto>, AppError> {
        let limit = limit.unwrap_or(24).clamp(1, 50).to_string();
        let page: Items<GifDto> = self
            .get_json(
                client,
                "/api/v1/gifs/search",
                &[("q", query.to_string()), ("limit", limit)],
            )
            .await?;
        Ok(page.items)
    }

    /// `POST /api/v1/gifs` `{id}` → непривязанное вложение.
    pub async fn gif_attachment(&self, client: &Client, id: &str) -> Result<Attachment, AppError> {
        let envelope: AttachmentEnvelope = self
            .post_json(client, "/api/v1/gifs", Some(json!({ "id": id })))
            .await?;
        Ok(envelope.attachment)
    }

    /// Превью GIF → `data:` URL; не больше 2 МиБ.
    pub async fn gif_preview(&self, client: &Client, id: &str) -> Result<String, AppError> {
        let path = format!("/api/v1/gifs/{}/preview?v=2", encode_segment(id));
        let (content_type, bytes) = self
            .get_raw_capped(client, &path, GIF_PREVIEW_LIMIT)
            .await?;
        let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
        Ok(format!("data:{content_type};base64,{encoded}"))
    }

    // --- стикеры (M24) ------------------------------------------------------

    /// `GET /api/v1/sticker-packs` → личные наборы пользователя.
    pub async fn sticker_packs(&self, client: &Client) -> Result<Vec<StickerPack>, AppError> {
        let page: Items<StickerPack> = self
            .get_json(client, "/api/v1/sticker-packs", &[])
            .await?;
        Ok(page.items)
    }

    /// `POST /api/v1/sticker-packs` `{title}`.
    pub async fn sticker_pack_create(
        &self,
        client: &Client,
        title: &str,
    ) -> Result<StickerPack, AppError> {
        #[derive(serde::Deserialize)]
        struct Envelope {
            pack: StickerPack,
        }

        let envelope: Envelope = self
            .post_json(
                client,
                "/api/v1/sticker-packs",
                Some(json!({ "title": title })),
            )
            .await?;
        Ok(envelope.pack)
    }

    /// `PATCH /api/v1/sticker-packs/{id}`: `None` — поле не меняется.
    pub async fn sticker_pack_update(
        &self,
        client: &Client,
        pack_id: &str,
        title: Option<&str>,
        hidden: Option<bool>,
    ) -> Result<StickerPack, AppError> {
        #[derive(serde::Deserialize)]
        struct Envelope {
            pack: StickerPack,
        }

        let mut body = serde_json::Map::new();
        if let Some(title) = title {
            body.insert("title".to_string(), json!(title));
        }
        if let Some(hidden) = hidden {
            body.insert("hidden".to_string(), json!(hidden));
        }

        let path = format!("/api/v1/sticker-packs/{}", encode_segment(pack_id));
        let envelope: Envelope = self
            .patch_json(client, &path, Some(Value::Object(body)))
            .await?;
        Ok(envelope.pack)
    }

    /// `DELETE /api/v1/sticker-packs/{id}`.
    pub async fn sticker_pack_delete(
        &self,
        client: &Client,
        pack_id: &str,
    ) -> Result<(), AppError> {
        let path = format!("/api/v1/sticker-packs/{}", encode_segment(pack_id));
        self.delete_empty(client, &path).await
    }

    /// `POST /api/v1/sticker-packs/{id}/stickers` `{blob_sha}`.
    pub async fn sticker_add(
        &self,
        client: &Client,
        pack_id: &str,
        blob_sha: &str,
    ) -> Result<Sticker, AppError> {
        #[derive(serde::Deserialize)]
        struct Envelope {
            sticker: Sticker,
        }

        let path = format!(
            "/api/v1/sticker-packs/{}/stickers",
            encode_segment(pack_id)
        );
        let envelope: Envelope = self
            .post_json(client, &path, Some(json!({ "blob_sha": blob_sha })))
            .await?;
        Ok(envelope.sticker)
    }

    /// `DELETE /api/v1/stickers/{id}`.
    pub async fn sticker_delete(&self, client: &Client, sticker_id: &str) -> Result<(), AppError> {
        let path = format!("/api/v1/stickers/{}", encode_segment(sticker_id));
        self.delete_empty(client, &path).await
    }

    // --- превью ссылок (контракт §5 «Превью ссылок») ------------------------

    /// `GET /api/v1/links/preview?url=`: 200 `{preview}` либо 204.
    ///
    /// `og:image` скачивается здесь и отдаётся `data:` URL: CSP webview не
    /// разрешает произвольные внешние картинки.
    pub async fn link_preview(
        &self,
        client: &Client,
        url: &str,
    ) -> Result<Option<LinkPreviewDto>, AppError> {
        let value = self
            .send(
                client,
                Method::GET,
                "/api/v1/links/preview",
                &[("url", url.to_string())],
                None,
            )
            .await?;

        if value.is_null() {
            return Ok(None);
        }

        let payload = value.get("preview").cloned().unwrap_or(value);
        if payload.is_null() {
            return Ok(None);
        }

        let mut preview: LinkPreviewDto = serde_json::from_value(payload)
            .map_err(|err| AppError::internal(format!("Некорректный ответ сервера: {err}")))?;

        if let Some(image) = preview.image_url.take() {
            preview.image_url = self.inline_image(&image).await;
        }

        Ok(Some(preview))
    }

    async fn inline_image(&self, url: &str) -> Option<String> {
        let parsed = reqwest::Url::parse(url).ok()?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return None;
        }

        // SSRF: private/loopback/link-local не скачиваем даже после DNS.
        if !is_public_url(&parsed).await {
            return None;
        }

        let response = self
            .http
            .get(parsed)
            .timeout(Duration::from_secs(4))
            .send()
            .await
            .ok()?;
        if !response.status().is_success() {
            return None;
        }

        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("")
            .to_string();
        if !content_type.starts_with("image/") {
            return None;
        }

        // Лимит проверяем по заголовку до чтения тела, затем по факту.
        if response
            .content_length()
            .is_some_and(|length| length > LINK_IMAGE_LIMIT as u64)
        {
            return None;
        }

        let mut response = response;
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.ok()? {
            if bytes.len() + chunk.len() > LINK_IMAGE_LIMIT {
                return None;
            }
            bytes.extend_from_slice(&chunk);
        }

        let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
        Some(format!("data:{content_type};base64,{encoded}"))
    }

    /// `GET /api/v1/admin/metrics?minutes=` → `{step_sec,items}`.
    pub async fn admin_metrics(
        &self,
        client: &Client,
        minutes: Option<u32>,
    ) -> Result<AdminMetricsResponse, AppError> {
        let minutes = minutes.unwrap_or(5).clamp(1, 120).to_string();
        self.get_json(client, "/api/v1/admin/metrics", &[("minutes", minutes)])
            .await
    }

    async fn get_raw(&self, client: &Client, path: &str) -> Result<(String, Vec<u8>), AppError> {
        self.get_raw_capped(client, path, usize::MAX).await
    }

    /// Сырой GET с потолком размера: лишние байты не попадут в память.
    async fn get_raw_capped(
        &self,
        client: &Client,
        path: &str,
        limit: usize,
    ) -> Result<(String, Vec<u8>), AppError> {
        let url = format!("{}{}", client.base_url(), path);
        let mut request = self.http.get(url);

        if let Some(token) = client.token() {
            request = request.header(reqwest::header::COOKIE, format!("{SESSION_COOKIE}={token}"));
        }

        let mut response = request.send().await.map_err(|err| {
            if err.is_timeout() {
                AppError::network("Сервер не ответил вовремя")
            } else {
                AppError::network(format!("Нет соединения с сервером: {err}"))
            }
        })?;

        let status = response.status();
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("application/octet-stream")
            .to_string();

        if !status.is_success() {
            let bytes = response
                .bytes()
                .await
                .map_err(|err| AppError::network(format!("Не удалось прочитать ответ: {err}")))?;
            return Err(decode_error(status, &bytes));
        }

        if let Some(length) = response.content_length()
            && length > limit as u64
        {
            return Err(AppError::new(
                "payload_too_large",
                "Ответ больше допустимого размера",
            ));
        }

        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|err| AppError::network(format!("Не удалось прочитать ответ: {err}")))?
        {
            if bytes.len() + chunk.len() > limit {
                return Err(AppError::new(
                    "payload_too_large",
                    "Ответ больше допустимого размера",
                ));
            }
            bytes.extend_from_slice(&chunk);
        }

        Ok((content_type, bytes))
    }
}

/// Относительный путь аватара → абсолютный по адресу сервера.
pub(crate) fn absolute_avatar(base: &str, path: Option<String>) -> Option<String> {
    path.map(|value| {
        if value.starts_with("http://") || value.starts_with("https://") {
            value
        } else {
            format!("{}{}", base.trim_end_matches('/'), value)
        }
    })
}

/// Аватары беседы: собеседник direct и собственно группа.
fn absolute_conversation(base: &str, mut conversation: Conversation) -> Conversation {
    if let Some(peer) = conversation.peer.as_mut() {
        peer.avatar_url = absolute_avatar(base, peer.avatar_url.take());
    }
    if conversation.kind == ConversationKind::Group {
        conversation.avatar_url = absolute_avatar(base, conversation.avatar_url.take());
    }
    if let Some(pinned) = conversation.pinned_message.as_mut() {
        if let Some(sender) = pinned.sender.as_mut() {
            sender.avatar_url = absolute_avatar(base, sender.avatar_url.take());
        }
    }
    conversation
}

fn decode_value<T: DeserializeOwned>(value: Value) -> Result<T, AppError> {
    serde_json::from_value(value)
        .map_err(|err| AppError::internal(format!("Некорректный ответ сервера: {err}")))
}

fn decode_error(status: StatusCode, bytes: &[u8]) -> AppError {
    if let Ok(envelope) = serde_json::from_slice::<mm_api::ErrorEnvelope>(bytes) {
        let message = if envelope.error.code == "forward_denied" {
            "Автор сообщения запретил пересылку".to_string()
        } else {
            envelope.error.message
        };
        return AppError::api(envelope.error.code, message, envelope.error.request_id)
            .with_status(status.as_u16());
    }

    let code = match status.as_u16() {
        400 => "validation_failed",
        401 => "unauthenticated",
        403 => "forbidden",
        404 => "not_found",
        409 => "conflict",
        413 => "payload_too_large",
        429 => "rate_limited",
        _ => "internal",
    };

    AppError::api(code, format!("HTTP {}", status.as_u16()), None).with_status(status.as_u16())
}

/// Разрешён ли адрес для скачивания картинки: только публичные IP.
async fn is_public_url(url: &reqwest::Url) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    let port = url.port_or_known_default().unwrap_or(443);

    let Ok(addresses) = tokio::net::lookup_host((host, port)).await else {
        return false;
    };

    let mut any = false;
    for address in addresses {
        any = true;
        if !is_public_ip(address.ip()) {
            return false;
        }
    }

    any
}

fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let octets = v4.octets();

            !(v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_multicast()
                || v4.is_broadcast()
                || v4.is_documentation()
                // 0.0.0.0/8, 100.64/10 (CGNAT), 192.0.0.0/24.
                || octets[0] == 0
                || (octets[0] == 100 && (64..128).contains(&octets[1]))
                || (octets[0] == 192 && octets[1] == 0 && octets[2] == 0))
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_public_ip(IpAddr::V4(v4));
            }

            let segments = v6.segments();
            !(v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                // fc00::/7 (unique local) и fe80::/10 (link-local).
                || segments[0] & 0xfe00 == 0xfc00
                || segments[0] & 0xffc0 == 0xfe80)
        }
    }
}

/// ULID: 26 символов Crockford base32 в верхнем регистре.
pub fn is_ulid(value: &str) -> bool {
    value.len() == 26
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte.is_ascii_uppercase())
}

/// Процентное кодирование одного сегмента пути.
fn encode_segment(value: &str) -> String {
    let mut out = String::with_capacity(value.len());

    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_ulid() {
        assert!(is_ulid("01J8ZQ8Q8Q8Q8Q8Q8Q8Q8Q8Q8Q"));
        assert!(!is_ulid("01j8zq8q8q8q8q8q8q8q8q8q8q"));
        assert!(!is_ulid("user@example.com"));
        assert!(!is_ulid("01J8ZQ"));
    }

    #[test]
    fn encodes_path_segments() {
        assert_eq!(encode_segment("01J/abc"), "01J%2Fabc");
        assert_eq!(encode_segment("ABCDEF"), "ABCDEF");
    }
}
