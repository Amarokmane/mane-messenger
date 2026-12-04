//! HTTP-роутер, состояние приложения и общие middleware.

use std::{convert::Infallible, net::SocketAddr, sync::Arc, time::Duration, time::Instant};

use axum::{
    body::Body,
    extract::{
        ConnectInfo, DefaultBodyLimit, Extension, FromRequest, FromRequestParts, Request, State,
    },
    http::{header::HeaderName, request::Parts, HeaderValue, Method, Request as HttpRequest},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
    Json, Router,
};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use sqlx::SqlitePool;
use tokio::sync::Semaphore;
use tower::ServiceExt;
use tower_http::{
    limit::RequestBodyLimitLayer,
    services::{ServeDir, ServeFile},
    trace::{DefaultOnResponse, TraceLayer},
};
use tracing::Level;

use crate::{
    auth, backgrounds, chat,
    config::Config,
    error::{AppError, RequestId},
    events, files, gifs, invites, links, privacy, push,
    ratelimit::RateLimiter,
    stickers, users,
    ws::{self, Hub},
};

#[path = "admin.rs"]
pub mod admin;

const REQUEST_ID_HEADER: &str = "x-request-id";
/// Общий предел тела: чанк 4 МиБ плюс запас на заголовки. JSON-эндпоинты
/// ограничены отдельно (`MAX_JSON_BODY`), аватар — своей проверкой в users.rs.
const MAX_REQUEST_BODY: usize = 4 * 1024 * 1024 + 64 * 1024;
/// Предел JSON-тела: длиннее — это уже не сообщение и не форма.
const MAX_JSON_BODY: usize = 64 * 1024;
/// Предел тела чанка: 4 МиБ плюс запас на заголовки.
const MAX_UPLOAD_BODY: usize = 4 * 1024 * 1024 + 64 * 1024;

/// Состояние приложения, доступное обработчикам и middleware.
#[derive(Clone)]
pub struct AppState {
    pub pool: SqlitePool,
    pub config: Arc<Config>,
    pub argon_semaphore: Arc<Semaphore>,
    pub dummy_hash: Arc<str>,
    pub login_limiter: Arc<RateLimiter>,
    pub register_limiter: Arc<RateLimiter>,
    pub reset_limiter: Arc<RateLimiter>,
    /// Публичный lookup приглашений по IP.
    pub invite_limiter: Arc<RateLimiter>,
    pub general_limiter: Arc<RateLimiter>,
    pub hub: Arc<Hub>,
    /// Кольцо истории метрик хоста для `admin/metrics`.
    pub metrics: Arc<crate::metrics::MetricsHistory>,
    /// Каталоги блобов, превью и незавершённых загрузок.
    pub storage: files::Storage,
    /// Кэш выдачи Giphy на 5 минут.
    pub gif_cache: Arc<gifs::GifCache>,
    /// Кэш превью ссылок на 1 час.
    pub link_cache: Arc<links::PreviewCache>,
    /// Клиент исходящих запросов к Giphy.
    pub http: reqwest::Client,
    /// Web Push; `None` — VAPID-ключи не заданы.
    pub push: Option<Arc<push::PushService>>,
    /// Каталог собранного SPA; `None` — статика выключена.
    pub static_dir: Option<std::path::PathBuf>,
    /// Момент старта процесса для `admin.stats`.
    pub started_at: Instant,
}

