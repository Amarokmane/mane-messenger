//! IPC-команды авторизации и настроек.
//!
//! HTTP делает только `mm_api::Client`; UI получает JSON через `invoke`.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use mm_api::{AuthConfig, AvatarResponse, Client, User};
use tauri::{AppHandle, Emitter, State};

use crate::api::{GifDto, Http, LinkPreviewDto, PushConfig};
use crate::auth::{self, AppError};
use crate::model::{
    Attendance, ContactCode, Conversation, CreatedInvite, GroupMember, InviteInfo, Items, Message,
    MessagePage, MessageStatus, SearchPage, Session, Sticker, StickerPack, StreamState, UserPublic,
};
use crate::settings::{self, Settings, SettingsView};
use crate::store::{Cache, MAX_SEND_ATTEMPTS, now_ms};
use crate::stream::StreamHandle;

/// Состояние Tauri-ядра: HTTP-клиент, настройки, кэш и WebSocket.
pub struct AppState {
    client: RwLock<Arc<Client>>,
    settings: Mutex<Settings>,
    cache: Option<Arc<Cache>>,
    http: Http,
    stream: StreamHandle,
    /// Пути, пришедшие нативным drag&drop. Только их разрешено загружать.
    dropped: Mutex<HashSet<PathBuf>>,
}

impl AppState {
    pub fn new(client: Client, settings: Settings) -> Self {
        let cache = match Cache::open_default() {
            Ok(cache) => Some(Arc::new(cache)),
            Err(err) => {
                log::warn!("cache unavailable: {}", err.error.message);
                None
            }
        };

        Self {
            client: RwLock::new(Arc::new(client)),
            settings: Mutex::new(settings),
            cache,
            http: Http::new(),
            stream: StreamHandle::new(),
            dropped: Mutex::new(HashSet::new()),
        }
    }

    /// Запоминает пути из нативного drag&drop (канонические).
    pub fn allow_dropped_paths(&self, paths: Vec<PathBuf>) {
        let mut dropped = self
            .dropped
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        // Защита от бесконечного роста, если событий много, а файлы не грузят.
        if dropped.len() > 256 {
            dropped.clear();
        }

        for path in paths {
            if let Ok(path) = std::fs::canonicalize(path) {
                dropped.insert(path);
            }
        }
    }

    /// Проверяет, что путь пришёл нативным drag&drop.
    pub fn is_dropped_path(&self, path: &Path) -> bool {
        self.dropped
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains(path)
    }

    /// Убирает путь из разрешённых после успешной отправки.
    pub fn forget_dropped_path(&self, path: &Path) {
        self.dropped
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(path);
    }

    pub(crate) fn client(&self) -> Arc<Client> {
        self.client
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn cache(&self) -> Result<Arc<Cache>, AppError> {
        self.cache
            .clone()
            .ok_or_else(|| AppError::storage("Локальный кэш недоступен"))
    }

    fn http(&self) -> &Http {
        &self.http
    }

    fn stream(&self) -> &StreamHandle {
        &self.stream
    }

    fn server_url(&self) -> String {
        self.settings
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .server_url
            .clone()
    }

    /// Сверяет владельца кэша после входа/восстановления сессии.
    fn remember_identity(&self, user: &User) {
        let Ok(cache) = self.cache() else {
            return;
        };

        if let Err(err) = cache.ensure_owner(&user.id, &self.server_url()) {
            log::warn!("cache identity: {}", err.error.message);
        }
    }

    fn replace_server_url(&self, url: &str) {
        self.stream.stop();

        {
            let mut settings = self
                .settings
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            settings.server_url = url.to_string();
        }

        let mut client = self
            .client
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *client = Arc::new(Client::new(url));

        // Чужой сервер не должен видеть кэш прошлого.
        if let Some(cache) = &self.cache
            && let Err(err) = cache.wipe()
        {
            log::warn!("cache wipe on server change: {}", err.error.message);
        }
    }

    /// Аккуратное завершение: останавливает поток, сбрасывает WAL и закрывает
    /// соединение до `app.exit(0)`.
    #[cfg(desktop)]
    pub fn shutdown(&self) {
        self.stream.stop();

        if let Some(cache) = &self.cache {
            if let Err(err) = cache.checkpoint() {
                log::warn!("cache checkpoint: {}", err.error.message);
            }
            if let Err(err) = cache.close() {
                log::warn!("cache close: {}", err.error.message);
            }
        }
    }
}

/// Короткая проверка доступности сервера для dev-меню.
async fn probe(client: &Client) -> bool {
    tokio::time::timeout(Duration::from_secs(2), client.health())
        .await
        .map(|result| result.is_ok())
        .unwrap_or(false)
}

#[tauri::command]
pub async fn auth_config(state: State<'_, AppState>) -> Result<AuthConfig, AppError> {
    let client = state.client();
    client.config().await.map_err(AppError::from)
}

#[tauri::command]
pub async fn auth_login(
    state: State<'_, AppState>,
    email: String,
    password: String,
    device_id: Option<String>,
    device_name: Option<String>,
) -> Result<User, AppError> {
    let client = state.client();
    let device_id = device_id
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty());
    let device_name = device_name
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty());
    let user = client
        .login_with_device(email.trim(), &password, device_id, device_name)
        .await
        .map_err(AppError::from)?;

    let token = client
        .token()
        .ok_or_else(|| AppError::internal("Сервер не выдал токен сессии"))?;

    if let Err(err) = auth::store_token(&token) {
        client.clear_token();
        return Err(err);
    }

    state.remember_identity(&user);
    Ok(user)
}

