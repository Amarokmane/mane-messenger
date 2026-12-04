//! Файлы и медиа: загрузка чанками, блобы, превью и TTL.
//!
//! Контракт: Docs/SPEC-FILES.md §3–§7, Docs/CONTRACT.md §5, §6, §8, §11, §14.
//! Файлы адресуются содержимым: `blobs/<2>/<sha256>`, превью —
//! `thumbs/<sha256>.jpg` рядом с файлом базы.

use std::{
    io::{Cursor, SeekFrom},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use axum::{
    body::{Body, Bytes},
    extract::{Path as UrlPath, State},
    http::{
        header::{
            ACCEPT_RANGES, CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_RANGE,
            CONTENT_TYPE, ETAG, RANGE,
        },
        HeaderMap, StatusCode,
    },
    response::{IntoResponse, Response},
    routing::{delete, get, post, put},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{FromRow, SqlitePool};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use ulid::Ulid;

use crate::{
    auth::AuthUser,
    error::{AppError, RequestId},
    http::{ApiJson, AppState},
};

/// Размер чанка загрузки: 4 МиБ.
const CHUNK_SIZE: u64 = 4 * 1024 * 1024;
/// Максимальный размер файла: 50 МБ.
const MAX_FILE: i64 = 50 * 1024 * 1024;
/// Максимальный размер картинки: 10 МБ.
const MAX_IMAGE: i64 = 10 * 1024 * 1024;
/// Минимум свободного места на диске под блобы: 1 ГБ.
const MIN_FREE: u64 = 1024 * 1024 * 1024;
/// Одновременных незавершённых загрузок на пользователя.
const MAX_PENDING_UPLOADS: i64 = 5;
/// Незавершённая загрузка живёт 24 часа.
const UPLOAD_TTL_MS: i64 = 24 * 60 * 60 * 1000;
/// Блоб живёт 7 дней с последнего обращения.
pub(crate) const BLOB_TTL_MS: i64 = 7 * 24 * 60 * 60 * 1000;
/// GIF из Giphy живут сутки с момента отправки (требование владельца).
pub(crate) const GIF_TTL_MS: i64 = 24 * 60 * 60 * 1000;
/// Размер батча очистки: не держим writer на большой выборке.
const CLEANUP_BATCH: i64 = 100;
/// Длинная сторона превью.
const THUMB_SIDE: u32 = 320;
/// Качество JPEG-превью.
const THUMB_QUALITY: u8 = 80;
/// Максимальная длина имени файла.
const MAX_NAME: usize = 255;
/// Сколько первых байт читаем для проверки сигнатуры.
const HEADER_BYTES: usize = 4096;

/// Допустимые MIME-типы.
const ALLOWED_MIME: [&str; 17] = [
    "image/jpeg",
    "image/png",
    "image/webp",
    "image/gif",
    "video/mp4",
    "video/webm",
    "audio/webm",
    "audio/ogg",
    "audio/mpeg",
    "audio/mp4",
    "audio/wav",
    "audio/aac",
    "audio/flac",
    "application/pdf",
    "text/plain",
    "application/zip",
    "application/octet-stream",
];

/// Голосовое: предел длительности 5 минут.
const MAX_AUDIO_DURATION_MS: i64 = 300_000;
/// Сколько сэмплов волны принимаем.
const MAX_WAVEFORM_POINTS: usize = 80;

/// Каталоги хранения рядом с файлом базы.
#[derive(Debug, Clone)]
pub struct Storage {
    root: PathBuf,
}

impl Storage {
    /// Корень данных — каталог файла базы.
    pub fn from_db_path(db_path: &Path) -> Self {
        let root = db_path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
        Self { root }
    }

    fn blobs_dir(&self) -> PathBuf {
        self.root.join("blobs")
    }

    fn thumbs_dir(&self) -> PathBuf {
        self.root.join("thumbs")
    }

    fn uploads_dir(&self) -> PathBuf {
        self.root.join("uploads")
    }

    pub(crate) fn blob_path(&self, sha: &str) -> PathBuf {
        let prefix = sha.get(..2).unwrap_or("00");
        self.blobs_dir().join(prefix).join(sha)
    }

    fn thumb_path(&self, sha: &str) -> PathBuf {
        self.thumbs_dir().join(format!("{sha}.jpg"))
    }

    fn part_path(&self, upload_id: &str) -> PathBuf {
        self.uploads_dir().join(format!("{upload_id}.part"))
    }

    /// Удаляет тело блоба и превью с диска; отсутствие файлов не ошибка.
    pub(crate) async fn remove_blob_files(&self, sha: &str) {
        let _ = tokio::fs::remove_file(self.blob_path(sha)).await;
        let _ = tokio::fs::remove_file(self.thumb_path(sha)).await;
    }

    /// Пишет блоб из памяти; существующий файл не перезаписывается.
    pub(crate) async fn write_blob(&self, sha: &str, bytes: &[u8]) -> std::io::Result<()> {
        let path = self.blob_path(sha);
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        if tokio::fs::try_exists(&path).await.unwrap_or(false) {
            return Ok(());
        }
        tokio::fs::write(&path, bytes).await
    }

    /// Удаляет `.part` незавершённой загрузки; отсутствие файла не ошибка.
    pub(crate) async fn remove_upload_part(&self, upload_id: &str) {
        let _ = tokio::fs::remove_file(self.part_path(upload_id)).await;
    }

    /// Есть ли тело блоба на диске.
    pub(crate) async fn blob_exists(&self, sha: &str) -> bool {
        tokio::fs::try_exists(self.blob_path(sha))
            .await
            .unwrap_or(false)
    }

    /// Создаёт каталоги при старте.
    pub fn create_dirs(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(self.blobs_dir())?;
        std::fs::create_dir_all(self.thumbs_dir())?;
        std::fs::create_dir_all(self.uploads_dir())
    }
}

/// Маршруты файлов.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/uploads", post(create_upload))
        .route("/api/v1/uploads/{id}", delete(delete_upload))
        .route("/api/v1/uploads/{id}/{n}", put(put_chunk))
        .route("/api/v1/uploads/{id}/complete", post(complete_upload))
        .route("/api/v1/attachments/{id}", get(get_attachment))
        .route("/api/v1/blobs/{sha}", get(get_blob))
        .route("/api/v1/thumbs/{sha}", get(get_thumb))
}

#[derive(Debug, Deserialize)]
struct CreateUploadRequest {
    size: i64,
    mime: String,
    name: String,
}

#[derive(Debug, Serialize)]
struct CreateUploadResponse {
    upload_id: String,
    chunk_size: u64,
}

#[derive(Debug, Default, Deserialize)]
struct CompleteUploadRequest {
    #[serde(default)]
    duration_ms: Option<i64>,
    #[serde(default)]
    waveform: Option<Vec<i64>>,
}

#[derive(Debug, FromRow)]
struct UploadRow {
    size: i64,
    mime: String,
    name: String,
}

#[derive(Debug, FromRow)]
struct AttachmentRow {
    id: String,
    message_id: Option<String>,
    owner_id: String,
    blob_sha: String,
    name: String,
    mime: String,
    size: i64,
    kind: String,
    width: Option<i64>,
    height: Option<i64>,
    duration_ms: Option<i64>,
    waveform: Option<String>,
}

impl AttachmentRow {
    fn into_data(self) -> AttachmentData {
        AttachmentData {
            id: self.id,
            name: self.name,
            mime: self.mime,
            size: self.size,
            kind: self.kind,
            width: self.width,
            height: self.height,
            duration_ms: self.duration_ms,
            waveform: self
                .waveform
                .and_then(|raw| serde_json::from_str::<Vec<i64>>(&raw).ok()),
            blob_sha: self.blob_sha,
        }
    }
}

/// Поля вложения без привязки к сообщению: общие для всех выборок.
#[derive(Debug, Clone)]
pub(crate) struct AttachmentData {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) mime: String,
    pub(crate) size: i64,
    pub(crate) kind: String,
    pub(crate) width: Option<i64>,
    pub(crate) height: Option<i64>,
    pub(crate) duration_ms: Option<i64>,
    /// M21: сэмплы громкости 0–100 для голосового.
    pub(crate) waveform: Option<Vec<i64>>,
    pub(crate) blob_sha: String,
}

