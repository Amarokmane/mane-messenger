//! Запись в `audit_log`.

use sqlx::SqlitePool;

/// Пишет строку аудита; ошибка записи только логируется.
#[allow(clippy::too_many_arguments)]
pub async fn record(
    pool: &SqlitePool,
    actor_id: Option<&str>,
    action: &str,
    result: &str,
    target: Option<&str>,
    ip: Option<&str>,
    at: i64,
) {
    let query = sqlx::query(
        "INSERT INTO audit_log (actor_id, action, result, target, ip, at) \
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(actor_id)
    .bind(action)
    .bind(result)
    .bind(target)
    .bind(ip)
    .bind(at);

    if let Err(err) = query.execute(pool).await {
        tracing::error!(error = %err, action, "failed to write audit log");
    }
}
