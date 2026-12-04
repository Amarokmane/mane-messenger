//! WebSocket-клиент: `hello`, догон, `delivered`, пинги и backoff.
//!
//! Один фоновый таск на всё приложение. Все входящие кадры уходят в UI
//! событием `stream:event` (payload — JSON-строка кадра), состояние канала —
//! `stream:state`. Токен берётся из `mm_api::Client`, cookie собирается
//! вручную: нативный клиент не шлёт `Origin` ([[CONTRACT|Контракт]] §4, §7).

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures_util::stream::SplitSink;
use futures_util::{SinkExt, StreamExt};
use mm_api::Client;
use serde::Serialize;
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter};
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use tokio::time::{MissedTickBehavior, interval, sleep};
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

use crate::api::{Http, absolute_avatar};
use crate::auth;
use crate::model::Message;
use crate::store::{Cache, MAX_SEND_ATTEMPTS, now_ms};

/// Пинг каждой стороны.
const PING_INTERVAL: Duration = Duration::from_secs(25);
/// Нет ни одного кадра — соединение мертво.
const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
/// Таймаут рукопожатия.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// Шаг служебного таймера: проверка stop и мёртвого соединения.
const TICK: Duration = Duration::from_millis(200);
/// Задержки backoff по [[SPEC-CLIENT|Клиент]] §7.3.
const BACKOFF_SECS: [u64; 6] = [1, 2, 4, 8, 16, 30];
/// Сколько id в одном кадре `delivered`: 500 × 29 байт < 64 КиБ.
const DELIVERED_CHUNK: usize = 500;
/// Пределы догона: не даём одной беседе занять весь реконнект.
const CATCH_UP_MAX_PAGES: usize = 20;
const CATCH_UP_BUDGET: Duration = Duration::from_secs(30);

type WsSink = SplitSink<WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>, WsMessage>;

/// Почему сессия закончилась.
enum End {
    /// Остановлено пользователем.
    Stopped,
    /// Разрыв: переподключиться по backoff.
    Retry,
    /// Сессия недействительна: автоповтора нет.
    Expired(&'static str),
}

/// Действие, которое нужно выполнить после разбора кадра.
enum Action {
    None,
    Sync,
    Pong,
}

/// Контекст обработки кадров.
struct Ctx<'a> {
    app: &'a AppHandle,
    client: &'a Client,
    cache: &'a Arc<Cache>,
    http: &'a Http,
    state: &'a Arc<Mutex<String>>,
    me: Option<String>,
    /// Уже обработанные id кадров `message.new`: защита от дублей.
    seen: Mutex<HashSet<String>>,
}

/// Фоновый таск WebSocket.
pub struct StreamHandle {
    task: Mutex<Option<Task>>,
    state: Arc<Mutex<String>>,
    outbound: Mutex<Option<UnboundedSender<Value>>>,
}

struct Task {
    stop: Arc<AtomicBool>,
    join: tokio::task::JoinHandle<()>,
}

impl StreamHandle {
    pub fn new() -> Self {
        Self {
            task: Mutex::new(None),
            state: Arc::new(Mutex::new("offline".to_string())),
            outbound: Mutex::new(None),
        }
    }