/// Публичная форма вложения (Docs/CONTRACT.md §6).
#[derive(Debug, Clone, Serialize)]
pub(crate) struct Attachment {
    id: String,
    name: String,
    mime: String,
    size: i64,
    kind: String,
    width: Option<i64>,
    height: Option<i64>,
    duration_ms: Option<i64>,
    /// M21: массив громкости 0–100; `null` у не-аудио и старых вложений.
    waveform: Option<Vec<i64>>,
    blob_sha: String,
    thumb: Option<String>,
    expired: bool,
}

impl Attachment {
    /// Единый конструктор для всех ответов: `expired` — блоба нет в `blobs`
    /// или файла нет на диске; `thumb` — только если превью есть и блоб жив.
    pub(crate) fn from_parts(
        data: AttachmentData,
        blob_present: bool,
        thumb_present: bool,
        file_exists: bool,
    ) -> Self {
        let expired = !blob_present || !file_exists;
        let thumb =
            (thumb_present && !expired).then(|| format!("/api/v1/thumbs/{}", data.blob_sha));
        Self {
            id: data.id,
            name: data.name,
            mime: data.mime,
            size: data.size,
            kind: data.kind,
            width: data.width,
            height: data.height,
            duration_ms: data.duration_ms,
            waveform: data.waveform,
            blob_sha: data.blob_sha,
            thumb,
            expired,
        }
    }

    pub(crate) fn id(&self) -> &str {
        &self.id
    }

    pub(crate) fn kind(&self) -> &str {
        &self.kind
    }

    /// M24: блоб, размеры для payload стикера.
    pub(crate) fn blob_sha(&self) -> &str {
        &self.blob_sha
    }

    pub(crate) fn dimensions(&self) -> (Option<i64>, Option<i64>) {
        (self.width, self.height)
    }
}

/// `POST /api/v1/uploads`
async fn create_upload(
    State(state): State<AppState>,
    auth: AuthUser,
    ApiJson(body): ApiJson<CreateUploadRequest>,
) -> Result<Response, AppError> {
    let rid = &auth.request_id;

    if !ALLOWED_MIME.contains(&body.mime.as_str()) {
        return Err(AppError::validation_failed(rid.clone()));
    }
    if body.size <= 0 || body.size > MAX_FILE {
        return Err(AppError::validation_failed(rid.clone()));
    }
    if body.mime.starts_with("image/") && body.size > MAX_IMAGE {
        return Err(AppError::validation_failed(rid.clone()));
    }
    if !valid_name(&body.name) {
        return Err(AppError::validation_failed(rid.clone()));
    }

    // Считаем только живые загрузки: брошенные сутки назад не должны блокировать новые.
    let pending: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM uploads WHERE user_id = ? AND created_at >= ?")
            .bind(&auth.user.id)
            .bind(now_ms() - 24 * 60 * 60 * 1000)
            .fetch_one(&state.pool)
            .await
            .map_err(|err| db_error(err, rid))?;
    if pending >= MAX_PENDING_UPLOADS {
        return Err(AppError::validation_failed(rid.clone()));
    }

    if available_space(&state.storage.uploads_dir()).is_some_and(|free| free < MIN_FREE) {
        return Err(AppError::storage_full(rid.clone()));
    }

    let upload_id = Ulid::new().to_string();
    sqlx::query(
        "INSERT INTO uploads (id, user_id, size, mime, name, received, created_at) \
         VALUES (?, ?, ?, ?, ?, 0, ?)",
    )
    .bind(&upload_id)
    .bind(&auth.user.id)
    .bind(body.size)
    .bind(&body.mime)
    .bind(&body.name)
    .bind(now_ms())
    .execute(&state.pool)
    .await
    .map_err(|err| db_error(err, rid))?;

    Ok((
        StatusCode::CREATED,
        Json(CreateUploadResponse {
            upload_id,
            chunk_size: CHUNK_SIZE,
        }),
    )
        .into_response())
}

