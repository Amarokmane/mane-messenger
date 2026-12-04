//! M24: личные наборы стикеров.
//!
//! У каждого пользователя свои наборы; чужие наборы и стикеры неотличимы от
//! несуществующих (404). Стикеры ссылаются на блобы по `sha256`; владение
//! блобом проверяется по `attachments.owner_id` — тем же правилом, что и в
//! `files.rs`.
//!
//! Контракт: Docs/CONTRACT.md §5, §6, §11, §14.

use std::collections::HashMap;

use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{delete, get, patch, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, SqlitePool};
use ulid::Ulid;

use crate::{
    auth::AuthUser,
    chat::db_error,
    error::{AppError, RequestId},
    files::valid_sha,
    http::{ApiJson, AppState},
};

/// Наборов на пользователя.
const MAX_PACKS: i64 = 50;
/// Стикеров в одном наборе.
const MAX_STICKERS: i64 = 120;
/// Размер одного стикера.
const MAX_STICKER_BYTES: i64 = 512 * 1024;
/// Допустимые форматы: без анимации и без JPEG-артефактов на прозрачности.
const STICKER_MIME: [&str; 2] = ["image/png", "image/webp"];
const MIN_TITLE_CHARS: usize = 1;
const MAX_TITLE_CHARS: usize = 64;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/sticker-packs", get(list_packs).post(create_pack))
        .route(
            "/api/v1/sticker-packs/{id}",
            patch(update_pack).delete(delete_pack),
        )
        .route("/api/v1/sticker-packs/{id}/stickers", post(add_sticker))
        .route("/api/v1/stickers/{id}", delete(delete_sticker))
}