    /// Текущее состояние канала: `online|reconnecting|offline`.
    pub fn state(&self) -> String {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Запускает поток, если он ещё не работает.
    pub fn start(
        &self,
        app: AppHandle,
        client: Arc<Client>,
        cache: Arc<Cache>,
    ) -> Result<(), crate::auth::AppError> {
        let mut guard = self
            .task
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        if guard.as_ref().is_some_and(|task| !task.join.is_finished()) {
            return Ok(());
        }

        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let state = self.state.clone();
        *state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = "reconnecting".to_string();
        let (outbound, inbound) = mpsc::unbounded_channel();
        let join = tokio::spawn(async move {
            run(app, client, cache, flag, state, inbound).await;
        });

        *guard = Some(Task { stop, join });
        *self
            .outbound
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(outbound);
        Ok(())
    }

    /// Ставит исходящий кадр в очередь WebSocket-цикла.
    ///
    /// Кадр уйдёт в текущем соединении, а если его нет — после переподключения.
    /// `stream_offline`, если поток не запущен.
    pub fn enqueue(&self, frame: Value) -> Result<(), crate::auth::AppError> {
        let guard = self
            .outbound
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        match guard.as_ref() {
            Some(tx) => tx
                .send(frame)
                .map_err(|_| crate::auth::AppError::new("stream_offline", "Поток уже остановлен")),
            None => Err(crate::auth::AppError::new(
                "stream_offline",
                "Поток не запущен",
            )),
        }
    }

    /// Останавливает поток и закрывает сокет.
    pub fn stop(&self) {
        let mut guard = self
            .task
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        if let Some(task) = guard.take() {
            task.stop.store(true, Ordering::SeqCst);
            task.join.abort();
        }

        *self
            .outbound
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;

        *self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = "offline".to_string();
    }
}

impl Default for StreamHandle {
    fn default() -> Self {
        Self::new()
    }
}

async fn run(
    app: AppHandle,
    client: Arc<Client>,
    cache: Arc<Cache>,
    stop: Arc<AtomicBool>,
    state: Arc<Mutex<String>>,
    mut outbound: UnboundedReceiver<Value>,
) {
    let http = Http::new();
    let mut attempt = 0u32;

    let ctx = Ctx {
        app: &app,
        client: &client,
        cache: &cache,
        http: &http,
        state: &state,
        me: cache.user_id().unwrap_or(None),
        seen: Mutex::new(HashSet::new()),
    };

    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }

        emit_state(&state, &app, "reconnecting");

        match session(&ctx, &stop, &mut attempt, &mut outbound).await {
            Ok(()) => {}
            Err(End::Stopped) => break,
            Err(End::Retry) => {}
            Err(End::Expired(reason)) => {
                emit(&app, "session:expired", json!({ "reason": reason }));
                if let Err(err) = auth::delete_token() {
                    log::warn!("keyring clear failed: {err:?}");
                }
                client.clear_token();
                break;
            }
        }

        if stop.load(Ordering::Relaxed) {
            break;
        }

        let delay = backoff_delay(attempt);
        attempt = attempt.saturating_add(1);
        emit_state(&state, &app, "reconnecting");
        sleep_until_stopped(delay, &stop).await;
    }

    emit_state(&state, &app, "offline");
}

