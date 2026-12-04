//! Общий HTTP-клиент и типы протокола.
//!
//! Единственное место, где описан протокол. Используется `mm-cli` и Tauri-ядром.
//! См. Docs/SPEC-PROTOCOL.md и Docs/CONTRACT.md.

use std::sync::{Arc, RwLock};
use std::time::Duration;

use reqwest::header::{HeaderMap, CONTENT_TYPE, COOKIE, SET_COOKIE};
use reqwest::{Method, RequestBuilder};
use serde::{Deserialize, Serialize};

/// Префикс всех API-эндпоинтов, кроме служебных `/healthz` и `/readyz`.
pub const API_PREFIX: &str = "/api/v1";

/// Имя сессионной cookie из контракта §4.
pub const SESSION_COOKIE: &str = "mm_session";

/// Заголовок подтверждения паролем на разрушающих запросах (SPEC-ADMIN §5).
pub const CONFIRM_PASSWORD_HEADER: &str = "X-Confirm-Password";

/// Таймаут одного HTTP-запроса.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

// ---------------------------------------------------------------------------
// §6. Форматы объектов
// ---------------------------------------------------------------------------

/// Роль пользователя.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Admin,
    User,
}

/// Пользователь.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct User {
    pub id: String,
    pub email: String,
    pub display_name: String,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub avatar_url: Option<String>,
    pub role: Role,
    #[serde(default)]
    pub disabled: bool,
    #[serde(default)]
    pub deleted_at: Option<i64>,
    pub created_at: i64,
    #[serde(default)]
    pub last_seen: Option<i64>,
}

/// Тип беседы.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConversationKind {
    Direct,
}

/// Публичные поля пользователя (`user_public`, контракт §6).
///
/// Email сюда не входит: сервер не отдаёт его в поиске и в карточке контакта.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserPublic {
    pub id: String,
    pub display_name: String,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub avatar_url: Option<String>,
    #[serde(default)]
    pub online: bool,
    #[serde(default)]
    pub last_seen: Option<i64>,
}

/// Беседа.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conversation {
    pub id: String,
    pub kind: ConversationKind,
    pub peer: UserPublic,
    #[serde(default)]
    pub last_message: Option<Message>,
    #[serde(default)]
    pub unread: u32,
    /// M19: id первого непрочитанного сообщения; `None` — непрочитанных нет.
    #[serde(default)]
    pub first_unread_id: Option<String>,
    /// M20: id закреплённого сообщения; `None` — ничего не закреплено.
    #[serde(default)]
    pub pinned_message_id: Option<String>,
    /// M20: полное закреплённое сообщение (в списке бесед может отсутствовать).
    #[serde(default)]
    pub pinned_message: Option<Message>,
    /// M18: личная беседа «Избранное» (direct с самим собой).
    #[serde(default)]
    pub saved: bool,
    pub updated_at: i64,
}

/// Тип сообщения. `image`, `video`, `file` — сообщения с вложением
/// (SPEC-FILES §5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MessageKind {
    Text,
    Image,
    Video,
    Audio,
    File,
    Sticker,
    #[serde(other)]
    Other,
}

/// Состояние сообщения.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MessageStatus {
    Sent,
    Delivered,
    Read,
    Failed,
}

/// Вложение ([[CONTRACT|Контракт]] §6, SPEC-FILES §5).
///
/// `expired` вычисляет сервер: блоб удалён по TTL, но метаданные остались.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    pub id: String,
    pub name: String,
    pub mime: String,
    pub size: i64,
    /// `image`, `video` или `file`.
    pub kind: String,
    #[serde(default)]
    pub width: Option<i64>,
    #[serde(default)]
    pub height: Option<i64>,
    #[serde(default)]
    pub duration_ms: Option<i64>,
    /// M21: сэмплы громкости 0–100 для голосового.
    #[serde(default)]
    pub waveform: Option<Vec<i64>>,
    /// sha256 содержимого: адрес блоба.
    pub blob_sha: String,
    #[serde(default)]
    pub thumb: Option<String>,
    #[serde(default)]
    pub expired: bool,
}

/// Тикет чанковой загрузки: `POST /api/v1/uploads` (SPEC-FILES §4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadTicket {
    pub upload_id: String,
    /// Размер чанка в байтах; последний чанк короче.
    pub chunk_size: u64,
}

/// Снимок сообщения, на которое отвечают (контракт §5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplyRef {
    pub id: String,
    pub sender_id: String,
    pub sender_name: String,
    pub kind: MessageKind,
    /// Тело, схлопнутые пробелы, не длиннее 120 символов.
    #[serde(default)]
    pub excerpt: String,
    #[serde(default)]
    pub has_attachment: bool,
    /// Оригинал удалён для всех уже после отправки ответа.
    #[serde(default)]
    pub deleted: bool,
}

/// Сообщение.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub id: String,
    pub conversation_id: String,
    pub sender_id: String,
    pub kind: MessageKind,
    /// Текст. `None` у удалённого сообщения (`deleted = true`).
    #[serde(default)]
    pub body: Option<String>,
    pub client_id: String,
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
    /// Удалено (`scope=me` или `scope=all`), но остаётся в истории.
    #[serde(default)]
    pub deleted: bool,
    /// Первое вложение сообщения (`kind != "text"`), см. SPEC-FILES §5.
    /// Оставлено для совместимости: полный список — `attachments`.
    #[serde(default)]
    pub attachment: Option<Attachment>,
    /// Все вложения сообщения. Пусто у обычного текста.
    #[serde(default)]
    pub attachments: Vec<Attachment>,
    /// Ответ на сообщение: снимок при выдаче (контракт §5).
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
}

fn forward_allowed() -> bool {
    true
}

/// Сессия пользователя.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

/// Ответ `GET /api/v1/auth/sessions`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionList {
    pub items: Vec<Session>,
}

/// M28: правила конфиденциальности. Отсутствующее поле — `all`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivacyRules {
    #[serde(default = "default_privacy_rule")]
    pub messages: String,
    #[serde(default = "default_privacy_rule")]
    pub groups: String,
    #[serde(default = "default_privacy_rule")]
    pub presence: String,
    #[serde(default = "default_privacy_rule")]
    pub invites: String,
    #[serde(default = "default_privacy_rule")]
    pub forward: String,
}

impl Default for PrivacyRules {
    fn default() -> Self {
        Self {
            messages: default_privacy_rule(),
            groups: default_privacy_rule(),
            presence: default_privacy_rule(),
            invites: default_privacy_rule(),
            forward: default_privacy_rule(),
        }
    }
}

fn default_privacy_rule() -> String {
    "all".to_string()
}

/// M28: персональное исключение для одного правила.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivacyException {
    pub subject_id: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub username: Option<String>,
    pub rule: String,
    pub effect: String,
}

/// M28: `GET /api/v1/me/privacy`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivacyView {
    #[serde(default)]
    pub rules: PrivacyRules,
    #[serde(default)]
    pub exceptions: Vec<PrivacyException>,
}

/// Страница сообщений (`GET /conversations/{id}/messages`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessagesPage {
    pub items: Vec<Message>,
    pub has_more: bool,
}

/// Одноразовый код контакта (`POST /contact-codes`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactCode {
    pub code: String,
    pub expires_at: i64,
}

/// Ответ `POST /api/v1/me/avatar`: новый адрес и время обновления.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AvatarResponse {
    pub avatar_url: String,
    pub avatar_updated_at: i64,
}

/// Режим регистрации (`MM_REGISTRATION`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RegistrationMode {
    Open,
    Invite,
    Closed,
}

impl RegistrationMode {
    pub fn as_str(self) -> &'static str {
        match self {
            RegistrationMode::Open => "open",
            RegistrationMode::Invite => "invite",
            RegistrationMode::Closed => "closed",
        }
    }
}

impl std::fmt::Display for RegistrationMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Ответ `GET /api/v1/auth/config`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthConfig {
    pub registration: RegistrationMode,
    pub signup_code_required: bool,
    pub bootstrap_required: bool,
}

/// Ответ `GET /healthz` и `GET /readyz`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Health {
    pub ok: bool,
}

// ---------------------------------------------------------------------------
// §6. Админ-панель (SPEC-ADMIN §3–§7)
// ---------------------------------------------------------------------------

/// Строка `GET /api/v1/admin/users`: `user` плюс счётчик сообщений.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminUser {
    pub id: String,
    pub email: String,
    pub display_name: String,
    pub role: Role,
    #[serde(default)]
    pub disabled: bool,
    #[serde(default)]
    pub deleted_at: Option<i64>,
    pub created_at: i64,
    #[serde(default)]
    pub last_seen: Option<i64>,
    #[serde(default)]
    pub messages_count: u64,
}

/// Ответ `GET /api/v1/admin/users`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminUsersPage {
    pub items: Vec<AdminUser>,
    pub total: u64,
}

