//! Типы протокола для IPC-границы.
//!
//! Дублируют форму объектов [[CONTRACT|Контракт]] §6, но добавляют
//! клиентский статус `sending`, которого в API нет ([[CONTRACT|Контракт]] §10).
//! Разбор HTTP-ответов идёт в эти же типы, чтобы UI получал ровно то, что
//! описано в контракте, независимо от внутренних типов `mm-api`.

use serde::ser::SerializeStruct;
use serde::{Deserialize, Serialize};

/// Роль пользователя.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Admin,
    #[default]
    User,
}

/// Полный пользователь (поле `peer` беседы).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct User {
    pub id: String,
    #[serde(default)]
    pub email: String,
    pub display_name: String,
    /// Публичный ник: `null` — не задан ([[CONTRACT|Контракт]] §3).
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub role: Role,
    #[serde(default)]
    pub disabled: bool,
    #[serde(default)]
    pub deleted_at: Option<i64>,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub last_seen: Option<i64>,
    #[serde(default)]
    pub avatar_url: Option<String>,
}

/// Публичная карточка пригласившего (M8): без email.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InviteInviter {
    pub id: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub avatar_url: Option<String>,
}

/// Публичная карточка группы в приглашении (M15): без участников.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InviteConversation {
    pub id: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default, alias = "members_count")]
    pub members_count: u32,
    #[serde(default, alias = "avatar_url")]
    pub avatar_url: Option<String>,
}

/// `GET /api/v1/invites/{code}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InviteInfo {
    pub valid: bool,
    #[serde(default)]
    pub used: bool,
    #[serde(default)]
    pub expires_at: Option<i64>,
    #[serde(default)]
    pub inviter: Option<InviteInviter>,
    #[serde(default)]
    pub conversation: Option<InviteConversation>,
}

/// `POST /api/v1/invites`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreatedInvite {
    pub code: String,
    pub url: String,
    pub expires_at: i64,
}

/// Публичные поля пользователя: поиск и коды контактов.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserPublic {
    pub id: String,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub avatar_url: Option<String>,
    #[serde(default)]
    pub online: bool,
    #[serde(default)]
    pub last_seen: Option<i64>,
}

impl From<User> for UserPublic {
    fn from(user: User) -> Self {
        Self {
            id: user.id,
            username: user.username,
            display_name: user.display_name,
            avatar_url: user.avatar_url,
            online: true,
            last_seen: user.last_seen,
        }
    }
}

/// Тип беседы.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ConversationKind {
    #[default]
    Direct,
    Group,
}

/// Тип сообщения.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum MessageKind {
    #[default]
    Text,
    System,
    Image,
    Video,
    Audio,
    File,
    Event,
    Geo,
    Poll,
    Contact,
    Sticker,
    #[serde(other)]
    Other,
}

impl MessageKind {
    pub fn as_str(self) -> &'static str {
        match self {
            MessageKind::Text => "text",
            MessageKind::System => "system",
            MessageKind::Image => "image",
            MessageKind::Video => "video",
            MessageKind::Audio => "audio",
            MessageKind::File => "file",
            MessageKind::Event => "event",
            MessageKind::Geo => "geo",
            MessageKind::Poll => "poll",
            MessageKind::Contact => "contact",
            MessageKind::Sticker => "sticker",
            MessageKind::Other => "other",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value {
            "text" => MessageKind::Text,
            "system" => MessageKind::System,
            "image" => MessageKind::Image,
            "video" => MessageKind::Video,
            "audio" => MessageKind::Audio,
            "file" => MessageKind::File,
            "event" => MessageKind::Event,
            "geo" => MessageKind::Geo,
            "poll" => MessageKind::Poll,
            "contact" => MessageKind::Contact,
            "sticker" => MessageKind::Sticker,
            _ => MessageKind::Other,
        }
    }
}

/// Состояние сообщения. `sending` существует только на клиенте.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum MessageStatus {
    Sending,
    #[default]
    Sent,
    Delivered,
    Read,
    Failed,
}