#[tauri::command]
pub async fn auth_register(
    state: State<'_, AppState>,
    email: String,
    password: String,
    display_name: String,
    code: Option<String>,
    device_id: Option<String>,
    device_name: Option<String>,
) -> Result<User, AppError> {
    let client = state.client();
    let email = email.trim().to_string();
    let display_name = display_name.trim().to_string();
    let code = code
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let device_id = device_id
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty());
    let device_name = device_name
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty());

    let user = client
        .register_with_device(
            &email,
            &password,
            &display_name,
            code,
            device_id,
            device_name,
        )
        .await
        .map_err(AppError::from)?;

    // Контракт не выдаёт cookie на регистрации: входим тем же паролем.
    if client.token().is_none() {
        client
            .login_with_device(&email, &password, device_id, device_name)
            .await
            .map_err(AppError::from)?;
    }

    let token = client
        .token()
        .ok_or_else(|| AppError::internal("Сервер не выдал токен сессии"))?;

    if let Err(err) = auth::store_token(&token) {
        client.clear_token();
        return Err(err);
    }

    state.remember_identity(&user);
    Ok(user)
}

/// `POST /api/v1/auth/reset-password` — без сессии ([[CONTRACT|Контракт]] §5).
///
/// Код выдаёт администратор: он действует 15 минут и используется один раз.
/// Ошибки сервера (`invalid_token`, `validation_failed`) уходят в UI как есть.
#[tauri::command]
pub async fn auth_reset_password(
    state: State<'_, AppState>,
    email: String,
    token: String,
    new_password: String,
) -> Result<(), AppError> {
    let client = state.client();
    client
        .reset_password(email.trim(), token.trim(), &new_password)
        .await
        .map_err(AppError::from)
}

#[tauri::command]
pub async fn auth_me(state: State<'_, AppState>) -> Result<User, AppError> {
    let client = state.client();
    let user = client.me().await.map_err(AppError::from)?;
    state.remember_identity(&user);
    Ok(user)
}

/// `PATCH /api/v1/me` — отображаемое имя и публичный ник.
///
/// `None` — поле не меняется. Ник нормализуется здесь: без `@`, в нижнем
/// регистре; пределы 3–24 и `[a-z0-9_]` проверяет сервер и отвечает
/// `validation_failed` / `username_taken` ([[CONTRACT|Контракт]] §5, §11).
#[tauri::command]
pub async fn me_update(
    state: State<'_, AppState>,
    display_name: Option<String>,
    username: Option<String>,
) -> Result<User, AppError> {
    let display_name = display_name
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let username = username
        .map(|value| value.trim().trim_start_matches('@').to_ascii_lowercase())
        .filter(|value| !value.is_empty());

    let client = state.client();
    client
        .update_me(display_name.as_deref(), username.as_deref())
        .await
        .map_err(AppError::from)
}

/// Поднимает сессию из Credential Manager. `null` — токена нет или он мёртв.
#[tauri::command]
pub async fn auth_restore(state: State<'_, AppState>) -> Result<Option<User>, AppError> {
    let Some(token) = auth::read_token()? else {
        return Ok(None);
    };

    let client = state.client();
    client.set_token(Some(token));

    match client.me().await {
        Ok(user) => {
            state.remember_identity(&user);
            Ok(Some(user))
        }
        Err(err) if err.status() == Some(401) => {
            client.clear_token();
            let _ = auth::delete_token();
            Ok(None)
        }
        Err(err) => {
            // 403 «нет прав» не убивает сессию; выходим только по явным
            // кодам блокировки аккаунта.
            let blocked = err
                .api_error()
                .is_some_and(|error| auth::is_account_blocked(&error.code));

            if blocked {
                client.clear_token();
                let _ = auth::delete_token();
            }

            Err(AppError::from(err))
        }
    }
}

#[tauri::command]
pub async fn auth_logout(state: State<'_, AppState>) -> Result<(), AppError> {
    state.stream().stop();

    let client = state.client();

    // Сеть может быть недоступна — локальный выход всё равно выполняется.
    if let Err(err) = client.logout().await {
        log::warn!("logout request failed: {err}");
    }

    if let Err(err) = auth::delete_token() {
        log::warn!("keyring clear failed: {:?}", err);
    }

    if let Some(cache) = &state.cache
        && let Err(err) = cache.wipe()
    {
        log::warn!("cache wipe on logout: {}", err.error.message);
    }

    Ok(())
}

#[tauri::command]
pub async fn settings_get(state: State<'_, AppState>) -> Result<SettingsView, AppError> {
    let client = state.client();
    let connected = probe(&client).await;

    Ok(SettingsView {
        server_url: state.server_url(),
        connected,
        session_cleared: false,
    })
}

#[tauri::command]
pub async fn settings_set_server_url(
    state: State<'_, AppState>,
    url: String,
) -> Result<SettingsView, AppError> {
    let normalized = settings::normalize(&url)?;
    let previous = state.server_url();
    let session_cleared = previous != normalized;

    settings::save_server_url(&normalized)?;

    if session_cleared {
        // Токен одного сервера другому не подходит.
        state.replace_server_url(&normalized);
        if let Err(err) = auth::delete_token() {
            log::warn!("keyring clear after server change failed: {:?}", err);
        }
    }

    let client = state.client();
    let connected = probe(&client).await;

    Ok(SettingsView {
        server_url: normalized,
        connected,
        session_cleared,
    })
}

#[tauri::command]
pub async fn appearance_get(state: State<'_, AppState>) -> Result<serde_json::Value, AppError> {
    let client = state.client();
    state.http.appearance_get(&client).await
}

#[tauri::command]
pub async fn appearance_put(
    state: State<'_, AppState>,
    appearance: serde_json::Value,
) -> Result<serde_json::Value, AppError> {
    let client = state.client();
    state.http.appearance_put(&client, appearance).await
}

#[tauri::command]
pub async fn backgrounds_list(state: State<'_, AppState>) -> Result<serde_json::Value, AppError> {
    let client = state.client();
    state.http.backgrounds_list(&client).await
}