async fn session(
    ctx: &Ctx<'_>,
    stop: &Arc<AtomicBool>,
    attempt: &mut u32,
    outbound: &mut UnboundedReceiver<Value>,
) -> Result<(), End> {
    let token = ctx.client.token().ok_or(End::Expired("unauthenticated"))?;
    let url = ws_url(ctx.client.base_url()).map_err(|err| {
        log::error!("stream url: {}", err.error.message);
        End::Retry
    })?;

    let mut request = url.into_client_request().map_err(|err| {
        log::error!("ws request: {err}");
        End::Retry
    })?;

    let cookie = format!("mm_session={token}");
    let value = cookie.parse().map_err(|err| {
        log::error!("ws cookie: {err}");
        End::Retry
    })?;
    request.headers_mut().insert("cookie", value);

    let (socket, _response) =
        match tokio::time::timeout(CONNECT_TIMEOUT, connect_async(request)).await {
            Err(_) => return Err(End::Retry),
            Ok(Err(err)) => return Err(map_connect_error(err)),
            Ok(Ok(pair)) => pair,
        };

    // Соединение установлено: следующий разрыв снова начинает с 1 с.
    *attempt = 0;
    emit_state(ctx.state, ctx.app, "online");

    let (mut sink, mut source) = socket.split();
    let last_seen = ctx.cache.max_message_id().unwrap_or(None);

    send_frame(
        &mut sink,
        &json!({ "t": "hello", "last_seen_id": last_seen }),
    )
    .await?;

    let mut ping = interval(PING_INTERVAL);
    ping.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut tick = interval(TICK);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut last_frame = Instant::now();

    loop {
        tokio::select! {
            _ = tick.tick() => {
                if stop.load(Ordering::Relaxed) {
                    let _ = sink.close().await;
                    return Err(End::Stopped);
                }
                if last_frame.elapsed() > IDLE_TIMEOUT {
                    log::warn!("stream idle for {:?}, reconnecting", IDLE_TIMEOUT);
                    return Err(End::Retry);
                }
            }
            _ = ping.tick() => {
                send_frame(&mut sink, &json!({ "t": "ping" })).await?;
            }
            frame = source.next() => {
                match frame {
                    None => return Err(End::Retry),
                    Some(Err(err)) => {
                        log::warn!("stream read: {err}");
                        return Err(End::Retry);
                    }
                    Some(Ok(WsMessage::Text(text))) => {
                        last_frame = Instant::now();
                        let action = handle_frame(ctx, text.as_str()).await?;

                        match action {
                            Action::Sync => {
                                catch_up(&mut sink, ctx).await?;
                                flush_delivered(&mut sink, ctx).await?;
                                flush_outbox(ctx).await;
                                emit(
                                    ctx.app,
                                    "stream:synced",
                                    json!({
                                        "conversations": ctx.cache.conversation_count().unwrap_or(0),
                                        "messages": ctx.cache.message_count().unwrap_or(0),
                                    }),
                                );
                            }
                            Action::Pong => {
                                send_frame(&mut sink, &json!({ "t": "pong" })).await?;
                            }
                            Action::None => {}
                        }

                        flush_delivered(&mut sink, ctx).await?;
                    }
                    Some(Ok(WsMessage::Ping(_) | WsMessage::Pong(_))) => {
                        last_frame = Instant::now();
                    }
                    Some(Ok(WsMessage::Close(_))) => return Err(End::Retry),
                    Some(Ok(_)) => {}
                }
            }
            frame = outbound.recv() => {
                match frame {
                    Some(value) => send_frame(&mut sink, &value).await?,
                    None => return Err(End::Stopped),
                }
            }
        }
    }
}