#[derive(Debug, Clone, Serialize)]
pub struct Sticker {
    pub id: String,
    pub blob_sha: String,
    pub url: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct StickerPack {
    pub id: String,
    pub title: String,
    pub hidden: bool,
    pub stickers: Vec<Sticker>,
}

#[derive(Debug, FromRow)]
struct PackRow {
    id: String,
    title: String,
    hidden: i64,
}

#[derive(Debug, FromRow)]
struct StickerRow {
    id: String,
    pack_id: String,
    blob_sha: String,
    created_at: i64,
}

impl StickerRow {
    fn into_dto(self) -> Sticker {
        Sticker {
            url: blob_url(&self.blob_sha),
            id: self.id,
            blob_sha: self.blob_sha,
            created_at: self.created_at,
        }
    }
}

fn blob_url(sha: &str) -> String {
    format!("/api/v1/blobs/{sha}")
}

fn valid_title(raw: &str) -> Option<String> {
    let title = raw.trim();
    let chars = title.chars().count();
    (MIN_TITLE_CHARS..=MAX_TITLE_CHARS)
        .contains(&chars)
        .then(|| title.to_string())
}

fn required_pack_id(raw: &str, request_id: &RequestId) -> Result<String, AppError> {
    if raw.is_empty() || raw.len() > 64 {
        return Err(AppError::validation_failed(request_id.clone()));
    }
    Ok(raw.to_string())
}

/// Наборы пользователя с вложенными стикерами. Два запроса: наборы, затем
/// стикеры всех наборов одним `IN (...)`, без N+1.
async fn load_packs(
    pool: &SqlitePool,
    user_id: &str,
    request_id: &RequestId,
) -> Result<Vec<StickerPack>, AppError> {
    let rows: Vec<PackRow> = sqlx::query_as(
        "SELECT id, title, hidden FROM sticker_packs \
         WHERE user_id = ? ORDER BY created_at, id",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
    .map_err(|err| db_error(err, request_id, "sticker packs"))?;

    let pack_ids: Vec<&str> = rows.iter().map(|row| row.id.as_str()).collect();
    let mut by_pack: HashMap<String, Vec<Sticker>> = HashMap::new();
    if !pack_ids.is_empty() {
        let placeholders = vec!["?"; pack_ids.len()].join(", ");
        let sql = format!(
            "SELECT id, pack_id, blob_sha, created_at FROM stickers \
             WHERE pack_id IN ({placeholders}) ORDER BY pack_id, sort_order, id"
        );
        let mut query = sqlx::query_as::<_, StickerRow>(&sql);
        for id in &pack_ids {
            query = query.bind(*id);
        }
        let stickers = query
            .fetch_all(pool)
            .await
            .map_err(|err| db_error(err, request_id, "stickers"))?;
        for row in stickers {
            by_pack
                .entry(row.pack_id.clone())
                .or_default()
                .push(row.into_dto());
        }
    }

    Ok(rows
        .into_iter()
        .map(|row| StickerPack {
            stickers: by_pack.remove(&row.id).unwrap_or_default(),
            hidden: row.hidden != 0,
            id: row.id,
            title: row.title,
        })
        .collect())
}

async fn load_pack(
    pool: &SqlitePool,
    user_id: &str,
    pack_id: &str,
    request_id: &RequestId,
) -> Result<Option<StickerPack>, AppError> {
    let packs = load_packs(pool, user_id, request_id).await?;
    Ok(packs.into_iter().find(|pack| pack.id == pack_id))
}

// --- Эндпоинты ---

/// `GET /api/v1/sticker-packs`
async fn list_packs(
    State(state): State<AppState>,
    auth: AuthUser,
) -> Result<Json<serde_json::Value>, AppError> {
    let packs = load_packs(&state.pool, &auth.user.id, &auth.request_id).await?;
    Ok(Json(serde_json::json!({ "items": packs })))
}

#[derive(Debug, Deserialize)]
struct CreatePackRequest {
    title: String,
}

/// `POST /api/v1/sticker-packs`
async fn create_pack(
    State(state): State<AppState>,
    auth: AuthUser,
    ApiJson(request): ApiJson<CreatePackRequest>,
) -> Result<Response, AppError> {
    let request_id = &auth.request_id;
    let title = valid_title(&request.title)
        .ok_or_else(|| AppError::validation_failed(request_id.clone()))?;

    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sticker_packs WHERE user_id = ?")
        .bind(&auth.user.id)
        .fetch_one(&state.pool)
        .await
        .map_err(|err| db_error(err, request_id, "sticker pack count"))?;
    if count >= MAX_PACKS {
        return Err(AppError::validation_failed(request_id.clone()));
    }

    let id = Ulid::new().to_string();
    let now = now_ms();
    sqlx::query(
        "INSERT INTO sticker_packs (id, user_id, title, hidden, created_at, updated_at) \
         VALUES (?, ?, ?, 0, ?, ?)",
    )
    .bind(&id)
    .bind(&auth.user.id)
    .bind(&title)
    .bind(now)
    .bind(now)
    .execute(&state.pool)
    .await
    .map_err(|err| db_error(err, request_id, "sticker pack insert"))?;

    let pack = StickerPack {
        id,
        title,
        hidden: false,
        stickers: Vec::new(),
    };
    Ok((
        StatusCode::CREATED,
        Json(serde_json::json!({ "pack": pack })),
    )
        .into_response())
}

#[derive(Debug, Default, Deserialize)]
struct UpdatePackRequest {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    hidden: Option<bool>,
}

/// `PATCH /api/v1/sticker-packs/{id}`
async fn update_pack(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(pack_id): Path<String>,
    ApiJson(request): ApiJson<UpdatePackRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let request_id = &auth.request_id;
    let pack_id = required_pack_id(&pack_id, request_id)?;
    let Some(pack) = load_pack(&state.pool, &auth.user.id, &pack_id, request_id).await? else {
        return Err(AppError::not_found(request_id.clone()));
    };
    if request.title.is_none() && request.hidden.is_none() {
        return Err(AppError::validation_failed(request_id.clone()));
    }
    let title = match request.title {
        Some(raw) => {
            valid_title(&raw).ok_or_else(|| AppError::validation_failed(request_id.clone()))?
        }
        None => pack.title,
    };
    let hidden = request.hidden.unwrap_or(pack.hidden);

    sqlx::query(
        "UPDATE sticker_packs SET title = ?, hidden = ?, updated_at = ? \
         WHERE id = ? AND user_id = ?",
    )
    .bind(&title)
    .bind(hidden)
    .bind(now_ms())
    .bind(&pack_id)
    .bind(&auth.user.id)
    .execute(&state.pool)
    .await
    .map_err(|err| db_error(err, request_id, "sticker pack update"))?;

    let updated = load_pack(&state.pool, &auth.user.id, &pack_id, request_id)
        .await?
        .ok_or_else(|| AppError::not_found(request_id.clone()))?;
    Ok(Json(serde_json::json!({ "pack": updated })))
}

/// `DELETE /api/v1/sticker-packs/{id}`
async fn delete_pack(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(pack_id): Path<String>,
) -> Result<Response, AppError> {
    let request_id = &auth.request_id;
    let result = sqlx::query("DELETE FROM sticker_packs WHERE id = ? AND user_id = ?")
        .bind(&pack_id)
        .bind(&auth.user.id)
        .execute(&state.pool)
        .await
        .map_err(|err| db_error(err, request_id, "sticker pack delete"))?;
    if result.rows_affected() == 0 {
        return Err(AppError::not_found(request_id.clone()));
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[derive(Debug, Deserialize)]
struct AddStickerRequest {
    blob_sha: String,
}

/// `POST /api/v1/sticker-packs/{id}/stickers`
async fn add_sticker(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(pack_id): Path<String>,
    ApiJson(request): ApiJson<AddStickerRequest>,
) -> Result<Response, AppError> {
    let request_id = &auth.request_id;
    let pack_id = required_pack_id(&pack_id, request_id)?;
    if !valid_sha(&request.blob_sha) {
        return Err(AppError::validation_failed(request_id.clone()));
    }
    if load_pack(&state.pool, &auth.user.id, &pack_id, request_id)
        .await?
        .is_none()
    {
        return Err(AppError::not_found(request_id.clone()));
    }

    // Блоб должен существовать и быть загружен этим пользователем. Владение
    // хранится во вложениях: `attachments.owner_id` появляется при загрузке.
    let blob: Option<(i64, String)> = sqlx::query_as(
        "SELECT b.size, b.mime FROM blobs b \
         WHERE b.sha256 = ? \
           AND EXISTS (SELECT 1 FROM attachments a \
                       WHERE a.blob_sha = b.sha256 AND a.owner_id = ?)",
    )
    .bind(&request.blob_sha)
    .bind(&auth.user.id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|err| db_error(err, request_id, "sticker blob"))?;
    let Some((size, mime)) = blob else {
        return Err(AppError::validation_failed(request_id.clone()));
    };
    if !STICKER_MIME.contains(&mime.as_str()) || size <= 0 || size > MAX_STICKER_BYTES {
        return Err(AppError::validation_failed(request_id.clone()));
    }

    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM stickers WHERE pack_id = ?")
        .bind(&pack_id)
        .fetch_one(&state.pool)
        .await
        .map_err(|err| db_error(err, request_id, "sticker count"))?;
    if count >= MAX_STICKERS {
        return Err(AppError::validation_failed(request_id.clone()));
    }
    let duplicate: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM stickers WHERE pack_id = ? AND blob_sha = ?")
            .bind(&pack_id)
            .bind(&request.blob_sha)
            .fetch_optional(&state.pool)
            .await
            .map_err(|err| db_error(err, request_id, "sticker duplicate"))?;
    if duplicate.is_some() {
        return Err(AppError::sticker_duplicate(request_id.clone()));
    }

    let sort_order: i64 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM stickers WHERE pack_id = ?",
    )
    .bind(&pack_id)
    .fetch_one(&state.pool)
    .await
    .map_err(|err| db_error(err, request_id, "sticker order"))?;
    let id = Ulid::new().to_string();
    let now = now_ms();
    let mut tx = state
        .pool
        .begin()
        .await
        .map_err(|err| db_error(err, request_id, "sticker begin"))?;
    sqlx::query(
        "INSERT INTO stickers (id, pack_id, blob_sha, created_at, sort_order) \
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&pack_id)
    .bind(&request.blob_sha)
    .bind(now)
    .bind(sort_order)
    .execute(&mut *tx)
    .await
    .map_err(|err| db_error(err, request_id, "sticker insert"))?;
    sqlx::query("UPDATE sticker_packs SET updated_at = ? WHERE id = ?")
        .bind(now)
        .bind(&pack_id)
        .execute(&mut *tx)
        .await
        .map_err(|err| db_error(err, request_id, "sticker pack touch"))?;
    tx.commit()
        .await
        .map_err(|err| db_error(err, request_id, "sticker commit"))?;

    let sticker = Sticker {
        url: blob_url(&request.blob_sha),
        id,
        blob_sha: request.blob_sha,
        created_at: now,
    };
    Ok((
        StatusCode::CREATED,
        Json(serde_json::json!({ "sticker": sticker })),
    )
        .into_response())
}

/// `DELETE /api/v1/stickers/{id}`
async fn delete_sticker(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(sticker_id): Path<String>,
) -> Result<Response, AppError> {
    let request_id = &auth.request_id;
    let pack_id: Option<String> = sqlx::query_scalar(
        "SELECT s.pack_id FROM stickers s \
         JOIN sticker_packs p ON p.id = s.pack_id \
         WHERE s.id = ? AND p.user_id = ?",
    )
    .bind(&sticker_id)
    .bind(&auth.user.id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|err| db_error(err, request_id, "sticker owner"))?;
    let Some(pack_id) = pack_id else {
        return Err(AppError::not_found(request_id.clone()));
    };
    sqlx::query("DELETE FROM stickers WHERE id = ?")
        .bind(&sticker_id)
        .execute(&state.pool)
        .await
        .map_err(|err| db_error(err, request_id, "sticker delete"))?;
    sqlx::query("UPDATE sticker_packs SET updated_at = ? WHERE id = ?")
        .bind(now_ms())
        .bind(&pack_id)
        .execute(&state.pool)
        .await
        .map_err(|err| db_error(err, request_id, "sticker pack touch"))?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// Данные стикера для отправки сообщением: блоб и его метаданные.
pub(crate) struct StickerAsset {
    pub(crate) sticker_id: String,
    pub(crate) blob_sha: String,
    pub(crate) mime: String,
    pub(crate) size: i64,
    pub(crate) width: Option<i64>,
    pub(crate) height: Option<i64>,
}

#[derive(Debug, FromRow)]
struct SendRow {
    id: String,
    blob_sha: String,
    mime: String,
    size: i64,
    width: Option<i64>,
    height: Option<i64>,
}

/// Проверяет, что стикер принадлежит отправителю, и отдаёт его блоб.
/// Чужой или удалённый стикер — 404, как несуществующий.
pub(crate) async fn sticker_for_send(
    pool: &SqlitePool,
    user_id: &str,
    sticker_id: &str,
    request_id: &RequestId,
) -> Result<StickerAsset, AppError> {
    if sticker_id.is_empty() || sticker_id.len() > 64 {
        return Err(AppError::not_found(request_id.clone()));
    }
    let row: Option<SendRow> = sqlx::query_as(
        "SELECT s.id, s.blob_sha, b.mime, b.size, \
         (SELECT a.width FROM attachments a \
           WHERE a.blob_sha = s.blob_sha AND a.owner_id = p.user_id AND a.width IS NOT NULL \
           ORDER BY a.created_at LIMIT 1) AS width, \
         (SELECT a.height FROM attachments a \
           WHERE a.blob_sha = s.blob_sha AND a.owner_id = p.user_id AND a.height IS NOT NULL \
           ORDER BY a.created_at LIMIT 1) AS height \
         FROM stickers s \
         JOIN sticker_packs p ON p.id = s.pack_id \
         JOIN blobs b ON b.sha256 = s.blob_sha \
         WHERE s.id = ? AND p.user_id = ?",
    )
    .bind(sticker_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
    .map_err(|err| db_error(err, request_id, "sticker send"))?;
    let Some(row) = row else {
        return Err(AppError::not_found(request_id.clone()));
    };
    Ok(StickerAsset {
        sticker_id: row.id,
        blob_sha: row.blob_sha,
        mime: row.mime,
        size: row.size,
        width: row.width,
        height: row.height,
    })
}

fn now_ms() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
        })
}