/// Метрики `GET /api/v1/admin/stats` — ровно шесть полей (SPEC-ADMIN §6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminStats {
    pub uptime_sec: u64,
    pub db_size_bytes: u64,
    pub ws_connections: u64,
    pub messages_total: u64,
    pub users_total: u64,
    pub rss_bytes: u64,
}

/// Запись журнала `GET /api/v1/admin/audit` (SPEC-ADMIN §7).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminAudit {
    pub id: i64,
    #[serde(default)]
    pub actor_id: Option<String>,
    pub action: String,
    pub result: String,
    #[serde(default)]
    pub target: Option<String>,
    #[serde(default)]
    pub ip: Option<String>,
    pub at: i64,
}

/// Ответ `GET /api/v1/admin/audit`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminAuditPage {
    pub items: Vec<AdminAudit>,
    pub has_more: bool,
}

/// Вложение, ссылающееся на блоб (`admin_blob.attachments`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminBlobAttachment {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub conversation_id: Option<String>,
    #[serde(default)]
    pub message_id: Option<String>,
}

/// Блоб на сервере (`GET /api/v1/admin/blobs`, контракт §6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminBlob {
    pub sha256: String,
    pub size: i64,
    pub mime: String,
    pub created_at: i64,
    #[serde(default)]
    pub last_access_at: Option<i64>,
    #[serde(default)]
    pub expires_at: Option<i64>,
    #[serde(default)]
    pub attachments: Vec<AdminBlobAttachment>,
}

/// Ответ `GET /api/v1/admin/blobs?before=&limit=`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminBlobsPage {
    pub items: Vec<AdminBlob>,
    pub has_more: bool,
}

/// Незавершённая загрузка (`GET /api/v1/admin/uploads`, контракт §6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminUpload {
    pub id: String,
    pub user_id: String,
    pub user_email: String,
    pub name: String,
    pub mime: String,
    pub size: i64,
    pub received: i64,
    pub created_at: i64,
}

/// Инвайт (контракт §6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Invite {
    pub code: String,
    #[serde(default)]
    pub created_by: Option<String>,
    pub created_at: i64,
    #[serde(default)]
    pub expires_at: Option<i64>,
    #[serde(default)]
    pub used_by: Option<String>,
    #[serde(default)]
    pub used_at: Option<i64>,
}

/// Ответ `POST /api/v1/admin/users/{id}/reset-password`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PasswordResetToken {
    pub token: String,
    pub expires_at: i64,
}

/// Ошибка протокола: код из контракта §11 плюс человеческое сообщение.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiError {
    pub code: String,
    pub message: String,
    #[serde(default)]
    pub request_id: Option<String>,
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for ApiError {}

/// Конверт ошибки: `{"error":{...}}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorEnvelope {
    pub error: ApiError,
}

/// Ответ с пользователем: `{"user":{...}}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct UserEnvelope {
    user: User,
}

/// Ответ `{"conversation":{...}}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ConversationEnvelope {
    conversation: Conversation,
}

/// Ответ `{"items":[conversation]}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ConversationsEnvelope {
    items: Vec<Conversation>,
}

/// Ответ `{"items":[user_public]}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct UsersEnvelope {
    items: Vec<UserPublic>,
}

/// Ответ `{"user":user_public}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct UserPublicEnvelope {
    user: UserPublic,
}

/// Ответ `{"message":{...},"messages":[...]}`.
///
/// `message` — первое отправленное сообщение, `messages` — все. Наружу отдаём
/// всю пачку: `messages`, а если он пуст — `message`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct MessageEnvelope {
    #[serde(default)]
    message: Option<Message>,
    #[serde(default)]
    messages: Vec<Message>,
}

impl MessageEnvelope {
    fn into_messages(self) -> Result<Vec<Message>, Error> {
        if !self.messages.is_empty() {
            return Ok(self.messages);
        }

        match self.message {
            Some(message) => Ok(vec![message]),
            None => Err(Error::EmptyMessage),
        }
    }
}

/// Ответ `{"attachment":{...}}` (`POST /uploads/{id}/complete`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct AttachmentEnvelope {
    attachment: Attachment,
}

/// Ответ `{"items":[invite]}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct InvitesEnvelope {
    items: Vec<Invite>,
}

/// Ответ `{"items":[admin_upload]}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct AdminUploadsEnvelope {
    items: Vec<AdminUpload>,
}

/// Ответ `{"stats":{...}}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct StatsEnvelope {
    stats: AdminStats,
}

/// Ответ `{"invite":{...}}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct InviteEnvelope {
    invite: Invite,
}

// ---------------------------------------------------------------------------
// Ошибки клиента
// ---------------------------------------------------------------------------