async fn handle_frame(ctx: &Ctx<'_>, text: &str) -> Result<Action, End> {
    let mut value: Value = match serde_json::from_str(text) {
        Ok(value) => value,
        Err(err) => {
            log::warn!("stream frame is not json: {err}");
            return Ok(Action::None);
        }
    };

    // Аватар отправителя сервер отдаёт относительным путём: в webview
    // он должен быть абсолютным, иначе не загрузится.
    if let Some(sender) = value
        .get_mut("message")
        .and_then(|message| message.get_mut("sender"))
    {
        let avatar = sender
            .get("avatar_url")
            .and_then(Value::as_str)
            .map(str::to_string);
        if let Some(url) = absolute_avatar(ctx.client.base_url(), avatar) {
            sender["avatar_url"] = Value::String(url);
        }
    }
    let text = value.to_string();
    let text = text.as_str();

    // Дубли `message.new` не должны второй раз попадать в UI и кэш.
    if value.get("t").and_then(Value::as_str) == Some("message.new")
        && let Some(id) = value
            .get("message")
            .and_then(|raw| raw.get("id"))
            .and_then(Value::as_str)
        && !mark_seen(ctx, id)
    {
        return Ok(Action::None);
    }

    emit(ctx.app, "stream:event", text.to_string());

    match value.get("t").and_then(Value::as_str) {
        Some("hello") => Ok(Action::Sync),
        Some("ping") => Ok(Action::Pong),
        Some("message.new") => {
            if let Some(message) = value
                .get("message")
                .and_then(|raw| serde_json::from_value::<Message>(raw.clone()).ok())
            {
                if let Err(err) = ctx.cache.upsert_message(&message) {
                    log::warn!("cache message.new: {err:?}");
                }
                if let Err(err) = ctx
                    .cache
                    .advance_conversation_cursor(&message.conversation_id, &message.id)
                {
                    log::warn!("cache cursor: {err:?}");
                }

                if is_peer_message(ctx, &message)
                    && let Err(err) =
                        ctx.cache
                            .queue_delivered(&message.id, &message.conversation_id, now_ms())
                {
                    log::warn!("cache pending delivered: {err:?}");
                }
            }
            Ok(Action::None)
        }
        Some("message.event") => {
            let id = value.get("id").and_then(Value::as_str);
            let attendance = value.get("attendance").and_then(|raw| {
                serde_json::from_value::<crate::model::Attendance>(raw.clone()).ok()
            });
            if let (Some(id), Some(attendance)) = (id, attendance)
                && let Err(err) = ctx.cache.set_attendance(id, &attendance)
            {
                log::warn!("cache attendance: {err:?}");
            }
            Ok(Action::None)
        }
        Some("message.delivered") => {
            let conversation_id = value.get("conversation_id").and_then(Value::as_str);
            let ids: Vec<String> = value
                .get("ids")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| item.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();

            if let Some(conversation_id) = conversation_id
                && let Err(err) = ctx.cache.mark_delivered(conversation_id, &ids, now_ms())
            {
                log::warn!("cache message.delivered: {err:?}");
            }
            Ok(Action::None)
        }
        Some("message.read") => {
            let conversation_id = value.get("conversation_id").and_then(Value::as_str);
            let up_to = value.get("up_to").and_then(Value::as_str);

            if let (Some(conversation_id), Some(up_to)) = (conversation_id, up_to)
                && let Err(err) =
                    ctx.cache
                        .mark_read(conversation_id, up_to, now_ms(), ctx.me.as_deref())
            {
                log::warn!("cache message.read: {err:?}");
            }
            Ok(Action::None)
        }
        Some("message.failed") => {
            let conversation_id = value.get("conversation_id").and_then(Value::as_str);
            let id = value.get("id").and_then(Value::as_str);
            let reason = value
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or("failed");

            if let (Some(conversation_id), Some(id)) = (conversation_id, id)
                && let Err(err) = ctx.cache.mark_failed(conversation_id, id, reason, now_ms())
            {
                log::warn!("cache message.failed: {err:?}");
            }
            Ok(Action::None)
        }
        _ => Ok(Action::None),
    }
}

/// Догон после разрыва ([[SPEC-CLIENT|Клиент]] §7.5).
///
/// Курсор хранится отдельно для каждой беседы: глобальный `MAX(id)` терял
/// сообщения бесед, чей последний id меньше чужого.
async fn catch_up(sink: &mut WsSink, ctx: &Ctx<'_>) -> Result<(), End> {
    let conversations = match ctx.http.conversations_list(ctx.client).await {
        Ok(items) => items,
        Err(err) => {
            log::warn!("catch-up conversations: {}", err.error.message);
            return Err(End::Retry);
        }
    };

    if let Err(err) = ctx.cache.upsert_conversations(&conversations) {
        log::warn!("cache conversations: {err:?}");
    }

    let mut count = 0usize;
    let deadline = Instant::now() + CATCH_UP_BUDGET;

    for conversation in &conversations {
        if Instant::now() >= deadline {
            log::warn!("catch-up budget exhausted, remaining conversations skipped");
            break;
        }

        let mut cursor = ctx
            .cache
            .conversation_cursor(&conversation.id)
            .unwrap_or(None);
        let initial = cursor.is_none();
        let mut pages = 0usize;

        loop {
            if pages >= CATCH_UP_MAX_PAGES || Instant::now() >= deadline {
                log::warn!("catch-up {} limited by pages/time", conversation.id);
                break;
            }

            let page = match ctx
                .http
                .messages_page(ctx.client, &conversation.id, None, cursor.as_deref(), 100)
                .await
            {
                Ok(page) => page,
                Err(err)
                    if matches!(err.http_status, Some(403 | 404))
                        || matches!(err.error.code.as_str(), "forbidden" | "not_found") =>
                {
                    // Доступ к конкретной беседе пропал — остальные догоняем.
                    log::warn!("catch-up skip {}: {}", conversation.id, err.error.message);
                    break;
                }
                Err(err) => {
                    log::warn!("catch-up page {}: {}", conversation.id, err.error.message);
                    return Err(End::Retry);
                }
            };

            if page.items.is_empty() {
                break;
            }

            for message in &page.items {
                let fresh = mark_seen(ctx, &message.id);
                if fresh
                    && conversation
                        .peer
                        .as_ref()
                        .is_some_and(|peer| message.sender_id == peer.id)
                    && let Err(err) =
                        ctx.cache
                            .queue_delivered(&message.id, &message.conversation_id, now_ms())
                {
                    log::warn!("cache pending delivered: {err:?}");
                }

                if fresh {
                    emit(
                        ctx.app,
                        "stream:event",
                        json!({ "t": "message.new", "message": message }).to_string(),
                    );
                }
            }

            if let Err(err) = ctx.cache.upsert_messages(&page.items) {
                log::warn!("cache messages: {err:?}");
            }

            count += page.items.len();
            pages += 1;

            if let Some(next) = page.items.iter().map(|item| &item.id).max()
                && let Err(err) = ctx
                    .cache
                    .advance_conversation_cursor(&conversation.id, next)
            {
                log::warn!("cache cursor: {err:?}");
            }
            cursor = page.items.iter().map(|item| &item.id).max().cloned();

            // Без курсора догонять нечего: берём только последнюю страницу.
            if !page.has_more || initial {
                break;
            }

            // Догон идёт по HTTP: не даём серверу закрыть сокет по тишине.
            send_frame(sink, &json!({ "t": "ping" })).await?;
        }
    }

    log::info!(
        "stream catch-up: {} conversations, {} messages",
        conversations.len(),
        count
    );
    Ok(())
}