impl AppState {
    pub async fn new(pool: SqlitePool, config: Config) -> Result<Self, String> {
        let dummy_hash =
            tokio::task::spawn_blocking(|| auth::hash_password_blocking(auth::DUMMY_PASSWORD))
                .await
                .map_err(|err| err.to_string())??;

        let storage = files::Storage::from_db_path(&config.db_path);
        storage
            .create_dirs()
            .map_err(|err| format!("cannot create storage directories: {err}"))?;

        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .user_agent("mm-server/gif")
            .build()
            .map_err(|err| format!("cannot create http client: {err}"))?;

        let push = push::PushService::from_config(
            config.vapid_public_key.as_deref(),
            config.vapid_private_key.as_deref(),
            &config.vapid_subject,
        )?;

        Ok(Self {
            pool,
            config: Arc::new(config),
            argon_semaphore: Arc::new(Semaphore::new(2)),
            dummy_hash: Arc::from(dummy_hash),
            login_limiter: Arc::new(RateLimiter::new(5, Duration::from_secs(15 * 60))),
            register_limiter: Arc::new(RateLimiter::new(5, Duration::from_secs(60 * 60))),
            reset_limiter: Arc::new(RateLimiter::new(5, Duration::from_secs(60 * 60))),
            invite_limiter: Arc::new(RateLimiter::new(60, Duration::from_secs(60))),
            general_limiter: Arc::new(RateLimiter::new(300, Duration::from_secs(60))),
            hub: Arc::new(Hub::new()),
            metrics: Arc::new(crate::metrics::MetricsHistory::new()),
            storage,
            gif_cache: Arc::new(gifs::GifCache::new()),
            link_cache: Arc::new(links::PreviewCache::new()),
            http,
            push,
            static_dir: static_dir_from_env(),
            started_at: Instant::now(),
        })
    }
}

/// `MM_STATIC_DIR`: каталог собранного SPA; пустое значение — статика выключена.
fn static_dir_from_env() -> Option<std::path::PathBuf> {
    std::env::var_os("MM_STATIC_DIR")
        .filter(|value| !value.is_empty())
        .map(std::path::PathBuf::from)
}

/// Адрес соединения, если сервер запущен с `ConnectInfo`.
pub struct ClientAddr(pub Option<SocketAddr>);

impl<S> FromRequestParts<S> for ClientAddr
where
    S: Send + Sync,
{
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        Ok(Self(
            parts
                .extensions
                .get::<ConnectInfo<SocketAddr>>()
                .map(|info| info.0),
        ))
    }
}

/// JSON-тело запроса, ошибки которого отдаются в общем формате API.
pub struct ApiJson<T>(pub T);

impl<S, T> FromRequest<S> for ApiJson<T>
where
    S: Send + Sync,
    T: DeserializeOwned,
{
    type Rejection = AppError;

    async fn from_request(request: Request, _state: &S) -> Result<Self, Self::Rejection> {
        let request_id = request
            .extensions()
            .get::<RequestId>()
            .cloned()
            .unwrap_or_default();

        let (parts, body) = request.into_parts();
        if parts
            .headers
            .get(axum::http::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| {
                let essence = value.split(';').next().unwrap_or("").trim();
                !essence.eq_ignore_ascii_case("application/json")
                    && !essence.to_ascii_lowercase().ends_with("+json")
            })
        {
            return Err(AppError::validation_failed(request_id));
        }

        let declared = parts
            .headers
            .get(axum::http::header::CONTENT_LENGTH)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<usize>().ok());
        if declared.is_some_and(|len| len > MAX_JSON_BODY) {
            return Err(AppError::payload_too_large(request_id));
        }

        // Читаем тело с реальным лимитом: проверки Content-Length мало —
        // chunked-запрос и заниженный заголовок иначе обходят ограничение.
        let bytes = match axum::body::to_bytes(body, MAX_JSON_BODY).await {
            Ok(bytes) if bytes.len() <= MAX_JSON_BODY => bytes,
            _ => return Err(AppError::payload_too_large(request_id)),
        };
        serde_json::from_slice::<T>(&bytes)
            .map(Self)
            .map_err(|_| AppError::validation_failed(request_id))
    }
}

/// Собирает роутер приложения.
pub async fn router(pool: SqlitePool, config: Config) -> Result<Router, std::io::Error> {
    let state = AppState::new(pool, config)
        .await
        .map_err(std::io::Error::other)?;
    spawn_metrics_collector(state.clone());
    crate::events::spawn_reminders(state.clone());
    Ok(router_with_state(state))
}