/// Вложение ([[CONTRACT|Контракт]] §6, SPEC-FILES §5).
///
/// UI знает адрес блоба как `sha`; JSON отдаёт и `blob_sha` (контракт),
/// и `sha` (удобное имя для кэша и URL).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(from = "AttachmentWire")]
pub struct Attachment {
    pub id: String,
    pub name: String,
    pub mime: String,
    pub size: i64,
    pub kind: String,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub duration_ms: Option<i64>,
    /// M21: сэмплы громкости 0–100 для голосового.
    pub waveform: Option<Vec<i64>>,
    pub blob_sha: String,
    pub thumb: Option<String>,
    pub expired: bool,
}

#[derive(Deserialize)]
struct AttachmentWire {
    id: String,
    name: String,
    mime: String,
    size: i64,
    kind: String,
    #[serde(default)]
    width: Option<i64>,
    #[serde(default)]
    height: Option<i64>,
    #[serde(default)]
    duration_ms: Option<i64>,
    #[serde(default)]
    waveform: Option<Vec<i64>>,
    blob_sha: String,
    #[serde(default)]
    thumb: Option<String>,
    #[serde(default)]
    expired: bool,
}

impl From<AttachmentWire> for Attachment {
    fn from(wire: AttachmentWire) -> Self {
        Self {
            id: wire.id,
            name: wire.name,
            mime: wire.mime,
            size: wire.size,
            kind: wire.kind,
            width: wire.width,
            height: wire.height,
            duration_ms: wire.duration_ms,
            waveform: wire.waveform,
            blob_sha: wire.blob_sha,
            thumb: wire.thumb,
            expired: wire.expired,
        }
    }
}

impl From<mm_api::Attachment> for Attachment {
    fn from(value: mm_api::Attachment) -> Self {
        Self {
            id: value.id,
            name: value.name,
            mime: value.mime,
            size: value.size,
            kind: value.kind,
            width: value.width,
            height: value.height,
            duration_ms: value.duration_ms,
            waveform: value.waveform,
            blob_sha: value.blob_sha,
            thumb: value.thumb,
            expired: value.expired,
        }
    }
}

impl Serialize for Attachment {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let mut state = serializer.serialize_struct("Attachment", 13)?;
        state.serialize_field("id", &self.id)?;
        state.serialize_field("name", &self.name)?;
        state.serialize_field("mime", &self.mime)?;
        state.serialize_field("size", &self.size)?;
        state.serialize_field("kind", &self.kind)?;
        state.serialize_field("width", &self.width)?;
        state.serialize_field("height", &self.height)?;
        state.serialize_field("duration_ms", &self.duration_ms)?;
        state.serialize_field("waveform", &self.waveform)?;
        state.serialize_field("blob_sha", &self.blob_sha)?;
        state.serialize_field("sha", &self.blob_sha)?;
        state.serialize_field("thumb", &self.thumb)?;
        state.serialize_field("expired", &self.expired)?;
        state.end()
    }
}

/// Снимок сообщения, на которое отвечают (контракт §5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplyRef {
    pub id: String,
    pub sender_id: String,
    pub sender_name: String,
    #[serde(default)]
    pub kind: MessageKind,
    #[serde(default)]
    pub excerpt: String,
    #[serde(default)]
    pub has_attachment: bool,
    #[serde(default)]
    pub deleted: bool,
}

/// Сервер отдаёт `body: null` у сообщений, удалённых «у всех».
/// Для кэша и UI это пустая строка, признак удаления — отдельное поле `deleted`.
fn string_or_empty<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Option::<String>::deserialize(deserializer)?.unwrap_or_default())
}

/// Payload сообщения-объекта M9. Сервер валидирует схему, клиент хранит
/// разобранный вариант: лишние ключи отбрасываются ещё на сервере.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ObjectPayload {
    Event(EventPayload),
    Geo(GeoPayload),
    Poll(PollPayload),
    Contact(ContactPayload),
    /// M24: у стикера payload — `{sticker:{…}}`, без M9-полей.
    Sticker(StickerPayload),
}

/// M24: стикер в личном наборе (`GET /api/v1/sticker-packs`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sticker {
    pub id: String,
    pub blob_sha: String,
    pub url: String,
    pub created_at: i64,
}

/// M24: набор стикеров.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StickerPack {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub stickers: Vec<Sticker>,
}

