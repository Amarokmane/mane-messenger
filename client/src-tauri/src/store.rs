//! Локальный кэш `%LOCALAPPDATA%\ManeMessenger\cache.db`.
//!
//! Схема — [[SPEC-DATA|Данные]] §5. Модуль не ходит в сеть: только SQL.
//! Запись — write-through после успешных ответов сервера, чтение — из кэша,
//! когда сеть недоступна.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, Row, params, params_from_iter};
use serde::{Deserialize, Serialize};

use crate::auth::AppError;
use crate::model::{
    Attendance, Conversation, ConversationKind, GroupRole, Message, MessageKind, MessageStatus,
    ReplyRef, Role, User, UserPublic,
};

const SCHEMA: &str = r#"
PRAGMA journal_mode = WAL;
PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS conversations (
    id            TEXT PRIMARY KEY NOT NULL,
    kind          TEXT NOT NULL,
    peer_id       TEXT,
    peer_email    TEXT,
    peer_name     TEXT,
    peer_username TEXT,
    title         TEXT,
    role          TEXT NOT NULL DEFAULT 'member',
    members_count INTEGER NOT NULL DEFAULT 0,
    updated_at    INTEGER NOT NULL,
    unread        INTEGER NOT NULL DEFAULT 0,
    muted         INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS messages (
    id              TEXT PRIMARY KEY NOT NULL,
    conversation_id TEXT NOT NULL,
    sender_id       TEXT NOT NULL,
    kind            TEXT NOT NULL,
    body            TEXT NOT NULL,
    client_id       TEXT UNIQUE,
    sent_at         INTEGER NOT NULL,
    delivered_at    INTEGER,
    read_at         INTEGER,
    failed_at       INTEGER,
    fail_reason     TEXT,
    attachment      TEXT,
    attachments     TEXT,
    reply_to_id       TEXT,
    reply_sender_name TEXT,
    reply_excerpt     TEXT,
    reply_deleted     INTEGER,
    forwarded_from_name TEXT,
    forward_batch_id  TEXT,
    sender          TEXT,
    deleted          INTEGER NOT NULL DEFAULT 0,
    payload         TEXT,
    poll            TEXT,
    attendance      TEXT,
    state           TEXT NOT NULL DEFAULT 'synced'
);

CREATE INDEX IF NOT EXISTS idx_messages_conv ON messages (conversation_id, id);

CREATE TABLE IF NOT EXISTS outbox (
    client_id       TEXT PRIMARY KEY NOT NULL,
    conversation_id TEXT NOT NULL,
    body            TEXT NOT NULL,
    kind            TEXT NOT NULL DEFAULT 'text',
    payload         TEXT,
    attachment_ids  TEXT,
    reply_to_id     TEXT,
    forward_ids     TEXT,
    created_at      INTEGER NOT NULL,
    attempts        INTEGER NOT NULL DEFAULT 0,
    last_error      TEXT
);

CREATE TABLE IF NOT EXISTS pending_delivered (
    message_id      TEXT PRIMARY KEY NOT NULL,
    conversation_id TEXT NOT NULL,
    created_at      INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_pending_delivered_created
    ON pending_delivered (created_at);

CREATE TABLE IF NOT EXISTS meta (
    key   TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
);
"#;

/// Максимум попыток отправки до локального `failed` ([[SPEC-CLIENT|Клиент]] §9.2).
pub const MAX_SEND_ATTEMPTS: i64 = 5;

/// Сколько id держать в `pending_delivered`: старые не критичны.
pub const MAX_PENDING_DELIVERED: i64 = 5000;

/// Запись очереди исходящих.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutboxEntry {
    pub client_id: String,
    pub conversation_id: String,
    pub body: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub payload: Option<String>,
    #[serde(default)]
    pub attachment_ids: Vec<String>,
    #[serde(default)]
    pub reply_to_id: Option<String>,
    #[serde(default)]
    pub forward_ids: Vec<String>,
    pub created_at: i64,
    #[serde(default)]
    pub attempts: i64,
    #[serde(default)]
    pub last_error: Option<String>,
}

/// SQLite-кэш. `Connection` под мьютексом: вызовы идут из async-команд,
/// но сами операции короткие и синхронные.
pub struct Cache {
    conn: Mutex<Connection>,
}

impl Cache {
    /// Путь к кэшу по [[SPEC-DATA|Данные]] §5.
    pub fn path() -> PathBuf {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        base.join("ManeMessenger").join("cache.db")
    }

    pub fn open_default() -> Result<Self, AppError> {
        Self::open(&Self::path())
    }

    pub fn open(path: &Path) -> Result<Self, AppError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|err| {
                AppError::storage(format!("Не удалось создать каталог кэша: {err}"))
            })?;
        }

        // Ошибку открытия (занятый файл, нет прав) не считаем порчей и не
        // трогаем базу. Восстановление — только для схемы/миграций.
        let conn = open_connection(path)?;

        let conn = match prepare(&conn) {
            Ok(()) => conn,
            Err(err) => {
                log::error!(
                    "cache migrate failed: {}; recreating database",
                    err.error.message
                );
                drop(conn);
                quarantine(path)?;
                let conn = open_connection(path)?;
                prepare(&conn)?;
                conn
            }
        };

        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Открывает in-memory базу для тестов.
    #[cfg(test)]
    pub fn open_memory() -> Self {
        let conn = Connection::open_in_memory().expect("open memory db");
        conn.execute_batch(SCHEMA).expect("schema");
        migrate(&conn).expect("migrate");
        Self {
            conn: Mutex::new(conn),
        }
    }

    fn lock(&self) -> Result<MutexGuard<'_, Connection>, AppError> {
        self.conn
            .lock()
            .map_err(|_| AppError::storage("Кэш заблокирован после паники"))
    }

    // --- meta ---------------------------------------------------------------

    pub fn meta_get(&self, key: &str) -> Result<Option<String>, AppError> {
        let conn = self.lock()?;
        conn.query_row("SELECT value FROM meta WHERE key = ?1", [key], |row| {
            row.get::<_, String>(0)
        })
        .optional()
        .map_err(sql_error)
    }

    pub fn meta_set(&self, key: &str, value: &str) -> Result<(), AppError> {
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )
        .map_err(sql_error)?;
        Ok(())
    }

    /// Сверка владельца кэша: другой пользователь или сервер → полная очистка
    /// ([[SPEC-DATA|Данные]] §5, шаг 1).
    pub fn ensure_owner(&self, user_id: &str, server_url: &str) -> Result<(), AppError> {
        let same_user = self.meta_get("user_id")?.as_deref() == Some(user_id);
        let same_server = self.meta_get("server_url")?.as_deref() == Some(server_url);

        if !(same_user && same_server) {
            self.wipe()?;
        }

        self.meta_set("user_id", user_id)?;
        self.meta_set("server_url", server_url)
    }

    /// Полная очистка кэша при выходе/смене аккаунта.
    ///
    /// `secure_delete` + `VACUUM` не оставляют старых строк в свободных
    /// страницах файла. WAL сбрасывается до `VACUUM`, иначе данные остаются
    /// в `cache.db-wal`. Каталог блобов принадлежит только кэшу, поэтому
    /// удаляется целиком.
    pub fn wipe(&self) -> Result<(), AppError> {
        {
            let conn = self.lock()?;
            conn.execute_batch(
                "PRAGMA secure_delete = ON;
                 DELETE FROM messages;
                 DELETE FROM conversations;
                 DELETE FROM outbox;
                 DELETE FROM pending_delivered;
                 DELETE FROM meta;
                 PRAGMA wal_checkpoint(TRUNCATE);
                 VACUUM;",
            )
            .map_err(sql_error)?;
        }

        let dir = crate::files::files_dir();
        if dir.exists()
            && let Err(err) = std::fs::remove_dir_all(&dir)
        {
            // Файл мог быть открыт просмотрщиком: это не повод не выходить.
            log::warn!("cache files wipe: {err}");
        }

        Ok(())
    }

    /// Сбрасывает WAL на диск перед завершением процесса.
    pub fn checkpoint(&self) -> Result<(), AppError> {
        let conn = self.lock()?;
        conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
            .map_err(sql_error)
    }

    /// Закрывает соединение, подменяя его пустой in-memory базой. Вызывается
    /// только при выходе, когда других операций уже нет.
    pub fn close(&self) -> Result<(), AppError> {
        let mut guard = self.lock()?;
        let placeholder = Connection::open_in_memory().map_err(sql_error)?;
        let conn = std::mem::replace(&mut *guard, placeholder);
        conn.close()
            .map_err(|(_, err)| AppError::storage(format!("Не удалось закрыть кэш: {err}")))
    }

    pub fn user_id(&self) -> Result<Option<String>, AppError> {
        self.meta_get("user_id")
    }

    /// Курсор догона конкретной беседы: последний известный серверный id.
    pub fn conversation_cursor(&self, conversation_id: &str) -> Result<Option<String>, AppError> {
        self.meta_get(&cursor_key(conversation_id))
    }

    /// Двигает курсор беседы только вперёд.
    pub fn advance_conversation_cursor(
        &self,
        conversation_id: &str,
        cursor: &str,
    ) -> Result<(), AppError> {
        let key = cursor_key(conversation_id);
        let current = self.meta_get(&key)?;

        if current.as_deref().is_none_or(|value| value < cursor) {
            self.meta_set(&key, cursor)?;
        }

        Ok(())
    }

    // --- conversations ------------------------------------------------------

    /// Upsert списка и удаление записей, которых нет в ответе сервера.
    pub fn upsert_conversations(&self, items: &[Conversation]) -> Result<(), AppError> {
        let mut conn = self.lock()?;
        let tx = conn.transaction().map_err(sql_error)?;

        for item in items {
            tx.execute(
                "INSERT INTO conversations
                     (id, kind, peer_id, peer_email, peer_name, peer_username, title, role,
                      members_count, updated_at, unread, muted)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
                 ON CONFLICT(id) DO UPDATE SET
                     kind = excluded.kind,
                     peer_id = excluded.peer_id,
                     peer_email = excluded.peer_email,
                     peer_name = excluded.peer_name,
                     peer_username = excluded.peer_username,
                     title = excluded.title,
                     role = excluded.role,
                     members_count = excluded.members_count,
                     updated_at = excluded.updated_at,
                     unread = excluded.unread,
                     muted = excluded.muted",
                params![
                    item.id,
                    kind_str(item.kind),
                    item.peer.as_ref().map(|peer| peer.id.clone()),
                    item.peer.as_ref().map(|peer| peer.email.clone()),
                    item.peer.as_ref().map(|peer| peer.display_name.clone()),
                    item.peer.as_ref().and_then(|peer| peer.username.clone()),
                    item.title,
                    role_str(item.role),
                    i64::from(item.members_count),
                    item.updated_at,
                    i64::from(item.unread),
                    i64::from(item.muted),
                ],
            )
            .map_err(sql_error)?;
        }

        if items.is_empty() {
            tx.execute("DELETE FROM conversations", [])
                .map_err(sql_error)?;
        } else {
            let placeholders = vec!["?"; items.len()].join(", ");
            let sql = format!("DELETE FROM conversations WHERE id NOT IN ({placeholders})");
            tx.execute(
                &sql,
                params_from_iter(items.iter().map(|item| item.id.as_str())),
            )
            .map_err(sql_error)?;
        }

        tx.commit().map_err(sql_error)
    }

    /// Upsert одной беседы без удаления остальных.
    pub fn upsert_conversation(&self, item: &Conversation) -> Result<(), AppError> {
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO conversations
                 (id, kind, peer_id, peer_email, peer_name, peer_username, title, role,
                  members_count, updated_at, unread, muted)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
             ON CONFLICT(id) DO UPDATE SET
                 kind = excluded.kind,
                 peer_id = excluded.peer_id,
                 peer_email = excluded.peer_email,
                 peer_name = excluded.peer_name,
                 peer_username = excluded.peer_username,
                 title = excluded.title,
                 role = excluded.role,
                 members_count = excluded.members_count,
                 updated_at = excluded.updated_at,
                 unread = excluded.unread,
                 muted = excluded.muted",
            params![
                item.id,
                kind_str(item.kind),
                item.peer.as_ref().map(|peer| peer.id.clone()),
                item.peer.as_ref().map(|peer| peer.email.clone()),
                item.peer.as_ref().map(|peer| peer.display_name.clone()),
                item.peer.as_ref().and_then(|peer| peer.username.clone()),
                item.title,
                role_str(item.role),
                i64::from(item.members_count),
                item.updated_at,
                i64::from(item.unread),
                i64::from(item.muted),
            ],
        )
        .map_err(sql_error)?;
        Ok(())
    }

    pub fn load_conversations(&self) -> Result<Vec<Conversation>, AppError> {
        let conn = self.lock()?;

        let mut statement = conn
            .prepare(
                "SELECT id, kind, peer_id, peer_email, peer_name, peer_username, updated_at, unread,
                        title, role, members_count, muted
                 FROM conversations ORDER BY updated_at DESC",
            )
            .map_err(sql_error)?;

        let rows = statement
            .query_map([], conversation_from_row)
            .map_err(sql_error)?;

        let mut items = Vec::new();
        for row in rows {
            items.push(row.map_err(sql_error)?);
        }
        drop(statement);

        for item in &mut items {
            item.last_message = load_last_message(&conn, &item.id)?;
        }

        Ok(items)
    }

    pub fn conversation_count(&self) -> Result<usize, AppError> {
        let conn = self.lock()?;
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM conversations", [], |row| row.get(0))
            .map_err(sql_error)?;
        Ok(count.max(0) as usize)
    }

    pub fn conversation_peer(&self, conversation_id: &str) -> Result<Option<String>, AppError> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT peer_id FROM conversations WHERE id = ?1",
            [conversation_id],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()
        .map_err(sql_error)
        .map(Option::flatten)
    }

    // --- messages -----------------------------------------------------------

    pub fn upsert_message(&self, message: &Message) -> Result<(), AppError> {
        let conn = self.lock()?;
        upsert_message(&conn, message)
    }

    pub fn upsert_messages(&self, messages: &[Message]) -> Result<(), AppError> {
        let mut conn = self.lock()?;
        let tx = conn.transaction().map_err(sql_error)?;
        for message in messages {
            upsert_message(&tx, message)?;
        }
        tx.commit().map_err(sql_error)
    }

    /// M27: обновить только участие в событии (HTTP-ответ или WS `message.event`).
    pub fn set_attendance(
        &self,
        message_id: &str,
        attendance: &Attendance,
    ) -> Result<(), AppError> {
        let conn = self.lock()?;
        conn.execute(
            "UPDATE messages SET attendance = ?1 WHERE id = ?2",
            params![serde_json::to_string(attendance).ok(), message_id],
        )
        .map_err(sql_error)?;
        Ok(())
    }

    /// Последний известный серверный id: `hello.last_seen_id`.
    pub fn max_message_id(&self) -> Result<Option<String>, AppError> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT MAX(id) FROM messages WHERE state = 'synced'",
            [],
            |row| row.get::<_, Option<String>>(0),
        )
        .map_err(sql_error)
    }

    /// Страница из кэша. `after` — по возрастанию id, иначе по убыванию.
    pub fn load_messages(
        &self,
        conversation_id: &str,
        before: Option<&str>,
        after: Option<&str>,
        limit: u32,
    ) -> Result<(Vec<Message>, bool), AppError> {
        if before.is_some() && after.is_some() {
            return Err(AppError::new(
                "invalid_cursor",
                "before и after взаимоисключающи",
            ));
        }

        let conn = self.lock()?;
        let limit = i64::from(limit.max(1));

        let (sql, cursor) = if after.is_some() {
            (
                "SELECT id, conversation_id, sender_id, kind, body, client_id, sent_at,
                        delivered_at, read_at, failed_at, fail_reason, state, attachment, attachments,
                        reply_to_id, reply_sender_name, reply_excerpt, reply_deleted,
                        forwarded_from_name, forward_batch_id, deleted, sender, payload, poll,
                        attendance
                 FROM messages WHERE conversation_id = ?1 AND id > ?2
                 ORDER BY id ASC LIMIT ?3",
                after.unwrap_or_default().to_string(),
            )
        } else {
            (
                "SELECT id, conversation_id, sender_id, kind, body, client_id, sent_at,
                        delivered_at, read_at, failed_at, fail_reason, state, attachment, attachments,
                        reply_to_id, reply_sender_name, reply_excerpt, reply_deleted,
                        forwarded_from_name, forward_batch_id, deleted, sender, payload, poll,
                        attendance
                 FROM messages WHERE conversation_id = ?1 AND (?2 IS NULL OR id < ?2)
                 ORDER BY id DESC LIMIT ?3",
                before.unwrap_or_default().to_string(),
            )
        };

        let cursor = if before.is_none() && after.is_none() {
            None
        } else {
            Some(cursor)
        };

        let mut statement = conn.prepare(sql).map_err(sql_error)?;
        let rows = statement
            .query_map(params![conversation_id, cursor, limit], message_from_row)
            .map_err(sql_error)?;

        let mut items = Vec::new();
        for row in rows {
            items.push(row.map_err(sql_error)?);
        }
        drop(statement);

        let has_more = if items.is_empty() {
            false
        } else if after.is_some() {
            let last = items
                .last()
                .map(|item| item.id.as_str())
                .unwrap_or_default();
            exists(&conn, conversation_id, "id > ?2", last)?
        } else {
            // Список по убыванию: самая старая строка — последняя.
            let last = items
                .last()
                .map(|item| item.id.as_str())
                .unwrap_or_default();
            exists(&conn, conversation_id, "id < ?2", last)?
        };

        Ok((items, has_more))
    }

    pub fn message_count(&self) -> Result<usize, AppError> {
        let conn = self.lock()?;
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM messages", [], |row| row.get(0))
            .map_err(sql_error)?;
        Ok(count.max(0) as usize)
    }

    /// `message.delivered`: отметить доставку.
    pub fn mark_delivered(
        &self,
        conversation_id: &str,
        ids: &[String],
        at: i64,
    ) -> Result<(), AppError> {
        let mut conn = self.lock()?;
        let tx = conn.transaction().map_err(sql_error)?;
        for id in ids {
            tx.execute(
                "UPDATE messages SET delivered_at = COALESCE(delivered_at, ?3)
                 WHERE conversation_id = ?1 AND id = ?2",
                params![conversation_id, id, at],
            )
            .map_err(sql_error)?;
        }
        tx.commit().map_err(sql_error)
    }

    /// `message.read`: отметить прочитанным всё до `up_to` включительно.
    pub fn mark_read(
        &self,
        conversation_id: &str,
        up_to: &str,
        at: i64,
        me: Option<&str>,
    ) -> Result<(), AppError> {
        let conn = self.lock()?;

        let changed = match me {
            Some(me) => conn.execute(
                "UPDATE messages SET read_at = COALESCE(read_at, ?3)
                 WHERE conversation_id = ?1 AND id <= ?2 AND sender_id <> ?4 AND read_at IS NULL",
                params![conversation_id, up_to, at, me],
            ),
            None => conn.execute(
                "UPDATE messages SET read_at = COALESCE(read_at, ?3)
                 WHERE conversation_id = ?1 AND id <= ?2 AND read_at IS NULL",
                params![conversation_id, up_to, at],
            ),
        }
        .map_err(sql_error)?;

        if changed > 0 {
            conn.execute(
                "UPDATE conversations SET unread = 0 WHERE id = ?1",
                [conversation_id],
            )
            .map_err(sql_error)?;
        }

        Ok(())
    }

    /// `message.failed`: сообщение не доставлено по причине сервера.
    pub fn mark_failed(
        &self,
        conversation_id: &str,
        id: &str,
        reason: &str,
        at: i64,
    ) -> Result<(), AppError> {
        let conn = self.lock()?;
        conn.execute(
            "UPDATE messages SET failed_at = COALESCE(failed_at, ?3), fail_reason = ?4
             WHERE conversation_id = ?1 AND id = ?2",
            params![conversation_id, id, at, reason],
        )
        .map_err(sql_error)?;
        Ok(())
    }

    // --- outbox -------------------------------------------------------------

    /// Кладёт исходящее в кэш и очередь. `client_id` не меняется при повторах.
    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_outgoing(
        &self,
        conversation_id: &str,
        client_id: &str,
        sender_id: &str,
        body: &str,
        attachment_ids: &[String],
        reply_to_id: Option<&str>,
        forward_ids: &[String],
        kind: &str,
        payload: Option<&str>,
        now: i64,
    ) -> Result<(), AppError> {
        let mut conn = self.lock()?;
        let tx = conn.transaction().map_err(sql_error)?;

        tx.execute(
            "INSERT INTO messages (id, conversation_id, sender_id, kind, body, client_id, sent_at, state, payload)
             VALUES (?1, ?2, ?3, ?4, ?5, ?1, ?6, 'sending', ?7)
             ON CONFLICT(client_id) DO NOTHING",
            params![client_id, conversation_id, sender_id, kind, body, now, payload],
        )
        .map_err(sql_error)?;

        let attachment_ids = serde_json::to_string(attachment_ids).unwrap_or_else(|_| "[]".into());
        let forward_ids = serde_json::to_string(forward_ids).unwrap_or_else(|_| "[]".into());
        tx.execute(
            "INSERT INTO outbox (client_id, conversation_id, body, kind, payload, attachment_ids,
                                 reply_to_id, forward_ids, created_at, attempts, last_error)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0, NULL)
             ON CONFLICT(client_id) DO NOTHING",
            params![
                client_id,
                conversation_id,
                body,
                kind,
                payload,
                attachment_ids,
                reply_to_id,
                forward_ids,
                now
            ],
        )
        .map_err(sql_error)?;

        tx.commit().map_err(sql_error)
    }

    /// Успешная отправка: убрать из очереди, заменить локальную строку серверными.
    pub fn complete_outgoing(&self, client_id: &str, messages: &[Message]) -> Result<(), AppError> {
        let mut conn = self.lock()?;
        let tx = conn.transaction().map_err(sql_error)?;

        tx.execute("DELETE FROM outbox WHERE client_id = ?1", [client_id])
            .map_err(sql_error)?;
        tx.execute("DELETE FROM messages WHERE client_id = ?1", [client_id])
            .map_err(sql_error)?;
        for message in messages {
            upsert_message(&tx, message)?;
        }

        tx.commit().map_err(sql_error)
    }

    pub fn outbox_entries(&self) -> Result<Vec<OutboxEntry>, AppError> {
        let conn = self.lock()?;
        let mut statement = conn
            .prepare(
                "SELECT client_id, conversation_id, body, created_at, attempts, last_error,
                        attachment_ids, reply_to_id, forward_ids, kind, payload
                 FROM outbox ORDER BY created_at ASC",
            )
            .map_err(sql_error)?;

        let rows = statement
            .query_map([], |row| {
                let raw_attachment_ids: Option<String> = row.get(6)?;
                let raw_forward_ids: Option<String> = row.get(8)?;
                Ok(OutboxEntry {
                    client_id: row.get(0)?,
                    conversation_id: row.get(1)?,
                    body: row.get(2)?,
                    created_at: row.get(3)?,
                    attempts: row.get(4)?,
                    last_error: row.get(5)?,
                    kind: row
                        .get::<_, Option<String>>(9)?
                        .unwrap_or_else(|| "text".into()),
                    payload: row.get(10)?,
                    attachment_ids: raw_attachment_ids
                        .and_then(|raw| serde_json::from_str(&raw).ok())
                        .unwrap_or_default(),
                    reply_to_id: row.get(7)?,
                    forward_ids: raw_forward_ids
                        .and_then(|raw| serde_json::from_str(&raw).ok())
                        .unwrap_or_default(),
                })
            })
            .map_err(sql_error)?;

        let mut items = Vec::new();
        for row in rows {
            items.push(row.map_err(sql_error)?);
        }
        Ok(items)
    }

    /// Считает неудачную попытку и возвращает новое число попыток.
    pub fn outbox_attempt_failed(&self, client_id: &str, error: &str) -> Result<i64, AppError> {
        let conn = self.lock()?;
        conn.execute(
            "UPDATE outbox SET attempts = attempts + 1, last_error = ?2 WHERE client_id = ?1",
            params![client_id, error],
        )
        .map_err(sql_error)?;

        conn.query_row(
            "SELECT attempts FROM outbox WHERE client_id = ?1",
            [client_id],
            |row| row.get(0),
        )
        .map_err(sql_error)
    }

    /// Исчерпал попытки: локально `failed`, но запись в outbox остаётся,
    /// чтобы повтор после восстановления связи всё ещё был возможен.
    pub fn outbox_mark_failed(&self, client_id: &str) -> Result<(), AppError> {
        let conn = self.lock()?;
        conn.execute(
            "UPDATE messages SET state = 'failed' WHERE client_id = ?1",
            [client_id],
        )
        .map_err(sql_error)?;
        Ok(())
    }

    /// Убрать из очереди без записи в историю (ошибка запроса, не сети).
    pub fn outbox_drop(&self, client_id: &str) -> Result<(), AppError> {
        let conn = self.lock()?;
        conn.execute("DELETE FROM outbox WHERE client_id = ?1", [client_id])
            .map_err(sql_error)?;
        conn.execute(
            "DELETE FROM messages WHERE client_id = ?1 AND state = 'sending'",
            [client_id],
        )
        .map_err(sql_error)?;
        Ok(())
    }

    // --- pending delivered --------------------------------------------------

    /// Кладёт id в очередь `delivered`, переживающую перезапуск.
    ///
    /// Повторный id не меняет `created_at`: порядок отправки стабилен.
    /// Больше [`MAX_PENDING_DELIVERED`] записей не держим — старые удаляем.
    pub fn queue_delivered(
        &self,
        message_id: &str,
        conversation_id: &str,
        created_at: i64,
    ) -> Result<(), AppError> {
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO pending_delivered (message_id, conversation_id, created_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(message_id) DO NOTHING",
            params![message_id, conversation_id, created_at],
        )
        .map_err(sql_error)?;

        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM pending_delivered", [], |row| {
                row.get(0)
            })
            .map_err(sql_error)?;

        if count > MAX_PENDING_DELIVERED {
            conn.execute(
                "DELETE FROM pending_delivered WHERE message_id IN (
                     SELECT message_id FROM pending_delivered
                     ORDER BY created_at ASC, message_id ASC
                     LIMIT ?1)",
                [count - MAX_PENDING_DELIVERED],
            )
            .map_err(sql_error)?;
        }

        Ok(())
    }

    /// Первые `limit` неподтверждённых id в порядке постановки.
    pub fn pending_delivered(&self, limit: usize) -> Result<Vec<String>, AppError> {
        let conn = self.lock()?;
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let mut statement = conn
            .prepare(
                "SELECT message_id FROM pending_delivered
                 ORDER BY created_at ASC, message_id ASC LIMIT ?1",
            )
            .map_err(sql_error)?;
        let rows = statement
            .query_map([limit], |row| row.get::<_, String>(0))
            .map_err(sql_error)?;

        let mut ids = Vec::new();
        for row in rows {
            ids.push(row.map_err(sql_error)?);
        }
        Ok(ids)
    }

    /// Сколько id ждёт подтверждения (только для тестов).
    #[cfg(test)]
    pub fn pending_delivered_count(&self) -> Result<i64, AppError> {
        let conn = self.lock()?;
        conn.query_row("SELECT COUNT(*) FROM pending_delivered", [], |row| {
            row.get(0)
        })
        .map_err(sql_error)
    }

    /// Удаляет id после успешной отправки кадра `delivered`.
    pub fn clear_delivered(&self, ids: &[String]) -> Result<(), AppError> {
        if ids.is_empty() {
            return Ok(());
        }

        let conn = self.lock()?;
        let placeholders = vec!["?"; ids.len()].join(", ");
        let sql = format!("DELETE FROM pending_delivered WHERE message_id IN ({placeholders})");
        conn.execute(&sql, params_from_iter(ids.iter().map(String::as_str)))
            .map_err(sql_error)?;
        Ok(())
    }
}

