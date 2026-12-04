//! Web Push: VAPID-ключи, RFC 8291 `aes128gcm` и подписки браузеров.
//!
//! Контракт — Docs/CONTRACT.md §5 «Web Push» и §8 `push_subscriptions`.
//! Шифрование и VAPID реализованы на RustCrypto (`p256`, `hkdf`, `aes-gcm`),
//! доставка — существующим `reqwest`; отдельный HTTP-клиент крейта `web-push`
//! не нужен.

use std::{
    collections::HashSet,
    net::IpAddr,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use aes_gcm::{
    aead::{Aead, KeyInit, Payload},
    Aes128Gcm, Nonce,
};
use axum::{
    extract::State,
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use base64::{
    engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD},
    Engine,
};
use hkdf::Hkdf;
use p256::{
    ecdh,
    ecdsa::{signature::Signer, Signature, SigningKey},
    elliptic_curve::sec1::ToEncodedPoint,
    PublicKey, SecretKey,
};
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::Sha256;
use sqlx::{FromRow, SqlitePool};
use tracing::warn;
use ulid::Ulid;

use crate::{
    auth::AuthUser,
    error::{AppError, RequestId},
    http::{ApiJson, AppState},
    links,
};

const MAX_ENDPOINT: usize = 2048;
const MAX_UA: usize = 200;
/// Предел подписок на пользователя.
const MAX_SUBSCRIPTIONS: i64 = 10;
const PUSH_TIMEOUT: Duration = Duration::from_secs(10);
const PAYLOAD_PREVIEW: usize = 120;
const RECORD_SIZE: u32 = 4096;
const TTL_SECONDS: u32 = 86_400;
const VAPID_LIFETIME: i64 = 12 * 60 * 60;
const MAX_FAILS: i64 = 5;

/// Маршруты Web Push.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/push/config", get(config))
        .route("/api/v1/push/subscribe", post(subscribe))
        .route("/api/v1/push/unsubscribe", post(unsubscribe))
        .route("/api/v1/push/test", post(test_push))
}

/// Payload уведомления (Docs/CONTRACT.md §5).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct PushPayload {
    pub title: String,
    pub body: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conversation_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    pub tag: String,
}

impl PushPayload {
    fn message(title: String, body: String, conversation_id: String, message_id: String) -> Self {
        Self {
            title,
            body,
            conversation_id: Some(conversation_id.clone()),
            message_id: Some(message_id),
            tag: format!("conv:{conversation_id}"),
        }
    }

    fn test_payload() -> Self {
        Self {
            title: "Mane Messenger".to_string(),
            body: "Уведомления работают".to_string(),
            conversation_id: None,
            message_id: None,
            tag: "test".to_string(),
        }
    }

    /// M23: уведомление о новом входе. Тело — «<устройство>, <ip>».
    fn login(device_name: Option<&str>, ip: &str) -> Self {
        let device = device_name
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .unwrap_or("Неизвестное устройство");
        Self {
            title: "Новый вход".to_string(),
            body: format!("{device}, {ip}"),
            conversation_id: None,
            message_id: None,
            tag: "login".to_string(),
        }
    }
}

/// Короткое превью сообщения для уведомления.
pub fn preview(kind: &str, body: &str, forwarded: bool) -> String {
    if forwarded {
        return "Переслано".to_string();
    }
    match kind {
        "image" => "Фото".to_string(),
        "video" => "Видео".to_string(),
        "audio" => "Голосовое сообщение".to_string(),
        "file" => "Вложение".to_string(),
        "event" => "Событие".to_string(),
        "geo" => "Геоточка".to_string(),
        "poll" => "Опрос".to_string(),
        "contact" => "Контакт".to_string(),
        "sticker" => "Стикер".to_string(),
        _ => body.chars().take(PAYLOAD_PREVIEW).collect(),
    }
}

/// M18: self-беседа «Избранное» — direct из одного участника. Push по ней
/// не отправляется: второй стороны нет.
pub(crate) fn is_saved_conversation(kind: &str, members_count: i64) -> bool {
    kind == "direct" && members_count == 1
}

/// Кому отправлять push: офлайн-участники, но замьюченные — только если их
/// упомянули. Упоминание важнее mute (M17).
pub(crate) fn push_recipients<I, F>(
    members: I,
    mentioned: &HashSet<String>,
    is_online: F,
) -> Vec<String>
where
    I: IntoIterator<Item = (String, bool)>,
    F: Fn(&str) -> bool,
{
    members
        .into_iter()
        .filter(|(id, muted)| (!*muted || mentioned.contains(id)) && !is_online(id))
        .map(|(id, _)| id)
        .collect()
}