/// Отмечает id как увиденный. `false` — кадр уже обрабатывали.
fn mark_seen(ctx: &Ctx<'_>, id: &str) -> bool {
    let mut seen = ctx
        .seen
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());

    if seen.len() > 8192 {
        seen.clear();
    }

    seen.insert(id.to_string())
}

/// Повторяет очередь отправки после восстановления соединения.
async fn flush_outbox(ctx: &Ctx<'_>) {
    let entries = match ctx.cache.outbox_entries() {
        Ok(entries) => entries,
        Err(err) => {
            log::warn!("outbox list: {err:?}");
            return;
        }
    };

    for entry in entries {
        match ctx
            .http
            .message_send(
                ctx.client,
                &entry.conversation_id,
                &entry.client_id,
                &entry.body,
                &entry.attachment_ids,
                entry.reply_to_id.as_deref(),
                &entry.forward_ids,
                &entry.kind,
                entry
                    .payload
                    .as_deref()
                    .and_then(|raw| serde_json::from_str(raw).ok())
                    .as_ref(),
            )
            .await
        {
            Ok(messages) => {
                if let Err(err) = ctx.cache.complete_outgoing(&entry.client_id, &messages) {
                    log::warn!("outbox complete: {err:?}");
                }
                emit(
                    ctx.app,
                    "outbox:changed",
                    json!({
                        "client_id": entry.client_id,
                        "status": "sent",
                        "message_id": messages.first().map(|message| message.id.as_str()),
                    }),
                );
            }
            Err(err) if !err.is_client_rejection() => {
                // Сеть/5xx/429/408: остальное ждёт следующего коннекта.
                let attempts = ctx
                    .cache
                    .outbox_attempt_failed(&entry.client_id, &err.error.message)
                    .unwrap_or(MAX_SEND_ATTEMPTS);

                if attempts >= MAX_SEND_ATTEMPTS {
                    // Outbox не удаляем: повтор остаётся возможным.
                    if let Err(err) = ctx.cache.outbox_mark_failed(&entry.client_id) {
                        log::warn!("outbox mark failed: {err:?}");
                    }
                    emit(
                        ctx.app,
                        "outbox:changed",
                        json!({ "client_id": entry.client_id, "status": "failed" }),
                    );
                }

                break;
            }
            Err(err) => {
                // Явная 4xx (кроме 408/429): повтор не поможет.
                if let Err(err) = ctx.cache.outbox_drop(&entry.client_id) {
                    log::warn!("outbox drop: {err:?}");
                }
                emit(
                    ctx.app,
                    "outbox:changed",
                    json!({
                        "client_id": entry.client_id,
                        "status": "failed",
                        "fail_reason": err.error.code,
                    }),
                );
            }
        }
    }
}