/// Текущее время в миллисекундах.
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or_default()
}

fn sql_error(err: rusqlite::Error) -> AppError {
    AppError::storage(format!("Ошибка кэша: {err}"))
}

fn kind_str(kind: ConversationKind) -> &'static str {
    match kind {
        ConversationKind::Direct => "direct",
        ConversationKind::Group => "group",
    }
}

fn parse_kind(value: &str) -> ConversationKind {
    match value {
        "group" => ConversationKind::Group,
        _ => ConversationKind::Direct,
    }
}

fn role_str(role: GroupRole) -> &'static str {
    match role {
        GroupRole::Owner => "owner",
        GroupRole::Admin => "admin",
        GroupRole::Member => "member",
    }
}

fn parse_group_role(value: &str) -> GroupRole {
    match value {
        "owner" => GroupRole::Owner,
        "admin" => GroupRole::Admin,
        _ => GroupRole::Member,
    }
}

/// Текущая версия схемы кэша. Инкрементируется при новых миграциях.
const SCHEMA_VERSION: i64 = 4;

fn open_connection(path: &Path) -> Result<Connection, AppError> {
    Connection::open(path)
        .map_err(|err| AppError::storage(format!("Не удалось открыть кэш: {err}")))
}

fn prepare(conn: &Connection) -> Result<(), AppError> {
    conn.busy_timeout(std::time::Duration::from_secs(5))
        .map_err(|err| AppError::storage(err.to_string()))?;
    conn.execute_batch(SCHEMA)
        .map_err(|err| AppError::storage(format!("Не удалось создать схему кэша: {err}")))?;
    migrate(conn)
}