#[tauri::command]
pub async fn background_url(state: State<'_, AppState>, id: String) -> Result<String, AppError> {
    let client = state.client();
    state.http.background_url(&client, &id).await
}

/// `GET /api/v1/me/privacy` — правила и исключения (M28).
#[tauri::command]
pub async fn privacy_get(state: State<'_, AppState>) -> Result<serde_json::Value, AppError> {
    let client = state.client();
    state.http.privacy_get(&client).await
}

/// `PATCH /api/v1/me/privacy` — частичное обновление правил.
#[tauri::command]
pub async fn privacy_update(
    state: State<'_, AppState>,
    rules: serde_json::Value,
) -> Result<serde_json::Value, AppError> {
    let client = state.client();
    state.http.privacy_update(&client, rules).await
}

/// `PUT /api/v1/me/privacy/exceptions/{subject_id}` — исключение контакта.
#[tauri::command]
pub async fn privacy_set_exception(
    state: State<'_, AppState>,
    subject_id: String,
    rule: String,
    effect: String,
) -> Result<serde_json::Value, AppError> {
    let client = state.client();
    state
        .http
        .privacy_set_exception(&client, &subject_id, &rule, &effect)
        .await
}

/// `DELETE /api/v1/me/privacy/exceptions/{subject_id}/{rule}`.
#[tauri::command]
pub async fn privacy_delete_exception(
    state: State<'_, AppState>,
    subject_id: String,
    rule: String,
) -> Result<(), AppError> {
    let client = state.client();
    state
        .http
        .privacy_delete_exception(&client, &subject_id, &rule)
        .await
}

/// `GET /api/v1/push/config` — доступность Web Push (контракт §5).
#[tauri::command]
pub async fn push_config(state: State<'_, AppState>) -> Result<PushConfig, AppError> {
    let client = state.client();
    state.http.push_config(&client).await
}

/// `POST /api/v1/push/subscribe` — регистрация подписки устройства.
#[tauri::command]
pub async fn push_subscribe(
    state: State<'_, AppState>,
    endpoint: String,
    p256dh: String,
    auth: String,
    ua: Option<String>,
) -> Result<(), AppError> {
    let client = state.client();
    state
        .http
        .push_subscribe(&client, &endpoint, &p256dh, &auth, ua.as_deref())
        .await
}

/// `POST /api/v1/push/unsubscribe` — отписка по endpoint.
#[tauri::command]
pub async fn push_unsubscribe(
    state: State<'_, AppState>,
    endpoint: String,
) -> Result<(), AppError> {
    let client = state.client();
    state.http.push_unsubscribe(&client, &endpoint).await
}

/// `POST /api/v1/push/test` — тестовое уведомление на свои подписки.
#[tauri::command]
pub async fn push_test(state: State<'_, AppState>) -> Result<(), AppError> {
    let client = state.client();
    state.http.push_test(&client).await
}

/// `GET /api/v1/gifs/search` — поиск GIF (контракт §5 «GIF»).
#[tauri::command]
pub async fn gifs_search(
    state: State<'_, AppState>,
    query: String,
    limit: Option<u32>,
) -> Result<Vec<GifDto>, AppError> {
    let client = state.client();
    state.http.gifs_search(&client, &query, limit).await
}

/// `POST /api/v1/gifs` — скачать GIF и получить непривязанное вложение.
#[tauri::command]
pub async fn gif_attachment(
    state: State<'_, AppState>,
    id: String,
) -> Result<crate::model::Attachment, AppError> {
    let client = state.client();
    state.http.gif_attachment(&client, &id).await
}

/// Превью GIF как `data:` URL: webview не ходит на сервер сам.
#[tauri::command]
pub async fn gif_preview(state: State<'_, AppState>, id: String) -> Result<String, AppError> {
    let client = state.client();
    state.http.gif_preview(&client, &id).await
}

/// M24: личные наборы стикеров.
#[tauri::command]
pub async fn sticker_packs(state: State<'_, AppState>) -> Result<Vec<StickerPack>, AppError> {
    let client = state.client();
    state.http.sticker_packs(&client).await
}

/// M24: создать набор.
#[tauri::command]
pub async fn sticker_pack_create(
    state: State<'_, AppState>,
    title: String,
) -> Result<StickerPack, AppError> {
    let title = title.trim();
    let length = title.chars().count();
    if !(1..=64).contains(&length) {
        return Err(AppError::validation("Название набора: от 1 до 64 символов"));
    }
    let client = state.client();
    state.http.sticker_pack_create(&client, title).await
}

/// M24: переименовать или скрыть набор.
#[tauri::command]
pub async fn sticker_pack_update(
    state: State<'_, AppState>,
    pack_id: String,
    title: Option<String>,
    hidden: Option<bool>,
) -> Result<StickerPack, AppError> {
    let title = title.as_deref().map(str::trim);
    if let Some(title) = title
        && !(1..=64).contains(&title.chars().count())
    {
        return Err(AppError::validation("Название набора: от 1 до 64 символов"));
    }
    if title.is_none() && hidden.is_none() {
        return Err(AppError::validation("Нечего менять"));
    }
    let client = state.client();
    state
        .http
        .sticker_pack_update(&client, &pack_id, title, hidden)
        .await
}

/// M24: удалить набор вместе со стикерами.
#[tauri::command]
pub async fn sticker_pack_delete(
    state: State<'_, AppState>,
    pack_id: String,
) -> Result<(), AppError> {
    let client = state.client();
    state.http.sticker_pack_delete(&client, &pack_id).await
}

/// M24: добавить стикер (blob уже загружен обычным upload).
#[tauri::command]
pub async fn sticker_add(
    state: State<'_, AppState>,
    pack_id: String,
    blob_sha: String,
) -> Result<Sticker, AppError> {
    let client = state.client();
    state.http.sticker_add(&client, &pack_id, &blob_sha).await
}