async fn send_frame(sink: &mut WsSink, value: &Value) -> Result<(), End> {
    sink.send(WsMessage::Text(value.to_string()))
        .await
        .map_err(|err| {
            log::warn!("stream send: {err}");
            End::Retry
        })
}

/// Отправляет накопленные в кэше id пачками по [`DELIVERED_CHUNK`].
///
/// Строки удаляются только после успешной отправки кадра: при разрыве
/// оставшиеся id уйдут при следующем подключении.
async fn flush_delivered(sink: &mut WsSink, ctx: &Ctx<'_>) -> Result<(), End> {
    loop {
        let ids = match ctx.cache.pending_delivered(DELIVERED_CHUNK) {
            Ok(ids) => ids,
            Err(err) => {
                log::warn!("pending delivered list: {err:?}");
                return Ok(());
            }
        };

        if ids.is_empty() {
            return Ok(());
        }

        send_frame(sink, &json!({ "t": "delivered", "ids": &ids })).await?;

        if let Err(err) = ctx.cache.clear_delivered(&ids) {
            log::warn!("pending delivered clear: {err:?}");
            return Ok(());
        }
    }
}

fn is_peer_message(ctx: &Ctx<'_>, message: &Message) -> bool {
    match ctx.cache.conversation_peer(&message.conversation_id) {
        Ok(Some(peer)) => message.sender_id == peer,
        _ => ctx
            .me
            .as_deref()
            .map(|me| message.sender_id != me)
            .unwrap_or(true),
    }
}

fn emit(app: &AppHandle, event: &str, payload: impl Serialize + Clone) {
    if let Err(err) = app.emit(event, payload) {
        log::warn!("emit {event}: {err}");
    }
}

fn emit_state(state: &Arc<Mutex<String>>, app: &AppHandle, value: &str) {
    *state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = value.to_string();
    emit(app, "stream:state", json!({ "state": value }));
}

async fn sleep_until_stopped(delay: Duration, stop: &Arc<AtomicBool>) {
    let deadline = Instant::now() + delay;

    while Instant::now() < deadline {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        sleep(Duration::from_millis(100).min(deadline.saturating_duration_since(Instant::now())))
            .await;
    }
}

fn map_connect_error(err: tokio_tungstenite::tungstenite::Error) -> End {
    use tokio_tungstenite::tungstenite::Error;

    if let Error::Http(response) = &err {
        let status = response.status().as_u16();

        if status == 401 {
            return End::Expired("unauthenticated");
        }

        if status == 403 {
            if let Some(body) = response.body()
                && let Ok(envelope) = serde_json::from_slice::<mm_api::ErrorEnvelope>(body)
                && crate::auth::is_account_blocked(&envelope.error.code)
            {
                return End::Expired(match envelope.error.code.as_str() {
                    "account_disabled" => "account_disabled",
                    _ => "account_deleted",
                });
            }
            // 403 «нет прав» — не повод разлогинивать: пробуем снова.
            return End::Retry;
        }
    }

    log::warn!("stream connect: {err}");
    End::Retry
}

/// `http(s)://host` → `ws(s)://host/api/v1/stream`.
fn ws_url(base: &str) -> Result<String, crate::auth::AppError> {
    let base = base.trim_end_matches('/');

    let url = if let Some(rest) = base.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = base.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        return Err(crate::auth::AppError::validation(
            "Некорректный адрес сервера",
        ));
    };

    Ok(format!("{url}/api/v1/stream"))
}

/// Базовая задержка без jitter: 1 → 2 → 4 → 8 → 16 → 30 с.
pub fn backoff_base(attempt: u32) -> Duration {
    let index = (attempt as usize).min(BACKOFF_SECS.len() - 1);
    Duration::from_secs(BACKOFF_SECS[index])
}