/// `PUT /api/v1/uploads/{id}/{n}`
async fn put_chunk(
    State(state): State<AppState>,
    auth: AuthUser,
    UrlPath((upload_id, n)): UrlPath<(String, u64)>,
    body: Bytes,
) -> Result<StatusCode, AppError> {
    let rid = &auth.request_id;

    let upload: Option<(i64,)> =
        sqlx::query_as("SELECT size FROM uploads WHERE id = ? AND user_id = ?")
            .bind(&upload_id)
            .bind(&auth.user.id)
            .fetch_optional(&state.pool)
            .await
            .map_err(|err| db_error(err, rid))?;
    let Some((size,)) = upload else {
        return Err(AppError::not_found(rid.clone()));
    };

    if body.is_empty() || body.len() as u64 > CHUNK_SIZE {
        return Err(AppError::validation_failed(rid.clone()));
    }
    let offset = n
        .checked_mul(CHUNK_SIZE)
        .ok_or_else(|| AppError::validation_failed(rid.clone()))?;
    let end = offset
        .checked_add(body.len() as u64)
        .ok_or_else(|| AppError::validation_failed(rid.clone()))?;
    if end > size as u64 {
        return Err(AppError::validation_failed(rid.clone()));
    }

    let path = state.storage.part_path(&upload_id);
    let mut file = tokio::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(&path)
        .await
        .map_err(|err| {
            tracing::error!(error = %err, upload = %upload_id, "cannot open upload part");
            AppError::internal(rid.clone())
        })?;
    file.seek(SeekFrom::Start(offset))
        .await
        .map_err(|err| db_error(err.into(), rid))?;
    file.write_all(&body)
        .await
        .map_err(|err| db_error(err.into(), rid))?;
    file.flush()
        .await
        .map_err(|err| db_error(err.into(), rid))?;

    sqlx::query("UPDATE uploads SET received = MAX(received, ?) WHERE id = ?")
        .bind(i64::try_from(end).unwrap_or(i64::MAX))
        .bind(&upload_id)
        .execute(&state.pool)
        .await
        .map_err(|err| db_error(err, rid))?;

    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/v1/uploads/{id}/complete`
async fn complete_upload(
    State(state): State<AppState>,
    auth: AuthUser,
    UrlPath(upload_id): UrlPath<String>,
    body: Bytes,
) -> Result<Response, AppError> {
    let rid = &auth.request_id;

    // Тело необязательно: старый клиент шлёт пустой POST без метаданных.
    let request: CompleteUploadRequest = if body.is_empty() {
        CompleteUploadRequest::default()
    } else {
        serde_json::from_slice(&body).map_err(|_| AppError::validation_failed(rid.clone()))?
    };

    let upload: Option<UploadRow> =
        sqlx::query_as("SELECT size, mime, name FROM uploads WHERE id = ? AND user_id = ?")
            .bind(&upload_id)
            .bind(&auth.user.id)
            .fetch_optional(&state.pool)
            .await
            .map_err(|err| db_error(err, rid))?;
    let Some(upload) = upload else {
        return Err(AppError::not_found(rid.clone()));
    };

    let part = state.storage.part_path(&upload_id);
    let metadata = tokio::fs::metadata(&part).await.map_err(|err| {
        tracing::warn!(error = %err, upload = %upload_id, "upload part missing");
        AppError::validation_failed(rid.clone())
    })?;
    if metadata.len() != upload.size as u64 {
        return Err(AppError::validation_failed(rid.clone()));
    }

    let (sha, head) = hash_file(&part)
        .await
        .map_err(|err| db_error(sqlx::Error::Io(err), rid))?;
    if !signature_matches(&upload.mime, &head) {
        return Err(AppError::validation_failed(rid.clone()));
    }

    let blob_path = state.storage.blob_path(&sha);
    if let Some(parent) = blob_path.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|err| db_error(err.into(), rid))?;
    }
    let blob_exists = tokio::fs::try_exists(&blob_path).await.unwrap_or(false);
    if blob_exists {
        let _ = tokio::fs::remove_file(&part).await;
    } else {
        tokio::fs::rename(&part, &blob_path)
            .await
            .map_err(|err| db_error(err.into(), rid))?;
    }

    let now = now_ms();
    sqlx::query(
        "INSERT INTO blobs (sha256, size, mime, created_at, last_access_at) \
         VALUES (?, ?, ?, ?, ?) \
         ON CONFLICT(sha256) DO UPDATE SET last_access_at = excluded.last_access_at, \
                                           expires_at = NULL",
    )
    .bind(&sha)
    .bind(upload.size)
    .bind(&upload.mime)
    .bind(now)
    .bind(now)
    .execute(&state.pool)
    .await
    .map_err(|err| db_error(err, rid))?;

    let kind = kind_for_mime(&upload.mime);
    let (duration_ms, waveform) = audio_metadata(kind, request.duration_ms, request.waveform, rid)?;
    let waveform_json = waveform
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(|_| AppError::validation_failed(rid.clone()))?;
    let mut width = None;
    let mut height = None;

    if kind == "image" {
        let thumb_path = state.storage.thumb_path(&sha);
        let thumb_ready = sqlx::query_scalar::<_, i64>("SELECT 1 FROM thumbs WHERE sha256 = ?")
            .bind(&sha)
            .fetch_optional(&state.pool)
            .await
            .map_err(|err| db_error(err, rid))?
            .is_some()
            && tokio::fs::try_exists(&thumb_path).await.unwrap_or(false);

        if !thumb_ready {
            let source = blob_path.clone();
            let target = thumb_path.clone();
            let generated = tokio::task::spawn_blocking(move || generate_thumb(&source, &target))
                .await
                .ok()
                .flatten();
            if let Some(info) = generated {
                width = Some(info.original_width);
                height = Some(info.original_height);
                sqlx::query(
                    "INSERT INTO thumbs (sha256, size, width, height, created_at) \
                     VALUES (?, ?, ?, ?, ?) ON CONFLICT(sha256) DO NOTHING",
                )
                .bind(&sha)
                .bind(info.size)
                .bind(info.width)
                .bind(info.height)
                .bind(now)
                .execute(&state.pool)
                .await
                .map_err(|err| db_error(err, rid))?;
            } else {
                tracing::warn!(sha = %sha, "thumbnail generation failed");
            }
        } else {
            // Превью уже есть: размеры оригинала берём из самого файла.
            let source = blob_path.clone();
            let original = tokio::task::spawn_blocking(move || image_dimensions(&source))
                .await
                .ok()
                .flatten();
            if let Some((ow, oh)) = original {
                width = Some(ow);
                height = Some(oh);
            }
        }
    } else if kind == "video" {
        let thumb_path = state.storage.thumb_path(&sha);
        let thumb_ready = sqlx::query_scalar::<_, i64>("SELECT 1 FROM thumbs WHERE sha256 = ?")
            .bind(&sha)
            .fetch_optional(&state.pool)
            .await
            .map_err(|err| db_error(err, rid))?
            .is_some()
            && tokio::fs::try_exists(&thumb_path).await.unwrap_or(false);

        if !thumb_ready {
            let source = blob_path.clone();
            let target = thumb_path.clone();
            let generated =
                tokio::task::spawn_blocking(move || generate_video_thumb(&source, &target))
                    .await
                    .unwrap_or_else(|err| Err(format!("video thumbnail task: {err}")));
            match generated {
                Ok(info) => {
                    sqlx::query(
                        "INSERT INTO thumbs (sha256, size, width, height, created_at) \
                         VALUES (?, ?, ?, ?, ?) ON CONFLICT(sha256) DO NOTHING",
                    )
                    .bind(&sha)
                    .bind(info.size)
                    .bind(info.width)
                    .bind(info.height)
                    .bind(now)
                    .execute(&state.pool)
                    .await
                    .map_err(|err| db_error(err, rid))?;
                }
                Err(err) => {
                    tracing::warn!(
                        sha = %sha,
                        error = %err,
                        "video thumbnail skipped: ffmpeg unavailable or failed"
                    );
                }
            }
        }
    }

    let attachment_id = Ulid::new().to_string();
    sqlx::query(
        "INSERT INTO attachments \
         (id, message_id, owner_id, blob_sha, name, mime, size, kind, width, height, duration_ms, waveform, created_at) \
         VALUES (?, NULL, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&attachment_id)
    .bind(&auth.user.id)
    .bind(&sha)
    .bind(&upload.name)
    .bind(&upload.mime)
    .bind(upload.size)
    .bind(kind)
    .bind(width)
    .bind(height)
    .bind(duration_ms)
    .bind(waveform_json.as_deref())
    .bind(now)
    .execute(&state.pool)
    .await
    .map_err(|err| db_error(err, rid))?;

    sqlx::query("DELETE FROM uploads WHERE id = ?")
        .bind(&upload_id)
        .execute(&state.pool)
        .await
        .map_err(|err| db_error(err, rid))?;

    let has_thumb: bool = sqlx::query_scalar::<_, i64>("SELECT 1 FROM thumbs WHERE sha256 = ?")
        .bind(&sha)
        .fetch_optional(&state.pool)
        .await
        .map_err(|err| db_error(err, rid))?
        .is_some();

    let attachment = Attachment::from_parts(
        AttachmentData {
            id: attachment_id,
            name: upload.name,
            mime: upload.mime,
            size: upload.size,
            kind: kind.to_string(),
            width,
            height,
            duration_ms,
            waveform,
            blob_sha: sha,
        },
        true,
        has_thumb,
        true,
    );

    Ok((
        StatusCode::CREATED,
        Json(serde_json::json!({ "attachment": attachment })),
    )
        .into_response())
}

/// `DELETE /api/v1/uploads/{id}`
async fn delete_upload(
    State(state): State<AppState>,
    auth: AuthUser,
    UrlPath(upload_id): UrlPath<String>,
) -> Result<StatusCode, AppError> {
    let rid = &auth.request_id;
    let deleted = sqlx::query("DELETE FROM uploads WHERE id = ? AND user_id = ?")
        .bind(&upload_id)
        .bind(&auth.user.id)
        .execute(&state.pool)
        .await
        .map_err(|err| db_error(err, rid))?
        .rows_affected();
    if deleted == 0 {
        return Err(AppError::not_found(rid.clone()));
    }
    let _ = tokio::fs::remove_file(state.storage.part_path(&upload_id)).await;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/v1/attachments/{id}`
async fn get_attachment(
    State(state): State<AppState>,
    auth: AuthUser,
    UrlPath(id): UrlPath<String>,
) -> Result<Json<serde_json::Value>, AppError> {
    let rid = &auth.request_id;
    let row: Option<AttachmentRow> = sqlx::query_as(
        "SELECT id, message_id, owner_id, blob_sha, name, mime, size, kind, width, height, duration_ms, waveform \
         FROM attachments WHERE id = ?",
    )
    .bind(&id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|err| db_error(err, rid))?;
    let Some(row) = row else {
        return Err(AppError::not_found(rid.clone()));
    };

    if !attachment_visible(&state.pool, &row, &auth.user.id)
        .await
        .map_err(|err| db_error(err, rid))?
    {
        return Err(AppError::not_found(rid.clone()));
    }

    let blob_meta: Option<i64> = sqlx::query_scalar("SELECT 1 FROM blobs WHERE sha256 = ?")
        .bind(&row.blob_sha)
        .fetch_optional(&state.pool)
        .await
        .map_err(|err| db_error(err, rid))?;
    let file_exists = tokio::fs::try_exists(state.storage.blob_path(&row.blob_sha))
        .await
        .unwrap_or(false);
    let has_thumb = if row.kind == "image" {
        sqlx::query_scalar::<_, i64>("SELECT 1 FROM thumbs WHERE sha256 = ?")
            .bind(&row.blob_sha)
            .fetch_optional(&state.pool)
            .await
            .map_err(|err| db_error(err, rid))?
            .is_some()
    } else {
        false
    };

    let attachment =
        Attachment::from_parts(row.into_data(), blob_meta.is_some(), has_thumb, file_exists);
    Ok(Json(serde_json::json!({ "attachment": attachment })))
}

/// `GET /api/v1/blobs/{sha}`
async fn get_blob(
    State(state): State<AppState>,
    auth: AuthUser,
    UrlPath(sha): UrlPath<String>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let rid = &auth.request_id;
    if !valid_sha(&sha) {
        return Err(AppError::not_found(rid.clone()));
    }

    let access: Option<(String, String)> = sqlx::query_as(
        "SELECT a.kind, a.name FROM attachments a \
         LEFT JOIN messages m ON m.id = a.message_id \
         LEFT JOIN conversation_members cm \
           ON cm.conversation_id = m.conversation_id AND cm.user_id = ? \
         WHERE a.blob_sha = ? \
           AND (a.owner_id = ? OR (a.message_id IS NOT NULL AND cm.user_id IS NOT NULL)) \
         ORDER BY CASE WHEN a.kind = 'file' THEN 0 ELSE 1 END, a.created_at DESC LIMIT 1",
    )
    .bind(&auth.user.id)
    .bind(&sha)
    .bind(&auth.user.id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|err| db_error(err, rid))?;
    let Some((kind, name)) = access else {
        return Err(AppError::not_found(rid.clone()));
    };

    let blob: Option<(String, i64, Option<i64>)> =
        sqlx::query_as("SELECT mime, size, expires_at FROM blobs WHERE sha256 = ?")
            .bind(&sha)
            .fetch_optional(&state.pool)
            .await
            .map_err(|err| db_error(err, rid))?;
    let Some((mime, size, expires_at)) = blob else {
        return Err(AppError::blob_expired(rid.clone()));
    };
    if expires_at.is_some_and(|value| value <= now_ms()) {
        return Err(AppError::blob_expired(rid.clone()));
    }

    let path = state.storage.blob_path(&sha);
    if !tokio::fs::try_exists(&path).await.unwrap_or(false) {
        return Err(AppError::blob_expired(rid.clone()));
    }

    let range = headers
        .get(RANGE)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let response = serve_file(
        &path,
        &mime,
        u64::try_from(size).unwrap_or(0),
        range.as_deref(),
        Some((&kind, &name)),
        Some(&sha),
    )
    .await
    .map_err(|err| db_error(sqlx::Error::Io(err), rid))?;
    if response.status() != StatusCode::RANGE_NOT_SATISFIABLE {
        touch_blob(&state.pool, &sha)
            .await
            .map_err(|err| db_error(err, rid))?;
    }
    Ok(response)
}

/// `GET /api/v1/thumbs/{sha}`
async fn get_thumb(
    State(state): State<AppState>,
    auth: AuthUser,
    UrlPath(sha): UrlPath<String>,
) -> Result<Response, AppError> {
    let rid = &auth.request_id;
    if !valid_sha(&sha) {
        return Err(AppError::not_found(rid.clone()));
    }

    let allowed: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM attachments a \
         LEFT JOIN messages m ON m.id = a.message_id \
         LEFT JOIN conversation_members cm \
           ON cm.conversation_id = m.conversation_id AND cm.user_id = ? \
         WHERE a.blob_sha = ? \
           AND (a.owner_id = ? OR (a.message_id IS NOT NULL AND cm.user_id IS NOT NULL)) \
         LIMIT 1",
    )
    .bind(&auth.user.id)
    .bind(&sha)
    .bind(&auth.user.id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|err| db_error(err, rid))?;
    if allowed.is_none() {
        return Err(AppError::not_found(rid.clone()));
    }

    let mut thumb: Option<(i64,)> = sqlx::query_as("SELECT size FROM thumbs WHERE sha256 = ?")
        .bind(&sha)
        .fetch_optional(&state.pool)
        .await
        .map_err(|err| db_error(err, rid))?;

    // Старые картинки (например, GIF из Giphy) могли сохраниться без превью:
    // делаем его на первом запросе, чтобы клиент не показывал битую плитку.
    if thumb.is_none() {
        let mime: Option<String> = sqlx::query_scalar("SELECT mime FROM blobs WHERE sha256 = ?")
            .bind(&sha)
            .fetch_optional(&state.pool)
            .await
            .map_err(|err| db_error(err, rid))?;
        if mime
            .as_deref()
            .is_some_and(|value| value.starts_with("image/"))
        {
            let blob_path = state.storage.blob_path(&sha);
            if ensure_thumb(&state.pool, &state.storage, &sha, &blob_path).await {
                thumb = sqlx::query_as("SELECT size FROM thumbs WHERE sha256 = ?")
                    .bind(&sha)
                    .fetch_optional(&state.pool)
                    .await
                    .map_err(|err| db_error(err, rid))?;
            }
        }
    }

    let Some((size,)) = thumb else {
        return Err(AppError::not_found(rid.clone()));
    };

    let path = state.storage.thumb_path(&sha);
    if !tokio::fs::try_exists(&path).await.unwrap_or(false) {
        return Err(AppError::blob_expired(rid.clone()));
    }

    touch_blob(&state.pool, &sha)
        .await
        .map_err(|err| db_error(err, rid))?;

    let etag = format!("{sha}-thumb");
    serve_file(
        &path,
        "image/jpeg",
        u64::try_from(size).unwrap_or(0),
        None,
        None,
        Some(&etag),
    )
    .await
    .map_err(|err| db_error(err.into(), rid))
}