/// Фоновый съём метрик: сразу после старта, затем каждые 10 секунд.
/// Задание живёт всё время процесса; съём уводится в `spawn_blocking`.
fn spawn_metrics_collector(state: AppState) {
    let metrics = state.metrics.clone();
    let db_path = state.config.db_path.clone();
    tokio::spawn(async move {
        loop {
            let history = metrics.clone();
            let path = db_path.clone();
            if let Ok(sample) = tokio::task::spawn_blocking(move || history.sample(&path)).await {
                metrics.record(sample);
            }
            tokio::time::sleep(Duration::from_secs(
                u64::try_from(crate::metrics::STEP_SEC).unwrap_or(10),
            ))
            .await;
        }
    });
}

/// Роутер с явно заданным каталогом статики — только для тестов.
#[cfg(test)]
pub async fn router_with_static(
    pool: SqlitePool,
    config: Config,
    static_dir: Option<std::path::PathBuf>,
) -> Result<Router, std::io::Error> {
    let mut state = AppState::new(pool, config)
        .await
        .map_err(std::io::Error::other)?;
    state.static_dir = static_dir;
    Ok(router_with_state(state))
}

fn router_with_state(state: AppState) -> Router {
    let api = Router::new()
        .route("/api/v1/auth/config", get(auth::auth_config))
        .route("/api/v1/auth/register", post(auth::register))
        .route("/api/v1/auth/login", post(auth::login))
        .route("/api/v1/auth/logout", post(auth::logout))
        .route("/api/v1/auth/reset-password", post(auth::reset_password))
        .route("/api/v1/me", get(auth::me))
        .route("/api/v1/auth/password", post(auth::change_password))
        .route("/api/v1/auth/sessions", get(auth::sessions))
        .route("/api/v1/auth/sessions/{id}", delete(auth::delete_session))
        .merge(chat::routes())
        .merge(events::routes())
        .merge(invites::routes())
        .merge(privacy::routes())
        .merge(users::routes())
        .merge(backgrounds::routes())
        .merge(gifs::routes())
        .merge(links::routes())
        .merge(push::routes())
        .merge(stickers::routes())
        .merge(admin::routes())
        .merge(ws::routes())
        .layer(middleware::from_fn_with_state(
            state.clone(),
            general_rate_limit,
        ))
        .layer(RequestBodyLimitLayer::new(MAX_REQUEST_BODY));

    // Чанки крупнее общего предела, поэтому у файлов свой лимит тела.
    let file_routes = files::routes()
        .layer(middleware::from_fn_with_state(
            state.clone(),
            general_rate_limit,
        ))
        .layer(RequestBodyLimitLayer::new(MAX_UPLOAD_BODY))
        // axum по умолчанию режет тело на 2 МиБ ещё до нашего слоя.
        .layer(DefaultBodyLimit::max(MAX_UPLOAD_BODY));

    // Аватары групп — сырые байты до 2 МиБ: свой лимит тела, как у файлов.
    let avatar_routes = chat::avatar_routes()
        .layer(middleware::from_fn_with_state(
            state.clone(),
            general_rate_limit,
        ))
        .layer(RequestBodyLimitLayer::new(MAX_UPLOAD_BODY))
        .layer(DefaultBodyLimit::max(MAX_UPLOAD_BODY));

    let app = Router::new()
        .route("/healthz", get(healthz))
        .route("/readyz", get(readyz))
        .merge(api)
        .merge(file_routes)
        .merge(avatar_routes);

    // Со статикой неизвестные пути уходят в SPA-fallback, но `/api/*`
    // внутри обработчика остаётся JSON-404.
    let app = if state.static_dir.is_some() {
        app.fallback(static_handler)
    } else {
        app.fallback(fallback)
    };

    app.layer(
        TraceLayer::new_for_http()
            .make_span_with(|request: &HttpRequest<Body>| {
                let request_id = request
                    .extensions()
                    .get::<RequestId>()
                    .map_or("-", RequestId::as_str);
                tracing::info_span!(
                    "http.request",
                    request_id = %request_id,
                    method = %request.method(),
                    uri = %request.uri(),
                )
            })
            .on_response(DefaultOnResponse::new().level(Level::INFO)),
    )
    .layer(middleware::from_fn(csrf))
    .layer(middleware::from_fn(request_id))
    .with_state(state)
}

/// Liveness: процесс отвечает, база не используется.
async fn healthz() -> Json<Value> {
    Json(json!({ "ok": true }))
}