/// M24: удалить стикер из набора.
#[tauri::command]
pub async fn sticker_delete(
    state: State<'_, AppState>,
    sticker_id: String,
) -> Result<(), AppError> {
    let client = state.client();
    state.http.sticker_delete(&client, &sticker_id).await
}

/// Только http/https: javascript:, file: и прочие схемы не открываются.
fn http_url(value: &str) -> Result<reqwest::Url, AppError> {
    let parsed = reqwest::Url::parse(value.trim())
        .map_err(|_| AppError::validation("Некорректная ссылка"))?;

    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(AppError::validation("Поддерживаются только http и https"));
    }

    Ok(parsed)
}

/// Превью первой ссылки сообщения: 200 `{preview}` или `null` (204).
#[tauri::command]
pub async fn link_preview(
    state: State<'_, AppState>,
    url: String,
) -> Result<Option<LinkPreviewDto>, AppError> {
    let parsed = http_url(&url)?;
    let client = state.client();
    state.http.link_preview(&client, parsed.as_str()).await
}

/// Открывает ссылку системным браузером (в вебе это делает `<a target="_blank">`).
#[tauri::command]
pub fn open_url(app: AppHandle, url: String) -> Result<(), AppError> {
    use tauri_plugin_opener::OpenerExt;

    let parsed = http_url(&url)?;
    app.opener()
        .open_url(parsed.as_str(), None::<&str>)
        .map_err(|err| AppError::internal(format!("Не удалось открыть ссылку: {err}")))
}