/// Владелец видит непривязанное вложение; привязанное — участник беседы.
async fn attachment_visible(
    pool: &SqlitePool,
    row: &AttachmentRow,
    user_id: &str,
) -> Result<bool, sqlx::Error> {
    if row.owner_id == user_id {
        return Ok(true);
    }
    let Some(message_id) = row.message_id.as_deref() else {
        return Ok(false);
    };
    let member: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM messages m JOIN conversation_members cm \
         ON cm.conversation_id = m.conversation_id \
         WHERE m.id = ? AND cm.user_id = ?",
    )
    .bind(message_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    Ok(member.is_some())
}

async fn touch_blob(pool: &SqlitePool, sha: &str) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE blobs SET last_access_at = ? WHERE sha256 = ?")
        .bind(now_ms())
        .bind(sha)
        .execute(pool)
        .await?;
    Ok(())
}

/// Отдаёт файл целиком или куском `Range`.
async fn serve_file(
    path: &Path,
    mime: &str,
    len: u64,
    range: Option<&str>,
    disposition: Option<(&str, &str)>,
    etag: Option<&str>,
) -> std::io::Result<Response> {
    let selected = match range {
        Some(value) => match parse_range(value, len) {
            Ok(selected) => selected,
            Err(()) => {
                return Response::builder()
                    .status(StatusCode::RANGE_NOT_SATISFIABLE)
                    .header(CONTENT_RANGE, format!("bytes */{len}"))
                    .body(Body::empty())
                    .map_err(std::io::Error::other);
            }
        },
        None => None,
    };

    let (status, bytes, content_range) = if let Some((start, end)) = selected {
        let count = end - start + 1;
        let mut file = tokio::fs::File::open(path).await?;
        file.seek(SeekFrom::Start(start)).await?;
        let mut bytes = Vec::with_capacity(usize::try_from(count).unwrap_or(0));
        file.take(count).read_to_end(&mut bytes).await?;
        (
            StatusCode::PARTIAL_CONTENT,
            bytes,
            Some(format!("bytes {start}-{end}/{len}")),
        )
    } else {
        (StatusCode::OK, tokio::fs::read(path).await?, None)
    };

    let mut response = Response::builder()
        .status(status)
        .header(CONTENT_TYPE, mime)
        .header(CACHE_CONTROL, "private, max-age=86400")
        .header(ACCEPT_RANGES, "bytes")
        .header("x-content-type-options", "nosniff")
        .header(CONTENT_LENGTH, bytes.len().to_string());
    if let Some(value) = content_range {
        response = response.header(CONTENT_RANGE, value);
    }
    if let Some(etag) = etag {
        response = response.header(ETAG, format!("\"{etag}\""));
    }
    if let Some((kind, name)) = disposition {
        let mode = if kind == "file" {
            "attachment"
        } else {
            "inline"
        };
        response = response.header(
            CONTENT_DISPOSITION,
            format!("{mode}; filename*=UTF-8''{}", encode_filename(name)),
        );
    }
    response
        .body(Body::from(bytes))
        .map_err(std::io::Error::other)
}

