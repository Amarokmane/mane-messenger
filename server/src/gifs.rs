//! GIF через Giphy: поиск, прокси превью и сохранение вложения.
//!
//! Контракт: Docs/CONTRACT.md §5 «GIF», §6. Ключ `GIPHY_API_KEY` живёт
//! только на сервере; клиент ходит в Giphy только через эти эндпоинты.

use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use axum::{
    extract::{Path as UrlPath, Query, State},
    http::{
        header::{CACHE_CONTROL, CONTENT_TYPE, ETAG, IF_NONE_MATCH},
        HeaderMap, HeaderValue, StatusCode,
    },
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use ulid::Ulid;

use crate::{
    auth::AuthUser,
    error::{AppError, RequestId},
    files::{Attachment, AttachmentData, Storage},
    http::{ApiJson, AppState},
};

const GIPHY_API: &str = "https://api.giphy.com/v1/gifs";
const GIPHY_MEDIA: &str = "https://media.giphy.com/media";

/// Максимальная длина поискового запроса.
const MAX_QUERY_CHARS: usize = 50;
/// Лимит выдачи по умолчанию и границы `limit`.
const DEFAULT_LIMIT: u32 = 24;
const MAX_LIMIT: u32 = 50;
/// Кэш выдачи Giphy: 5 минут.
const CACHE_TTL: Duration = Duration::from_secs(5 * 60);
/// Предохранитель от неограниченного роста кэша.
const CACHE_MAX_ENTRIES: usize = 256;
/// Таймаут запроса к Giphy API.
const SEARCH_TIMEOUT: Duration = Duration::from_secs(8);
/// Предел ответа API поиска.
const SEARCH_MAX_BYTES: usize = 2 * 1024 * 1024;
/// Предел превью `giphy_s.gif`.
const PREVIEW_MAX_BYTES: usize = 2 * 1024 * 1024;
/// Таймаут скачивания превью.
const PREVIEW_TIMEOUT: Duration = Duration::from_secs(8);
/// Предел скачиваемого GIF.
const GIF_MAX_BYTES: usize = 8 * 1024 * 1024;
/// Таймаут скачивания GIF.
const GIF_TIMEOUT: Duration = Duration::from_secs(15);

/// Один результат поиска (Docs/CONTRACT.md §5).
#[derive(Debug, Clone, Serialize)]
pub(crate) struct GifItem {
    id: String,
    title: String,
    preview_url: String,
    width: i64,
    height: i64,
}

struct CacheEntry {
    expires: Instant,
    items: Vec<GifItem>,
}

/// Кэш выдачи Giphy в памяти по паре `(q, limit)`.
#[derive(Default)]
pub(crate) struct GifCache {
    entries: Mutex<HashMap<(String, u32), CacheEntry>>,
}

impl GifCache {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    fn get(&self, key: &(String, u32)) -> Option<Vec<GifItem>> {
        let now = Instant::now();
        let mut entries = self.entries.lock().unwrap_or_else(|err| err.into_inner());
        match entries.get(key) {
            Some(entry) if entry.expires > now => Some(entry.items.clone()),
            Some(_) => {
                entries.remove(key);
                None
            }
            None => None,
        }
    }

    fn put(&self, key: (String, u32), items: Vec<GifItem>) {
        let now = Instant::now();
        let mut entries = self.entries.lock().unwrap_or_else(|err| err.into_inner());
        if entries.len() >= CACHE_MAX_ENTRIES {
            entries.retain(|_, entry| entry.expires > now);
            if entries.len() >= CACHE_MAX_ENTRIES {
                entries.clear();
            }
        }
        entries.insert(
            key,
            CacheEntry {
                expires: now + CACHE_TTL,
                items,
            },
        );
    }
}

/// Маршруты GIF.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/gifs/search", get(search))
        .route("/api/v1/gifs/{id}/preview", get(preview))
        .route("/api/v1/gifs", post(create))
}

#[derive(Debug, Deserialize)]
struct SearchParams {
    q: Option<String>,
    limit: Option<String>,
}