/// Полноэкранное видео на Android: landscape и скрытые системные бары.
#[tauri::command]
pub fn set_video_fullscreen(enter: bool) -> Result<(), AppError> {
    #[cfg(target_os = "android")]
    {
        crate::android_ui::set_video_fullscreen(enter)
    }

    #[cfg(not(target_os = "android"))]
    {
        let _ = enter;
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// M2: беседы, сообщения, контакты, поток
// ---------------------------------------------------------------------------

/// Предел аватара из контракта §5.
const MAX_AVATAR_BYTES: usize = 2 * 1024 * 1024;

fn emit_outbox(
    app: &AppHandle,
    client_id: &str,
    status: &str,
    message_id: Option<&str>,
    fail_reason: Option<&str>,
) {
    let mut payload = serde_json::json!({ "client_id": client_id, "status": status });
    if let Some(message_id) = message_id {
        payload["message_id"] = serde_json::json!(message_id);
    }
    if let Some(fail_reason) = fail_reason {
        payload["fail_reason"] = serde_json::json!(fail_reason);
    }

    if let Err(err) = app.emit("outbox:changed", payload) {
        log::warn!("emit outbox:changed: {err}");
    }
}

fn validate_limit(limit: Option<u32>) -> Result<u32, AppError> {
    let limit = limit.unwrap_or(50);

    if (1..=100).contains(&limit) {
        Ok(limit)
    } else {
        Err(AppError::new("limit_out_of_range", "limit от 1 до 100"))
    }
}

/// Список бесед: сеть, при недоступности — кэш ([[SPEC-CLIENT|Клиент]] §4).
#[tauri::command]
pub async fn conversations_list(
    state: State<'_, AppState>,
) -> Result<Items<Conversation>, AppError> {
    let client = state.client();
    let cache = state.cache().ok();

    match state.http().conversations_list(&client).await {
        Ok(items) => {
            if let Some(cache) = &cache
                && let Err(err) = cache.upsert_conversations(&items)
            {
                log::warn!("cache conversations: {}", err.error.message);
            }
            Ok(Items { items })
        }
        Err(err) if err.is_network() => match cache {
            Some(cache) => {
                let items = cache.load_conversations()?;
                if items.is_empty() {
                    Err(err)
                } else {
                    Ok(Items { items })
                }
            }
            None => Err(err),
        },
        Err(err) => Err(err),
    }
}

/// Открывает (или создаёт) диалог с собеседником.
#[tauri::command]
pub async fn conversation_open(
    state: State<'_, AppState>,
    peer_email: String,
) -> Result<Conversation, AppError> {
    let client = state.client();
    let conversation = state.http().conversation_open(&client, &peer_email).await?;

    if let Ok(cache) = state.cache()
        && let Err(err) = cache.upsert_conversation(&conversation)
    {
        log::warn!("cache conversation: {}", err.error.message);
    }

    Ok(conversation)
}

/// M18: открывает (или создаёт) личную беседу «Избранное».
#[tauri::command]
pub async fn conversation_self(state: State<'_, AppState>) -> Result<Conversation, AppError> {
    let client = state.client();
    let conversation = state.http().conversation_self(&client).await?;

    if let Ok(cache) = state.cache()
        && let Err(err) = cache.upsert_conversation(&conversation)
    {
        log::warn!("cache conversation: {}", err.error.message);
    }

    Ok(conversation)
}

/// Текущее состояние беседы: нужно после `conversation.updated`.
#[tauri::command]
pub async fn conversation_get(
    state: State<'_, AppState>,
    conversation_id: String,
) -> Result<Conversation, AppError> {
    let client = state.client();
    let conversation = state
        .http()
        .conversation_get(&client, &conversation_id)
        .await?;

    if let Ok(cache) = state.cache()
        && let Err(err) = cache.upsert_conversation(&conversation)
    {
        log::warn!("cache conversation: {}", err.error.message);
    }

    Ok(conversation)
}

/// M17: mute беседы для текущего пользователя; возвращает свежий DTO.
#[tauri::command]
pub async fn conversation_mute(
    state: State<'_, AppState>,
    conversation_id: String,
    muted: bool,
) -> Result<Conversation, AppError> {
    let client = state.client();
    let conversation = state
        .http()
        .conversation_mute(&client, &conversation_id, muted)
        .await?;

    if let Ok(cache) = state.cache()
        && let Err(err) = cache.upsert_conversation(&conversation)
    {
        log::warn!("cache conversation: {}", err.error.message);
    }

    Ok(conversation)
}

/// Создание группы: создатель получает роль `owner` (контракт §6).
#[tauri::command]
pub async fn group_create(
    state: State<'_, AppState>,
    title: String,
    member_ids: Vec<String>,
) -> Result<Conversation, AppError> {
    let client = state.client();
    let conversation = state
        .http()
        .group_create(&client, &title, &member_ids)
        .await?;

    if let Ok(cache) = state.cache()
        && let Err(err) = cache.upsert_conversation(&conversation)
    {
        log::warn!("cache group: {}", err.error.message);
    }

    Ok(conversation)
}

/// Участники группы с ролями.
#[tauri::command]
pub async fn group_members(
    state: State<'_, AppState>,
    conversation_id: String,
) -> Result<Items<GroupMember>, AppError> {
    let client = state.client();
    let items = state
        .http()
        .group_members(&client, &conversation_id)
        .await?;
    Ok(Items { items })
}

/// Добавление участника: доступно owner/admin.
#[tauri::command]
pub async fn group_member_add(
    state: State<'_, AppState>,
    conversation_id: String,
    user_id: String,
) -> Result<GroupMember, AppError> {
    let client = state.client();
    state
        .http()
        .group_member_add(&client, &conversation_id, &user_id)
        .await
}

/// Удаление участника или выход из группы (сам себя удаляет любой участник).
#[tauri::command]
pub async fn group_member_remove(
    state: State<'_, AppState>,
    conversation_id: String,
    user_id: String,
) -> Result<(), AppError> {
    let client = state.client();
    state
        .http()
        .group_member_remove(&client, &conversation_id, &user_id)
        .await
}

/// Переименование группы: доступно owner/admin.
#[tauri::command]
pub async fn group_rename(
    state: State<'_, AppState>,
    conversation_id: String,
    title: String,
) -> Result<(), AppError> {
    let client = state.client();
    state
        .http()
        .group_rename(&client, &conversation_id, &title)
        .await
}

/// `PUT /api/v1/conversations/{id}/avatar`: base64 из UI → сырые байты.
#[tauri::command]
pub async fn group_avatar_set(
    state: State<'_, AppState>,
    conversation_id: String,
    base64: String,
    content_type: String,
) -> Result<Conversation, AppError> {
    use base64::Engine as _;

    if !matches!(
        content_type.as_str(),
        "image/png" | "image/jpeg" | "image/webp"
    ) {
        return Err(AppError::validation(
            "Content-Type: image/png, image/jpeg или image/webp",
        ));
    }

    let bytes = base64::engine::general_purpose::STANDARD
        .decode(base64.as_bytes())
        .map_err(|err| AppError::validation(format!("Некорректный base64: {err}")))?;

    if bytes.len() > MAX_AVATAR_BYTES {
        return Err(AppError::new("payload_too_large", "Аватар больше 2 МиБ"));
    }

    let client = state.client();
    let conversation = state
        .http()
        .group_avatar_set(&client, &conversation_id, bytes, &content_type)
        .await?;

    if let Ok(cache) = state.cache()
        && let Err(err) = cache.upsert_conversation(&conversation)
    {
        log::warn!("cache group avatar: {}", err.error.message);
    }

    Ok(conversation)
}

/// `DELETE /api/v1/conversations/{id}/avatar`: только owner/admin.
#[tauri::command]
pub async fn group_avatar_remove(
    state: State<'_, AppState>,
    conversation_id: String,
) -> Result<(), AppError> {
    let client = state.client();
    state
        .http()
        .group_avatar_remove(&client, &conversation_id)
        .await
}

/// Страница сообщений: сеть + write-through в кэш, офлайн — из кэша.
#[tauri::command]
pub async fn messages_page(
    state: State<'_, AppState>,
    conversation_id: String,
    before: Option<String>,
    after: Option<String>,
    limit: Option<u32>,
) -> Result<MessagePage, AppError> {
    let limit = validate_limit(limit)?;

    if before.is_some() && after.is_some() {
        return Err(AppError::new(
            "invalid_cursor",
            "before и after взаимоисключающи",
        ));
    }

    let client = state.client();
    let cache = state.cache().ok();

    match state
        .http()
        .messages_page(
            &client,
            &conversation_id,
            before.as_deref(),
            after.as_deref(),
            limit,
        )
        .await
    {
        Ok(page) => {
            if let Some(cache) = &cache {
                if let Err(err) = cache.upsert_messages(&page.items) {
                    log::warn!("cache messages: {}", err.error.message);
                }

                match cache.load_messages(
                    &conversation_id,
                    before.as_deref(),
                    after.as_deref(),
                    limit,
                ) {
                    Ok((items, has_more)) => return Ok(MessagePage { items, has_more }),
                    Err(err) => log::warn!("cache page: {}", err.error.message),
                }
            }

            Ok(page)
        }
        Err(err) if err.is_network() => match cache {
            Some(cache) => {
                let (items, has_more) = cache.load_messages(
                    &conversation_id,
                    before.as_deref(),
                    after.as_deref(),
                    limit,
                )?;
                Ok(MessagePage { items, has_more })
            }
            None => Err(err),
        },
        Err(err) => Err(err),
    }
}

/// Поиск по сообщениям (контракт v10, M16): без кэша, только актуальный ответ.
#[tauri::command]
pub async fn messages_search(
    state: State<'_, AppState>,
    q: String,
    conversation_id: Option<String>,
    before: Option<String>,
    limit: Option<u32>,
) -> Result<SearchPage, AppError> {
    let query = q.trim();

    if query.chars().count() < 2 || query.chars().count() > 100 {
        return Err(AppError::validation(
            "Запрос должен быть от 2 до 100 символов",
        ));
    }

    let limit = limit.unwrap_or(20);
    if !(1..=50).contains(&limit) {
        return Err(AppError::validation("limit должен быть от 1 до 50"));
    }

    let client = state.client();
    state
        .http()
        .messages_search(
            &client,
            query,
            conversation_id.as_deref(),
            before.as_deref(),
            limit,
        )
        .await
}

/// Отправка: сначала outbox, затем сеть. `client_id` не меняется при повторах.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn message_send(
    app: AppHandle,
    state: State<'_, AppState>,
    conversation_id: String,
    text: String,
    attachment_ids: Vec<String>,
    reply_to_id: Option<String>,
    forward_ids: Vec<String>,
    client_id: Option<String>,
    kind: Option<String>,
    payload: Option<serde_json::Value>,
) -> Result<Vec<Message>, AppError> {
    let object_kind = match kind.as_deref() {
        Some("event" | "geo" | "poll" | "contact" | "sticker") => kind.clone(),
        _ => None,
    };

    if object_kind.is_some() && payload.is_none() {
        return Err(AppError::validation("Не хватает данных объекта"));
    }
    if object_kind.is_none() && payload.is_some() {
        return Err(AppError::validation("Payload допустим только у объекта"));
    }
    if object_kind.is_none()
        && text.trim().is_empty()
        && attachment_ids.is_empty()
        && forward_ids.is_empty()
    {
        return Err(AppError::validation("Введите сообщение"));
    }
    if text.len() > 4096 {
        return Err(AppError::validation("Сообщение длиннее 4096 байт"));
    }

    // Объект не несёт текст: `body` пустой, payload уходит отдельным JSON.
    let kind = object_kind.clone().unwrap_or_else(|| "text".to_string());
    let body = if object_kind.is_some() {
        String::new()
    } else {
        text
    };
    let payload_json = payload
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(|_| AppError::validation("Некорректный payload"))?;
    let message_kind = crate::model::MessageKind::parse(&kind);
    let parsed_payload: Option<crate::model::ObjectPayload> = payload_json
        .as_deref()
        .and_then(|raw| serde_json::from_str(raw).ok());

    let cache = state.cache()?;
    let client = state.client();
    // Повтор из UI приходит с тем же client_id: сервер не создаст дубль.
    let client_id = client_id
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| ulid::Ulid::new().to_string());
    let now = now_ms();
    let me = cache.user_id()?.unwrap_or_default();

    cache.enqueue_outgoing(
        &conversation_id,
        &client_id,
        &me,
        &body,
        &attachment_ids,
        reply_to_id.as_deref(),
        &forward_ids,
        &kind,
        payload_json.as_deref(),
        now,
    )?;
    emit_outbox(&app, &client_id, "sending", None, None);

    match state
        .http()
        .message_send(
            &client,
            &conversation_id,
            &client_id,
            &body,
            &attachment_ids,
            reply_to_id.as_deref(),
            &forward_ids,
            &kind,
            payload.as_ref(),
        )
        .await
    {
        Ok(messages) => {
            if let Err(err) = cache.complete_outgoing(&client_id, &messages) {
                log::warn!("outbox complete: {}", err.error.message);
            }
            if let Some(first) = messages.first() {
                emit_outbox(&app, &client_id, "sent", Some(&first.id), None);
            }
            Ok(messages)
        }
        Err(err) if !err.is_client_rejection() => {
            let attempts = cache
                .outbox_attempt_failed(&client_id, &err.error.message)
                .unwrap_or(MAX_SEND_ATTEMPTS);

            if attempts >= MAX_SEND_ATTEMPTS {
                // Не удаляем outbox: сообщение можно повторить, в т.ч.
                // автоматически после восстановления связи.
                cache.outbox_mark_failed(&client_id)?;
                emit_outbox(&app, &client_id, "failed", None, Some(&err.error.code));

                return Ok(vec![Message {
                    id: client_id.clone(),
                    conversation_id,
                    sender_id: me,
                    kind: message_kind,
                    body: body.clone(),
                    client_id,
                    status: MessageStatus::Failed,
                    sent_at: now,
                    edited_at: None,
                    delivered_at: None,
                    read_at: None,
                    failed_at: Some(now_ms()),
                    fail_reason: None,
                    attachment: None,
                    attachments: Vec::new(),
                    reply_to: None,
                    forwarded_from: None,
                    forward_batch_id: None,
                    can_forward: true,
                    sender: None,
                    deleted: false,
                    payload: parsed_payload.clone(),
                    poll: None,
                    attendance: None,
                    mentions: Vec::new(),
                }]);
            }

            Ok(vec![Message {
                id: client_id.clone(),
                conversation_id,
                sender_id: me,
                kind: message_kind,
                body,
                client_id,
                status: MessageStatus::Sending,
                sent_at: now,
                edited_at: None,
                delivered_at: None,
                read_at: None,
                failed_at: None,
                fail_reason: None,
                attachment: None,
                attachments: Vec::new(),
                reply_to: None,
                forwarded_from: None,
                forward_batch_id: None,
                can_forward: true,
                sender: None,
                deleted: false,
                payload: parsed_payload,
                poll: None,
                attendance: None,
                mentions: Vec::new(),
            }])
        }
        Err(err) => {
            if let Err(drop_err) = cache.outbox_drop(&client_id) {
                log::warn!("outbox drop: {}", drop_err.error.message);
            }
            emit_outbox(&app, &client_id, "failed", None, Some(&err.error.code));
            Err(err)
        }
    }
}

