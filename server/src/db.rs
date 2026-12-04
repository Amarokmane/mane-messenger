//! Подключение к SQLite, PRAGMA-настройки и миграции.

use std::{path::Path, time::Duration};

use sqlx::{
    migrate::MigrateError,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous},
    SqlitePool,
};

/// Ошибка инициализации базы.
#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error("cannot create database directory {path}: {source}")]
    CreateDir {
        path: String,
        source: std::io::Error,
    },
    #[error("database error: {0}")]
    Sqlx(#[from] sqlx::Error),
    #[error("migration error: {0}")]
    Migrate(#[from] MigrateError),
}

/// Открывает пул, применяет PRAGMA и миграции.
///
/// `journal_mode` — свойство файла, остальные PRAGMA выставляются для каждого
/// соединения через `SqliteConnectOptions`.
pub async fn init(path: &Path) -> Result<SqlitePool, DbError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|source| DbError::CreateDir {
                path: parent.display().to_string(),
                source,
            })?;
        }
    }

    let options = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .busy_timeout(Duration::from_secs(5))
        .foreign_keys(true);

    let pool = SqlitePoolOptions::new()
        .max_connections(4)
        .min_connections(1)
        .connect_with(options)
        .await?;

    // Явно фиксируем режим журнала на файле и проверяем остальные настройки.
    for pragma in [
        "PRAGMA journal_mode=WAL",
        "PRAGMA synchronous=NORMAL",
        "PRAGMA busy_timeout=5000",
        "PRAGMA foreign_keys=ON",
    ] {
        sqlx::query(pragma).fetch_optional(&pool).await?;
    }

    sqlx::migrate!("./migrations").run(&pool).await?;

    Ok(pool)
}

/// Отдельное соединение без внешних ключей. Нужно для операций, которые
/// намеренно оставляют висячие ссылки; в пул такое соединение не попадает.
pub async fn open_without_foreign_keys(path: &Path) -> Result<sqlx::SqliteConnection, sqlx::Error> {
    use sqlx::ConnectOptions;

    SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(false)
        .busy_timeout(Duration::from_secs(5))
        .foreign_keys(false)
        .connect()
        .await
}

/// Сколько записей удалила плановая очистка.
#[derive(Debug, Default)]
pub struct RetentionCounts {
    pub sessions: u64,
    pub invites: u64,
    pub contact_codes: u64,
    pub audit: u64,
}

/// Срок хранения audit_log.
const AUDIT_RETENTION_MS: i64 = 90 * 24 * 60 * 60 * 1000;

/// Удаляет истёкшие сессии, приглашения и коды контактов, а также старый
/// audit_log. Возвращает счётчики для лога.
pub async fn retention_cleanup(
    pool: &SqlitePool,
    now: i64,
) -> Result<RetentionCounts, sqlx::Error> {
    let sessions = sqlx::query("DELETE FROM sessions WHERE expires_at <= ?")
        .bind(now)
        .execute(pool)
        .await?
        .rows_affected();
    let invites =
        sqlx::query("DELETE FROM invites WHERE expires_at IS NOT NULL AND expires_at <= ?")
            .bind(now)
            .execute(pool)
            .await?
            .rows_affected();
    let contact_codes = sqlx::query("DELETE FROM contact_codes WHERE expires_at <= ?")
        .bind(now)
        .execute(pool)
        .await?
        .rows_affected();
    let audit = sqlx::query("DELETE FROM audit_log WHERE at < ?")
        .bind(now - AUDIT_RETENTION_MS)
        .execute(pool)
        .await?
        .rows_affected();

    Ok(RetentionCounts {
        sessions,
        invites,
        contact_codes,
        audit,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn migration_applies_to_empty_database() {
        let path = std::env::temp_dir().join(format!("mm-test-{}.db", ulid::Ulid::new()));
        let pool = init(&path).await.expect("migration must apply");

        let tables: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM sqlite_master \
             WHERE type = 'table' AND name IN \
             ('users', 'sessions', 'conversations', 'conversation_members', \
              'messages', 'invites', 'audit_log', 'message_hidden')",
        )
        .fetch_one(&pool)
        .await
        .expect("table count query");
        assert_eq!(tables, 8);

        let indexes: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM sqlite_master \
             WHERE type = 'index' AND name IN \
             ('idx_messages_conv', 'idx_messages_sender', 'idx_sessions_user', \
              'idx_members_user', 'idx_audit_at', 'idx_message_hidden_user')",
        )
        .fetch_one(&pool)
        .await
        .expect("index count query");
        assert_eq!(indexes, 6);

        let journal_mode: String = sqlx::query_scalar("PRAGMA journal_mode")
            .fetch_one(&pool)
            .await
            .expect("journal_mode query");
        assert_eq!(journal_mode, "wal");

        pool.close().await;
        remove_db_files(&path);
    }

    fn remove_db_files(path: &Path) {
        let _ = std::fs::remove_file(path);
        for suffix in ["-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }
}