/// Миграции в транзакции с контролем версии. Старые базы получают новые
/// колонки; ошибка не глотается — вызывающий отложит базу и создаст новую.
fn migrate(conn: &Connection) -> Result<(), AppError> {
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(sql_error)?;

    if version > SCHEMA_VERSION {
        return Err(AppError::storage(format!(
            "Версия кэша {version} новее поддерживаемой {SCHEMA_VERSION}"
        )));
    }
    if version == SCHEMA_VERSION {
        return Ok(());
    }

    let tx = conn.unchecked_transaction().map_err(sql_error)?;

    // Идемпотентно: колонка добавляется, только если её ещё нет.
    add_column(&tx, "messages", "attachment", "attachment TEXT")?;
    add_column(&tx, "messages", "attachments", "attachments TEXT")?;
    add_column(&tx, "messages", "reply_to_id", "reply_to_id TEXT")?;
    add_column(
        &tx,
        "messages",
        "reply_sender_name",
        "reply_sender_name TEXT",
    )?;
    add_column(&tx, "messages", "reply_excerpt", "reply_excerpt TEXT")?;
    add_column(&tx, "messages", "reply_deleted", "reply_deleted INTEGER")?;
    add_column(
        &tx,
        "messages",
        "forwarded_from_name",
        "forwarded_from_name TEXT",
    )?;
    add_column(&tx, "messages", "forward_batch_id", "forward_batch_id TEXT")?;
    add_column(
        &tx,
        "messages",
        "deleted",
        "deleted INTEGER NOT NULL DEFAULT 0",
    )?;
    add_column(&tx, "outbox", "attachment_ids", "attachment_ids TEXT")?;
    add_column(&tx, "outbox", "reply_to_id", "reply_to_id TEXT")?;
    add_column(&tx, "outbox", "forward_ids", "forward_ids TEXT")?;
    add_column(&tx, "conversations", "peer_username", "peer_username TEXT")?;
    add_column(&tx, "conversations", "title", "title TEXT")?;
    add_column(
        &tx,
        "conversations",
        "role",
        "role TEXT NOT NULL DEFAULT 'member'",
    )?;
    add_column(
        &tx,
        "conversations",
        "members_count",
        "members_count INTEGER NOT NULL DEFAULT 0",
    )?;
    add_column(&tx, "messages", "sender", "sender TEXT")?;
    // v3: объекты M9 в кэше и очереди отправки.
    add_column(&tx, "messages", "payload", "payload TEXT")?;
    add_column(&tx, "messages", "poll", "poll TEXT")?;
    // M27: участие в событиях переживает перезапуск и офлайн-страницы.
    add_column(&tx, "messages", "attendance", "attendance TEXT")?;
    add_column(&tx, "outbox", "kind", "kind TEXT NOT NULL DEFAULT 'text'")?;
    add_column(&tx, "outbox", "payload", "payload TEXT")?;
    // v4: M17 — mute беседы в кэше.
    add_column(
        &tx,
        "conversations",
        "muted",
        "muted INTEGER NOT NULL DEFAULT 0",
    )?;

    tx.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION};"))
        .map_err(sql_error)?;
    tx.commit().map_err(sql_error)
}