/// Jitter ±20 %.
pub fn apply_jitter(base: Duration, factor: f64) -> Duration {
    let millis = base.as_secs_f64() * 1000.0 * factor;
    Duration::from_millis(millis.max(0.0) as u64)
}

/// Задержка переподключения с jitter.
pub fn backoff_delay(attempt: u32) -> Duration {
    apply_jitter(backoff_base(attempt), jitter_factor())
}

fn jitter_factor() -> f64 {
    thread_local! {
        static SEED: std::cell::Cell<u64> = std::cell::Cell::new(seed());
    }

    SEED.with(|seed| {
        let mut x = seed.get();
        // xorshift64: детерминированный и без внешних зависимостей.
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        seed.set(x);
        0.8 + (x % 4001) as f64 / 10_000.0
    })
}

fn seed() -> u64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0x9E37_79B9_7F4A_7C15);

    if nanos == 0 {
        0x9E37_79B9_7F4A_7C15
    } else {
        nanos
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_follows_contract_sequence() {
        let expected = [1, 2, 4, 8, 16, 30, 30, 30];
        for (attempt, seconds) in expected.iter().enumerate() {
            assert_eq!(
                backoff_base(attempt as u32),
                Duration::from_secs(*seconds),
                "attempt {attempt}"
            );
        }
    }

    #[test]
    fn jitter_bounds_are_twenty_percent() {
        let base = Duration::from_secs(10);
        assert_eq!(apply_jitter(base, 0.8), Duration::from_secs(8));
        assert_eq!(apply_jitter(base, 1.0), Duration::from_secs(10));
        assert_eq!(apply_jitter(base, 1.2), Duration::from_secs(12));
    }

    #[test]
    fn random_backoff_stays_within_bounds() {
        for attempt in 0..10 {
            let base = backoff_base(attempt);
            let low = apply_jitter(base, 0.8);
            let high = apply_jitter(base, 1.2);

            for _ in 0..100 {
                let delay = backoff_delay(attempt);
                assert!(delay >= low, "attempt {attempt}: {delay:?} < {low:?}");
                assert!(delay <= high, "attempt {attempt}: {delay:?} > {high:?}");
            }
        }
    }

    #[test]
    fn builds_ws_url() {
        assert_eq!(
            ws_url("https://chat.example.com/").expect("url"),
            "wss://chat.example.com/api/v1/stream"
        );
        assert_eq!(
            ws_url("http://localhost:8081").expect("url"),
            "ws://localhost:8081/api/v1/stream"
        );
        assert!(ws_url("ftp://localhost").is_err());
    }

    #[test]
    fn outbox_payload_keeps_client_id() {
        let entry = crate::store::OutboxEntry {
            client_id: "01J8ZQ8Q8Q8Q8Q8Q8Q8Q8Q8Q8Q".to_string(),
            conversation_id: "01J8ZQ8Q8Q8Q8Q8Q8Q8Q8Q8Q8R".to_string(),
            body: "привет".to_string(),
            kind: "text".to_string(),
            payload: None,
            attachment_ids: vec!["01A".to_string(), "01B".to_string()],
            reply_to_id: Some("01R".to_string()),
            forward_ids: vec!["01F".to_string()],
            created_at: 1,
            attempts: 2,
            last_error: Some("local.network".to_string()),
        };

        let raw = serde_json::to_string(&entry).expect("encode");
        let back: crate::store::OutboxEntry = serde_json::from_str(&raw).expect("decode");
        assert_eq!(back, entry);

        let payload = json!({
            "client_id": back.client_id,
            "body": back.body,
            "kind": "text",
            "attachment_ids": back.attachment_ids,
            "reply_to_id": back.reply_to_id,
            "forward_ids": back.forward_ids,
        });
        assert_eq!(payload["client_id"], entry.client_id);
        assert_eq!(payload["kind"], "text");
        assert_eq!(payload["reply_to_id"], "01R");
    }
}