/// `POST /api/v1/messages/{id}/vote`: голос за один или несколько вариантов.
#[tauri::command]
pub async fn poll_vote(
    state: State<'_, AppState>,
    message_id: String,
    options: Vec<i64>,
) -> Result<crate::model::PollState, AppError> {
    let client = state.client();
    state.http().poll_vote(&client, &message_id, &options).await
}

/// M27: `POST /api/v1/messages/{id}/attend`; кэш обновляется сразу.
#[tauri::command]
pub async fn message_attend(
    state: State<'_, AppState>,
    message_id: String,
    status: String,
) -> Result<Attendance, AppError> {
    if !matches!(status.as_str(), "going" | "declined" | "none") {
        return Err(AppError::new(
            "validation_failed",
            "status должен быть going, declined или none",
        ));
    }

    let client = state.client();
    let attendance = state
        .http()
        .message_attend(&client, &message_id, &status)
        .await?;

    if let Ok(cache) = state.cache()
        && let Err(err) = cache.set_attendance(&message_id, &attendance)
    {
        log::warn!("cache attendance: {}", err.error.message);
    }

    Ok(attendance)
}

/// Отметка прочтения: локально сразу, на сервер — `POST …/read`.
#[tauri::command]
pub async fn conversation_read(
    state: State<'_, AppState>,
    conversation_id: String,
    up_to: String,
) -> Result<(), AppError> {
    let client = state.client();

    if let Ok(cache) = state.cache() {
        let me = cache.user_id()?;
        if let Err(err) = cache.mark_read(&conversation_id, &up_to, now_ms(), me.as_deref()) {
            log::warn!("cache read: {}", err.error.message);
        }
    }

    state
        .http()
        .conversation_read(&client, &conversation_id, &up_to)
        .await
}