/// M24: `payload.sticker` сообщения `kind='sticker'`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StickerRef {
    pub id: String,
    pub blob_sha: String,
    pub url: String,
    #[serde(default)]
    pub width: Option<i64>,
    #[serde(default)]
    pub height: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StickerPayload {
    pub sticker: StickerRef,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventPayload {
    pub title: String,
    pub starts_at: i64,
    #[serde(default)]
    pub ends_at: Option<i64>,
    #[serde(default)]
    pub location: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GeoPayload {
    pub lat: f64,
    pub lon: f64,
    #[serde(default)]
    pub label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PollPayload {
    pub question: String,
    pub options: Vec<String>,
    #[serde(default)]
    pub multiple: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactPayload {
    pub user_id: String,
}

/// Агрегат голосов опроса (`poll` в DTO и WS `message.poll`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct PollState {
    #[serde(default)]
    pub votes: Vec<i64>,
    #[serde(default)]
    pub total: i64,
    #[serde(default)]
    pub my_vote: Vec<i64>,
}

/// M27: участие в событии (`attendance` в DTO и WS `message.event`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Attendance {
    /// Число `going`.
    #[serde(default)]
    pub count: i64,
    /// Мой голос: `going`, `declined` или `None`.
    #[serde(default)]
    pub my_status: Option<String>,
}

/// M28: отсутствие `can_forward` в старом ответе не запрещает пересылку.
fn forward_allowed() -> bool {
    true
}

/// Сообщение из [[CONTRACT|Контракт]] §6.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub id: String,
    pub conversation_id: String,
    pub sender_id: String,
    #[serde(default)]
    pub kind: MessageKind,
    /// Публичный профиль автора; нужен для имени над пузырём в группах.
    #[serde(default)]
    pub sender: Option<UserPublic>,
    #[serde(default, deserialize_with = "string_or_empty")]
    pub body: String,
    #[serde(default)]
    pub client_id: String,
    #[serde(default)]
    pub status: MessageStatus,
    pub sent_at: i64,
    /// M20: время последнего редактирования, мс; `None` — не редактировалось.
    #[serde(default)]
    pub edited_at: Option<i64>,
    #[serde(default)]
    pub delivered_at: Option<i64>,
    #[serde(default)]
    pub read_at: Option<i64>,
    #[serde(default)]
    pub failed_at: Option<i64>,
    #[serde(default)]
    pub fail_reason: Option<String>,
    /// Первое вложение: совместимость со старым контрактом.
    #[serde(default)]
    pub attachment: Option<Attachment>,
    /// Все вложения сообщения. Пусто у обычного текста.
    #[serde(default)]
    pub attachments: Vec<Attachment>,
    /// Ответ на сообщение: снимок при выдаче.
    #[serde(default)]
    pub reply_to: Option<ReplyRef>,
    /// Автор пересланного сообщения; повторная пересылка сохраняет первого.
    #[serde(default)]
    pub forwarded_from: Option<UserPublic>,
    /// Общий ULID пачки пересылки; у обычных сообщений `None`.
    #[serde(default)]
    pub forward_batch_id: Option<String>,
    /// M28: автор разрешил пересылку текущему зрителю.
    #[serde(default = "forward_allowed")]
    pub can_forward: bool,
    /// Удалено «у всех»: тело пустое, показываем «Сообщение удалено».
    #[serde(default)]
    pub deleted: bool,
    /// M9: JSON-payload объекта; `None` у текста, вложений и системных.
    #[serde(default)]
    pub payload: Option<ObjectPayload>,
    /// M9: агрегат голосов у опроса.
    #[serde(default)]
    pub poll: Option<PollState>,
    /// M27: участие в событии; `None` у остальных типов.
    #[serde(default)]
    pub attendance: Option<Attendance>,
    /// M17: id упомянутых участников группы; пусто у direct.
    #[serde(default)]
    pub mentions: Vec<String>,
}

/// Роль участника группы.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum GroupRole {
    Owner,
    Admin,
    #[default]
    Member,
}

/// `group_member` из `GET /conversations/{id}/members`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupMember {
    pub user: UserPublic,
    #[serde(default)]
    pub role: GroupRole,
}