fn add_column(
    conn: &Connection,
    table: &str,
    column: &str,
    definition: &str,
) -> Result<(), AppError> {
    let mut statement = conn
        .prepare(&format!("PRAGMA table_info({table})"))
        .map_err(sql_error)?;
    let exists = statement
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(sql_error)?
        .filter_map(Result::ok)
        .any(|name| name == column);
    drop(statement);

    if !exists {
        conn.execute(&format!("ALTER TABLE {table} ADD COLUMN {definition}"), [])
            .map_err(sql_error)?;
    }

    Ok(())
}

/// Откладывает неподходящую базу рядом и убирает её WAL/SHM.
fn quarantine(path: &Path) -> Result<(), AppError> {
    if !path.exists() {
        return Ok(());
    }

    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_secs())
        .unwrap_or(0);
    let mut target = path.to_path_buf();
    target.set_file_name(format!("cache.db.corrupt-{stamp}"));

    std::fs::rename(path, &target)
        .map_err(|err| AppError::storage(format!("Не удалось отложить кэш: {err}")))?;

    for suffix in ["-wal", "-shm"] {
        let mut side = path.as_os_str().to_os_string();
        side.push(suffix);
        let _ = std::fs::remove_file(PathBuf::from(side));
    }

    log::warn!("cache database moved to {}", target.display());
    Ok(())
}