/// Разбирает один диапазон `bytes=…`; `Err` — 416.
fn parse_range(header: &str, len: u64) -> Result<Option<(u64, u64)>, ()> {
    let spec = header.strip_prefix("bytes=").ok_or(())?.trim();
    if spec.contains(',') || spec.is_empty() || len == 0 {
        return Err(());
    }
    let (start_raw, end_raw) = spec.split_once('-').ok_or(())?;
    if start_raw.is_empty() {
        let suffix: u64 = end_raw.parse().map_err(|_| ())?;
        if suffix == 0 {
            return Err(());
        }
        return Ok(Some((len.saturating_sub(suffix), len - 1)));
    }
    let start: u64 = start_raw.parse().map_err(|_| ())?;
    if start >= len {
        return Err(());
    }
    let end = if end_raw.is_empty() {
        len - 1
    } else {
        end_raw.parse::<u64>().map_err(|_| ())?.min(len - 1)
    };
    if end < start {
        return Err(());
    }
    Ok(Some((start, end)))
}

fn encode_filename(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for byte in name.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= MAX_NAME && !name.chars().any(|ch| ch.is_control())
}

pub(crate) fn valid_sha(sha: &str) -> bool {
    sha.len() == 64 && sha.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn kind_for_mime(mime: &str) -> &'static str {
    if mime.starts_with("image/") {
        "image"
    } else if mime.starts_with("video/") {
        "video"
    } else if mime.starts_with("audio/") {
        "audio"
    } else {
        "file"
    }
}