/// `DELETE /api/v1/conversations/{id}`: скрывает беседу у пользователя
/// на всех устройствах; сообщения остаются у собеседника и в админке.
#[tauri::command]
pub async fn conversation_delete(
    state: State<'_, AppState>,
    conversation_id: String,
) -> Result<(), AppError> {
    let client = state.client();
    client
        .delete_conversation(&conversation_id)
        .await
        .map_err(AppError::from)
}

/// `DELETE /api/v1/messages/{id}`: `scope=me` — скрыть у себя, `all` — у обоих.
#[tauri::command]
pub async fn message_delete(
    state: State<'_, AppState>,
    message_id: String,
    scope: String,
) -> Result<(), AppError> {
    if !matches!(scope.as_str(), "me" | "all") {
        return Err(AppError::validation("scope: me или all"));
    }

    let client = state.client();
    client
        .delete_message(&message_id, &scope)
        .await
        .map_err(AppError::from)
}

/// `PATCH /api/v1/messages/{id}`: автор меняет текст сообщения.
#[tauri::command]
pub async fn message_edit(
    state: State<'_, AppState>,
    message_id: String,
    body: String,
) -> Result<Message, AppError> {
    if body.trim().is_empty() {
        return Err(AppError::validation("Введите текст сообщения"));
    }

    let client = state.client();
    state.http().message_edit(&client, &message_id, &body).await
}

/// `PATCH /api/v1/conversations/{id}/pin`: `null` открепляет сообщение.
#[tauri::command]
pub async fn conversation_pin(
    state: State<'_, AppState>,
    conversation_id: String,
    message_id: Option<String>,
) -> Result<Option<Message>, AppError> {
    let client = state.client();
    state
        .http()
        .conversation_pin(&client, &conversation_id, message_id.as_deref())
        .await
}

/// `POST /api/v1/me/avatar`: base64 из UI → сырые байты, без JSON.
#[tauri::command]
pub async fn avatar_upload(
    state: State<'_, AppState>,
    base64: String,
    content_type: String,
) -> Result<AvatarResponse, AppError> {
    use base64::Engine as _;

    if !matches!(content_type.as_str(), "image/png" | "image/jpeg") {
        return Err(AppError::validation(
            "Content-Type: image/png или image/jpeg",
        ));
    }

    let bytes = base64::engine::general_purpose::STANDARD
        .decode(base64.as_bytes())
        .map_err(|err| AppError::validation(format!("Некорректный base64: {err}")))?;

    if bytes.len() > MAX_AVATAR_BYTES {
        return Err(AppError::new("payload_too_large", "Аватар больше 2 МиБ"));
    }

    let client = state.client();
    client
        .upload_avatar(bytes, &content_type)
        .await
        .map_err(AppError::from)
}

/// Поиск по `@нику` ([[CONTRACT|Контракт]] §5).
#[tauri::command]
pub async fn users_search(
    state: State<'_, AppState>,
    query: String,
) -> Result<Items<UserPublic>, AppError> {
    let client = state.client();
    let items = state.http().users_search(&client, &query).await?;
    Ok(Items { items })
}

/// Создаёт код контакта на 24 часа.
#[tauri::command]
pub async fn contact_code_create(state: State<'_, AppState>) -> Result<ContactCode, AppError> {
    let client = state.client();
    state.http().contact_code_create(&client).await
}

/// Раскрывает код контакта в публичного пользователя.
#[tauri::command]
pub async fn contact_code_resolve(
    state: State<'_, AppState>,
    code: String,
) -> Result<UserPublic, AppError> {
    let client = state.client();
    state.http().contact_code_resolve(&client, &code).await
}

/// Создаёт приглашение по ссылке на 7 дней (M8).
#[tauri::command]
pub async fn invite_create(state: State<'_, AppState>) -> Result<CreatedInvite, AppError> {
    let client = state.client();
    state.http().invite_create(&client).await
}

/// Публичная карточка приглашения по коду (M8).
#[tauri::command]
pub async fn invite_info(state: State<'_, AppState>, code: String) -> Result<InviteInfo, AppError> {
    let client = state.client();
    state.http().invite_info(&client, &code).await
}