/// Служба отправки: подпись VAPID. HTTP-клиент создаётся на отправку с
/// прибитым DNS-адресом, чтобы исключить rebinding.
pub struct PushService {
    signing: SigningKey,
    public_key: String,
    subject: String,
}

impl PushService {
    /// Собирает службу, если заданы оба ключа; иначе push выключен.
    pub fn from_config(
        public: Option<&str>,
        private: Option<&str>,
        subject: &str,
    ) -> Result<Option<Arc<Self>>, String> {
        let (Some(public), Some(private)) = (public, private) else {
            if public.is_some() || private.is_some() {
                warn!("Web Push disabled: both MM_VAPID_PUBLIC_KEY and MM_VAPID_PRIVATE_KEY are required");
            }
            return Ok(None);
        };

        let public_bytes = decode_b64(public)
            .ok_or_else(|| "MM_VAPID_PUBLIC_KEY must be base64url".to_string())?;
        if public_bytes.len() != 65 || public_bytes.first() != Some(&0x04) {
            return Err("MM_VAPID_PUBLIC_KEY must be an uncompressed P-256 point".to_string());
        }
        PublicKey::from_sec1_bytes(&public_bytes)
            .map_err(|_| "MM_VAPID_PUBLIC_KEY is not a P-256 point".to_string())?;

        let private_bytes = decode_b64(private)
            .ok_or_else(|| "MM_VAPID_PRIVATE_KEY must be base64url".to_string())?;
        if private_bytes.len() != 32 {
            return Err("MM_VAPID_PRIVATE_KEY must be a 32-byte scalar".to_string());
        }
        let signing = SigningKey::from_slice(&private_bytes)
            .map_err(|_| "MM_VAPID_PRIVATE_KEY is not a valid P-256 scalar".to_string())?;

        let derived = signing
            .verifying_key()
            .to_encoded_point(false)
            .as_bytes()
            .to_vec();
        if derived != public_bytes {
            return Err("MM_VAPID_PUBLIC_KEY and MM_VAPID_PRIVATE_KEY do not match".to_string());
        }

        Ok(Some(Arc::new(Self {
            signing,
            public_key: public.to_string(),
            subject: subject.to_string(),
        })))
    }

    fn public_key(&self) -> &str {
        &self.public_key
    }