/// Ошибка запроса к серверу.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Сервер ответил не-2xx телом контракта §11.
    #[error("API error (HTTP {status}): {error}")]
    Api { status: u16, error: ApiError },

    /// Сервер ответил не-2xx без разбираемого тела.
    #[error("HTTP {status}")]
    HttpStatus { status: u16 },

    /// Транспортная ошибка: соединение, DNS, таймаут.
    #[error("network error: {0}")]
    Network(#[from] reqwest::Error),

    /// Тело ответа не совпало с контрактом.
    #[error("failed to decode response: {0}")]
    Decode(#[from] serde_json::Error),

    /// Успешный вход без `Set-Cookie: mm_session=…`.
    #[error("server did not set the {SESSION_COOKIE} cookie")]
    MissingToken,

    /// Некорректный курсор пагинации: оба сразу локально или `invalid_cursor` от сервера.
    #[error("invalid cursor: {0}")]
    InvalidCursor(String),

    /// Поиск по нику не нашёл пользователя.
    #[error("not found: {0}")]
    NotFound(String),

    /// Сервер вернул `{message,messages}` без единого сообщения.
    #[error("response contains no message")]
    EmptyMessage,
}

impl Error {
    /// HTTP-статус, если ответ сервера был получен.
    pub fn status(&self) -> Option<u16> {
        match self {
            Error::Api { status, .. } | Error::HttpStatus { status } => Some(*status),
            Error::Network(_)
            | Error::Decode(_)
            | Error::MissingToken
            | Error::InvalidCursor(_)
            | Error::NotFound(_)
            | Error::EmptyMessage => None,
        }
    }

    /// Разобранная ошибка протокола, если сервер её прислал.
    pub fn api_error(&self) -> Option<&ApiError> {
        match self {
            Error::Api { error, .. } => Some(error),
            Error::HttpStatus { .. }
            | Error::Network(_)
            | Error::Decode(_)
            | Error::MissingToken
            | Error::InvalidCursor(_)
            | Error::NotFound(_)
            | Error::EmptyMessage => None,
        }
    }
}

/// Разбирает не-2xx ответ: конверт контракта §11 либо голый статус.
fn parse_api_error(status: u16, body: &[u8]) -> Error {
    match serde_json::from_slice::<ErrorEnvelope>(body) {
        Ok(envelope) if envelope.error.code == "invalid_cursor" => {
            Error::InvalidCursor(envelope.error.message)
        }
        Ok(envelope) => Error::Api {
            status,
            error: envelope.error,
        },
        Err(_) => Error::HttpStatus { status },
    }
}

/// Достаёт значение `mm_session` из заголовков `Set-Cookie`.
fn session_token_from(headers: &HeaderMap) -> Option<String> {
    for header in headers.get_all(SET_COOKIE) {
        let Ok(text) = header.to_str() else {
            continue;
        };
        for part in text.split([';', ',']) {
            let part = part.trim();
            let Some((name, value)) = part.split_once('=') else {
                continue;
            };
            if name.trim() == SESSION_COOKIE {
                let value = value.trim().trim_matches('"');
                if !value.is_empty() {
                    return Some(value.to_string());
                }
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Клиент
// ---------------------------------------------------------------------------

/// HTTP-клиент к серверу Messenger.
///
/// Токен сессии хранится в памяти процесса и подставляется заголовком `Cookie`
/// вручную: браузерных запросов нет. Клоны клиента делят один токен.
#[derive(Debug, Clone)]
pub struct Client {
    base_url: String,
    http: reqwest::Client,
    token: Arc<RwLock<Option<String>>>,
}

impl Client {
    /// Создаёт клиент. Хвостовой `/` у адреса отбрасывается.
    pub fn new(base_url: impl Into<String>) -> Self {
        let base_url = base_url.into().trim_end_matches('/').to_string();
        Self {
            base_url,
            http: reqwest::Client::new(),
            token: Arc::new(RwLock::new(None)),
        }
    }

    /// Базовый адрес без хвостового `/`.
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// Текущий токен сессии, если он есть.
    pub fn token(&self) -> Option<String> {
        match self.token.read() {
            Ok(guard) => guard.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }

    /// Заменяет токен сессии (`None` — очистить).
    pub fn set_token(&self, token: Option<String>) {
        match self.token.write() {
            Ok(mut guard) => *guard = token,
            Err(poisoned) => *poisoned.into_inner() = token,
        }
    }

    /// Создаёт клиент с готовым токеном.
    pub fn with_token(self, token: impl Into<String>) -> Self {
        self.set_token(Some(token.into()));
        self
    }

    /// Забывает токен сессии.
    pub fn clear_token(&self) {
        self.set_token(None);
    }

    // --- служебные эндпоинты ------------------------------------------------

    /// `GET /healthz` — liveness, БД не трогает.
    pub async fn health(&self) -> Result<Health, Error> {
        let reply = self.send(self.request(Method::GET, "/healthz")).await?;
        decode(&reply)
    }

    /// `GET /api/v1/auth/config` — настройки регистрации без авторизации.
    pub async fn config(&self) -> Result<AuthConfig, Error> {
        let reply = self
            .send(self.request(Method::GET, &format!("{API_PREFIX}/auth/config")))
            .await?;
        decode(&reply)
    }

    // --- аккаунт ------------------------------------------------------------

    /// `POST /api/v1/auth/register`.
    ///
    /// Сервер по контракту cookie не выдаёт; если всё же выдал — токен
    /// сохраняется, иначе вызывающий делает `login`.
    pub async fn register(
        &self,
        email: &str,
        password: &str,
        display_name: &str,
        code: Option<&str>,
    ) -> Result<User, Error> {
        self.register_with_device(email, password, display_name, code, None, None)
            .await
    }

    /// `POST /api/v1/auth/register` с идентификацией устройства (M23).
    pub async fn register_with_device(
        &self,
        email: &str,
        password: &str,
        display_name: &str,
        code: Option<&str>,
        device_id: Option<&str>,
        device_name: Option<&str>,
    ) -> Result<User, Error> {
        #[derive(Serialize)]
        struct Body<'a> {
            email: &'a str,
            password: &'a str,
            display_name: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            code: Option<&'a str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            device_id: Option<&'a str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            device_name: Option<&'a str>,
        }

        let body = Body {
            email,
            password,
            display_name,
            code,
            device_id,
            device_name,
        };
        let reply = self
            .send(
                self.request(Method::POST, &format!("{API_PREFIX}/auth/register"))
                    .json(&body),
            )
            .await?;
        let envelope: UserEnvelope = decode(&reply)?;
        if let Some(token) = session_token_from(&reply.headers) {
            self.set_token(Some(token));
        }
        let mut user = envelope.user;
        user.avatar_url = self.absolute_avatar(user.avatar_url.take());
        Ok(user)
    }

    /// `POST /api/v1/auth/login`. Токен из `Set-Cookie` сохраняется в клиенте.
    pub async fn login(&self, email: &str, password: &str) -> Result<User, Error> {
        self.login_with_device(email, password, None, None).await
    }

    /// `POST /api/v1/auth/login` с идентификацией устройства (M23).
    pub async fn login_with_device(
        &self,
        email: &str,
        password: &str,
        device_id: Option<&str>,
        device_name: Option<&str>,
    ) -> Result<User, Error> {
        #[derive(Serialize)]
        struct Body<'a> {
            email: &'a str,
            password: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            device_id: Option<&'a str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            device_name: Option<&'a str>,
        }

        let reply = self
            .send(
                self.request(Method::POST, &format!("{API_PREFIX}/auth/login"))
                    .json(&Body {
                        email,
                        password,
                        device_id,
                        device_name,
                    }),
            )
            .await?;
        let envelope: UserEnvelope = decode(&reply)?;
        let token = session_token_from(&reply.headers).ok_or(Error::MissingToken)?;
        self.set_token(Some(token));
        let mut user = envelope.user;
        user.avatar_url = self.absolute_avatar(user.avatar_url.take());
        Ok(user)
    }

    /// `POST /api/v1/auth/logout`. Локальный токен очищается в любом случае.
    pub async fn logout(&self) -> Result<(), Error> {
        let result = self
            .send(self.request(Method::POST, &format!("{API_PREFIX}/auth/logout")))
            .await
            .map(|_| ());
        self.clear_token();
        result
    }

    /// `GET /api/v1/me`.
    pub async fn me(&self) -> Result<User, Error> {
        let reply = self
            .send(self.request(Method::GET, &format!("{API_PREFIX}/me")))
            .await?;
        let envelope: UserEnvelope = decode(&reply)?;
        let mut user = envelope.user;
        user.avatar_url = self.absolute_avatar(user.avatar_url.take());
        Ok(user)
    }

    /// `POST /api/v1/auth/password` — смена своего пароля.
    pub async fn change_password(
        &self,
        current_password: &str,
        new_password: &str,
    ) -> Result<(), Error> {
        #[derive(Serialize)]
        struct Body<'a> {
            current_password: &'a str,
            new_password: &'a str,
        }

        self.send(
            self.request(Method::POST, &format!("{API_PREFIX}/auth/password"))
                .json(&Body {
                    current_password,
                    new_password,
                }),
        )
        .await
        .map(|_| ())
    }

    /// `PATCH /api/v1/me` — отображаемое имя и публичный ник.
    ///
    /// `None` — поле не отправляется и остаётся прежним. Ник приводит сервер:
    /// 3–24 символа `[a-z0-9_]` в нижнем регистре, занятый — `username_taken`
    /// ([[CONTRACT|Контракт]] §5, §11).
    pub async fn update_me(
        &self,
        display_name: Option<&str>,
        username: Option<&str>,
    ) -> Result<User, Error> {
        #[derive(Serialize)]
        struct Body<'a> {
            #[serde(skip_serializing_if = "Option::is_none")]
            display_name: Option<&'a str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            username: Option<&'a str>,
        }

        let reply = self
            .send(
                self.request(Method::PATCH, &format!("{API_PREFIX}/me"))
                    .json(&Body {
                        display_name,
                        username,
                    }),
            )
            .await?;
        let envelope: UserEnvelope = decode(&reply)?;
        Ok(envelope.user)
    }

    /// `GET /api/v1/me/privacy` — правила и исключения.
    pub async fn privacy(&self) -> Result<PrivacyView, Error> {
        let reply = self
            .send(self.request(Method::GET, &format!("{API_PREFIX}/me/privacy")))
            .await?;
        decode(&reply)
    }

    /// `PATCH /api/v1/me/privacy` — обновление правил.
    pub async fn update_privacy(&self, rules: &PrivacyRules) -> Result<PrivacyRules, Error> {
        #[derive(Serialize)]
        struct Body<'a> {
            rules: &'a PrivacyRules,
        }

        #[derive(Deserialize)]
        struct Envelope {
            rules: PrivacyRules,
        }

        let reply = self
            .send(
                self.request(Method::PATCH, &format!("{API_PREFIX}/me/privacy"))
                    .json(&Body { rules }),
            )
            .await?;
        let envelope: Envelope = decode(&reply)?;
        Ok(envelope.rules)
    }

    /// `PUT /api/v1/me/privacy/exceptions/{subject_id}` — upsert исключения.
    pub async fn set_privacy_exception(
        &self,
        subject_id: &str,
        rule: &str,
        effect: &str,
    ) -> Result<PrivacyException, Error> {
        #[derive(Serialize)]
        struct Body<'a> {
            rule: &'a str,
            effect: &'a str,
        }

        #[derive(Deserialize)]
        struct Envelope {
            #[serde(alias = "exception")]
            exception: PrivacyException,
        }

        let reply = self
            .send(
                self.request(
                    Method::PUT,
                    &format!("{API_PREFIX}/me/privacy/exceptions/{subject_id}"),
                )
                .json(&Body { rule, effect }),
            )
            .await?;
        let envelope: Envelope = decode(&reply)?;
        Ok(envelope.exception)
    }

    /// `DELETE /api/v1/me/privacy/exceptions/{subject_id}/{rule}`.
    pub async fn delete_privacy_exception(
        &self,
        subject_id: &str,
        rule: &str,
    ) -> Result<(), Error> {
        self.send(self.request(
            Method::DELETE,
            &format!("{API_PREFIX}/me/privacy/exceptions/{subject_id}/{rule}"),
        ))
        .await
        .map(|_| ())
    }

    /// `POST /api/v1/me/avatar` — сырые байты картинки и её `Content-Type`.
    ///
    /// JSON не используется: тело запроса — сам файл. Сервер проверяет и
    /// заголовок, и магические байты ([[CONTRACT|Контракт]] §5).
    pub async fn upload_avatar(
        &self,
        bytes: Vec<u8>,
        content_type: &str,
    ) -> Result<AvatarResponse, Error> {
        let reply = self
            .send(
                self.request(Method::POST, &format!("{API_PREFIX}/me/avatar"))
                    .header(CONTENT_TYPE, content_type)
                    .body(bytes),
            )
            .await?;
        decode(&reply)
    }

    // --- файлы (SPEC-FILES §4) ---------------------------------------------

    /// `POST /api/v1/uploads` — открывает чанковую загрузку.
    pub async fn upload_begin(
        &self,
        size: i64,
        mime: &str,
        name: &str,
    ) -> Result<UploadTicket, Error> {
        #[derive(Serialize)]
        struct Body<'a> {
            size: i64,
            mime: &'a str,
            name: &'a str,
        }

        let reply = self
            .send(
                self.request(Method::POST, &format!("{API_PREFIX}/uploads"))
                    .json(&Body { size, mime, name }),
            )
            .await?;
        decode(&reply)
    }

    /// `PUT /api/v1/uploads/{id}/{n}` — сырые байты одного чанка.
    ///
    /// `index` считается от нуля; смещение на сервере — `index * chunk_size`.
    pub async fn upload_chunk(
        &self,
        upload_id: &str,
        index: u64,
        bytes: Vec<u8>,
    ) -> Result<(), Error> {
        self.send(
            self.request(
                Method::PUT,
                &format!("{API_PREFIX}/uploads/{upload_id}/{index}"),
            )
            .header(CONTENT_TYPE, "application/octet-stream")
            .body(bytes),
        )
        .await
        .map(|_| ())
    }

    /// `POST /api/v1/uploads/{id}/complete` — сервер собирает блоб.
    ///
    /// M21: для голосового передаются длительность (0–300000 мс) и волна
    /// (до 80 сэмплов 0–100); для остальных файлов — `None`.
    pub async fn upload_complete(
        &self,
        upload_id: &str,
        duration_ms: Option<i64>,
        waveform: Option<&[i64]>,
    ) -> Result<Attachment, Error> {
        #[derive(Serialize)]
        struct Body<'a> {
            #[serde(skip_serializing_if = "Option::is_none")]
            duration_ms: Option<i64>,
            #[serde(skip_serializing_if = "Option::is_none")]
            waveform: Option<&'a [i64]>,
        }

        let reply = self
            .send(
                self.request(
                    Method::POST,
                    &format!("{API_PREFIX}/uploads/{upload_id}/complete"),
                )
                .json(&Body {
                    duration_ms,
                    waveform,
                }),
            )
            .await?;
        let envelope: AttachmentEnvelope = decode(&reply)?;
        Ok(envelope.attachment)
    }

    /// `DELETE /api/v1/uploads/{id}` — отменяет незавершённую загрузку.
    pub async fn upload_cancel(&self, upload_id: &str) -> Result<(), Error> {
        self.send(self.request(Method::DELETE, &format!("{API_PREFIX}/uploads/{upload_id}")))
            .await
            .map(|_| ())
    }

    // --- сессии -------------------------------------------------------------
    /// `GET /api/v1/auth/sessions`.
    pub async fn list_sessions(&self) -> Result<SessionList, Error> {
        let reply = self
            .send(self.request(Method::GET, &format!("{API_PREFIX}/auth/sessions")))
            .await?;
        decode(&reply)
    }

    /// `DELETE /api/v1/auth/sessions/{id}`.
    pub async fn revoke_session(&self, id: &str) -> Result<(), Error> {
        self.send(self.request(Method::DELETE, &format!("{API_PREFIX}/auth/sessions/{id}")))
            .await
            .map(|_| ())
    }

    /// `POST /api/v1/auth/reset-password` — без сессии.
    pub async fn reset_password(
        &self,
        email: &str,
        token: &str,
        new_password: &str,
    ) -> Result<(), Error> {
        #[derive(Serialize)]
        struct Body<'a> {
            email: &'a str,
            token: &'a str,
            new_password: &'a str,
        }

        self.send(
            self.request(Method::POST, &format!("{API_PREFIX}/auth/reset-password"))
                .json(&Body {
                    email,
                    token,
                    new_password,
                }),
        )
        .await
        .map(|_| ())
    }

    // --- беседы -------------------------------------------------------------

    /// Относительный путь аватара → абсолютный по адресу сервера этого клиента.
    /// Сервер отдаёт путь, потому что в браузере он должен остаться относительным.
    fn absolute_avatar(&self, path: Option<String>) -> Option<String> {
        path.map(|value| {
            if value.starts_with("http://") || value.starts_with("https://") {
                value
            } else {
                format!("{}{}", self.base_url.trim_end_matches('/'), value)
            }
        })
    }

    /// `GET /api/v1/conversations`. Порядок — `updated_at` по убыванию.
    pub async fn conversations_list(&self) -> Result<Vec<Conversation>, Error> {
        let reply = self
            .send(self.request(Method::GET, &format!("{API_PREFIX}/conversations")))
            .await?;
        let envelope: ConversationsEnvelope = decode(&reply)?;
        let mut items = envelope.items;
        for conversation in &mut items {
            conversation.peer.avatar_url =
                self.absolute_avatar(conversation.peer.avatar_url.take());
        }
        Ok(items)
    }

    /// `POST /api/v1/conversations`: открывает диалог с `peer`.
    ///
    /// `peer` — email, `@ник` или ULID пользователя. Ник разрешается через
    /// `GET /users/search`, затем беседа открывается по `peer_id`; email уходит
    /// как `peer_email`, ULID — сразу как `peer_id`.
    pub async fn conversation_open(&self, peer: &str) -> Result<Conversation, Error> {
        let peer = peer.trim();

        #[derive(Serialize)]
        struct EmailBody<'a> {
            peer_email: &'a str,
        }

        #[derive(Serialize)]
        struct IdBody<'a> {
            peer_id: &'a str,
        }

        let path = format!("{API_PREFIX}/conversations");
        let request = if let Some(username) = peer.strip_prefix('@') {
            let users = self.users_search(peer).await?;
            let user = pick_username(users, username)
                .ok_or_else(|| Error::NotFound(format!("пользователь @{username} не найден")))?;
            self.request(Method::POST, &path)
                .json(&IdBody { peer_id: &user.id })
        } else if peer.contains('@') {
            self.request(Method::POST, &path)
                .json(&EmailBody { peer_email: peer })
        } else {
            self.request(Method::POST, &path)
                .json(&IdBody { peer_id: peer })
        };

        let reply = self.send(request).await?;
        let envelope: ConversationEnvelope = decode(&reply)?;
        let mut conversation = envelope.conversation;
        conversation.peer.avatar_url = self.absolute_avatar(conversation.peer.avatar_url.take());
        Ok(conversation)
    }

    /// `GET /api/v1/conversations/{id}/messages`.
    ///
    /// `before` и `after` взаимоисключающи: оба сразу — `Error::InvalidCursor`
    /// без запроса к серверу.
    pub async fn messages_page(
        &self,
        conversation_id: &str,
        before: Option<&str>,
        after: Option<&str>,
        limit: Option<u32>,
    ) -> Result<MessagesPage, Error> {
        let query = messages_query(before, after, limit)?;
        let reply = self
            .send(
                self.request(
                    Method::GET,
                    &format!("{API_PREFIX}/conversations/{conversation_id}/messages"),
                )
                .query(&query),
            )
            .await?;
        decode(&reply)
    }

    /// `POST /api/v1/conversations/{id}/messages`.
    ///
    /// `client_id` — ULID идемпотентности, его придумывает вызывающий.
    /// Возвращает всю пачку: одно сообщение или результат пересылки.
    #[allow(clippy::too_many_arguments)]
    pub async fn message_send(
        &self,
        conversation_id: &str,
        client_id: &str,
        body: &str,
        kind: &str,
        attachment_ids: &[String],
        reply_to_id: Option<&str>,
        forward_ids: &[String],
    ) -> Result<Vec<Message>, Error> {
        #[derive(Serialize)]
        struct Body<'a> {
            client_id: &'a str,
            body: &'a str,
            kind: &'a str,
            attachment_ids: &'a [String],
            reply_to_id: Option<&'a str>,
            forward_ids: &'a [String],
        }

        let reply = self
            .send(
                self.request(
                    Method::POST,
                    &format!("{API_PREFIX}/conversations/{conversation_id}/messages"),
                )
                .json(&Body {
                    client_id,
                    body,
                    kind,
                    attachment_ids,
                    reply_to_id,
                    forward_ids,
                }),
            )
            .await?;
        let envelope: MessageEnvelope = decode(&reply)?;
        envelope.into_messages()
    }

    /// `PATCH /api/v1/messages/{id}` (M20): автор меняет текст.
    pub async fn message_edit(&self, id: &str, body: &str) -> Result<Message, Error> {
        #[derive(Serialize)]
        struct Body<'a> {
            body: &'a str,
        }

        #[derive(Deserialize)]
        struct Envelope {
            message: Message,
        }

        let reply = self
            .send(
                self.request(Method::PATCH, &format!("{API_PREFIX}/messages/{id}"))
                    .json(&Body { body }),
            )
            .await?;
        let envelope: Envelope = decode(&reply)?;
        Ok(envelope.message)
    }

    /// `PATCH /api/v1/conversations/{id}/pin` (M20): закрепить/открепить.
    ///
    /// `None` — открепить. Возвращает закреплённое сообщение или `None`.
    pub async fn conversation_pin(
        &self,
        id: &str,
        message_id: Option<&str>,
    ) -> Result<Option<Message>, Error> {
        #[derive(Serialize)]
        struct Body<'a> {
            message_id: Option<&'a str>,
        }

        #[derive(Deserialize)]
        struct Envelope {
            #[serde(default)]
            pinned_message: Option<Message>,
        }

        let reply = self
            .send(
                self.request(
                    Method::PATCH,
                    &format!("{API_PREFIX}/conversations/{id}/pin"),
                )
                .json(&Body { message_id }),
            )
            .await?;
        let envelope: Envelope = decode(&reply)?;
        Ok(envelope.pinned_message)
    }

    /// `POST /api/v1/conversations/{id}/read`.
    pub async fn conversation_read(&self, conversation_id: &str, up_to: &str) -> Result<(), Error> {
        #[derive(Serialize)]
        struct Body<'a> {
            up_to: &'a str,
        }

        self.send(
            self.request(
                Method::POST,
                &format!("{API_PREFIX}/conversations/{conversation_id}/read"),
            )
            .json(&Body { up_to }),
        )
        .await
        .map(|_| ())
    }

    /// `DELETE /api/v1/conversations/{id}` → `204`.
    ///
    /// Скрывает беседу у вызывающего на всех устройствах. Сообщения не удаляются
    /// и остаются доступными собеседнику и админке.
    pub async fn delete_conversation(&self, id: &str) -> Result<(), Error> {
        self.send(self.request(Method::DELETE, &format!("{API_PREFIX}/conversations/{id}")))
            .await
            .map(|_| ())
    }

    /// `DELETE /api/v1/messages/{id}` с `{scope:"me"|"all"}` → `204`.
    ///
    /// `scope=me` скрывает сообщение только у вызывающего, `all` — у обоих.
    /// Из БД сообщение не стирается, меняется `deleted`.
    pub async fn delete_message(&self, id: &str, scope: &str) -> Result<(), Error> {
        #[derive(Serialize)]
        struct Body<'a> {
            scope: &'a str,
        }

        self.send(
            self.request(Method::DELETE, &format!("{API_PREFIX}/messages/{id}"))
                .json(&Body { scope }),
        )
        .await
        .map(|_| ())
    }

    // --- контакты -----------------------------------------------------------

    /// `GET /api/v1/users/search?q=…`.
    pub async fn users_search(&self, q: &str) -> Result<Vec<UserPublic>, Error> {
        let reply = self
            .send(
                self.request(Method::GET, &format!("{API_PREFIX}/users/search"))
                    .query(&[("q", q)]),
            )
            .await?;
        let envelope: UsersEnvelope = decode(&reply)?;
        let mut items = envelope.items;
        for user in &mut items {
            user.avatar_url = self.absolute_avatar(user.avatar_url.take());
        }
        Ok(items)
    }

    /// `POST /api/v1/contact-codes`.
    pub async fn contact_code_create(&self) -> Result<ContactCode, Error> {
        let reply = self
            .send(self.request(Method::POST, &format!("{API_PREFIX}/contact-codes")))
            .await?;
        decode(&reply)
    }

    /// `POST /api/v1/contact-codes/{code}/resolve`.
    pub async fn contact_code_resolve(&self, code: &str) -> Result<UserPublic, Error> {
        let code = code.trim();
        let reply = self
            .send(self.request(
                Method::POST,
                &format!("{API_PREFIX}/contact-codes/{code}/resolve"),
            ))
            .await?;
        let envelope: UserPublicEnvelope = decode(&reply)?;
        let mut user = envelope.user;
        user.avatar_url = self.absolute_avatar(user.avatar_url.take());
        Ok(user)
    }

    // --- админ-панель (SPEC-ADMIN §3–§7) -----------------------------------

    /// `GET /api/v1/admin/users?q=&before=&limit=`.
    pub async fn admin_users(
        &self,
        q: Option<&str>,
        before: Option<&str>,
        limit: Option<u32>,
    ) -> Result<AdminUsersPage, Error> {
        let mut query: Vec<(&str, String)> = Vec::new();
        if let Some(q) = q {
            if !q.trim().is_empty() {
                query.push(("q", q.trim().to_string()));
            }
        }
        if let Some(before) = before {
            query.push(("before", before.to_string()));
        }
        if let Some(limit) = limit {
            query.push(("limit", limit.to_string()));
        }

        let reply = self
            .send(
                self.admin_request(Method::GET, &format!("{API_PREFIX}/admin/users"), None)
                    .query(&query),
            )
            .await?;
        decode(&reply)
    }

    /// `POST /api/v1/admin/users/{id}/disable` → `204`.
    pub async fn admin_set_disabled(
        &self,
        id: &str,
        disabled: bool,
        confirm_password: &str,
    ) -> Result<(), Error> {
        #[derive(Serialize)]
        struct Body {
            disabled: bool,
        }

        self.send(
            self.admin_request(
                Method::POST,
                &format!("{API_PREFIX}/admin/users/{id}/disable"),
                Some(confirm_password),
            )
            .json(&Body { disabled }),
        )
        .await
        .map(|_| ())
    }

    /// `POST /api/v1/admin/users/{id}/reset-password` → `{token,expires_at}`.
    pub async fn admin_reset_password(
        &self,
        id: &str,
        confirm_password: &str,
    ) -> Result<PasswordResetToken, Error> {
        let reply = self
            .send(self.admin_request(
                Method::POST,
                &format!("{API_PREFIX}/admin/users/{id}/reset-password"),
                Some(confirm_password),
            ))
            .await?;
        decode(&reply)
    }

    /// `DELETE /api/v1/admin/users/{id}` → `204`.
    pub async fn admin_delete_user(
        &self,
        id: &str,
        confirm_email: &str,
        confirm_password: &str,
    ) -> Result<(), Error> {
        #[derive(Serialize)]
        struct Body<'a> {
            confirm_email: &'a str,
        }

        self.send(
            self.admin_request(
                Method::DELETE,
                &format!("{API_PREFIX}/admin/users/{id}"),
                Some(confirm_password),
            )
            .json(&Body { confirm_email }),
        )
        .await
        .map(|_| ())
    }

    /// `GET /api/v1/admin/sessions`.
    pub async fn admin_sessions(&self) -> Result<SessionList, Error> {
        let reply = self
            .send(self.admin_request(Method::GET, &format!("{API_PREFIX}/admin/sessions"), None))
            .await?;
        decode(&reply)
    }

    /// `DELETE /api/v1/admin/sessions/{id}` → `204`.
    pub async fn admin_revoke_session(
        &self,
        id: &str,
        confirm_password: &str,
    ) -> Result<(), Error> {
        self.send(self.admin_request(
            Method::DELETE,
            &format!("{API_PREFIX}/admin/sessions/{id}"),
            Some(confirm_password),
        ))
        .await
        .map(|_| ())
    }

    /// `GET /api/v1/admin/invites`.
    pub async fn admin_invites(&self) -> Result<Vec<Invite>, Error> {
        let reply = self
            .send(self.admin_request(Method::GET, &format!("{API_PREFIX}/admin/invites"), None))
            .await?;
        let envelope: InvitesEnvelope = decode(&reply)?;
        Ok(envelope.items)
    }

    /// `POST /api/v1/admin/invites` → `201 {invite}`.
    pub async fn admin_create_invite(&self, confirm_password: &str) -> Result<Invite, Error> {
        let reply = self
            .send(self.admin_request(
                Method::POST,
                &format!("{API_PREFIX}/admin/invites"),
                Some(confirm_password),
            ))
            .await?;
        let envelope: InviteEnvelope = decode(&reply)?;
        Ok(envelope.invite)
    }

    /// `GET /api/v1/admin/stats` → `{stats}`.
    pub async fn admin_stats(&self) -> Result<AdminStats, Error> {
        let reply = self
            .send(self.admin_request(Method::GET, &format!("{API_PREFIX}/admin/stats"), None))
            .await?;
        let envelope: StatsEnvelope = decode(&reply)?;
        Ok(envelope.stats)
    }

    /// `GET /api/v1/admin/audit?before=&limit=`.
    pub async fn admin_audit(
        &self,
        before: Option<&str>,
        limit: Option<u32>,
    ) -> Result<AdminAuditPage, Error> {
        let mut query: Vec<(&str, String)> = Vec::new();
        if let Some(before) = before {
            query.push(("before", before.to_string()));
        }
        if let Some(limit) = limit {
            query.push(("limit", limit.to_string()));
        }

        let reply = self
            .send(
                self.admin_request(Method::GET, &format!("{API_PREFIX}/admin/audit"), None)
                    .query(&query),
            )
            .await?;
        decode(&reply)
    }

    /// `GET /api/v1/admin/users/{id}/conversations` → `{items:[conversation]}`.
    pub async fn admin_user_conversations(
        &self,
        user_id: &str,
    ) -> Result<Vec<Conversation>, Error> {
        let reply = self
            .send(self.admin_request(
                Method::GET,
                &format!("{API_PREFIX}/admin/users/{user_id}/conversations"),
                None,
            ))
            .await?;
        let envelope: ConversationsEnvelope = decode(&reply)?;
        let mut items = envelope.items;
        for conversation in &mut items {
            conversation.peer.avatar_url =
                self.absolute_avatar(conversation.peer.avatar_url.take());
        }
        Ok(items)
    }

    /// `GET /api/v1/admin/conversations/{id}/messages` → `{items,has_more}`.
    ///
    /// В отличие от клиентской страницы включает удалённые сообщения
    /// (`deleted = true`, `body = null`).
    pub async fn admin_conversation_messages(
        &self,
        conversation_id: &str,
        before: Option<&str>,
        limit: Option<u32>,
    ) -> Result<MessagesPage, Error> {
        let query = messages_query(before, None, limit)?;
        let reply = self
            .send(
                self.admin_request(
                    Method::GET,
                    &format!("{API_PREFIX}/admin/conversations/{conversation_id}/messages"),
                    None,
                )
                .query(&query),
            )
            .await?;
        decode(&reply)
    }

    /// `GET /api/v1/admin/blobs?before=<sha>&limit=` → `{items,has_more}`.
    pub async fn admin_blobs(
        &self,
        before: Option<&str>,
        limit: Option<u32>,
    ) -> Result<AdminBlobsPage, Error> {
        let mut query: Vec<(&str, String)> = Vec::new();
        if let Some(before) = before {
            query.push(("before", before.to_string()));
        }
        if let Some(limit) = limit {
            query.push(("limit", limit.to_string()));
        }

        let reply = self
            .send(
                self.admin_request(Method::GET, &format!("{API_PREFIX}/admin/blobs"), None)
                    .query(&query),
            )
            .await?;
        decode(&reply)
    }

    /// `DELETE /api/v1/admin/blobs/{sha}` → `204`.
    pub async fn admin_blob_delete(&self, sha: &str, confirm_password: &str) -> Result<(), Error> {
        self.send(self.admin_request(
            Method::DELETE,
            &format!("{API_PREFIX}/admin/blobs/{sha}"),
            Some(confirm_password),
        ))
        .await
        .map(|_| ())
    }

    /// `GET /api/v1/admin/uploads` → `{items}`.
    pub async fn admin_uploads(&self) -> Result<Vec<AdminUpload>, Error> {
        let reply = self
            .send(self.admin_request(Method::GET, &format!("{API_PREFIX}/admin/uploads"), None))
            .await?;
        let envelope: AdminUploadsEnvelope = decode(&reply)?;
        Ok(envelope.items)
    }

    /// `DELETE /api/v1/admin/uploads/{id}` → `204`.
    pub async fn admin_upload_cancel(&self, id: &str, confirm_password: &str) -> Result<(), Error> {
        self.send(self.admin_request(
            Method::DELETE,
            &format!("{API_PREFIX}/admin/uploads/{id}"),
            Some(confirm_password),
        ))
        .await
        .map(|_| ())
    }

    // --- транспорт ----------------------------------------------------------

    /// Собирает запрос к `/admin/*`, добавляя `X-Confirm-Password` на мутациях.
    ///
    /// `confirm_password = None` — чтение: заголовок не отправляется.
    fn admin_request(
        &self,
        method: Method,
        path: &str,
        confirm_password: Option<&str>,
    ) -> RequestBuilder {
        let builder = self.request(method, path);
        match confirm_password {
            Some(password) => builder.header(CONFIRM_PASSWORD_HEADER, password),
            None => builder,
        }
    }

    fn request(&self, method: Method, path: &str) -> RequestBuilder {
        let url = format!("{}{path}", self.base_url);
        let mut builder = self
            .http
            .request(method.clone(), url)
            .timeout(REQUEST_TIMEOUT);
        if method == Method::POST
            || method == Method::PATCH
            || method == Method::PUT
            || method == Method::DELETE
        {
            builder = builder.header("X-Requested-With", "mm");
        }
        if let Some(token) = self.token() {
            builder = builder.header(COOKIE, format!("{SESSION_COOKIE}={token}"));
        }
        builder
    }

    async fn send(&self, builder: RequestBuilder) -> Result<Reply, Error> {
        let response = builder.send().await?;
        let status = response.status();
        let headers = response.headers().clone();
        let body = response.bytes().await?.to_vec();

        if status.is_success() {
            Ok(Reply { headers, body })
        } else {
            Err(parse_api_error(status.as_u16(), &body))
        }
    }
}