/// Принимает приглашение существующим пользователем (M15).
#[tauri::command]
pub async fn invite_accept(state: State<'_, AppState>, code: String) -> Result<String, AppError> {
    let client = state.client();
    state.http().invite_accept(&client, &code).await
}

/// Создаёт многоразовую ссылку в группу (M15).
#[tauri::command]
pub async fn group_invite_create(
    state: State<'_, AppState>,
    conversation_id: String,
) -> Result<CreatedInvite, AppError> {
    let client = state.client();
    state
        .http()
        .group_invite_create(&client, &conversation_id)
        .await
}

/// Запускает WebSocket-поток.
#[tauri::command]
pub async fn stream_start(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<StreamState, AppError> {
    let client = state.client();

    if client.token().is_none() {
        return Err(AppError::new("unauthenticated", "Нет активной сессии"));
    }

    let cache = state.cache()?;
    state.stream().start(app, client, cache)?;

    Ok(StreamState {
        state: state.stream().state(),
    })
}

/// Останавливает WebSocket-поток.
#[tauri::command]
pub async fn stream_stop(state: State<'_, AppState>) -> Result<(), AppError> {
    state.stream().stop();
    Ok(())
}

/// Кадр `typing` в текущий WebSocket ([[CONTRACT|Контракт]] §7).
#[tauri::command]
pub async fn stream_typing(
    state: State<'_, AppState>,
    conversation_id: String,
) -> Result<(), AppError> {
    state
        .stream()
        .enqueue(mm_api::send_typing(&conversation_id))
}

/// Кадры `delivered` в текущий WebSocket, с нарезкой по 500 id.
#[tauri::command]
pub async fn stream_delivered(
    state: State<'_, AppState>,
    ids: Vec<String>,
) -> Result<(), AppError> {
    for frame in mm_api::send_delivered(&ids) {
        state.stream().enqueue(frame)?;
    }
    Ok(())
}

/// Смена пароля; сервер отзывает остальные сессии.
#[tauri::command]
pub async fn password_change(
    state: State<'_, AppState>,
    current_password: String,
    new_password: String,
) -> Result<(), AppError> {
    if new_password.chars().count() < 10 || new_password.chars().count() > 128 {
        return Err(AppError::validation("Пароль от 10 до 128 символов"));
    }

    let client = state.client();
    state
        .http()
        .password_change(&client, &current_password, &new_password)
        .await
}

/// Список своих сессий.
#[tauri::command]
pub async fn sessions_list(state: State<'_, AppState>) -> Result<Items<Session>, AppError> {
    let client = state.client();
    let items = state.http().sessions_list(&client).await?;
    Ok(Items { items })
}

/// Отзыв своей сессии по id.
#[tauri::command]
pub async fn session_revoke(
    state: State<'_, AppState>,
    session_id: String,
) -> Result<(), AppError> {
    let client = state.client();
    state.http().session_revoke(&client, &session_id).await
}

/// Подготовить перезапуск после установки обновления.
///
/// Windows-установщик завершает процесс сразу после запуска и не всегда
/// поднимает приложение обратно (MSI `AUTOLAUNCHAPP` на практике не сработал).
/// Скрытый помощник ждёт выхода процесса, завершения установщика и запускает
/// новую версию. Возвращает `true`, если помощник запущен.
#[tauri::command]
pub fn prepare_update_restart() -> Result<bool, AppError> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;

        let exe = std::env::current_exe().map_err(|err| {
            AppError::internal(format!("не удалось определить путь приложения: {err}"))
        })?;
        let exe = exe.to_string_lossy().replace('\'', "''");
        let pid = std::process::id();

        let script = r#"$ErrorActionPreference = 'SilentlyContinue'
$waitedPid = __PID__
$exe = '__EXE__'
$beforeTime = (Get-Item -LiteralPath $exe).LastWriteTimeUtc
$beforeSize = (Get-Item -LiteralPath $exe).Length
$exitDeadline = (Get-Date).AddMinutes(2)
while ((Get-Process -Id $waitedPid -ErrorAction SilentlyContinue) -and ((Get-Date) -lt $exitDeadline)) { Start-Sleep -Milliseconds 400 }
if (Get-Process -Id $waitedPid -ErrorAction SilentlyContinue) { exit 0 }
Start-Sleep -Seconds 4
$deadline = (Get-Date).AddMinutes(5)
while ((Get-Date) -lt $deadline) {
  $nowTime = (Get-Item -LiteralPath $exe).LastWriteTimeUtc
  $nowSize = (Get-Item -LiteralPath $exe).Length
  if ($nowTime -ne $beforeTime -or $nowSize -ne $beforeSize) { break }
  Start-Sleep -Seconds 2
}
Start-Sleep -Seconds 3
$unlock = (Get-Date).AddSeconds(60)
while ((Get-Date) -lt $unlock) {
  try {
    $fs = [IO.File]::Open($exe, 'Open', 'ReadWrite', 'None')
    $fs.Close()
    break
  } catch { Start-Sleep -Seconds 1 }
}
if (Test-Path -LiteralPath $exe) { Start-Process -FilePath $exe }
"#
        .replace("__PID__", &pid.to_string())
        .replace("__EXE__", &exe);

        let path = std::env::temp_dir().join(format!("mm-update-restart-{pid}.ps1"));
        std::fs::write(&path, script).map_err(|err| {
            AppError::internal(format!("не удалось записать помощник перезапуска: {err}"))
        })?;

        std::process::Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-WindowStyle",
                "Hidden",
                "-File",
            ])
            .arg(&path)
            .creation_flags(0x0800_0000)
            .spawn()
            .map_err(|err| {
                AppError::internal(format!("не удалось запустить помощник перезапуска: {err}"))
            })?;

        Ok(true)
    }

    #[cfg(not(windows))]
    {
        Ok(false)
    }
}