    /// `Authorization: vapid t=<JWT>, k=<public key>` (RFC 8292).
    fn authorization(&self, endpoint: &str, now: i64) -> Option<String> {
        let url = reqwest::Url::parse(endpoint).ok()?;
        let host = url.host_str()?;
        let aud = match url.port() {
            Some(port) => format!("{}://{host}:{port}", url.scheme()),
            None => format!("{}://{host}", url.scheme()),
        };

        let header = URL_SAFE_NO_PAD.encode(br#"{"typ":"JWT","alg":"ES256"}"#);
        let claims = serde_json::to_vec(&json!({
            "aud": aud,
            "exp": now + VAPID_LIFETIME,
            "sub": self.subject,
        }))
        .ok()?;
        let payload = URL_SAFE_NO_PAD.encode(claims);
        let signing_input = format!("{header}.{payload}");
        let signature: Signature = self.signing.sign(signing_input.as_bytes());
        let signature = URL_SAFE_NO_PAD.encode(signature.to_bytes());
        Some(format!(
            "vapid t={signing_input}.{signature}, k={}",
            self.public_key
        ))
    }

    async fn send(&self, sub: &Subscription, payload: &[u8]) -> Outcome {
        let body = match encrypt(&sub.p256dh, &sub.auth, payload) {
            Ok(body) => body,
            Err(_) => return Outcome::Removed,
        };
        let now = unix_now();
        let Some(authorization) = self.authorization(&sub.endpoint, now) else {
            return Outcome::Removed;
        };

        // SSRF: проверяем endpoint и прибиваем проверенный IP к клиенту.
        let Some(url) = validate_endpoint(&sub.endpoint) else {
            return Outcome::Removed;
        };
        let Some(host) = url.host_str().map(str::to_string) else {
            return Outcome::Removed;
        };
        let Some(port) = url.port_or_known_default() else {
            return Outcome::Removed;
        };
        let addrs = match links::resolve_target(&host, port).await {
            Ok(addrs) if !addrs.is_empty() => addrs,
            _ => {
                warn!("push endpoint rejected by SSRF policy");
                return Outcome::Removed;
            }
        };
        let Some(addr) = addrs.first().copied() else {
            return Outcome::Removed;
        };
        let bare = host.trim_start_matches('[').trim_end_matches(']');
        let mut builder = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .connect_timeout(Duration::from_secs(5))
            .timeout(PUSH_TIMEOUT)
            .user_agent("mm-server/push");
        if bare.parse::<IpAddr>().is_err() {
            builder = builder.resolve(bare, addr);
        }
        let Ok(client) = builder.build() else {
            return Outcome::Failed;
        };

        let response = client
            .post(url)
            .header("Content-Encoding", "aes128gcm")
            .header("Content-Type", "application/octet-stream")
            .header("TTL", TTL_SECONDS.to_string())
            .header("Authorization", authorization)
            .body(body)
            .send()
            .await;

        match response {
            Ok(response) => match response.status().as_u16() {
                200..=299 => Outcome::Success,
                404 | 410 => Outcome::Removed,
                status => {
                    warn!(status, "push endpoint rejected notification");
                    Outcome::Failed
                }
            },
            Err(_) => Outcome::Failed,
        }
    }
}

#[derive(Debug, FromRow)]
struct Subscription {
    id: String,
    endpoint: String,
    p256dh: Vec<u8>,
    auth: Vec<u8>,
    session_id: Option<String>,
    device_id: Option<String>,
}

enum Outcome {
    Success,
    Removed,
    Failed,
}

async fn load_subscriptions(
    pool: &SqlitePool,
    user_id: &str,
) -> Result<Vec<Subscription>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, endpoint, p256dh, auth, session_id, device_id \
         FROM push_subscriptions WHERE user_id = ? ORDER BY created_at",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

async fn deliver(
    pool: &SqlitePool,
    push: &PushService,
    subs: Vec<Subscription>,
    payload: &PushPayload,
) {
    let Ok(bytes) = serde_json::to_vec(payload) else {
        return;
    };
    for sub in subs {
        match push.send(&sub, &bytes).await {
            Outcome::Success => {
                let _ = sqlx::query(
                    "UPDATE push_subscriptions SET last_success_at = ?, fail_count = 0 WHERE id = ?",
                )
                .bind(unix_now())
                .bind(&sub.id)
                .execute(pool)
                .await;
            }
            Outcome::Removed => {
                let _ = sqlx::query("DELETE FROM push_subscriptions WHERE id = ?")
                    .bind(&sub.id)
                    .execute(pool)
                    .await;
            }
            Outcome::Failed => {
                let _ = sqlx::query(
                    "UPDATE push_subscriptions SET fail_count = fail_count + 1 WHERE id = ?",
                )
                .bind(&sub.id)
                .execute(pool)
                .await;
                let _ =
                    sqlx::query("DELETE FROM push_subscriptions WHERE id = ? AND fail_count >= ?")
                        .bind(&sub.id)
                        .bind(MAX_FAILS)
                        .execute(pool)
                        .await;
            }
        }
    }
}

/// Отправка уведомления о новом сообщении офлайн-получателям беседы.
pub async fn notify_conversation(
    state: AppState,
    conversation_id: String,
    sender_id: String,
    title: String,
    body: String,
    message_id: String,
    mentions: Vec<String>,
) {
    let Some(push) = state.push.as_ref() else {
        return;
    };

    // M18: «Избранное» — беседа с самим собой, уведомлять некого.
    let saved: Option<(String, i64)> = sqlx::query_as(
        "SELECT c.kind, (SELECT COUNT(*) FROM conversation_members m \
         WHERE m.conversation_id = c.id) FROM conversations c WHERE c.id = ?",
    )
    .bind(&conversation_id)
    .fetch_optional(&state.pool)
    .await
    .unwrap_or(None);
    if let Some((kind, members_count)) = saved {
        if is_saved_conversation(&kind, members_count) {
            return;
        }
    }

    let members: Vec<(String, bool)> = match sqlx::query_as(
        "SELECT cm.user_id, cm.muted FROM conversation_members cm \
         JOIN users u ON u.id = cm.user_id \
         WHERE cm.conversation_id = ? AND cm.user_id <> ? \
           AND u.deleted_at IS NULL AND u.disabled = 0",
    )
    .bind(&conversation_id)
    .bind(&sender_id)
    .fetch_all(&state.pool)
    .await
    {
        Ok(rows) => rows,
        Err(err) => {
            warn!(error = %err, "push recipients query failed");
            return;
        }
    };

    let mentioned: HashSet<String> = mentions.into_iter().collect();
    let recipients = push_recipients(members, &mentioned, |id| state.hub.is_online(id));
    for user_id in recipients {
        let mut payload = PushPayload::message(
            title.clone(),
            body.clone(),
            conversation_id.clone(),
            message_id.clone(),
        );
        if mentioned.contains(&user_id) {
            payload.title = format!("{title} упомянул вас");
        }
        match load_subscriptions(&state.pool, &user_id).await {
            Ok(subs) => deliver(&state.pool, push, subs, &payload).await,
            Err(err) => warn!(error = %err, "push subscriptions query failed"),
        }
    }
}

/// M27: push-напоминание о событии. Получатели уже отобраны по участию;
/// здесь уважается mute и онлайн-статус (онлайн-клиент получит кадр по WS).
pub(crate) async fn notify_event_reminder(
    state: &AppState,
    conversation_id: &str,
    message_id: &str,
    title: &str,
    body: &str,
    recipients: &[(String, bool)],
) {
    let Some(push) = state.push.as_ref() else {
        return;
    };
    for (user_id, muted) in recipients {
        if *muted || state.hub.is_online(user_id) {
            continue;
        }
        let payload = PushPayload::message(
            title.to_string(),
            body.to_string(),
            conversation_id.to_string(),
            message_id.to_string(),
        );
        match load_subscriptions(&state.pool, user_id).await {
            Ok(subs) => deliver(&state.pool, push, subs, &payload).await,
            Err(err) => warn!(error = %err, "push subscriptions query failed"),
        }
    }
}

/// M23: подписки, которым уходит уведомление о новом входе. Пропускаем
/// подписку текущей сессии и текущего устройства, если привязка известна.
/// Старые подписки без привязки остаются получателями.
pub(crate) fn login_notification_recipients<I>(
    subs: I,
    current_session_id: &str,
    current_device_id: Option<&str>,
) -> Vec<String>
where
    I: IntoIterator<Item = (String, Option<String>, Option<String>)>,
{
    subs.into_iter()
        .filter(|(_, session_id, device_id)| {
            let same_session = session_id.as_deref() == Some(current_session_id);
            let same_device = matches!(
                (current_device_id, device_id.as_deref()),
                (Some(current), Some(sub)) if current == sub
            );
            !same_session && !same_device
        })
        .map(|(id, _, _)| id)
        .collect()
}

/// Уведомление о новом входе на другие устройства пользователя. Вызывается
/// после создания сессии; ошибки только логируются и не влияют на login.
pub async fn notify_login(
    state: &AppState,
    user_id: &str,
    session_id: &str,
    device_id: Option<&str>,
    device_name: Option<&str>,
    ip: &str,
) {
    let Some(push) = state.push.as_ref() else {
        return;
    };

    let other_sessions: Result<i64, sqlx::Error> = sqlx::query_scalar(
        "SELECT count(*) FROM sessions WHERE user_id = ? AND id <> ? AND expires_at > ?",
    )
    .bind(user_id)
    .bind(session_id)
    .bind(unix_now() * 1000)
    .fetch_one(&state.pool)
    .await;
    match other_sessions {
        Ok(0) => return,
        Ok(_) => {}
        Err(err) => {
            warn!(error = %err, "login notification sessions query failed");
            return;
        }
    }

    let subs = match load_subscriptions(&state.pool, user_id).await {
        Ok(subs) => subs,
        Err(err) => {
            warn!(error = %err, "login notification subscriptions query failed");
            return;
        }
    };
    let keep: HashSet<String> = login_notification_recipients(
        subs.iter().map(|sub| {
            (
                sub.id.clone(),
                sub.session_id.clone(),
                sub.device_id.clone(),
            )
        }),
        session_id,
        device_id,
    )
    .into_iter()
    .collect();
    let recipients: Vec<Subscription> = subs
        .into_iter()
        .filter(|sub| keep.contains(&sub.id))
        .collect();
    if recipients.is_empty() {
        return;
    }

    let payload = PushPayload::login(device_name, ip);
    deliver(&state.pool, push, recipients, &payload).await;
}

/// `GET /api/v1/push/config`
async fn config(State(state): State<AppState>) -> Json<Value> {
    let public_key = state.push.as_ref().map(|push| push.public_key());
    Json(json!({ "enabled": public_key.is_some(), "public_key": public_key }))
}

#[derive(Debug, Deserialize)]
struct SubscribeRequest {
    endpoint: String,
    p256dh: String,
    auth: String,
    #[serde(default)]
    ua: Option<String>,
}

/// `POST /api/v1/push/subscribe`
async fn subscribe(
    State(state): State<AppState>,
    auth: AuthUser,
    ApiJson(request): ApiJson<SubscribeRequest>,
) -> Result<StatusCode, AppError> {
    let request_id = &auth.request_id;
    let Some(_push) = state.push.as_ref() else {
        return Err(AppError::push_unavailable(request_id.clone()));
    };

    let Some(url) = validate_endpoint(&request.endpoint) else {
        return Err(AppError::validation_failed(request_id.clone()));
    };
    // DNS-проверка: приватный адрес отклоняем сразу; если хост временно не
    // резолвится, оставляем подписку — отправка всё равно проверит адрес.
    if let (Some(host), Some(port)) = (url.host_str(), url.port_or_known_default()) {
        if matches!(
            links::resolve_target(host, port).await,
            Err(links::TargetError::Blocked)
        ) {
            return Err(AppError::validation_failed(request_id.clone()));
        }
    }
    let existing: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM push_subscriptions WHERE user_id = ? AND endpoint = ?",
    )
    .bind(&auth.user.id)
    .bind(&request.endpoint)
    .fetch_one(&state.pool)
    .await
    .map_err(|err| db_error(err, request_id))?;
    if existing == 0 {
        let count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM push_subscriptions WHERE user_id = ?")
                .bind(&auth.user.id)
                .fetch_one(&state.pool)
                .await
                .map_err(|err| db_error(err, request_id))?;
        if count >= MAX_SUBSCRIPTIONS {
            return Err(AppError::validation_failed(request_id.clone()));
        }
    }
    let p256dh = decode_b64(&request.p256dh)
        .filter(|bytes| bytes.len() == 65)
        .ok_or_else(|| AppError::validation_failed(request_id.clone()))?;
    let auth_secret = decode_b64(&request.auth)
        .filter(|bytes| bytes.len() == 16)
        .ok_or_else(|| AppError::validation_failed(request_id.clone()))?;
    if request
        .ua
        .as_deref()
        .is_some_and(|ua| ua.chars().count() > MAX_UA)
    {
        return Err(AppError::validation_failed(request_id.clone()));
    }