#[derive(Debug, Deserialize)]
struct CreateGifRequest {
    id: String,
}

#[derive(Debug, Deserialize)]
struct GiphyResponse {
    data: Vec<GiphyGif>,
}

#[derive(Debug, Deserialize)]
struct GiphyGif {
    id: String,
    #[serde(default)]
    title: String,
    images: GiphyImages,
}

#[derive(Debug, Deserialize)]
struct GiphyImages {
    original: Option<GiphyImage>,
    fixed_width: Option<GiphyImage>,
}

#[derive(Debug, Deserialize)]
struct GiphyImage {
    width: Option<Dim>,
    height: Option<Dim>,
}

/// Giphy отдаёт размеры то числом, то строкой.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Dim {
    Int(i64),
    Text(String),
}

impl Dim {
    fn value(&self) -> i64 {
        match self {
            Self::Int(value) => *value,
            Self::Text(text) => text.parse().unwrap_or(0),
        }
    }
}

/// `GET /api/v1/gifs/search?q=&limit=24`
async fn search(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(params): Query<SearchParams>,
) -> Result<Json<serde_json::Value>, AppError> {
    let rid = &auth.request_id;

    let limit = match params.limit.as_deref() {
        None | Some("") => DEFAULT_LIMIT,
        Some(raw) => match raw.parse::<u32>() {
            Ok(limit) if (1..=MAX_LIMIT).contains(&limit) => limit,
            _ => return Err(AppError::validation_failed(rid.clone())),
        },
    };

    let query = params.q.unwrap_or_default();
    let query = query.trim();
    let query: String = query.chars().take(MAX_QUERY_CHARS).collect();
    let query = query.trim().to_string();

    let key = state
        .config
        .giphy_api_key
        .as_deref()
        .ok_or_else(|| AppError::gif_unavailable(rid.clone()))?;

    let cache_key = (query.clone(), limit);
    if let Some(items) = state.gif_cache.get(&cache_key) {
        return Ok(Json(serde_json::json!({ "items": items })));
    }

    let endpoint = if query.is_empty() {
        format!("{GIPHY_API}/trending")
    } else {
        format!("{GIPHY_API}/search")
    };
    let mut request = state.http.get(endpoint).query(&[
        ("api_key", key.to_string()),
        ("limit", limit.to_string()),
        ("rating", "pg-13".to_string()),
    ]);
    if !query.is_empty() {
        request = request.query(&[("q", query.clone())]);
    }

    let response = request
        .timeout(SEARCH_TIMEOUT)
        .send()
        .await
        .map_err(|err| {
            tracing::warn!(error = %err.without_url(), "giphy search request failed");
            AppError::gif_upstream(rid.clone())
        })?;
    if !response.status().is_success() {
        tracing::warn!(status = %response.status(), "giphy search returned error");
        return Err(AppError::gif_upstream(rid.clone()));
    }

    let body = read_limited(response, SEARCH_MAX_BYTES, rid).await?;
    let payload: GiphyResponse = serde_json::from_slice(&body).map_err(|err| {
        tracing::warn!(error = %err, "giphy search response is malformed");
        AppError::gif_upstream(rid.clone())
    })?;

    let items: Vec<GifItem> = payload
        .data
        .into_iter()
        .filter_map(|gif| {
            let image = gif.images.original.or(gif.images.fixed_width)?;
            let width = image.width.as_ref().map_or(0, Dim::value);
            let height = image.height.as_ref().map_or(0, Dim::value);
            Some(GifItem {
                preview_url: format!("/api/v1/gifs/{}/preview?v=2", gif.id),
                id: gif.id,
                title: gif.title,
                width,
                height,
            })
        })
        .collect();

    state.gif_cache.put(cache_key, items.clone());
    Ok(Json(serde_json::json!({ "items": items })))
}