/// Readiness: проверяет, что база отвечает на `SELECT 1`.
async fn readyz(
    State(state): State<AppState>,
    Extension(request_id): Extension<RequestId>,
) -> Result<Json<Value>, AppError> {
    match sqlx::query_scalar::<_, i64>("SELECT 1")
        .fetch_one(&state.pool)
        .await
    {
        Ok(_) => Ok(Json(json!({ "ok": true }))),
        Err(err) => {
            tracing::error!(
                request_id = %request_id,
                error = %err,
                "readiness check failed"
            );
            Err(AppError::internal(request_id))
        }
    }
}

/// Единый JSON-ответ для неизвестных маршрутов.
async fn fallback(Extension(request_id): Extension<RequestId>) -> AppError {
    AppError::not_found(request_id)
}

/// Отдача собранного SPA и `index.html` для клиентских маршрутов.
///
/// Вызывается только как fallback: известные API-маршруты сюда не попадают.
/// Неизвестный `/api/*` остаётся JSON-404, а не HTML.
async fn static_handler(
    State(state): State<AppState>,
    Extension(request_id): Extension<RequestId>,
    request: Request,
) -> Response {
    let path = request.uri().path();
    if path == "/api" || path.starts_with("/api/") || path == "/healthz" || path == "/readyz" {
        return AppError::not_found(request_id).into_response();
    }

    let Some(dir) = state.static_dir.clone() else {
        return AppError::not_found(request_id).into_response();
    };

    let service = ServeDir::new(&dir).fallback(ServeFile::new(dir.join("index.html")));
    let mut response = match service.oneshot(request).await {
        Ok(response) => response.map(Body::new),
        Err(err) => {
            tracing::error!(request_id = %request_id, error = %err, "static service failed");
            return AppError::internal(request_id).into_response();
        }
    };

    let headers = response.headers_mut();
    headers.insert(
        axum::http::header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        axum::http::header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        axum::http::header::X_FRAME_OPTIONS,
        HeaderValue::from_static("DENY"),
    );
    response
}

/// Выдаёт ULID на каждый запрос и возвращает его в заголовке `x-request-id`.
async fn request_id(mut request: Request, next: Next) -> Response {
    let request_id = RequestId::new();
    request.extensions_mut().insert(request_id.clone());

    let mut response = next.run(request).await;

    if let Ok(value) = HeaderValue::from_str(request_id.as_str()) {
        response
            .headers_mut()
            .insert(HeaderName::from_static(REQUEST_ID_HEADER), value);
    }

    response
}

/// CSRF: `X-Requested-With: mm` на всех POST и DELETE.
async fn csrf(request: Request, next: Next) -> Result<Response, AppError> {
    let method = request.method();
    if method == Method::POST || method == Method::DELETE {
        let valid = request
            .headers()
            .get("x-requested-with")
            .and_then(|value| value.to_str().ok())
            == Some("mm");
        if !valid {
            let request_id = request
                .extensions()
                .get::<RequestId>()
                .cloned()
                .unwrap_or_default();
            return Err(AppError::forbidden(request_id));
        }
    }
    Ok(next.run(request).await)
}

/// Общий лимит: 300 запросов/мин на сессию или IP.
async fn general_rate_limit(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Result<Response, AppError> {
    let request_id = request
        .extensions()
        .get::<RequestId>()
        .cloned()
        .unwrap_or_default();
    let addr = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|info| info.0);
    let ip = auth::client_ip(request.headers(), addr, state.config.trust_proxy);
    // Ключ по cookie только для токена правильного формата: произвольная
    // cookie иначе заводила бы новую запись лимитера на каждый запрос.
    let key = match auth::session_cookie_value(request.headers()) {
        Some(token) if auth::valid_session_token(token) => {
            format!("s:{}", auth::sha256_hex(token))
        }
        _ => format!("ip:{ip}"),
    };

    if let Err(retry_after) = state.general_limiter.hit(&key) {
        return Err(AppError::rate_limited(request_id, retry_after));
    }

    Ok(next.run(request).await)
}