    // M23: привязываем подписку к текущей сессии и устройству, чтобы
    // уведомление о новом входе не уходило самому вошедшему устройству.
    let device_id: Option<String> =
        sqlx::query_scalar("SELECT device_id FROM sessions WHERE id = ?")
            .bind(&auth.session_id)
            .fetch_optional(&state.pool)
            .await
            .map_err(|err| db_error(err, request_id))?
            .flatten();

    sqlx::query(
        "INSERT INTO push_subscriptions \
         (id, user_id, endpoint, p256dh, auth, ua, created_at, last_success_at, fail_count, \
          session_id, device_id) \
         VALUES (?, ?, ?, ?, ?, ?, ?, NULL, 0, ?, ?) \
         ON CONFLICT(endpoint) DO UPDATE SET \
           user_id = excluded.user_id, p256dh = excluded.p256dh, auth = excluded.auth, \
           ua = excluded.ua, fail_count = 0, session_id = excluded.session_id, \
           device_id = excluded.device_id",
    )
    .bind(Ulid::new().to_string())
    .bind(&auth.user.id)
    .bind(&request.endpoint)
    .bind(&p256dh)
    .bind(&auth_secret)
    .bind(&request.ua)
    .bind(unix_now())
    .bind(&auth.session_id)
    .bind(&device_id)
    .execute(&state.pool)
    .await
    .map_err(|err| db_error(err, request_id))?;

    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
struct UnsubscribeRequest {
    endpoint: String,
}

/// `POST /api/v1/push/unsubscribe`
async fn unsubscribe(
    State(state): State<AppState>,
    auth: AuthUser,
    ApiJson(request): ApiJson<UnsubscribeRequest>,
) -> Result<StatusCode, AppError> {
    let request_id = &auth.request_id;
    let Some(_push) = state.push.as_ref() else {
        return Err(AppError::push_unavailable(request_id.clone()));
    };

    sqlx::query("DELETE FROM push_subscriptions WHERE endpoint = ? AND user_id = ?")
        .bind(&request.endpoint)
        .bind(&auth.user.id)
        .execute(&state.pool)
        .await
        .map_err(|err| db_error(err, request_id))?;

    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/v1/push/test`
async fn test_push(State(state): State<AppState>, auth: AuthUser) -> Result<StatusCode, AppError> {
    let request_id = &auth.request_id;
    let Some(push) = state.push.as_ref() else {
        return Err(AppError::push_unavailable(request_id.clone()));
    };

    let subs = load_subscriptions(&state.pool, &auth.user.id)
        .await
        .map_err(|err| db_error(err, request_id))?;
    deliver(&state.pool, push, subs, &PushPayload::test_payload()).await;

    Ok(StatusCode::NO_CONTENT)
}

/// Синтаксическая проверка endpoint: только https, без учётных данных и
/// заведомо служебных хостов. DNS-адреса проверяются отдельно.
fn validate_endpoint(endpoint: &str) -> Option<reqwest::Url> {
    if endpoint.len() > MAX_ENDPOINT {
        return None;
    }
    let url = reqwest::Url::parse(endpoint).ok()?;
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    let host = url.host_str()?;
    if links::is_localhost_name(host) {
        return None;
    }
    if let Ok(ip) = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .parse::<IpAddr>()
    {
        if links::is_blocked_ip(&ip) {
            return None;
        }
    }
    Some(url)
}

fn db_error(err: sqlx::Error, request_id: &RequestId) -> AppError {
    crate::chat::db_error(err, request_id, "push subscription")
}

/// Генерирует пару VAPID: публичный uncompressed point и приватный скаляр,
/// оба base64url без паддинга.
pub fn generate_vapid() -> (String, String) {
    let secret = SecretKey::random(&mut OsRng);
    let public = secret.public_key().to_encoded_point(false);
    (
        URL_SAFE_NO_PAD.encode(public.as_bytes()),
        URL_SAFE_NO_PAD.encode(secret.to_bytes()),
    )
}

fn decode_b64(value: &str) -> Option<Vec<u8>> {
    let value = value.trim();
    URL_SAFE_NO_PAD
        .decode(value.trim_end_matches('='))
        .ok()
        .or_else(|| URL_SAFE.decode(value).ok())
}

/// RFC 8291: шифрование одним `aes128gcm`-записью.
fn encrypt(p256dh: &[u8], auth: &[u8], payload: &[u8]) -> Result<Vec<u8>, ()> {
    let user_public = PublicKey::from_sec1_bytes(p256dh).map_err(|_| ())?;
    let ephemeral = SecretKey::random(&mut OsRng);
    let ephemeral_public = ephemeral.public_key().to_encoded_point(false);
    let ephemeral_public = ephemeral_public.as_bytes();
    let shared = ecdh::diffie_hellman(ephemeral.to_nonzero_scalar(), user_public.as_affine());

    let mut info = b"WebPush: info\0".to_vec();
    info.extend_from_slice(p256dh);
    info.extend_from_slice(ephemeral_public);
    let mut key = [0u8; 32];
    Hkdf::<Sha256>::new(Some(auth), shared.raw_secret_bytes())
        .expand(&info, &mut key)
        .map_err(|_| ())?;

    let mut salt = [0u8; 16];
    OsRng.fill_bytes(&mut salt);

    let hk = Hkdf::<Sha256>::new(Some(&salt), &key);
    let mut cek = [0u8; 16];
    hk.expand(b"Content-Encoding: aes128gcm\0", &mut cek)
        .map_err(|_| ())?;
    let mut nonce = [0u8; 12];
    hk.expand(b"Content-Encoding: nonce\0", &mut nonce)
        .map_err(|_| ())?;

    let cipher = Aes128Gcm::new_from_slice(&cek).map_err(|_| ())?;
    let mut plaintext = payload.to_vec();
    plaintext.push(0x02);
    let ciphertext = cipher
        .encrypt(
            Nonce::from_slice(&nonce),
            Payload {
                msg: &plaintext,
                aad: &[],
            },
        )
        .map_err(|_| ())?;

    let mut body = Vec::with_capacity(16 + 4 + 1 + 65 + ciphertext.len());
    body.extend_from_slice(&salt);
    body.extend_from_slice(&RECORD_SIZE.to_be_bytes());
    body.push(ephemeral_public.len() as u8);
    body.extend_from_slice(ephemeral_public);
    body.extend_from_slice(&ciphertext);
    Ok(body)
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vapid_pair_has_expected_sizes() {
        let (public, private) = generate_vapid();
        let public = URL_SAFE_NO_PAD.decode(public).expect("public base64url");
        let private = URL_SAFE_NO_PAD.decode(private).expect("private base64url");
        assert_eq!(public.len(), 65);
        assert_eq!(public[0], 0x04);
        assert_eq!(private.len(), 32);
        assert!(PublicKey::from_sec1_bytes(&public).is_ok());
        assert!(SigningKey::from_slice(&private).is_ok());
    }

    #[test]
    fn vapid_jwt_uses_endpoint_origin_and_subject() {
        let (public, private) = generate_vapid();
        let service =
            PushService::from_config(Some(&public), Some(&private), "mailto:push@example.com")
                .expect("config")
                .expect("enabled");

        let endpoint = "https://push.example.com:8443/send/abc";
        let header = service
            .authorization(endpoint, 1_700_000_000)
            .expect("auth");
        let jwt = header
            .strip_prefix("vapid t=")
            .and_then(|rest| rest.split(", k=").next())
            .expect("vapid header");
        let mut parts = jwt.split('.');
        let jwt_header = parts.next().expect("header");
        let claims = parts.next().expect("claims");
        let signature = parts.next().expect("signature");
        assert_eq!(parts.next(), None);

        let jwt_header: Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(jwt_header).expect("header b64"))
                .expect("header json");
        assert_eq!(jwt_header["alg"], "ES256");
        let claims: Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(claims).expect("claims b64"))
                .expect("claims json");
        assert_eq!(claims["aud"], "https://push.example.com:8443");
        assert_eq!(claims["sub"], "mailto:push@example.com");
        assert_eq!(claims["exp"], 1_700_000_000 + VAPID_LIFETIME);
        assert_eq!(URL_SAFE_NO_PAD.decode(signature).expect("sig").len(), 64);
        assert_eq!(header.split(", k=").nth(1), Some(public.as_str()));
    }

    #[test]
    fn payload_serializes_contract_fields() {
        let payload = PushPayload::message(
            "Аня".to_string(),
            "привет".to_string(),
            "01CONV".to_string(),
            "01MSG".to_string(),
        );
        let value = serde_json::to_value(&payload).expect("json");
        assert_eq!(value["title"], "Аня");
        assert_eq!(value["body"], "привет");
        assert_eq!(value["conversation_id"], "01CONV");
        assert_eq!(value["message_id"], "01MSG");
        assert_eq!(value["tag"], "conv:01CONV");

        let test = serde_json::to_value(PushPayload::test_payload()).expect("json");
        assert_eq!(test["tag"], "test");
        assert!(test.get("conversation_id").is_none());
        assert!(test.get("message_id").is_none());
    }

    #[test]
    fn preview_labels_and_truncates() {
        assert_eq!(preview("image", "", false), "Фото");
        assert_eq!(preview("video", "", false), "Видео");
        assert_eq!(preview("file", "", false), "Вложение");
        assert_eq!(preview("sticker", "", false), "Стикер");
        assert_eq!(preview("text", "привет", true), "Переслано");
        assert_eq!(
            preview("text", &"я".repeat(200), false).chars().count(),
            120
        );
    }

    #[test]
    fn saved_conversation_has_no_push() {
        assert!(is_saved_conversation("direct", 1));
        assert!(!is_saved_conversation("direct", 2));
        assert!(!is_saved_conversation("group", 3));
    }

    #[test]
    fn login_payload_names_device_and_falls_back() {
        let payload = PushPayload::login(Some("Chrome · веб"), "203.0.113.5");
        assert_eq!(payload.title, "Новый вход");
        assert_eq!(payload.body, "Chrome · веб, 203.0.113.5");
        assert_eq!(payload.tag, "login");
        assert!(payload.conversation_id.is_none());

        let payload = PushPayload::login(None, "203.0.113.5");
        assert_eq!(payload.body, "Неизвестное устройство, 203.0.113.5");
    }

    #[test]
    fn login_notifications_skip_current_session_and_device() {
        let subs = || {
            vec![
                (
                    "current".to_string(),
                    Some("s1".to_string()),
                    Some("d1".to_string()),
                ),
                (
                    "same-device".to_string(),
                    Some("s0".to_string()),
                    Some("d1".to_string()),
                ),
                (
                    "other".to_string(),
                    Some("s2".to_string()),
                    Some("d2".to_string()),
                ),
                ("legacy".to_string(), None, None),
            ]
        };

        assert_eq!(
            login_notification_recipients(subs(), "s1", Some("d1")),
            vec!["other".to_string(), "legacy".to_string()]
        );
        // Без device_id исключаем только текущую сессию.
        assert_eq!(
            login_notification_recipients(subs(), "s1", None),
            vec![
                "same-device".to_string(),
                "other".to_string(),
                "legacy".to_string()
            ]
        );
    }

    #[test]
    fn muted_recipients_skip_online_and_unmentioned() {
        let members = vec![
            ("a".to_string(), false),
            ("b".to_string(), true),
            ("c".to_string(), true),
            ("d".to_string(), false),
        ];
        let mentioned = HashSet::from(["c".to_string()]);
        let selected = push_recipients(members, &mentioned, |id| id == "d");
        // a — не замьючен; b — замьючен и не упомянут; c — упомянут; d — онлайн.
        assert_eq!(selected, vec!["a".to_string(), "c".to_string()]);
    }

    #[test]
    fn endpoint_rejects_insecure_and_private_hosts() {
        for bad in [
            "http://push.example.com/send/1",
            "https://127.0.0.1/send/1",
            "https://10.0.0.1/send/1",
            "https://172.16.0.1/send/1",
            "https://192.168.1.1/send/1",
            "https://169.254.1.1/send/1",
            "https://192.0.2.1/send/1",
            "https://198.51.100.1/send/1",
            "https://203.0.113.1/send/1",
            "https://[2001:db8::1]/send/1",
            "https://[::1]/send/1",
            "https://localhost/send/1",
            "https://app.localhost/send/1",
            "https://user:pass@push.example.com/send/1",
        ] {
            assert!(validate_endpoint(bad).is_none(), "endpoint: {bad}");
        }
        assert!(validate_endpoint("https://push.example.com/send/1").is_some());
        assert!(validate_endpoint("https://push.example.com:8443/send/1").is_some());
    }

    #[test]
    fn encryption_roundtrip() {
        let user_secret = SecretKey::random(&mut OsRng);
        let user_public = user_secret.public_key().to_encoded_point(false);
        let mut auth = [0u8; 16];
        OsRng.fill_bytes(&mut auth);
        let payload = br#"{"title":"x"}"#;

        let body = encrypt(user_public.as_bytes(), &auth, payload).expect("encrypt");
        assert_eq!(&body[16..20], &RECORD_SIZE.to_be_bytes());
        assert_eq!(body[20] as usize, 65);
        let ephemeral_public = PublicKey::from_sec1_bytes(&body[21..86]).expect("ephemeral");

        let shared = ecdh::diffie_hellman(
            user_secret.to_nonzero_scalar(),
            ephemeral_public.as_affine(),
        );
        let mut info = b"WebPush: info\0".to_vec();
        info.extend_from_slice(user_public.as_bytes());
        info.extend_from_slice(&body[21..86]);
        let mut key = [0u8; 32];
        Hkdf::<Sha256>::new(Some(&auth), shared.raw_secret_bytes())
            .expand(&info, &mut key)
            .expect("ikm");
        let hk = Hkdf::<Sha256>::new(Some(&body[..16]), &key);
        let mut cek = [0u8; 16];
        hk.expand(b"Content-Encoding: aes128gcm\0", &mut cek)
            .expect("cek");
        let mut nonce = [0u8; 12];
        hk.expand(b"Content-Encoding: nonce\0", &mut nonce)
            .expect("nonce");
        let cipher = Aes128Gcm::new_from_slice(&cek).expect("cipher");
        let mut plaintext = cipher
            .decrypt(Nonce::from_slice(&nonce), &body[86..])
            .expect("decrypt");
        assert_eq!(plaintext.pop(), Some(0x02));
        assert_eq!(plaintext, payload);
    }
}
