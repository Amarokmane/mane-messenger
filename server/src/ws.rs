//! WebSocket: реестр соединений и обработка кадров.
//!
//! Кадры передаются строками JSON: хаб не знает их структуру, только адресата.
//! Каталог кадров — Docs/SPEC-PROTOCOL.md §9.1.

use std::{
    collections::{HashMap, HashSet},
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex,
    },
    time::{Duration, Instant},
};

use axum::{
    extract::{
        ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade},
        State,
    },
    http::{header::ORIGIN, HeaderMap},
    response::Response,
    routing::get,
    Router,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use sqlx::SqlitePool;
use tokio::{
    sync::mpsc::{self, Sender},
    time::{interval, MissedTickBehavior},
};
use ulid::Ulid;

use crate::{
    auth::AuthUser,
    error::{AppError, RequestId},
    http::AppState,
    privacy,
};

const PING_INTERVAL: Duration = Duration::from_secs(25);
const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_FRAME_BYTES: usize = 64 * 1024;
const MAX_FRAMES_PER_SECOND: u32 = 20;
const ULID_LEN: usize = 26;
const LOCAL_ORIGIN: &str = "http://localhost:8081";
/// Очередь исходящих кадров одного соединения. Переполнение — медленный
/// клиент, соединение закрывается.
const OUTBOUND_QUEUE: usize = 256;
/// Сколько соединений допускается на пользователя и всего.
const MAX_CONNECTIONS_PER_USER: usize = 5;
const MAX_CONNECTIONS: usize = 512;
/// Предел ids в кадре `delivered`.
const MAX_DELIVERED_IDS: usize = 100;

/// Соединения пользователя. У одного аккаунта в MVP одно устройство,
/// но храним вектор: переподключение не должно терять предыдущее.
/// Идентификатор соединения нужен, чтобы при переполнении очереди убрать
/// именно его и закрыть сокет.
type ConnectionId = u64;
type Clients = HashMap<String, Vec<(ConnectionId, Sender<String>)>>;

#[derive(Default)]
pub struct Hub {
    clients: Mutex<Clients>,
    next_id: AtomicU64,
}

impl Hub {
    pub fn new() -> Self {
        Self::default()
    }