/// `GET /api/v1/gifs/{id}/preview`
async fn preview(
    State(state): State<AppState>,
    auth: AuthUser,
    UrlPath(id): UrlPath<String>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let rid = &auth.request_id;
    validate_gif_id(&id, rid)?;
    if state.config.giphy_api_key.is_none() {
        return Err(AppError::gif_unavailable(rid.clone()));
    }

    let url = format!("{GIPHY_MEDIA}/{id}/200w.gif");
    let response = state
        .http
        .get(url)
        .timeout(PREVIEW_TIMEOUT)
        .send()
        .await
        .map_err(|err| {
            tracing::warn!(error = %err, gif = %id, "giphy preview request failed");
            AppError::gif_upstream(rid.clone())
        })?;
    if !response.status().is_success() {
        return Err(AppError::gif_upstream(rid.clone()));
    }

    let bytes = read_limited(response, PREVIEW_MAX_BYTES, rid).await?;
    if !is_gif(&bytes) {
        return Err(AppError::gif_upstream(rid.clone()));
    }

    let etag = sha256_hex(&bytes);
    let quoted = format!("\"{etag}\"");
    if headers
        .get(IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value == quoted)
    {
        return Ok(StatusCode::NOT_MODIFIED.into_response());
    }

    let mut response = (StatusCode::OK, bytes).into_response();
    let out = response.headers_mut();
    out.insert(CONTENT_TYPE, HeaderValue::from_static("image/gif"));
    out.insert(
        CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=3600"),
    );
    out.insert(
        ETAG,
        HeaderValue::from_str(&quoted).unwrap_or(HeaderValue::from_static("\"\"")),
    );
    Ok(response)
}

/// `POST /api/v1/gifs` `{id}` — скачивает GIF и создаёт вложение.
async fn create(
    State(state): State<AppState>,
    auth: AuthUser,
    ApiJson(body): ApiJson<CreateGifRequest>,
) -> Result<Response, AppError> {
    let rid = &auth.request_id;
    validate_gif_id(&body.id, rid)?;
    if state.config.giphy_api_key.is_none() {
        return Err(AppError::gif_unavailable(rid.clone()));
    }

    // Оригинал у Giphy часто больше 8 МиБ. Пробуем по убыванию качества:
    // downsized → 200w → original. Первый вариант, который влез, и сохраняем.
    let mut chosen: Option<Vec<u8>> = None;
    let mut last_error: Option<AppError> = None;

    for variant in ["downsized.gif", "200w.gif", "giphy.gif"] {
        let url = format!("{GIPHY_MEDIA}/{}/{variant}", body.id);
        let response = match state.http.get(url).timeout(GIF_TIMEOUT).send().await {
            Ok(response) if response.status().is_success() => response,
            Ok(_) => continue,
            Err(err) => {
                tracing::warn!(error = %err, gif = %body.id, variant, "giphy gif request failed");
                continue;
            }
        };

        match read_limited(response, GIF_MAX_BYTES, rid).await {
            Ok(bytes) if is_gif(&bytes) => {
                chosen = Some(bytes);
                break;
            }
            Ok(_) => {
                tracing::warn!(gif = %body.id, variant, "giphy returned non-gif body");
            }
            Err(err) => {
                tracing::warn!(gif = %body.id, variant, "giphy gif too large or failed");
                last_error = Some(err);
            }
        }
    }

    let bytes = chosen.ok_or_else(|| {
        last_error.unwrap_or_else(|| AppError::gif_upstream(rid.clone()))
    })?;

    let attachment = save_gif_attachment(
        &state.pool,
        &state.storage,
        &auth.user.id,
        &body.id,
        &bytes,
        rid,
    )
    .await?;

    Ok((
        StatusCode::CREATED,
        Json(serde_json::json!({ "attachment": attachment })),
    )
        .into_response())
}