fn cursor_key(conversation_id: &str) -> String {
    format!("cursor:{conversation_id}")
}

fn conversation_from_row(row: &Row<'_>) -> rusqlite::Result<Conversation> {
    let peer_id: Option<String> = row.get(2)?;
    let peer_email: Option<String> = row.get(3)?;
    let peer_name: Option<String> = row.get(4)?;
    let peer_username: Option<String> = row.get(5)?;
    let kind = parse_kind(&row.get::<_, String>(1)?);

    let peer = if kind == ConversationKind::Group {
        None
    } else {
        Some(User {
            id: peer_id.unwrap_or_default(),
            email: peer_email.unwrap_or_default(),
            display_name: peer_name.unwrap_or_default(),
            username: peer_username,
            role: Role::User,
            disabled: false,
            deleted_at: None,
            created_at: 0,
            last_seen: None,
            avatar_url: None,
        })
    };

    let members_count = row.get::<_, i64>(10)?.clamp(0, i64::from(u32::MAX)) as u32;
    Ok(Conversation {
        id: row.get(0)?,
        kind,
        peer,
        title: row.get(8)?,
        avatar_url: None,
        role: parse_group_role(&row.get::<_, Option<String>>(9)?.unwrap_or_default()),
        members_count,
        last_message: None,
        pinned_message_id: None,
        pinned_message: None,
        unread: row.get::<_, i64>(7)?.clamp(0, i64::from(u32::MAX)) as u32,
        muted: row.get::<_, i64>(11)? != 0,
        saved: kind == ConversationKind::Direct && members_count == 1,
        updated_at: row.get(6)?,
    })
}