/// M21: метаданные голосового. Для не-аудио параметры игнорируются.
fn audio_metadata(
    kind: &str,
    duration_ms: Option<i64>,
    waveform: Option<Vec<i64>>,
    request_id: &RequestId,
) -> Result<(Option<i64>, Option<Vec<i64>>), AppError> {
    if kind != "audio" {
        return Ok((None, None));
    }
    if duration_ms.is_some_and(|value| !(0..=MAX_AUDIO_DURATION_MS).contains(&value)) {
        return Err(AppError::validation_failed(request_id.clone()));
    }
    if waveform.as_ref().is_some_and(|points| {
        points.len() > MAX_WAVEFORM_POINTS || points.iter().any(|point| !(0..=100).contains(point))
    }) {
        return Err(AppError::validation_failed(request_id.clone()));
    }
    Ok((duration_ms, waveform))
}

/// Проверка сигнатуры по первым байтам файла.
fn signature_matches(mime: &str, head: &[u8]) -> bool {
    match mime {
        "image/jpeg" => head.starts_with(&[0xFF, 0xD8, 0xFF]),
        "image/png" => head.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]),
        "image/webp" => head.len() >= 12 && &head[..4] == b"RIFF" && &head[8..12] == b"WEBP",
        "image/gif" => head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a"),
        "video/mp4" => head.len() >= 8 && &head[4..8] == b"ftyp",
        "video/webm" => head.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]),
        "audio/webm" => head.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]),
        "audio/ogg" => head.starts_with(b"OggS"),
        "audio/mpeg" => {
            head.starts_with(b"ID3")
                || (head.len() >= 2 && head[0] == 0xFF && head[1] & 0xE0 == 0xE0)
        }
        "audio/mp4" => head.len() >= 8 && &head[4..8] == b"ftyp",
        "audio/wav" => head.len() >= 12 && &head[..4] == b"RIFF" && &head[8..12] == b"WAVE",
        "audio/aac" => head.len() >= 2 && head[0] == 0xFF && head[1] & 0xF0 == 0xF0,
        "audio/flac" => head.starts_with(b"fLaC"),
        "application/pdf" => head.starts_with(b"%PDF-"),
        "application/zip" => {
            head.starts_with(b"PK\x03\x04")
                || head.starts_with(b"PK\x05\x06")
                || head.starts_with(b"PK\x07\x08")
        }
        "text/plain" => !head.contains(&0),
        "application/octet-stream" => !is_executable(head),
        _ => false,
    }
}