/// Сохраняет GIF в `blobs` и создаёт непривязанное вложение.
pub(crate) async fn save_gif_attachment(
    pool: &SqlitePool,
    storage: &Storage,
    owner_id: &str,
    gif_id: &str,
    bytes: &[u8],
    request_id: &RequestId,
) -> Result<Attachment, AppError> {
    if !is_gif(bytes) {
        return Err(AppError::validation_failed(request_id.clone()));
    }
    let (width, height) =
        gif_dimensions(bytes).ok_or_else(|| AppError::validation_failed(request_id.clone()))?;

    let sha = sha256_hex(bytes);
    storage.write_blob(&sha, bytes).await.map_err(|err| {
        tracing::error!(error = %err, "gif blob write failed");
        AppError::internal(request_id.clone())
    })?;

    let size =
        i64::try_from(bytes.len()).map_err(|_| AppError::payload_too_large(request_id.clone()))?;
    let now = now_ms();

    sqlx::query(
        "INSERT INTO blobs (sha256, size, mime, created_at, last_access_at) \
         VALUES (?, ?, 'image/gif', ?, ?) \
         ON CONFLICT(sha256) DO UPDATE SET last_access_at = excluded.last_access_at",
    )
    .bind(&sha)
    .bind(size)
    .bind(now)
    .bind(now)
    .execute(pool)
    .await
    .map_err(|err| {
        tracing::error!(error = %err, "gif blob insert failed");
        AppError::internal(request_id.clone())
    })?;

    // Превью из первого кадра: без него клиент показывает битую картинку с именем файла.
    let blob_path = storage.blob_path(&sha);
    let thumb_ready = crate::files::ensure_thumb(pool, storage, &sha, &blob_path).await;

    let attachment_id = Ulid::new().to_string();
    let name = format!("{gif_id}.gif");
    sqlx::query(
        "INSERT INTO attachments \
         (id, message_id, owner_id, blob_sha, name, mime, size, kind, width, height, duration_ms, created_at) \
         VALUES (?, NULL, ?, ?, ?, 'image/gif', ?, 'image', ?, ?, NULL, ?)",
    )
    .bind(&attachment_id)
    .bind(owner_id)
    .bind(&sha)
    .bind(&name)
    .bind(size)
    .bind(width)
    .bind(height)
    .bind(now)
    .execute(pool)
    .await
    .map_err(|err| {
        tracing::error!(error = %err, "gif attachment insert failed");
        AppError::internal(request_id.clone())
    })?;

    Ok(Attachment::from_parts(
        AttachmentData {
            id: attachment_id,
            name,
            mime: "image/gif".to_string(),
            size,
            kind: "image".to_string(),
            width: Some(width),
            height: Some(height),
            duration_ms: None,
            blob_sha: sha,
        },
        true,
        thumb_ready,
        true,
    ))
}

/// `id` — только `[A-Za-z0-9]{5,32}`.
fn validate_gif_id(id: &str, request_id: &RequestId) -> Result<(), AppError> {
    let valid = (5..=32).contains(&id.len()) && id.bytes().all(|byte| byte.is_ascii_alphanumeric());
    if valid {
        Ok(())
    } else {
        Err(AppError::validation_failed(request_id.clone()))
    }
}

fn is_gif(bytes: &[u8]) -> bool {
    bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")
}

/// Ширина и высота из заголовка GIF: little-endian u16 по смещениям 6 и 8.
fn gif_dimensions(bytes: &[u8]) -> Option<(i64, i64)> {
    let width = u16::from_le_bytes([*bytes.get(6)?, *bytes.get(7)?]);
    let height = u16::from_le_bytes([*bytes.get(8)?, *bytes.get(9)?]);
    (width > 0 && height > 0).then_some((i64::from(width), i64::from(height)))
}

/// Читает тело ответа с пределом; превышение — `413`, ошибка чтения — `502`.
async fn read_limited(
    mut response: reqwest::Response,
    limit: usize,
    request_id: &RequestId,
) -> Result<Vec<u8>, AppError> {
    if response
        .content_length()
        .is_some_and(|len| len > limit as u64)
    {
        return Err(AppError::payload_too_large(request_id.clone()));
    }

    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|err| {
        tracing::warn!(error = %err.without_url(), "giphy response read failed");
        AppError::gif_upstream(request_id.clone())
    })? {
        if bytes.len() + chunk.len() > limit {
            return Err(AppError::payload_too_large(request_id.clone()));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
        })
}
