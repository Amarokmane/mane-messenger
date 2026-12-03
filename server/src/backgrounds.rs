//! Предустановленные фоны внешнего вида.
//!
//! Контракт: Docs/CONTRACT.md §5 (внешний вид). SVG встроены через
//! `include_str!`, поэтому работают в контейнере без копирования ассетов.

use axum::{
    body::Body,
    extract::Path as PathParam,
    http::{
        header::{CACHE_CONTROL, CONTENT_TYPE, ETAG, IF_NONE_MATCH},
        HeaderMap, StatusCode,
    },
    response::Response,
    routing::get,
    Extension, Router,
};
use serde::Serialize;

use crate::{
    auth::{self, AuthUser},
    error::{AppError, RequestId},
    http::AppState,
};

/// Предустановки кэшируются навсегда: содержимое меняется только с релизом.
const BACKGROUND_CACHE_CONTROL: &str = "public, max-age=31536000, immutable";
/// Ширина и высота всех предустановленных фонов.
const BACKGROUND_WIDTH: u32 = 1920;
const BACKGROUND_HEIGHT: u32 = 1080;

struct Preset {
    id: &'static str,
    name: &'static str,
    svg: &'static str,
}

/// Список отсортирован по `id` — порядок отдачи в API.
const PRESETS: [Preset; 6] = [
    Preset {
        id: "aurora",
        name: "Аврора",
        svg: include_str!("../assets/backgrounds/aurora.svg"),
    },
    Preset {
        id: "dusk",
        name: "Сумерки",
        svg: include_str!("../assets/backgrounds/dusk.svg"),
    },
    Preset {
        id: "forest",
        name: "Лес",
        svg: include_str!("../assets/backgrounds/forest.svg"),
    },
    Preset {
        id: "mono",
        name: "Моно",
        svg: include_str!("../assets/backgrounds/mono.svg"),
    },
    Preset {
        id: "ocean",
        name: "Океан",
        svg: include_str!("../assets/backgrounds/ocean.svg"),
    },
    Preset {
        id: "sand",
        name: "Дюны",
        svg: include_str!("../assets/backgrounds/sand.svg"),
    },
];

#[derive(Serialize)]
struct BackgroundItem {
    id: &'static str,
    name: &'static str,
    url: String,
    kind: &'static str,
    width: u32,
    height: u32,
}

#[derive(Serialize)]
struct BackgroundsResponse {
    items: Vec<BackgroundItem>,
}

/// Маршруты предустановленных фонов.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/appearance/backgrounds", get(list_backgrounds))
        .route("/api/v1/appearance/backgrounds/{id}", get(get_background))
}

/// `GET /api/v1/appearance/backgrounds` — каталог фонов.
async fn list_backgrounds(_auth: AuthUser) -> axum::Json<BackgroundsResponse> {
    let items = PRESETS
        .iter()
        .map(|preset| BackgroundItem {
            id: preset.id,
            name: preset.name,
            url: format!("/api/v1/appearance/backgrounds/{}", preset.id),
            kind: "image",
            width: BACKGROUND_WIDTH,
            height: BACKGROUND_HEIGHT,
        })
        .collect();

    axum::Json(BackgroundsResponse { items })
}

/// `GET /api/v1/appearance/backgrounds/{id}` — SVG с вечным кэшем.
async fn get_background(
    Extension(request_id): Extension<RequestId>,
    _auth: AuthUser,
    PathParam(id): PathParam<String>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let Some(preset) = PRESETS.iter().find(|preset| preset.id == id) else {
        return Err(AppError::not_found(request_id));
    };

    let etag = format!("\"{}\"", auth::sha256_hex(preset.svg));
    if headers
        .get(IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.trim() == etag)
    {
        return Response::builder()
            .status(StatusCode::NOT_MODIFIED)
            .header(CACHE_CONTROL, BACKGROUND_CACHE_CONTROL)
            .header(ETAG, etag)
            .body(Body::empty())
            .map_err(|_| AppError::internal(request_id));
    }

    Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, "image/svg+xml")
        .header(CACHE_CONTROL, BACKGROUND_CACHE_CONTROL)
        .header(ETAG, etag)
        .body(Body::from(preset.svg))
        .map_err(|_| AppError::internal(request_id))
}