fn is_executable(head: &[u8]) -> bool {
    head.starts_with(b"MZ")
        || head.starts_with(b"\x7FELF")
        || head.starts_with(&[0xFE, 0xED, 0xFA, 0xCE])
        || head.starts_with(&[0xFE, 0xED, 0xFA, 0xCF])
        || head.starts_with(&[0xCE, 0xFA, 0xED, 0xFE])
        || head.starts_with(&[0xCF, 0xFA, 0xED, 0xFE])
        || head.starts_with(&[0xCA, 0xFE, 0xBA, 0xBE])
}

async fn hash_file(path: &Path) -> std::io::Result<(String, Vec<u8>)> {
    let mut file = tokio::fs::File::open(path).await?;
    let mut hasher = Sha256::new();
    let mut head = Vec::with_capacity(HEADER_BYTES);
    let mut buf = vec![0_u8; 64 * 1024];
    loop {
        let read = file.read(&mut buf).await?;
        if read == 0 {
            break;
        }
        if head.len() < HEADER_BYTES {
            let take = (HEADER_BYTES - head.len()).min(read);
            head.extend_from_slice(&buf[..take]);
        }
        hasher.update(&buf[..read]);
    }
    Ok((format!("{:x}", hasher.finalize()), head))
}

struct ThumbInfo {
    original_width: i64,
    original_height: i64,
    width: i64,
    height: i64,
    size: i64,
}

/// Превью для уже сохранённого блоба: создаёт JPEG 320 px, если его ещё нет.
/// Возвращает `false`, если файла нет или картинка не читается.
pub(crate) async fn ensure_thumb(
    pool: &sqlx::SqlitePool,
    storage: &Storage,
    sha: &str,
    blob_path: &Path,
) -> bool {
    let target = storage.thumb_path(sha);
    if tokio::fs::try_exists(&target).await.unwrap_or(false) {
        return true;
    }

    let source = blob_path.to_path_buf();
    let output = target.clone();
    let info = tokio::task::spawn_blocking(move || generate_thumb(&source, &output))
        .await
        .ok()
        .flatten();

    let Some(info) = info else {
        return false;
    };

    let now = now_ms();
    sqlx::query(
        "INSERT INTO thumbs (sha256, size, width, height, created_at) \
         VALUES (?, ?, ?, ?, ?) ON CONFLICT(sha256) DO NOTHING",
    )
    .bind(sha)
    .bind(info.size)
    .bind(info.width)
    .bind(info.height)
    .bind(now)
    .execute(pool)
    .await
    .is_ok()
}

/// Превью: длинная сторона 320, JPEG q=80, прозрачность — на белом.
fn generate_thumb(source: &Path, target: &Path) -> Option<ThumbInfo> {
    let bytes = std::fs::read(source).ok()?;
    let image = image::load_from_memory(&bytes).ok()?;
    let (original_width, original_height) = (image.width(), image.height());
    if original_width == 0 || original_height == 0 {
        return None;
    }

    let scale = f64::from(THUMB_SIDE) / f64::from(original_width.max(original_height));
    let width = (f64::from(original_width) * scale).round().max(1.0) as u32;
    let height = (f64::from(original_height) * scale).round().max(1.0) as u32;
    let resized = image.resize_exact(width, height, image::imageops::FilterType::Lanczos3);
    let rgba = resized.to_rgba8();
    let mut rgb = image::RgbImage::new(width, height);
    for (x, y, pixel) in rgba.enumerate_pixels() {
        let alpha = u32::from(pixel[3]);
        let blend =
            |channel: u8| ((u32::from(channel) * alpha + 255 * (255 - alpha)) / 255).min(255) as u8;
        rgb.put_pixel(
            x,
            y,
            image::Rgb([blend(pixel[0]), blend(pixel[1]), blend(pixel[2])]),
        );
    }

    let mut out = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, THUMB_QUALITY);
    encoder
        .encode_image(&image::DynamicImage::ImageRgb8(rgb))
        .ok()?;
    std::fs::write(target, &out).ok()?;

    Some(ThumbInfo {
        original_width: i64::from(original_width),
        original_height: i64::from(original_height),
        width: i64::from(width),
        height: i64::from(height),
        size: i64::try_from(out.len()).unwrap_or(i64::MAX),
    })
}

/// Кадр видео через `ffmpeg`: `-ss 1` (файл короче секунды — повтор с `-ss 0`),
/// один кадр, ширина 320. Best-effort: `Err` — вызывающий пишет warn и живёт дальше,
/// поэтому сервер и тесты работают без установленного ffmpeg.
fn generate_video_thumb(source: &Path, target: &Path) -> Result<ThumbInfo, String> {
    let scale = format!("scale={THUMB_SIDE}:-2");
    let mut last_error = String::new();
    for seek in ["1", "0"] {
        let output = std::process::Command::new("ffmpeg")
            .args(["-nostdin", "-y", "-loglevel", "error", "-ss", seek, "-i"])
            .arg(source)
            .args(["-frames:v", "1", "-vf", scale.as_str(), "-q:v", "5"])
            .arg(target)
            .output()
            .map_err(|err| format!("ffmpeg not started: {err}"))?;
        if output.status.success() {
            let frame = image_dimensions(target)
                .ok_or_else(|| "ffmpeg produced no readable frame".to_string())
                .and_then(|(width, height)| {
                    let size = std::fs::metadata(target)
                        .map_err(|err| format!("thumb stat: {err}"))?
                        .len();
                    let size = i64::try_from(size).map_err(|_| "thumb too large".to_string())?;
                    if size == 0 {
                        return Err("ffmpeg produced an empty frame".to_string());
                    }
                    Ok(ThumbInfo {
                        original_width: width,
                        original_height: height,
                        width,
                        height,
                        size,
                    })
                });
            match frame {
                Ok(info) => return Ok(info),
                Err(err) => last_error = err,
            }
            let _ = std::fs::remove_file(target);
            continue;
        }
        last_error = String::from_utf8_lossy(&output.stderr).trim().to_string();
        if last_error.is_empty() {
            last_error = format!("ffmpeg exited with {}", output.status);
        }
    }
    let _ = std::fs::remove_file(target);
    Err(last_error)
}

