//! События: участие и напоминания (M27).
//!
//! Контракт: Docs/CONTRACT.md §5, §6, §7, §8. `event_attendees` хранит голос
//! `going`/`declined`; `event_reminders` — дедупликация push по
//! `(message_id, user_id, kind)`, где `kind` — `soon` или `start`.

use std::{
    collections::HashMap,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use axum::{
    extract::{Path, State},
    routing::post,
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::SqlitePool;

use crate::{
    auth::AuthUser,
    chat::db_error,
    error::AppError,
    http::{ApiJson, AppState},
    push,
};

/// Напоминание «скоро»: за 15 минут до начала.
const REMINDER_SOON_MS: i64 = 15 * 60 * 1000;
/// Напоминание «началось»: в пределах минуты после `starts_at`.
const REMINDER_START_GRACE_MS: i64 = 60 * 1000;
/// Окно выборки: минута назад (start) и 16 минут вперёд (soon).
const REMINDER_LOOKAHEAD_MS: i64 = 16 * 60 * 1000;
/// Период фонового цикла.
const REMINDER_PERIOD: Duration = Duration::from_secs(60);

/// Маршруты событий.
pub fn routes() -> Router<AppState> {
    Router::new().route("/api/v1/messages/{id}/attend", post(attend))
}

#[derive(Debug, Deserialize)]
struct AttendRequest {
    status: AttendStatus,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum AttendStatus {
    Going,
    Declined,
    None,
}

/// `POST /api/v1/messages/{id}/attend`
///
/// Только участник беседы и только `kind='event'`; удалённое «у всех»
/// сообщение недоступно. `none` удаляет голос, иначе — upsert.
async fn attend(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(message_id): Path<String>,
    ApiJson(request): ApiJson<AttendRequest>,
) -> Result<Json<Value>, AppError> {
    let request_id = &auth.request_id;
    let row: Option<(String, String, Option<i64>)> =
        sqlx::query_as("SELECT conversation_id, kind, deleted_at FROM messages WHERE id = ?")
            .bind(&message_id)
            .fetch_optional(&state.pool)
            .await
            .map_err(|err| db_error(err, request_id, "event lookup"))?;
    let Some((conversation_id, kind, deleted_at)) = row else {
        return Err(AppError::not_found(request_id.clone()));
    };

    let member: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM conversation_members WHERE conversation_id = ? AND user_id = ?",
    )
    .bind(&conversation_id)
    .bind(&auth.user.id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|err| db_error(err, request_id, "event membership"))?;
    if member.is_none() {
        return Err(AppError::not_found(request_id.clone()));
    }
    if kind != "event" || deleted_at.is_some() {
        return Err(AppError::validation_failed(request_id.clone()));
    }

    let now = now_ms();
    match request.status {
        AttendStatus::None => {
            sqlx::query("DELETE FROM event_attendees WHERE message_id = ? AND user_id = ?")
                .bind(&message_id)
                .bind(&auth.user.id)
                .execute(&state.pool)
                .await
                .map_err(|err| db_error(err, request_id, "event attend delete"))?;
        }
        AttendStatus::Going | AttendStatus::Declined => {
            let status = if request.status == AttendStatus::Going {
                "going"
            } else {
                "declined"
            };
            sqlx::query(
                "INSERT INTO event_attendees (message_id, user_id, status, created_at) \
                 VALUES (?, ?, ?, ?) \
                 ON CONFLICT(message_id, user_id) DO UPDATE SET status = excluded.status",
            )
            .bind(&message_id)
            .bind(&auth.user.id)
            .bind(status)
            .bind(now)
            .execute(&state.pool)
            .await
            .map_err(|err| db_error(err, request_id, "event attend upsert"))?;
        }
    }

    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM event_attendees WHERE message_id = ? AND status = 'going'",
    )
    .bind(&message_id)
    .fetch_one(&state.pool)
    .await
    .map_err(|err| db_error(err, request_id, "event attend count"))?;

    let my_status = match request.status {
        AttendStatus::Going => Some("going".to_string()),
        AttendStatus::Declined => Some("declined".to_string()),
        AttendStatus::None => None,
    };

    broadcast_attendance(&state, &conversation_id, &message_id, count, request_id).await?;

    Ok(Json(json!({
        "attendance": { "count": count, "my_status": my_status }
    })))
}

/// `message.event` всем участникам с персональным `my_status`.
async fn broadcast_attendance(
    state: &AppState,
    conversation_id: &str,
    message_id: &str,
    count: i64,
    request_id: &crate::error::RequestId,
) -> Result<(), AppError> {
    let statuses: Vec<(String, String)> =
        sqlx::query_as("SELECT user_id, status FROM event_attendees WHERE message_id = ?")
            .bind(message_id)
            .fetch_all(&state.pool)
            .await
            .map_err(|err| db_error(err, request_id, "event attendance statuses"))?;
    let statuses: HashMap<String, String> = statuses.into_iter().collect();

    let members: Vec<String> =
        sqlx::query_scalar("SELECT user_id FROM conversation_members WHERE conversation_id = ?")
            .bind(conversation_id)
            .fetch_all(&state.pool)
            .await
            .map_err(|err| db_error(err, request_id, "event members"))?;

    for member in members {
        let frame = json!({
            "t": "message.event",
            "id": message_id,
            "attendance": {
                "count": count,
                "my_status": statuses.get(&member).cloned(),
            }
        })
        .to_string();
        state.hub.send_to(&member, &frame);
    }
    Ok(())
}

/// Запускает цикл напоминаний раз в минуту.
pub fn spawn_reminders(state: AppState) {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(REMINDER_PERIOD);
        loop {
            ticker.tick().await;
            match run_reminders_once(&state.pool, now_ms()).await {
                Ok(dispatches) => {
                    for dispatch in dispatches {
                        push::notify_event_reminder(
                            &state,
                            &dispatch.conversation_id,
                            &dispatch.message_id,
                            &dispatch.title,
                            &dispatch.body,
                            &dispatch.recipients,
                        )
                        .await;
                    }
                }
                Err(err) => tracing::warn!(error = %err, "event reminders failed"),
            }
        }
    });
}