const MESSAGE_COLUMNS: &str = "id, conversation_id, sender_id, kind, body, client_id, sent_at,
     delivered_at, read_at, failed_at, fail_reason, state, attachment, attachments,
     reply_to_id, reply_sender_name, reply_excerpt, reply_deleted, forwarded_from_name,
     forward_batch_id, deleted, sender, payload, poll, attendance";

fn message_from_row(row: &Row<'_>) -> rusqlite::Result<Message> {
    let delivered_at: Option<i64> = row.get(7)?;
    let read_at: Option<i64> = row.get(8)?;
    let failed_at: Option<i64> = row.get(9)?;
    let state: String = row.get(11)?;

    let status = match state.as_str() {
        "sending" => MessageStatus::Sending,
        "failed" => MessageStatus::Failed,
        _ => Message::status_from_times(delivered_at, read_at, failed_at),
    };

    let attachment = row
        .get::<_, Option<String>>(12)?
        .and_then(|raw| serde_json::from_str::<crate::model::Attachment>(&raw).ok());

    let mut attachments: Vec<crate::model::Attachment> = row
        .get::<_, Option<String>>(13)?
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default();
    if attachments.is_empty()
        && let Some(item) = attachment.clone()
    {
        attachments.push(item);
    }

    let reply_to_id: Option<String> = row.get(14)?;
    let reply_to = match reply_to_id {
        Some(id) => Some(ReplyRef {
            id,
            // Автор ответа в кэше не хранится: UI показывает имя и выдержку.
            sender_id: String::new(),
            sender_name: row.get::<_, Option<String>>(15)?.unwrap_or_default(),
            kind: MessageKind::Text,
            excerpt: row.get::<_, Option<String>>(16)?.unwrap_or_default(),
            has_attachment: false,
            deleted: row.get::<_, Option<i64>>(17)?.unwrap_or(0) != 0,
        }),
        None => None,
    };

    let forwarded_from = row
        .get::<_, Option<String>>(18)?
        .map(|display_name| UserPublic {
            id: String::new(),
            username: None,
            display_name,
            avatar_url: None,
            online: false,
            last_seen: None,
        });

    Ok(Message {
        id: row.get(0)?,
        conversation_id: row.get(1)?,
        sender_id: row.get(2)?,
        kind: MessageKind::parse(&row.get::<_, String>(3)?),
        body: row.get(4)?,
        client_id: row.get::<_, Option<String>>(5)?.unwrap_or_default(),
        status,
        sent_at: row.get(6)?,
        edited_at: None,
        delivered_at,
        read_at,
        failed_at,
        fail_reason: row.get(10)?,
        attachment,
        attachments,
        reply_to,
        forwarded_from,
        forward_batch_id: row.get(19)?,
        can_forward: true,
        sender: row
            .get::<_, Option<String>>(21)?
            .and_then(|raw| serde_json::from_str(&raw).ok()),
        deleted: row.get::<_, Option<i64>>(20)?.unwrap_or(0) != 0,
        payload: row
            .get::<_, Option<String>>(22)?
            .and_then(|raw| serde_json::from_str(&raw).ok()),
        poll: row
            .get::<_, Option<String>>(23)?
            .and_then(|raw| serde_json::from_str(&raw).ok()),
        attendance: row
            .get::<_, Option<String>>(24)?
            .and_then(|raw| serde_json::from_str(&raw).ok()),
        mentions: Vec::new(),
    })
}

fn upsert_message(conn: &Connection, message: &Message) -> Result<(), AppError> {
    if !message.client_id.is_empty() {
        conn.execute(
            "DELETE FROM messages WHERE client_id = ?1 AND id <> ?2",
            params![message.client_id, message.id],
        )
        .map_err(sql_error)?;
    }

    conn.execute(
        "INSERT INTO messages (id, conversation_id, sender_id, kind, body, client_id, sent_at,
                               delivered_at, read_at, failed_at, fail_reason, state, attachment, attachments,
                               reply_to_id, reply_sender_name, reply_excerpt, reply_deleted,
                               forwarded_from_name, forward_batch_id, deleted, sender, payload, poll,
                        attendance)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 'synced', ?12, ?13,
                 ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24)
         ON CONFLICT(id) DO UPDATE SET
             conversation_id = excluded.conversation_id,
             sender_id = excluded.sender_id,
             kind = excluded.kind,
             body = excluded.body,
             client_id = excluded.client_id,
             sent_at = excluded.sent_at,
             delivered_at = excluded.delivered_at,
             read_at = excluded.read_at,
             failed_at = excluded.failed_at,
             fail_reason = excluded.fail_reason,
             attachment = excluded.attachment,
             attachments = excluded.attachments,
             reply_to_id = excluded.reply_to_id,
             reply_sender_name = excluded.reply_sender_name,
             reply_excerpt = excluded.reply_excerpt,
             reply_deleted = excluded.reply_deleted,
             forwarded_from_name = excluded.forwarded_from_name,
             forward_batch_id = excluded.forward_batch_id,
             deleted = excluded.deleted,
             sender = excluded.sender,
             payload = excluded.payload,
             poll = excluded.poll,
             attendance = excluded.attendance,
             state = 'synced'",
        params![
            message.id,
            message.conversation_id,
            message.sender_id,
            message.kind.as_str(),
            message.body,
            if message.client_id.is_empty() {
                None
            } else {
                Some(message.client_id.clone())
            },
            message.sent_at,
            message.delivered_at,
            message.read_at,
            message.failed_at,
            message.fail_reason,
            message
                .attachment
                .as_ref()
                .and_then(|item| serde_json::to_string(item).ok()),
            if message.attachments.is_empty() {
                None
            } else {
                serde_json::to_string(&message.attachments).ok()
            },
            message.reply_to.as_ref().map(|reply| reply.id.clone()),
            message.reply_to.as_ref().map(|reply| reply.sender_name.clone()),
            message.reply_to.as_ref().map(|reply| reply.excerpt.clone()),
            message
                .reply_to
                .as_ref()
                .map(|reply| if reply.deleted { 1i64 } else { 0 }),
            message
                .forwarded_from
                .as_ref()
                .map(|user| user.display_name.clone()),
            message.forward_batch_id.clone(),
            if message.deleted { 1i64 } else { 0 },
            message
                .sender
                .as_ref()
                .and_then(|sender| serde_json::to_string(sender).ok()),
            message
                .payload
                .as_ref()
                .and_then(|payload| serde_json::to_string(payload).ok()),
            message
                .poll
                .as_ref()
                .and_then(|poll| serde_json::to_string(poll).ok()),
            message
                .attendance
                .as_ref()
                .and_then(|attendance| serde_json::to_string(attendance).ok()),
        ],
    )
    .map_err(sql_error)?;

    Ok(())
}