/// Беседа из [[CONTRACT|Контракт]] §6.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Conversation {
    pub id: String,
    #[serde(default)]
    pub kind: ConversationKind,
    /// null у групп.
    #[serde(default)]
    pub peer: Option<User>,
    /// Название группы; null у direct.
    #[serde(default)]
    pub title: Option<String>,
    /// Аватар группы с версией; null у direct и групп без фото.
    #[serde(default)]
    pub avatar_url: Option<String>,
    /// Роль текущего пользователя; у direct — `member`.
    #[serde(default)]
    pub role: GroupRole,
    /// Число участников группы; у direct — 2.
    #[serde(default)]
    pub members_count: u32,
    #[serde(default)]
    pub last_message: Option<Message>,
    /// M20: id закреплённого сообщения; `None` — ничего не закреплено.
    #[serde(default)]
    pub pinned_message_id: Option<String>,
    /// M20: полное закреплённое сообщение; в списке бесед может отсутствовать.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_message: Option<Message>,
    #[serde(default)]
    pub unread: u32,
    /// M17: уведомления по беседе выключены.
    #[serde(default)]
    pub muted: bool,
    /// M18: личная беседа «Избранное» (direct с самим собой).
    #[serde(default)]
    pub saved: bool,
    pub updated_at: i64,
}

/// Ответ со списком.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Items<T> {
    pub items: Vec<T>,
}

/// Ответ страницы сообщений.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessagePage {
    pub items: Vec<Message>,
    pub has_more: bool,
}

/// Контракт v10: попадание поиска по сообщениям (M16).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchHit {
    pub id: String,
    pub conversation_id: String,
    pub sent_at: i64,
    pub sender_id: String,
    #[serde(default)]
    pub sender_name: String,
    #[serde(default)]
    pub snippet: String,
}

/// Ответ `GET /api/v1/messages/search`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchPage {
    pub items: Vec<SearchHit>,
    pub has_more: bool,
}

/// Ответ создания кода контакта.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContactCode {
    pub code: String,
    pub expires_at: i64,
}

/// Сессия пользователя из [[CONTRACT|Контракт]] §6.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    pub user_id: String,
    #[serde(default)]
    pub ua: Option<String>,
    #[serde(default)]
    pub ip: Option<String>,
    /// M23: стабильный id устройства; `None` — сессия до v16.
    #[serde(default)]
    pub device_id: Option<String>,
    /// M23: «Windows · приложение»; `None` — сессия до v16.
    #[serde(default)]
    pub device_name: Option<String>,
    pub created_at: i64,
    pub expires_at: i64,
    #[serde(default)]
    pub current: bool,
}

/// Ответ `stream_start`: текущее состояние канала.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StreamState {
    pub state: String,
}

/// Конверт `{"user":{...}}` для публичных полей.
#[derive(Debug, Clone, Deserialize)]
pub struct PublicUserEnvelope {
    pub user: UserPublic,
}

impl Message {
    /// Вычисляет статус по временам доставки ([[CONTRACT|Контракт]] §10).
    pub fn status_from_times(
        delivered_at: Option<i64>,
        read_at: Option<i64>,
        failed_at: Option<i64>,
    ) -> MessageStatus {
        if failed_at.is_some() {
            MessageStatus::Failed
        } else if read_at.is_some() {
            MessageStatus::Read
        } else if delivered_at.is_some() {
            MessageStatus::Delivered
        } else {
            MessageStatus::Sent
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_follows_timestamps() {
        assert_eq!(
            Message::status_from_times(None, None, None),
            MessageStatus::Sent
        );
        assert_eq!(
            Message::status_from_times(Some(2), None, None),
            MessageStatus::Delivered
        );
        assert_eq!(
            Message::status_from_times(Some(2), Some(3), None),
            MessageStatus::Read
        );
        assert_eq!(
            Message::status_from_times(Some(2), Some(3), Some(4)),
            MessageStatus::Failed
        );
    }

    #[test]
    fn parses_message_with_unknown_kind() {
        let raw = r#"{"id":"01J","conversation_id":"01C","sender_id":"01S",
            "kind":"reaction","body":"","client_id":"01K","status":"sent","sent_at":1}"#;
        let message: Message = serde_json::from_str(raw).expect("decode");
        assert_eq!(message.kind, MessageKind::Other);
    }

    #[test]
    fn sending_serializes_lowercase() {
        assert_eq!(
            serde_json::to_string(&MessageStatus::Sending).expect("encode"),
            "\"sending\""
        );
    }
}