/// Одноразовый проход: выбирает события в окне, определяет вид напоминания,
/// отбирает `going`-участников и фиксирует отправку в `event_reminders`.
/// Возвращает только тех, для кого дедупликация прошла впервые.
pub(crate) async fn run_reminders_once(
    pool: &SqlitePool,
    now: i64,
) -> Result<Vec<ReminderDispatch>, sqlx::Error> {
    let rows: Vec<(String, String, Vec<u8>)> = sqlx::query_as(
        "SELECT id, conversation_id, body FROM messages \
         WHERE kind = 'event' AND deleted_at IS NULL \
           AND json_extract(CAST(body AS TEXT), '$.starts_at') BETWEEN ? AND ?",
    )
    .bind(now - REMINDER_START_GRACE_MS)
    .bind(now + REMINDER_LOOKAHEAD_MS)
    .fetch_all(pool)
    .await?;

    let mut dispatches = Vec::new();
    for (message_id, conversation_id, body) in rows {
        let Ok(payload) = serde_json::from_slice::<Value>(&body) else {
            continue;
        };
        let Some(starts_at) = payload.get("starts_at").and_then(Value::as_i64) else {
            continue;
        };
        let title = payload
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("Событие");

        let mut kinds = Vec::new();
        if starts_at > now && starts_at - now <= REMINDER_SOON_MS {
            kinds.push(("soon", format!("{title} начнётся через 15 минут")));
        }
        if starts_at <= now && now - starts_at <= REMINDER_START_GRACE_MS {
            kinds.push(("start", format!("{title} начинается")));
        }

        for (kind, body) in kinds {
            let recipients = claim_recipients(pool, &message_id, kind, now).await?;
            if recipients.is_empty() {
                continue;
            }
            dispatches.push(ReminderDispatch {
                message_id: message_id.clone(),
                conversation_id: conversation_id.clone(),
                title: title.to_string(),
                body,
                recipients,
            });
        }
    }
    Ok(dispatches)
}

/// Получатели: `going`, всё ещё в беседе, активный аккаунт. Вставка в
/// `event_reminders` — атомарная дедупликация: уже отправленным не повторяем.
async fn claim_recipients(
    pool: &SqlitePool,
    message_id: &str,
    kind: &str,
    now: i64,
) -> Result<Vec<(String, bool)>, sqlx::Error> {
    let candidates: Vec<(String, bool)> = sqlx::query_as(
        "SELECT ea.user_id, cm.muted FROM event_attendees ea \
         JOIN conversation_members cm \
           ON cm.conversation_id = (SELECT conversation_id FROM messages WHERE id = ea.message_id) \
          AND cm.user_id = ea.user_id \
         JOIN users u ON u.id = ea.user_id AND u.deleted_at IS NULL AND u.disabled = 0 \
         LEFT JOIN event_reminders er \
           ON er.message_id = ea.message_id AND er.user_id = ea.user_id AND er.kind = ? \
         WHERE ea.message_id = ? AND ea.status = 'going' AND er.message_id IS NULL",
    )
    .bind(kind)
    .bind(message_id)
    .fetch_all(pool)
    .await?;

    let mut recipients = Vec::new();
    for (user_id, muted) in candidates {
        let inserted = sqlx::query(
            "INSERT OR IGNORE INTO event_reminders (message_id, user_id, kind, sent_at) \
             VALUES (?, ?, ?, ?)",
        )
        .bind(message_id)
        .bind(&user_id)
        .bind(kind)
        .bind(now)
        .execute(pool)
        .await?
        .rows_affected();
        if inserted == 1 {
            recipients.push((user_id, muted));
        }
    }
    Ok(recipients)
}

#[derive(Debug)]
pub(crate) struct ReminderDispatch {
    pub(crate) message_id: String,
    pub(crate) conversation_id: String,
    pub(crate) title: String,
    pub(crate) body: String,
    pub(crate) recipients: Vec<(String, bool)>,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
        })
}