fn load_last_message(
    conn: &Connection,
    conversation_id: &str,
) -> Result<Option<Message>, AppError> {
    let sql = format!(
        "SELECT {MESSAGE_COLUMNS} FROM messages WHERE conversation_id = ?1
         ORDER BY id DESC LIMIT 1"
    );
    conn.query_row(&sql, [conversation_id], message_from_row)
        .optional()
        .map_err(sql_error)
}

fn exists(
    conn: &Connection,
    conversation_id: &str,
    predicate: &str,
    id: &str,
) -> Result<bool, AppError> {
    let sql =
        format!("SELECT EXISTS(SELECT 1 FROM messages WHERE conversation_id = ?1 AND {predicate})");
    conn.query_row(&sql, params![conversation_id, id], |row| row.get(0))
        .map_err(sql_error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::MessageStatus;

    fn conversation(id: &str, peer: &str) -> Conversation {
        Conversation {
            id: id.to_string(),
            kind: ConversationKind::Direct,
            peer: Some(User {
                id: peer.to_string(),
                email: format!("{peer}@example.com"),
                display_name: peer.to_string(),
                ..Default::default()
            }),
            title: None,
            avatar_url: None,
            role: GroupRole::Member,
            members_count: 2,
            last_message: None,
            pinned_message_id: None,
            pinned_message: None,
            unread: 0,
            muted: false,
            saved: false,
            updated_at: 1,
        }
    }

    fn message(id: &str, conversation_id: &str, sender: &str, client_id: &str) -> Message {
        Message {
            id: id.to_string(),
            conversation_id: conversation_id.to_string(),
            sender_id: sender.to_string(),
            kind: MessageKind::Text,
            body: "hi".to_string(),
            client_id: client_id.to_string(),
            status: MessageStatus::Sent,
            sent_at: 1,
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
            payload: None,
            poll: None,
            attendance: None,
            mentions: Vec::new(),
        }
    }

    #[test]
    fn outbox_roundtrip_and_attempts() {
        let cache = Cache::open_memory();
        cache
            .enqueue_outgoing(
                "c1",
                "k1",
                "me",
                "hello",
                &["01A".into()],
                Some("01R"),
                &["01F".into()],
                "text",
                None,
                10,
            )
            .expect("enqueue");

        let entries = cache.outbox_entries().expect("list");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].client_id, "k1");
        assert_eq!(entries[0].attempts, 0);
        assert_eq!(entries[0].reply_to_id.as_deref(), Some("01R"));
        assert_eq!(entries[0].forward_ids, vec!["01F".to_string()]);

        assert_eq!(
            cache
                .outbox_attempt_failed("k1", "local.network")
                .expect("fail"),
            1
        );
        assert_eq!(
            cache
                .outbox_attempt_failed("k1", "local.network")
                .expect("fail"),
            2
        );

        // Локальная строка видна как sending.
        let (items, _) = cache.load_messages("c1", None, None, 50).expect("page");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].status, MessageStatus::Sending);

        cache.outbox_mark_failed("k1").expect("mark failed");
        // Запись остаётся в очереди: повтор после восстановления связи возможен.
        assert_eq!(cache.outbox_entries().expect("list").len(), 1);
        let (items, _) = cache.load_messages("c1", None, None, 50).expect("page");
        assert_eq!(items[0].status, MessageStatus::Failed);
    }

    #[test]
    fn complete_outgoing_replaces_placeholder() {
        let cache = Cache::open_memory();
        cache
            .enqueue_outgoing("c1", "k1", "me", "hi", &[], None, &[], "text", None, 10)
            .expect("enqueue");

        let mut server = message("srv1", "c1", "me", "k1");
        server.status = MessageStatus::Sent;
        cache.complete_outgoing("k1", &[server]).expect("complete");

        assert!(cache.outbox_entries().expect("list").is_empty());
        let (items, _) = cache.load_messages("c1", None, None, 50).expect("page");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, "srv1");
        assert_eq!(items[0].status, MessageStatus::Sent);
    }

    #[test]
    fn conversation_upsert_prunes_missing() {
        let cache = Cache::open_memory();
        cache
            .upsert_conversations(&[conversation("c1", "p1"), conversation("c2", "p2")])
            .expect("upsert");
        cache
            .upsert_conversations(&[conversation("c2", "p2")])
            .expect("upsert");
        let items = cache.load_conversations().expect("load");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, "c2");
    }

    #[test]
    fn page_has_more_and_cursor_order() {
        let cache = Cache::open_memory();
        for id in ["a1", "a2", "a3"] {
            cache
                .upsert_message(&message(id, "c1", "p1", ""))
                .expect("insert");
        }

        let (page, more) = cache.load_messages("c1", None, None, 2).expect("page");
        assert_eq!(page.len(), 2);
        assert_eq!(page[0].id, "a3");
        assert!(more);

        let (page, more) = cache
            .load_messages("c1", Some("a3"), None, 10)
            .expect("page");
        assert_eq!(page.len(), 2);
        assert!(!more);

        let (page, more) = cache
            .load_messages("c1", None, Some("a1"), 10)
            .expect("page");
        assert_eq!(page.len(), 2);
        assert_eq!(page[0].id, "a2");
        assert!(!more);
    }

    #[test]
    fn max_message_id_ignores_local_outbox() {
        let cache = Cache::open_memory();
        cache
            .upsert_message(&message("a1", "c1", "p1", ""))
            .expect("insert");
        cache
            .enqueue_outgoing("c1", "k9", "me", "x", &[], None, &[], "text", None, 1)
            .expect("enqueue");
        assert_eq!(cache.max_message_id().expect("max"), Some("a1".to_string()));
    }

    fn temp_db_path() -> PathBuf {
        std::env::temp_dir().join(format!(
            "mm-cache-test-{}-{}.db",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ))
    }

    fn cleanup_db(path: &Path) {
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_file(path.with_extension("db-wal"));
        let _ = std::fs::remove_file(path.with_extension("db-shm"));
    }

    #[test]
    fn peer_username_survives_reopen() {
        let path = temp_db_path();
        {
            let cache = Cache::open(&path).expect("open");
            let mut named = conversation("c1", "p1");
            named.peer.as_mut().expect("peer").username = Some("nick".to_string());
            cache
                .upsert_conversations(&[named, conversation("c2", "p2")])
                .expect("save");
        }

        // «Перезапуск»: ник должен читаться из кэша для офлайна.
        let cache = Cache::open(&path).expect("reopen");
        let items = cache.load_conversations().expect("load");
        let named = items.iter().find(|c| c.id == "c1").expect("c1");
        assert_eq!(
            named.peer.as_ref().expect("peer").username.as_deref(),
            Some("nick")
        );
        let anon = items.iter().find(|c| c.id == "c2").expect("c2");
        assert_eq!(anon.peer.as_ref().expect("peer").username, None);

        drop(cache);
        cleanup_db(&path);
    }

    #[test]
    fn old_conversations_table_gets_username_column() {
        let path = temp_db_path();
        {
            // Схема до появления peer_username.
            let conn = Connection::open(&path).expect("raw open");
            conn.execute_batch(
                "CREATE TABLE conversations (
                     id         TEXT PRIMARY KEY NOT NULL,
                     kind       TEXT NOT NULL,
                     peer_id    TEXT,
                     peer_email TEXT,
                     peer_name  TEXT,
                     updated_at INTEGER NOT NULL,
                     unread     INTEGER NOT NULL DEFAULT 0
                 );",
            )
            .expect("old schema");
        }

        let cache = Cache::open(&path).expect("migrated open");
        let mut named = conversation("c1", "p1");
        named.peer.as_mut().expect("peer").username = Some("nick".to_string());
        cache.upsert_conversation(&named).expect("save");
        assert_eq!(
            cache.load_conversations().expect("load")[0]
                .peer
                .as_ref()
                .expect("peer")
                .username
                .as_deref(),
            Some("nick")
        );

        // Повторное открытие не должно падать на уже добавленной колонке.
        drop(cache);
        let cache = Cache::open(&path).expect("reopen");
        drop(cache);
        cleanup_db(&path);
    }

    #[test]
    fn message_reply_and_forward_survive_cache() {
        let cache = Cache::open_memory();
        let mut item = message("a1", "c1", "p1", "");
        item.reply_to = Some(ReplyRef {
            id: "a0".to_string(),
            sender_id: "p2".to_string(),
            sender_name: "Аня".to_string(),
            kind: MessageKind::Text,
            excerpt: "hello".to_string(),
            has_attachment: false,
            deleted: true,
        });
        item.forwarded_from = Some(UserPublic {
            id: "p3".to_string(),
            username: None,
            display_name: "Боря".to_string(),
            avatar_url: None,
            online: false,
            last_seen: None,
        });
        item.forward_batch_id = Some("b1".to_string());
        cache.upsert_message(&item).expect("insert");

        let (items, _) = cache.load_messages("c1", None, None, 10).expect("page");
        let stored = &items[0];
        assert_eq!(
            stored
                .reply_to
                .as_ref()
                .map(|reply| reply.sender_name.as_str()),
            Some("Аня")
        );
        assert_eq!(
            stored.reply_to.as_ref().map(|reply| reply.excerpt.as_str()),
            Some("hello")
        );
        assert_eq!(
            stored.reply_to.as_ref().map(|reply| reply.deleted),
            Some(true)
        );
        assert_eq!(
            stored
                .forwarded_from
                .as_ref()
                .map(|user| user.display_name.as_str()),
            Some("Боря")
        );
        assert_eq!(stored.forward_batch_id.as_deref(), Some("b1"));
    }

    #[test]
    fn old_messages_table_reads_null_reply_and_forward() {
        let path = temp_db_path();
        {
            // Схема до появления ответов и пересылки.
            let conn = Connection::open(&path).expect("raw open");
            conn.execute_batch(
                "CREATE TABLE messages (
                     id              TEXT PRIMARY KEY NOT NULL,
                     conversation_id TEXT NOT NULL,
                     sender_id       TEXT NOT NULL,
                     kind            TEXT NOT NULL,
                     body            TEXT NOT NULL,
                     client_id       TEXT UNIQUE,
                     sent_at         INTEGER NOT NULL,
                     delivered_at    INTEGER,
                     read_at         INTEGER,
                     failed_at       INTEGER,
                     fail_reason     TEXT,
                     state           TEXT NOT NULL DEFAULT 'synced'
                 );
                 INSERT INTO messages (id, conversation_id, sender_id, kind, body, client_id, sent_at)
                 VALUES ('a1', 'c1', 'p1', 'text', 'hi', NULL, 1);",
            )
            .expect("old schema");
        }

        let cache = Cache::open(&path).expect("migrated open");
        let (items, _) = cache.load_messages("c1", None, None, 10).expect("page");
        assert_eq!(items.len(), 1);
        assert!(items[0].reply_to.is_none());
        assert!(items[0].forwarded_from.is_none());
        assert!(items[0].forward_batch_id.is_none());

        drop(cache);
        cleanup_db(&path);
    }

    #[test]
    fn pending_delivered_survives_reopen_and_clears() {
        let path = std::env::temp_dir().join(format!(
            "mm-cache-test-{}-{}.db",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));

        {
            let cache = Cache::open(&path).expect("open");
            cache.queue_delivered("m1", "c1", 10).expect("queue");
            cache.queue_delivered("m2", "c1", 11).expect("queue");
            // Повторный id не создаёт вторую строку и не сдвигает порядок.
            cache.queue_delivered("m1", "c1", 99).expect("queue");
            assert_eq!(cache.pending_delivered_count().expect("count"), 2);
        }

        // «Перезапуск»: новое соединение с той же БД.
        let cache = Cache::open(&path).expect("reopen");
        assert_eq!(
            cache.pending_delivered(500).expect("pending"),
            vec!["m1".to_string(), "m2".to_string()]
        );

        cache.clear_delivered(&["m1".to_string()]).expect("clear");
        assert_eq!(
            cache.pending_delivered(500).expect("pending"),
            vec!["m2".to_string()]
        );

        cache.clear_delivered(&["m2".to_string()]).expect("clear");
        assert_eq!(cache.pending_delivered_count().expect("count"), 0);

        drop(cache);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("db-wal"));
        let _ = std::fs::remove_file(path.with_extension("db-shm"));
    }

    #[test]
    fn pending_delivered_caps_oldest() {
        let cache = Cache::open_memory();

        for i in 0..=MAX_PENDING_DELIVERED {
            cache
                .queue_delivered(&format!("m{i:05}"), "c1", i)
                .expect("queue");
        }

        assert_eq!(
            cache.pending_delivered_count().expect("count"),
            MAX_PENDING_DELIVERED
        );
        // Самый старый вытеснен, следующий — первый в очереди.
        assert_eq!(
            cache.pending_delivered(1).expect("first"),
            vec!["m00001".to_string()]
        );
    }
}