struct Reply {
    headers: HeaderMap,
    body: Vec<u8>,
}

fn decode<T: serde::de::DeserializeOwned>(reply: &Reply) -> Result<T, Error> {
    Ok(serde_json::from_slice(&reply.body)?)
}

/// Query-параметры страницы сообщений. Оба курсора сразу — `InvalidCursor`.
fn messages_query(
    before: Option<&str>,
    after: Option<&str>,
    limit: Option<u32>,
) -> Result<Vec<(&'static str, String)>, Error> {
    if before.is_some() && after.is_some() {
        return Err(Error::InvalidCursor(
            "before and after are mutually exclusive".to_string(),
        ));
    }

    let mut query = Vec::new();
    if let Some(before) = before {
        query.push(("before", before.to_string()));
    }
    if let Some(after) = after {
        query.push(("after", after.to_string()));
    }
    if let Some(limit) = limit {
        query.push(("limit", limit.to_string()));
    }
    Ok(query)
}

/// Выбирает пользователя по нику: точное совпадение без учёта регистра,
/// иначе единственный результат поиска.
fn pick_username(users: Vec<UserPublic>, username: &str) -> Option<UserPublic> {
    if let Some(exact) = users.iter().find(|user| {
        user.username
            .as_deref()
            .is_some_and(|name| name.eq_ignore_ascii_case(username))
    }) {
        return Some(exact.clone());
    }
    if users.len() == 1 {
        users.into_iter().next()
    } else {
        None
    }
}