    /// Регистрирует соединение; `None` — превышен лимит на пользователя
    /// или общий лимит соединений.
    pub fn register(&self, user_id: &str, tx: Sender<String>) -> Option<u64> {
        let mut clients = self.clients.lock().expect("hub mutex");
        let total = clients.values().map(Vec::len).sum::<usize>();
        if total >= MAX_CONNECTIONS {
            return None;
        }
        let list = clients.entry(user_id.to_string()).or_default();
        if list.len() >= MAX_CONNECTIONS_PER_USER {
            return None;
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        list.push((id, tx));
        Some(id)
    }

    pub fn unregister(&self, user_id: &str, connection_id: u64) {
        let mut clients = self.clients.lock().expect("hub mutex");
        if let Some(list) = clients.get_mut(user_id) {
            list.retain(|(id, _)| *id != connection_id);
            if list.is_empty() {
                clients.remove(user_id);
            }
        }
    }

    /// Отправить кадр всем соединениям пользователя. Мёртвое или медленное
    /// соединение (очередь переполнена) удаляется: его сокет закроется.
    pub fn send_to(&self, user_id: &str, frame: &str) {
        let mut clients = self.clients.lock().expect("hub mutex");
        if let Some(list) = clients.get_mut(user_id) {
            list.retain(|(_, tx)| tx.try_send(frame.to_string()).is_ok());
            if list.is_empty() {
                clients.remove(user_id);
            }
        }
    }

    pub fn is_online(&self, user_id: &str) -> bool {
        let clients = self.clients.lock().expect("hub mutex");
        clients.get(user_id).is_some_and(|list| !list.is_empty())
    }

    /// Число открытых соединений всех пользователей — для `admin.stats`.
    pub fn count(&self) -> usize {
        let clients = self.clients.lock().expect("hub mutex");
        clients.values().map(Vec::len).sum()
    }

    /// Число пользователей хотя бы с одним открытым соединением — для `admin.stats`.
    pub fn users_online(&self) -> usize {
        let clients = self.clients.lock().expect("hub mutex");
        clients.values().filter(|list| !list.is_empty()).count()
    }
}

/// Маршруты WebSocket.
pub fn routes() -> Router<AppState> {
    Router::new().route("/api/v1/stream", get(stream))
}

/// `GET /api/v1/stream`
async fn stream(
    State(state): State<AppState>,
    auth: AuthUser,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Result<Response, AppError> {
    check_origin(&state, &headers, &auth.request_id)?;
    let user_id = auth.user.id.clone();
    Ok(ws.on_upgrade(move |socket| handle_socket(state, user_id, socket)))
}

fn check_origin(
    state: &AppState,
    headers: &HeaderMap,
    request_id: &RequestId,
) -> Result<(), AppError> {
    let Some(value) = headers.get(ORIGIN) else {
        return Ok(());
    };
    let origin = value
        .to_str()
        .map_err(|_| AppError::forbidden(request_id.clone()))?
        .trim_end_matches('/');
    // Публичный адрес, локальная разработка и всё, что перечислено в
    // MM_ALLOWED_ORIGINS — нужно на время переезда с LAN на домен.
    let extra = std::env::var("MM_ALLOWED_ORIGINS").unwrap_or_default();
    let allowed = origin == LOCAL_ORIGIN.trim_end_matches('/')
        || origin == state.config.public_url.trim_end_matches('/')
        || extra
            .split(',')
            .map(|item| item.trim().trim_end_matches('/'))
            .any(|item| !item.is_empty() && item == origin);
    if allowed {
        Ok(())
    } else {
        Err(AppError::forbidden(request_id.clone()))
    }
}

async fn handle_socket(state: AppState, user_id: String, socket: WebSocket) {
    let (tx, mut rx) = mpsc::channel::<String>(OUTBOUND_QUEUE);
    let Some(connection_id) = state.hub.register(&user_id, tx) else {
        // Лимит соединений: сокет уже апгрейжен, вежливо закрываем.
        let (mut sink, _) = socket.split();
        close_with(&mut sink, 1008, "too many connections").await;
        return;
    };

    let (mut sink, mut stream) = socket.split();

    let hello = json!({
        "t": "hello",
        "user_id": user_id,
        "server_time": now_ms(),
    })
    .to_string();
    if sink.send(Message::Text(hello.into())).await.is_err() {
        state.hub.unregister(&user_id, connection_id);
        return;
    }

    let peers = conversation_peers(&state.pool, &user_id).await;
    let online = presence_frame(&user_id, true);
    broadcast_presence(&state, &peers, &user_id, &online).await;

    let mut ticker = interval(PING_INTERVAL);
    ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
    ticker.tick().await;

    let mut last_activity = Instant::now();
    let mut window_start = Instant::now();
    let mut window_count: u32 = 0;

    loop {
        tokio::select! {
            outbound = rx.recv() => {
                match outbound {
                    Some(frame) => {
                        if sink.send(Message::Text(frame.into())).await.is_err() {
                            break;
                        }
                    }
                    None => break,
                }
            }
            incoming = stream.next() => {
                let Some(Ok(message)) = incoming else {
                    break;
                };
                last_activity = Instant::now();

                if window_start.elapsed() >= Duration::from_secs(1) {
                    window_start = Instant::now();
                    window_count = 0;
                }
                window_count += 1;
                if window_count > MAX_FRAMES_PER_SECOND {
                    close_with(&mut sink, 1008, "too many frames").await;
                    break;
                }

                match message {
                    Message::Text(text) => {
                        if text.len() > MAX_FRAME_BYTES {
                            close_with(&mut sink, 1009, "frame too large").await;
                            break;
                        }
                        if handle_frame(&state, &user_id, &mut sink, text.as_str()).await {
                            break;
                        }
                    }
                    Message::Binary(bytes) => {
                        if bytes.len() > MAX_FRAME_BYTES {
                            close_with(&mut sink, 1009, "frame too large").await;
                            break;
                        }
                    }
                    Message::Close(_) => break,
                    Message::Ping(_) | Message::Pong(_) => {}
                }
            }
            _ = ticker.tick() => {
                if last_activity.elapsed() >= IDLE_TIMEOUT {
                    close_with(&mut sink, 1008, "idle timeout").await;
                    break;
                }
                if sink.send(Message::Text(json!({"t":"ping"}).to_string().into())).await.is_err() {
                    break;
                }
            }
        }
    }

    state.hub.unregister(&user_id, connection_id);
    if !state.hub.is_online(&user_id) {
        let offline = presence_frame(&user_id, false);
        let peers = conversation_peers(&state.pool, &user_id).await;
        broadcast_presence(&state, &peers, &user_id, &offline).await;
    }
}

/// Обрабатывает текстовый кадр. Возвращает `true`, если соединение пора закрыть.
async fn handle_frame(
    state: &AppState,
    user_id: &str,
    sink: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    text: &str,
) -> bool {
    let Ok(frame) = serde_json::from_str::<Value>(text) else {
        return false;
    };
    match frame["t"].as_str().unwrap_or_default() {
        "ping" => sink
            .send(Message::Text(json!({"t":"pong"}).to_string().into()))
            .await
            .is_err(),
        "hello" | "pong" => false,
        "delivered" => {
            let ids: Vec<String> = frame["ids"]
                .as_array()
                .map(|values| {
                    values
                        .iter()
                        .filter_map(|value| value.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            handle_delivered(state, user_id, &ids).await;
            false
        }
        "typing" => {
            if let Some(conversation_id) = frame["conversation_id"].as_str() {
                handle_typing(state, user_id, conversation_id).await;
            }
            false
        }
        _ => false,
    }
}

async fn close_with(
    sink: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    code: u16,
    reason: &'static str,
) {
    let _ = sink
        .send(Message::Close(Some(CloseFrame {
            code,
            reason: reason.into(),
        })))
        .await;
}

async fn handle_delivered(state: &AppState, user_id: &str, ids: &[String]) {
    let now = now_ms();
    let mut seen = HashSet::new();
    let candidates: Vec<&str> = ids
        .iter()
        .take(MAX_DELIVERED_IDS)
        .filter(|id| is_ulid(id))
        .map(String::as_str)
        .filter(|id| seen.insert(*id))
        .collect();
    if candidates.is_empty() {
        return;
    }

    // Один SELECT: только сообщения, где пользователь — член беседы.
    let placeholders = vec!["?"; candidates.len()].join(",");
    let select = format!(
        "SELECT m.id, m.conversation_id, m.sender_id FROM messages m \
         WHERE m.id IN ({placeholders}) AND m.sender_id <> ? AND m.delivered_at IS NULL \
           AND EXISTS (SELECT 1 FROM conversation_members cm \
                       WHERE cm.conversation_id = m.conversation_id AND cm.user_id = ?)"
    );
    let mut query = sqlx::query_as::<_, (String, String, String)>(&select);
    for id in &candidates {
        query = query.bind(id);
    }
    let rows = match query
        .bind(user_id)
        .bind(user_id)
        .fetch_all(&state.pool)
        .await
    {
        Ok(rows) => rows,
        Err(err) => {
            tracing::warn!(error = %err, "delivered lookup failed");
            return;
        }
    };
    if rows.is_empty() {
        return;
    }

    // Один UPDATE на весь батч; членство проверяется ещё раз на случай гонки.
    let update_placeholders = vec!["?"; rows.len()].join(",");
    let update = format!(
        "UPDATE messages SET delivered_at = ? WHERE id IN ({update_placeholders}) \
         AND delivered_at IS NULL \
         AND EXISTS (SELECT 1 FROM conversation_members cm \
                     WHERE cm.conversation_id = messages.conversation_id AND cm.user_id = ?)"
    );
    let mut update = sqlx::query(&update).bind(now);
    for (id, _, _) in &rows {
        update = update.bind(id);
    }
    if let Err(err) = update.bind(user_id).execute(&state.pool).await {
        tracing::warn!(error = %err, "delivered update failed");
        return;
    }

    let mut events: HashMap<(String, String), Vec<String>> = HashMap::new();
    for (id, conversation_id, sender_id) in rows {
        events
            .entry((sender_id, conversation_id))
            .or_default()
            .push(id);
    }

    for ((sender_id, conversation_id), ids) in events {
        let frame = json!({
            "t": "message.delivered",
            "conversation_id": conversation_id,
            "ids": ids,
        })
        .to_string();
        state.hub.send_to(&sender_id, &frame);
    }
}

async fn handle_typing(state: &AppState, user_id: &str, conversation_id: &str) {
    let member: Result<Option<String>, _> = sqlx::query_scalar(
        "SELECT user_id FROM conversation_members WHERE conversation_id = ? AND user_id = ?",
    )
    .bind(conversation_id)
    .bind(user_id)
    .fetch_optional(&state.pool)
    .await;
    if !matches!(member, Ok(Some(_))) {
        return;
    }

    let peers: Vec<String> = match sqlx::query_scalar(
        "SELECT user_id FROM conversation_members WHERE conversation_id = ? AND user_id <> ?",
    )
    .bind(conversation_id)
    .bind(user_id)
    .fetch_all(&state.pool)
    .await
    {
        Ok(peers) => peers,
        Err(err) => {
            tracing::warn!(error = %err, "typing peers lookup");
            return;
        }
    };

    let frame = json!({
        "t": "typing",
        "conversation_id": conversation_id,
        "user_id": user_id,
    })
    .to_string();
    for peer in peers {
        state.hub.send_to(&peer, &frame);
    }
}

async fn conversation_peers(pool: &SqlitePool, user_id: &str) -> Vec<String> {
    match sqlx::query_scalar(
        "SELECT DISTINCT other.user_id FROM conversation_members mine \
         JOIN conversation_members other ON other.conversation_id = mine.conversation_id \
          AND other.user_id <> mine.user_id \
         WHERE mine.user_id = ?",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
    {
        Ok(peers) => peers,
        Err(err) => {
            tracing::warn!(error = %err, "conversation peers lookup");
            Vec::new()
        }
    }
}

fn presence_frame(user_id: &str, online: bool) -> String {
    json!({ "t": "presence", "user_id": user_id, "online": online }).to_string()
}

/// Рассылает кадр присутствия только тем, кому правило `presence`
/// пользователя это разрешает. Ошибка БД трактуется как запрет: лучше
/// скрыть статус, чем показать его вопреки настройке.
async fn broadcast_presence(state: &AppState, peers: &[String], user_id: &str, frame: &str) {
    let request_id = RequestId::new();
    for peer in peers {
        let visible = privacy::presence_visible(&state.pool, user_id, peer, &request_id)
            .await
            .unwrap_or(false);
        if visible {
            state.hub.send_to(peer, frame);
        }
    }
}

fn is_ulid(value: &str) -> bool {
    value.len() == ULID_LEN && Ulid::from_string(value).is_ok()
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis() as i64)
}