fn image_dimensions(path: &Path) -> Option<(i64, i64)> {
    let bytes = std::fs::read(path).ok()?;
    let reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let (width, height) = reader.into_dimensions().ok()?;
    Some((i64::from(width), i64::from(height)))
}

/// Свободное место на диске, где лежат каталоги блобов.
fn available_space(path: &Path) -> Option<u64> {
    let disks = sysinfo::Disks::new_with_refreshed_list();
    let mut target = path
        .canonicalize()
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .to_lowercase();
    // Windows canonicalize возвращает verbatim-путь `\\?\C:\…`.
    if let Some(stripped) = target.strip_prefix(r"\\?\") {
        target = stripped.to_string();
    }
    disks
        .list()
        .iter()
        .filter(|disk| target.starts_with(&disk.mount_point().to_string_lossy().to_lowercase()))
        .max_by_key(|disk| disk.mount_point().as_os_str().len())
        .map(sysinfo::Disk::available_space)
}

fn db_error(err: sqlx::Error, request_id: &RequestId) -> AppError {
    tracing::error!(error = %err, "files database error");
    AppError::internal(request_id.clone())
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
        })
}

/// Запускает очистку раз в 15 минут: блобы по TTL/GIF-сроку и брошенные загрузки.
pub fn spawn_cleanup(pool: SqlitePool, storage: Storage) {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(15 * 60));
        loop {
            ticker.tick().await;
            match cleanup_once(&pool, &storage).await {
                Ok((blobs, uploads)) if blobs > 0 || uploads > 0 => {
                    tracing::info!(blobs, uploads, "expired files cleaned up");
                }
                Ok(_) => {}
                Err(err) => tracing::warn!(error = %err, "file cleanup failed"),
            }
            match crate::db::retention_cleanup(&pool, now_ms()).await {
                Ok(counts)
                    if counts.sessions > 0
                        || counts.invites > 0
                        || counts.contact_codes > 0
                        || counts.audit > 0 =>
                {
                    tracing::info!(
                        sessions = counts.sessions,
                        invites = counts.invites,
                        contact_codes = counts.contact_codes,
                        audit = counts.audit,
                        "expired records cleaned up"
                    );
                }
                Ok(_) => {}
                Err(err) => tracing::warn!(error = %err, "retention cleanup failed"),
            }
        }
    });
}

/// Удаляет старые блобы и незавершённые загрузки. Возвращает счётчики.
async fn cleanup_once(pool: &SqlitePool, storage: &Storage) -> Result<(usize, usize), sqlx::Error> {
    let now = now_ms();
    let cutoff = now - BLOB_TTL_MS;

    let mut blobs_removed = 0;
    loop {
        let expired: Vec<String> = sqlx::query_scalar(
            "SELECT sha256 FROM blobs \
             WHERE last_access_at < ? OR (expires_at IS NOT NULL AND expires_at <= ?) \
             LIMIT ?",
        )
        .bind(cutoff)
        .bind(now)
        .bind(CLEANUP_BATCH)
        .fetch_all(pool)
        .await?;
        if expired.is_empty() {
            break;
        }

        for sha in expired {
            // M24: блоб, на который ссылается стикер, — часть личного
            // хранилища пользователя. TTL его не трогает: файл и превью
            // остаются, пока стикер существует.
            let sticker_ref: i64 =
                sqlx::query_scalar("SELECT COUNT(*) FROM stickers WHERE blob_sha = ?")
                    .bind(&sha)
                    .fetch_one(pool)
                    .await?;
            if sticker_ref > 0 {
                sqlx::query(
                    "UPDATE blobs SET last_access_at = ?, expires_at = NULL WHERE sha256 = ?",
                )
                .bind(now)
                .bind(&sha)
                .execute(pool)
                .await?;
                continue;
            }

            let mut removed = false;
            if tokio::fs::remove_file(storage.blob_path(&sha))
                .await
                .is_ok()
            {
                removed = true;
            }
            if tokio::fs::remove_file(storage.thumb_path(&sha))
                .await
                .is_ok()
            {
                removed = true;
            }
            sqlx::query("DELETE FROM thumbs WHERE sha256 = ?")
                .bind(&sha)
                .execute(pool)
                .await?;

            let referenced: i64 =
                sqlx::query_scalar("SELECT COUNT(*) FROM attachments WHERE blob_sha = ?")
                    .bind(&sha)
                    .fetch_one(pool)
                    .await?;
            if referenced == 0 {
                sqlx::query("DELETE FROM blobs WHERE sha256 = ?")
                    .bind(&sha)
                    .execute(pool)
                    .await?;
            } else {
                // Метаданные вложения остаются: файл уже удалён, отдача даст 410.
                // Отметка времени сдвигается, а срок GIF сбрасывается, чтобы не
                // сканировать один и тот же блоб каждые 15 минут.
                sqlx::query(
                    "UPDATE blobs SET last_access_at = ?, expires_at = NULL WHERE sha256 = ?",
                )
                .bind(now)
                .bind(&sha)
                .execute(pool)
                .await?;
            }
            if removed {
                blobs_removed += 1;
            }
        }
    }

    let upload_cutoff = now - UPLOAD_TTL_MS;
    let mut uploads_removed = 0;
    loop {
        let stale: Vec<String> =
            sqlx::query_scalar("SELECT id FROM uploads WHERE created_at < ? LIMIT ?")
                .bind(upload_cutoff)
                .bind(CLEANUP_BATCH)
                .fetch_all(pool)
                .await?;
        if stale.is_empty() {
            break;
        }
        for id in stale {
            let _ = tokio::fs::remove_file(storage.part_path(&id)).await;
            sqlx::query("DELETE FROM uploads WHERE id = ?")
                .bind(&id)
                .execute(pool)
                .await?;
            uploads_removed += 1;
        }
    }

    Ok((blobs_removed, uploads_removed))
}