/// Сколько id в одном кадре `delivered`: 500 × 29 байт < 64 КиБ (§7).
pub const DELIVERED_CHUNK: usize = 500;

/// Кадр `typing` (клиент → сервер, [[CONTRACT|Контракт]] §7).
///
/// Транспорт — WebSocket; `mm-api` только собирает кадр, отправляет его
/// вызывающая сторона (Tauri-ядро).
pub fn send_typing(conversation_id: &str) -> serde_json::Value {
    serde_json::json!({ "t": "typing", "conversation_id": conversation_id })
}

/// Кадры `delivered`, нарезанные по [`DELIVERED_CHUNK`].
///
/// Пустой список — пустой вектор кадров: слать нечего.
pub fn send_delivered(ids: &[String]) -> Vec<serde_json::Value> {
    ids.chunks(DELIVERED_CHUNK)
        .map(|chunk| serde_json::json!({ "t": "delivered", "ids": chunk }))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::header::HeaderValue;

    #[test]
    fn deserializes_user() {
        let json = r#"{
            "id": "01J00000000000000000000000",
            "email": "a@b.c",
            "display_name": "A",
            "role": "admin",
            "disabled": false,
            "deleted_at": null,
            "created_at": 1735700000000,
            "last_seen": 1735700000000
        }"#;
        let user: User = serde_json::from_str(json).unwrap();
        assert_eq!(user.role, Role::Admin);
        assert_eq!(user.email, "a@b.c");
        assert!(!user.disabled);
        assert_eq!(user.deleted_at, None);
    }

    #[test]
    fn deserializes_message_statuses() {
        for (raw, expected) in [
            ("sent", MessageStatus::Sent),
            ("delivered", MessageStatus::Delivered),
            ("read", MessageStatus::Read),
            ("failed", MessageStatus::Failed),
        ] {
            assert_eq!(
                serde_json::from_str::<MessageStatus>(&format!("\"{raw}\"")).unwrap(),
                expected
            );
        }
    }

    #[test]
    fn deserializes_auth_config() {
        let config: AuthConfig = serde_json::from_str(
            r#"{"registration":"open","signup_code_required":false,"bootstrap_required":true}"#,
        )
        .unwrap();
        assert_eq!(config.registration, RegistrationMode::Open);
        assert!(!config.signup_code_required);
        assert!(config.bootstrap_required);
    }

    #[test]
    fn deserializes_session_with_current() {
        let session: Session = serde_json::from_str(
            r#"{"id":"01J","user_id":"01U","ua":"Tauri/2","ip":"203.0.113.5",
                "created_at":1,"expires_at":2,"current":true}"#,
        )
        .unwrap();
        assert!(session.current);
        assert_eq!(session.ua.as_deref(), Some("Tauri/2"));
    }

    #[test]
    fn parses_error_envelope() {
        let envelope: ErrorEnvelope = serde_json::from_str(
            r#"{"error":{"code":"unauthenticated","message":"no cookie","request_id":"req-1"}}"#,
        )
        .unwrap();
        assert_eq!(envelope.error.code, "unauthenticated");
        assert_eq!(envelope.error.request_id.as_deref(), Some("req-1"));
    }

    #[test]
    fn parses_api_error_from_body() {
        let body = br#"{"error":{"code":"invalid_credentials","message":"bad","request_id":null}}"#;
        let error = parse_api_error(401, body);
        assert_eq!(error.status(), Some(401));
        let api = error.api_error().expect("api error");
        assert_eq!(api.code, "invalid_credentials");
        assert_eq!(api.message, "bad");
    }

    #[test]
    fn falls_back_to_http_status() {
        let error = parse_api_error(502, b"<html>bad gateway</html>");
        assert!(matches!(error, Error::HttpStatus { status: 502 }));
        assert!(error.api_error().is_none());
    }

    #[test]
    fn extracts_session_cookie() {
        let mut headers = HeaderMap::new();
        headers.append(
            SET_COOKIE,
            HeaderValue::from_static("mm_session=abc123; Path=/; HttpOnly; SameSite=Lax"),
        );
        assert_eq!(session_token_from(&headers).as_deref(), Some("abc123"));
    }

    #[test]
    fn extracts_session_cookie_among_others() {
        let mut headers = HeaderMap::new();
        headers.append(SET_COOKIE, HeaderValue::from_static("theme=dark; Path=/"));
        headers.append(
            SET_COOKIE,
            HeaderValue::from_static("mm_session=\"quoted-token\"; Max-Age=2592000"),
        );
        assert_eq!(
            session_token_from(&headers).as_deref(),
            Some("quoted-token")
        );
    }

    #[test]
    fn ignores_missing_session_cookie() {
        let mut headers = HeaderMap::new();
        headers.append(SET_COOKIE, HeaderValue::from_static("theme=dark; Path=/"));
        assert_eq!(session_token_from(&headers), None);
    }

    #[test]
    fn strips_trailing_slash() {
        let client = Client::new("http://localhost:8081/");
        assert_eq!(client.base_url(), "http://localhost:8081");
    }

    #[test]
    fn token_is_shared_between_clones() {
        let client = Client::new("http://localhost:8081").with_token("t");
        let clone = client.clone();
        assert_eq!(clone.token().as_deref(), Some("t"));
        clone.clear_token();
        assert_eq!(client.token(), None);
    }

    #[test]
    fn deserializes_attachment_envelope() {
        let attachment: Attachment = serde_json::from_str(
            r#"{"id":"01A","name":"photo.jpg","mime":"image/jpeg","size":184320,
                "kind":"image","width":1920,"height":1080,"duration_ms":null,
                "blob_sha":"abc","thumb":"/api/v1/thumbs/abc","expired":false}"#,
        )
        .unwrap();
        assert_eq!(attachment.kind, "image");
        assert_eq!(attachment.size, 184_320);
        assert_eq!(attachment.blob_sha, "abc");
        assert_eq!(attachment.thumb.as_deref(), Some("/api/v1/thumbs/abc"));
        assert!(!attachment.expired);
    }

    #[test]
    fn attachment_defaults_are_permissive() {
        let attachment: Attachment = serde_json::from_str(
            r#"{"id":"01A","name":"a.bin","mime":"application/octet-stream",
                "size":1,"kind":"file","blob_sha":"abc"}"#,
        )
        .unwrap();
        assert_eq!(attachment.width, None);
        assert_eq!(attachment.duration_ms, None);
        assert_eq!(attachment.thumb, None);
        assert!(!attachment.expired);
    }

    #[test]
    fn deserializes_upload_ticket() {
        let ticket: UploadTicket =
            serde_json::from_str(r#"{"upload_id":"01U","chunk_size":4194304}"#).unwrap();
        assert_eq!(ticket.upload_id, "01U");
        assert_eq!(ticket.chunk_size, 4 * 1024 * 1024);
    }

    #[test]
    fn message_carries_optional_attachment() {
        let message: Message = serde_json::from_str(
            r#"{"id":"01J","conversation_id":"01C","sender_id":"01U",
                "kind":"image","body":"","client_id":"01K","status":"sent",
                "sent_at":1,"attachment":{"id":"01A","name":"p.jpg",
                "mime":"image/jpeg","size":2,"kind":"image","blob_sha":"abc"}}"#,
        )
        .unwrap();
        assert_eq!(
            message
                .attachment
                .as_ref()
                .map(|item| item.blob_sha.as_str()),
            Some("abc")
        );
    }

    #[test]
    fn message_carries_attachments() {
        let message: Message = serde_json::from_str(
            r#"{"id":"01J","conversation_id":"01C","sender_id":"01U",
                "kind":"image","body":"","client_id":"01K","status":"sent",
                "sent_at":1,
                "attachment":{"id":"01A","name":"a.jpg","mime":"image/jpeg",
                    "size":2,"kind":"image","blob_sha":"abc"},
                "attachments":[
                  {"id":"01A","name":"a.jpg","mime":"image/jpeg","size":2,"kind":"image","blob_sha":"abc"},
                  {"id":"01B","name":"b.pdf","mime":"application/pdf","size":3,"kind":"file","blob_sha":"def"}
                ]}"#,
        )
        .unwrap();
        assert_eq!(message.attachments.len(), 2);
        assert_eq!(message.attachments[1].blob_sha, "def");
        assert_eq!(
            message.attachment.as_ref().map(|item| item.id.as_str()),
            Some("01A")
        );
    }

    #[test]
    fn message_envelope_returns_whole_batch() {
        let envelope: MessageEnvelope = serde_json::from_str(
            r#"{"messages":[{"id":"01J","conversation_id":"01C","sender_id":"01U",
                "kind":"text","body":"hi","client_id":"01K","status":"sent","sent_at":1},
                {"id":"01K","conversation_id":"01C","sender_id":"01U",
                "kind":"text","body":"second","client_id":"01L","status":"sent","sent_at":2}]}"#,
        )
        .unwrap();
        let messages = envelope.into_messages().unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].id, "01J");
        assert_eq!(messages[1].id, "01K");
    }

    #[test]
    fn message_envelope_accepts_single_message() {
        let envelope: MessageEnvelope = serde_json::from_str(
            r#"{"message":{"id":"01J","conversation_id":"01C","sender_id":"01U",
                "kind":"text","body":"hi","client_id":"01K","status":"sent","sent_at":1}}"#,
        )
        .unwrap();
        let messages = envelope.into_messages().unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].id, "01J");
    }

    #[test]
    fn message_carries_reply_and_forward_snapshot() {
        let message: Message = serde_json::from_str(
            r#"{"id":"01J","conversation_id":"01C","sender_id":"01U",
                "kind":"text","body":"hi","client_id":"01K","status":"sent","sent_at":1,
                "reply_to":{"id":"01A","sender_id":"01V","sender_name":"Аня",
                    "kind":"text","excerpt":"hello","has_attachment":false,"deleted":false},
                "forwarded_from":{"id":"01W","display_name":"Боря","online":false},
                "forward_batch_id":"01BATCH"}"#,
        )
        .unwrap();
        let reply = message.reply_to.expect("reply");
        assert_eq!(reply.id, "01A");
        assert_eq!(reply.sender_name, "Аня");
        assert_eq!(reply.excerpt, "hello");
        assert!(!reply.deleted);
        assert_eq!(
            message.forwarded_from.as_ref().map(|user| user.id.as_str()),
            Some("01W")
        );
        assert_eq!(message.forward_batch_id.as_deref(), Some("01BATCH"));
    }

    #[test]
    fn deserializes_messages_page_with_has_more() {
        let page: MessagesPage = serde_json::from_str(
            r#"{"items":[{"id":"01J","conversation_id":"01C","sender_id":"01U",
                 "kind":"text","body":"hi","client_id":"01K","status":"delivered",
                 "sent_at":1,"delivered_at":2,"read_at":null,
                 "failed_at":null,"fail_reason":null}],
                "has_more":true}"#,
        )
        .unwrap();
        assert!(page.has_more);
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].status, MessageStatus::Delivered);
        assert_eq!(page.items[0].body.as_deref(), Some("hi"));
        assert!(!page.items[0].deleted);
    }

    #[test]
    fn deserializes_deleted_message_with_null_body() {
        let message: Message = serde_json::from_str(
            r#"{"id":"01J","conversation_id":"01C","sender_id":"01U",
                "kind":"text","body":null,"client_id":"01K","status":"sent",
                "sent_at":1,"deleted":true}"#,
        )
        .unwrap();
        assert!(message.deleted);
        assert_eq!(message.body, None);
        assert_eq!(message.delivered_at, None);
        assert_eq!(message.fail_reason, None);
    }

    #[test]
    fn deleted_defaults_to_false_when_field_absent() {
        let message: Message = serde_json::from_str(
            r#"{"id":"01J","conversation_id":"01C","sender_id":"01U",
                "kind":"text","body":"hi","client_id":"01K","status":"sent",
                "sent_at":1}"#,
        )
        .unwrap();
        assert!(!message.deleted);
        assert_eq!(message.body.as_deref(), Some("hi"));
    }

    #[test]
    fn deserializes_admin_blobs_page() {
        let page: AdminBlobsPage = serde_json::from_str(
            r#"{"items":[{"sha256":"ab12","size":2692176,"mime":"image/png",
                 "created_at":1735700000000,"last_access_at":1735700000001,
                 "expires_at":1736304800000,
                 "attachments":[{"id":"01A","name":"photo.png",
                   "conversation_id":"01C","message_id":"01M"}]}],
                "has_more":true}"#,
        )
        .unwrap();
        assert!(page.has_more);
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].sha256, "ab12");
        assert_eq!(page.items[0].attachments.len(), 1);
        assert_eq!(page.items[0].attachments[0].name, "photo.png");
    }

    #[test]
    fn admin_blob_allows_missing_optional_fields() {
        let blob: AdminBlob = serde_json::from_str(
            r#"{"sha256":"ab12","size":10,"mime":"text/plain","created_at":1}"#,
        )
        .unwrap();
        assert_eq!(blob.last_access_at, None);
        assert_eq!(blob.expires_at, None);
        assert!(blob.attachments.is_empty());
    }

    #[test]
    fn deserializes_admin_upload() {
        let upload: AdminUpload = serde_json::from_str(
            r#"{"id":"01U","user_id":"01X","user_email":"a@b.c","name":"photo.png",
                "mime":"image/png","size":2692176,"received":1048576,
                "created_at":1735700000000}"#,
        )
        .unwrap();
        assert_eq!(upload.received, 1_048_576);
        assert_eq!(upload.user_email, "a@b.c");
    }

    #[test]
    fn builds_typing_frame() {
        let frame = send_typing("01C");
        assert_eq!(frame["t"], "typing");
        assert_eq!(frame["conversation_id"], "01C");
    }

    #[test]
    fn delivered_frames_are_chunked() {
        assert!(send_delivered(&[]).is_empty());

        let ids: Vec<String> = (0..=DELIVERED_CHUNK)
            .map(|index| format!("{index:026}"))
            .collect();
        let frames = send_delivered(&ids);
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0]["t"], "delivered");
        assert_eq!(frames[0]["ids"].as_array().unwrap().len(), DELIVERED_CHUNK);
        assert_eq!(frames[1]["ids"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn deserializes_conversation_peer_as_user_public() {
        let conversation: Conversation = serde_json::from_str(
            r#"{"id":"01C","kind":"direct",
                "peer":{"id":"01U","email":"a@b.c","display_name":"A","role":"user",
                        "disabled":false,"deleted_at":null,"created_at":1,"last_seen":2,
                        "username":"amarok","avatar_url":null,"online":true},
                "last_message":null,"unread":3,"updated_at":4}"#,
        )
        .unwrap();
        assert_eq!(conversation.peer.username.as_deref(), Some("amarok"));
        assert!(conversation.peer.online);
        assert_eq!(conversation.unread, 3);
        assert!(conversation.last_message.is_none());
    }

    #[test]
    fn user_public_defaults_optional_fields() {
        let user: UserPublic = serde_json::from_str(r#"{"id":"01U","display_name":"A"}"#).unwrap();
        assert_eq!(user.username, None);
        assert_eq!(user.avatar_url, None);
        assert!(!user.online);
    }

    #[test]
    fn messages_query_keeps_single_cursor_and_limit() {
        assert_eq!(
            messages_query(Some("01B"), None, Some(20)).unwrap(),
            vec![("before", "01B".to_string()), ("limit", "20".to_string())]
        );
        assert_eq!(
            messages_query(None, Some("01A"), None).unwrap(),
            vec![("after", "01A".to_string())]
        );
        assert!(messages_query(None, None, None).unwrap().is_empty());
    }

    #[test]
    fn messages_query_rejects_both_cursors() {
        let error = messages_query(Some("01B"), Some("01A"), None).unwrap_err();
        assert!(matches!(error, Error::InvalidCursor(_)));
    }

    #[tokio::test]
    async fn messages_page_does_not_send_both_cursors() {
        // Адрес заведомо недоступен: если бы клиент отправил запрос, была бы Network.
        let client = Client::new("http://127.0.0.1:1");
        let error = client
            .messages_page("01C", Some("01B"), Some("01A"), None)
            .await
            .unwrap_err();
        assert!(matches!(error, Error::InvalidCursor(_)));
    }

    #[test]
    fn maps_invalid_cursor_from_server() {
        let body = br#"{"error":{"code":"invalid_cursor","message":"both cursors"}}"#;
        let error = parse_api_error(400, body);
        assert!(matches!(error, Error::InvalidCursor(_)));
        assert!(error.api_error().is_none());
    }

    #[test]
    fn admin_mutations_send_confirm_header() {
        let client = Client::new("http://127.0.0.1:1");

        for (method, path) in [
            (
                Method::POST,
                format!("{API_PREFIX}/admin/users/01U/disable"),
            ),
            (
                Method::POST,
                format!("{API_PREFIX}/admin/users/01U/reset-password"),
            ),
            (Method::DELETE, format!("{API_PREFIX}/admin/users/01U")),
            (Method::POST, format!("{API_PREFIX}/admin/invites")),
            (Method::DELETE, format!("{API_PREFIX}/admin/sessions/01S")),
        ] {
            let request = client
                .admin_request(method.clone(), &path, Some("s3cret"))
                .build()
                .unwrap();
            assert_eq!(
                request
                    .headers()
                    .get(CONFIRM_PASSWORD_HEADER)
                    .and_then(|value| value.to_str().ok()),
                Some("s3cret"),
                "{method} {path}"
            );
            assert_eq!(
                request
                    .headers()
                    .get("X-Requested-With")
                    .and_then(|value| value.to_str().ok()),
                Some("mm"),
                "{method} {path}"
            );
        }
    }

    #[test]
    fn admin_reads_skip_confirm_header() {
        let client = Client::new("http://127.0.0.1:1");

        for path in [
            format!("{API_PREFIX}/admin/users"),
            format!("{API_PREFIX}/admin/sessions"),
            format!("{API_PREFIX}/admin/invites"),
            format!("{API_PREFIX}/admin/stats"),
            format!("{API_PREFIX}/admin/audit"),
        ] {
            let request = client
                .admin_request(Method::GET, &path, None)
                .build()
                .unwrap();
            assert!(
                request.headers().get(CONFIRM_PASSWORD_HEADER).is_none(),
                "GET {path} must not confirm a password"
            );
            assert!(
                request.headers().get("X-Requested-With").is_none(),
                "GET {path} must not carry the mutation header"
            );
        }
    }

    #[test]
    fn update_me_is_patch_with_mutation_header() {
        let client = Client::new("http://127.0.0.1:1");
        let request = client
            .request(Method::PATCH, &format!("{API_PREFIX}/me"))
            .build()
            .unwrap();

        assert_eq!(request.method(), Method::PATCH);
        assert_eq!(
            request
                .headers()
                .get("X-Requested-With")
                .and_then(|value| value.to_str().ok()),
            Some("mm")
        );
    }

    #[test]
    fn deserializes_admin_users_page() {
        let page: AdminUsersPage = serde_json::from_str(
            r#"{"items":[{"id":"01U","email":"a@b.c","display_name":"A","role":"admin",
                    "disabled":true,"deleted_at":null,"created_at":1,"last_seen":null,
                    "messages_count":7}],"total":1}"#,
        )
        .unwrap();
        assert_eq!(page.total, 1);
        assert!(page.items[0].disabled);
        assert_eq!(page.items[0].messages_count, 7);
        assert_eq!(page.items[0].last_seen, None);
    }

    #[test]
    fn deserializes_admin_stats_and_audit() {
        let stats: StatsEnvelope = serde_json::from_str(
            r#"{"stats":{"uptime_sec":1,"db_size_bytes":2,"ws_connections":3,
                    "messages_total":4,"users_total":5,"rss_bytes":6}}"#,
        )
        .unwrap();
        assert_eq!(stats.stats.users_total, 5);

        let audit: AdminAudit = serde_json::from_str(
            r#"{"id":17,"actor_id":"01A","action":"user.disabled","result":"ok",
                "target":"01U","ip":"203.0.113.5","at":1735700000000}"#,
        )
        .unwrap();
        assert_eq!(audit.id, 17);
        assert_eq!(audit.action, "user.disabled");
        assert_eq!(audit.result, "ok");
    }

    #[test]
    fn deserializes_invite_and_reset_token() {
        let invite: Invite = serde_json::from_str(
            r#"{"code":"ABCDEFGHJKLM","created_by":"01A","created_at":1,
                "expires_at":null,"used_by":null,"used_at":null}"#,
        )
        .unwrap();
        assert_eq!(invite.code, "ABCDEFGHJKLM");
        assert_eq!(invite.expires_at, None);

        let token: PasswordResetToken =
            serde_json::from_str(r#"{"token":"abc","expires_at":2}"#).unwrap();
        assert_eq!(token.token, "abc");
        assert_eq!(token.expires_at, 2);
    }
}
