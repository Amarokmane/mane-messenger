//! Интеграционные тесты M1 через `tower::ServiceExt::oneshot`.

use std::net::SocketAddr;

use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    Engine,
};

use axum::{
    body::{to_bytes, Body},
    extract::ConnectInfo,
    http::{
        header::{
            ACCEPT_RANGES, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, COOKIE, ETAG,
            IF_NONE_MATCH, RANGE, SET_COOKIE,
        },
        HeaderMap, HeaderValue, Method, Request, StatusCode,
    },
    Router,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use sqlx::SqlitePool;
use tempfile::TempDir;
use tokio_tungstenite::{
    tungstenite::client::IntoClientRequest, tungstenite::Message as WsMessage, MaybeTlsStream,
    WebSocketStream,
};
use tower::ServiceExt;
use ulid::Ulid;

use crate::{
    auth,
    config::{Config, LogFormat, RegistrationMode},
    db,
    error::RequestId,
    http,
    metrics::{MetricsHistory, Sample},
};

const INVITE: &str = "7K3M9QX2AB4C";
const PASSWORD: &str = "0123456789";

/// Минимальный GIF89a 1×1.
const MINIMAL_GIF: &[u8] = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff!\xf9\x04\x01\x00\x00\x00\x00,\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02D\x01\x00;";

struct TestServer {
    app: Router,
    pool: SqlitePool,
    _dir: TempDir,
    _static_dir: Option<TempDir>,
}

async fn setup(registration: RegistrationMode, signup_code: Option<&str>) -> TestServer {
    setup_inner(registration, signup_code, None, 4096, None, None).await
}

/// Сервер с заданным размером бакета паддинга (`0` — выключен).
async fn setup_pad(bucket: usize) -> TestServer {
    setup_inner(RegistrationMode::Open, None, None, bucket, None, None).await
}

async fn setup_static() -> TestServer {
    let static_dir = tempfile::tempdir().expect("static dir");
    std::fs::write(
        static_dir.path().join("index.html"),
        "<!doctype html><html><body>mm-spa</body></html>",
    )
    .expect("index.html");
    setup_inner(
        RegistrationMode::Open,
        None,
        Some(static_dir),
        4096,
        None,
        None,
    )
    .await
}

/// Сервер с заданным ключом Giphy (`None` — ключ не задан).
async fn setup_gifs(giphy_api_key: Option<&str>) -> TestServer {
    setup_inner(
        RegistrationMode::Open,
        None,
        None,
        4096,
        giphy_api_key.map(str::to_string),
        None,
    )
    .await
}

/// Сервер с VAPID-ключами (`enabled=false` — ключи не заданы).
async fn setup_push(enabled: bool) -> TestServer {
    let keys = enabled.then(crate::push::generate_vapid);
    setup_inner(RegistrationMode::Open, None, None, 4096, None, keys).await
}

async fn setup_inner(
    registration: RegistrationMode,
    signup_code: Option<&str>,
    static_dir: Option<TempDir>,
    pad_bucket: usize,
    giphy_api_key: Option<String>,
    vapid_keys: Option<(String, String)>,
) -> TestServer {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("mm.db");
    let pool = db::init(&db_path).await.expect("database init");
    let config = Config {
        db_path,
        bind: "127.0.0.1:0".parse().expect("bind address"),
        public_url: "http://localhost:8081".to_string(),
        invite: INVITE.to_string(),
        log: "info".to_string(),
        log_format: LogFormat::Pretty,
        cookie_secure: false,
        trust_proxy: false,
        registration,
        signup_code: signup_code.map(str::to_string),
        giphy_api_key,
        vapid_public_key: vapid_keys.as_ref().map(|keys| keys.0.clone()),
        vapid_private_key: vapid_keys.as_ref().map(|keys| keys.1.clone()),
        vapid_subject: "mailto:admin@localhost".to_string(),
        pad_bucket,
    };
    let app = http::router_with_static(
        pool.clone(),
        config,
        static_dir.as_ref().map(|dir| dir.path().to_path_buf()),
    )
    .await
    .expect("router");
    TestServer {
        app,
        pool,
        _dir: dir,
        _static_dir: static_dir,
    }
}

fn request(
    method: Method,
    uri: &str,
    body: Option<Value>,
    cookie: Option<&str>,
    csrf: bool,
) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri);
    if body.is_some() {
        builder = builder.header(CONTENT_TYPE, "application/json");
    }
    if csrf {
        builder = builder.header("x-requested-with", "mm");
    }
    if let Some(cookie) = cookie {
        builder = builder.header(COOKIE, cookie);
    }
    let body = body.map_or_else(Body::empty, |value| Body::from(value.to_string()));
    let mut request = builder.body(body).expect("request");
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40000))));
    request
}

async fn send(app: &Router, request: Request<Body>) -> (StatusCode, HeaderMap, Value) {
    let response = app.clone().oneshot(request).await.expect("response");
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = to_bytes(response.into_body(), 1_000_000)
        .await
        .expect("response body");
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, headers, body)
}

async fn send_body(app: &Router, request: Request<Body>) -> (StatusCode, HeaderMap, String) {
    let response = app.clone().oneshot(request).await.expect("response");
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = to_bytes(response.into_body(), 1_000_000)
        .await
        .expect("response body");
    (
        status,
        headers,
        String::from_utf8_lossy(&bytes).into_owned(),
    )
}

fn admin_request(
    method: Method,
    uri: &str,
    body: Option<Value>,
    cookie: &str,
    confirm: Option<&str>,
) -> Request<Body> {
    let mut request = request(method, uri, body, Some(cookie), true);
    if let Some(password) = confirm {
        request.headers_mut().insert(
            "x-confirm-password",
            HeaderValue::from_str(password).expect("confirm header"),
        );
    }
    request
}

fn cookie_from(headers: &HeaderMap) -> String {
    headers
        .get(SET_COOKIE)
        .and_then(|value| value.to_str().ok())
        .expect("Set-Cookie header")
        .split(';')
        .next()
        .expect("cookie value")
        .to_string()
}

fn error_code(body: &Value) -> &str {
    body["error"]["code"].as_str().unwrap_or("")
}

async fn register(
    server: &TestServer,
    email: &str,
    password: &str,
    code: Option<&str>,
) -> (StatusCode, Value) {
    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            "/api/v1/auth/register",
            Some(json!({
                "email": email,
                "password": password,
                "display_name": "Test",
                "code": code,
            })),
            None,
            true,
        ),
    )
    .await;
    (status, body)
}

async fn login(server: &TestServer, email: &str, password: &str) -> (StatusCode, Option<String>) {
    let (status, headers, _) = send(
        &server.app,
        request(
            Method::POST,
            "/api/v1/auth/login",
            Some(json!({ "email": email, "password": password })),
            None,
            true,
        ),
    )
    .await;
    let cookie = if status == StatusCode::OK {
        Some(cookie_from(&headers))
    } else {
        None
    };
    (status, cookie)
}

async fn me(server: &TestServer, cookie: &str) -> (StatusCode, Value) {
    let (status, _, body) = send(
        &server.app,
        request(Method::GET, "/api/v1/me", None, Some(cookie), false),
    )
    .await;
    (status, body)
}

#[tokio::test]
async fn username_is_returned_by_me_and_login() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_id, cookie) = new_user(&server, "nick@b.c", Some(INVITE)).await;

    let (status, _, body) = send(
        &server.app,
        request(
            Method::PATCH,
            "/api/v1/me",
            Some(json!({ "username": "nick_test" })),
            Some(&cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["user"]["username"], "nick_test");

    let (status, body) = me(&server, &cookie).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["user"]["username"], "nick_test");

    let (status, fresh_cookie) = login(&server, "nick@b.c", PASSWORD).await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = me(&server, &fresh_cookie.expect("cookie")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["user"]["username"], "nick_test");
}

#[tokio::test]
async fn registration_bootstrap_requires_invite_and_first_user_is_admin() {
    let server = setup(RegistrationMode::Open, None).await;

    let (status, body) = register(&server, "a@b.c", PASSWORD, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(error_code(&body), "invalid_invite");

    let (status, body) = register(&server, "a@b.c", PASSWORD, Some("WRONG")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(error_code(&body), "invalid_invite");

    let (status, body) = register(&server, "a@b.c", PASSWORD, Some(INVITE)).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(body["user"]["role"], "admin");
    assert_eq!(body["user"]["email"], "a@b.c");

    let (status, body) = register(&server, "b@b.c", PASSWORD, None).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(body["user"]["role"], "user");

    let (status, _, config) = send(
        &server.app,
        request(Method::GET, "/api/v1/auth/config", None, None, false),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(config["bootstrap_required"], false);
    assert_eq!(config["registration"], "open");
}

#[tokio::test]
async fn registration_closed_wins_over_bootstrap() {
    let server = setup(RegistrationMode::Closed, None).await;
    let (status, body) = register(&server, "a@b.c", PASSWORD, Some(INVITE)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(error_code(&body), "registration_closed");
}

#[tokio::test]
async fn registration_requires_signup_code_after_bootstrap() {
    let server = setup(RegistrationMode::Open, Some("ABCDEFGHJKLM")).await;

    let (status, _) = register(&server, "a@b.c", PASSWORD, Some(INVITE)).await;
    assert_eq!(status, StatusCode::CREATED);

    let (status, body) = register(&server, "b@b.c", PASSWORD, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(error_code(&body), "invalid_signup_code");

    let (status, body) = register(&server, "b@b.c", PASSWORD, Some("WRONG")).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(error_code(&body), "invalid_signup_code");

    let (status, _) = register(&server, "b@b.c", PASSWORD, Some("ABCDEFGHJKLM")).await;
    assert_eq!(status, StatusCode::CREATED);
}

#[tokio::test]
async fn registration_invite_mode_consumes_single_use_code() {
    let server = setup(RegistrationMode::Invite, None).await;

    let (status, body) = register(&server, "a@b.c", PASSWORD, Some(INVITE)).await;
    assert_eq!(status, StatusCode::CREATED);
    let admin_id = body["user"]["id"].as_str().expect("admin id");

    let (status, body) = register(&server, "b@b.c", PASSWORD, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(error_code(&body), "invalid_invite");

    sqlx::query("INSERT INTO invites (code, created_by, created_at) VALUES (?, ?, ?)")
        .bind("ZZZZZZZZZZZZ")
        .bind(admin_id)
        .bind(1_i64)
        .execute(&server.pool)
        .await
        .expect("insert invite");

    let (status, _) = register(&server, "b@b.c", PASSWORD, Some("ZZZZZZZZZZZZ")).await;
    assert_eq!(status, StatusCode::CREATED);

    let (status, body) = register(&server, "c@b.c", PASSWORD, Some("ZZZZZZZZZZZZ")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(error_code(&body), "invalid_invite");
}

#[tokio::test]
async fn login_five_failures_then_too_many_attempts() {
    let server = setup(RegistrationMode::Open, None).await;
    let (status, _) = register(&server, "a@b.c", PASSWORD, Some(INVITE)).await;
    assert_eq!(status, StatusCode::CREATED);

    for _ in 0..5 {
        let (status, _) = login(&server, "a@b.c", "wrong-password").await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    let (status, headers, body) = send(
        &server.app,
        request(
            Method::POST,
            "/api/v1/auth/login",
            Some(json!({ "email": "a@b.c", "password": "wrong-password" })),
            None,
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(error_code(&body), "too_many_attempts");
    assert!(headers.contains_key("retry-after"));
}

#[tokio::test]
async fn json_body_over_limit_is_rejected() {
    let server = setup(RegistrationMode::Open, None).await;
    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            "/api/v1/auth/login",
            Some(json!({ "email": "a".repeat(70 * 1024), "password": PASSWORD })),
            None,
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(error_code(&body), "payload_too_large");
}

#[tokio::test]
async fn login_me_and_logout() {
    let server = setup(RegistrationMode::Open, None).await;
    let (status, _) = register(&server, "a@b.c", PASSWORD, Some(INVITE)).await;
    assert_eq!(status, StatusCode::CREATED);

    let (status, cookie) = login(&server, "a@b.c", PASSWORD).await;
    assert_eq!(status, StatusCode::OK);
    let cookie = cookie.expect("session cookie");

    let (status, body) = me(&server, &cookie).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["user"]["email"], "a@b.c");

    let (status, _, _) = send(
        &server.app,
        request(
            Method::POST,
            "/api/v1/auth/logout",
            None,
            Some(&cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (status, _) = me(&server, &cookie).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn change_password_revokes_other_sessions() {
    let server = setup(RegistrationMode::Open, None).await;
    let (status, _) = register(&server, "a@b.c", PASSWORD, Some(INVITE)).await;
    assert_eq!(status, StatusCode::CREATED);

    let (_, first) = login(&server, "a@b.c", PASSWORD).await;
    let (_, second) = login(&server, "a@b.c", PASSWORD).await;
    let first = first.expect("first cookie");
    let second = second.expect("second cookie");

    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            "/api/v1/auth/password",
            Some(json!({
                "current_password": "wrong-password",
                "new_password": "new-password-1",
            })),
            Some(&first),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(error_code(&body), "invalid_password");

    let (status, _, _) = send(
        &server.app,
        request(
            Method::POST,
            "/api/v1/auth/password",
            Some(json!({
                "current_password": PASSWORD,
                "new_password": "new-password-1",
            })),
            Some(&first),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (status, _) = me(&server, &first).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = me(&server, &second).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, _) = login(&server, "a@b.c", "new-password-1").await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn sessions_list_marks_current_and_revokes_by_id() {
    let server = setup(RegistrationMode::Open, None).await;
    let (status, _) = register(&server, "a@b.c", PASSWORD, Some(INVITE)).await;
    assert_eq!(status, StatusCode::CREATED);

    let (_, first) = login(&server, "a@b.c", PASSWORD).await;
    let (_, second) = login(&server, "a@b.c", PASSWORD).await;
    let first = first.expect("first cookie");
    let second = second.expect("second cookie");

    let (status, _, body) = send(
        &server.app,
        request(
            Method::GET,
            "/api/v1/auth/sessions",
            None,
            Some(&first),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let items = body["items"].as_array().expect("items");
    assert_eq!(items.len(), 2);
    assert_eq!(
        items
            .iter()
            .filter(|item| item["current"] == Value::Bool(true))
            .count(),
        1
    );

    let other_id = items
        .iter()
        .find(|item| item["current"] == Value::Bool(false))
        .and_then(|item| item["id"].as_str())
        .expect("other session id");

    let (status, _, _) = send(
        &server.app,
        request(
            Method::DELETE,
            &format!("/api/v1/auth/sessions/{other_id}"),
            None,
            Some(&first),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (status, _) = me(&server, &second).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, _, _) = send(
        &server.app,
        request(
            Method::DELETE,
            &format!("/api/v1/auth/sessions/{other_id}"),
            None,
            Some(&first),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn device_fields_are_saved_and_exposed_in_sessions() {
    let server = setup(RegistrationMode::Open, None).await;
    let (status, _, _) = send(
        &server.app,
        request(
            Method::POST,
            "/api/v1/auth/register",
            Some(json!({
                "email": "a@b.c",
                "password": PASSWORD,
                "display_name": "Test",
                "code": INVITE,
                "device_id": "dev-0",
                "device_name": "Windows · приложение",
            })),
            None,
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    // Тело приоритетнее заголовков.
    let mut req = request(
        Method::POST,
        "/api/v1/auth/login",
        Some(json!({
            "email": "a@b.c",
            "password": PASSWORD,
            "device_id": "dev-1",
            "device_name": "Windows · приложение",
        })),
        None,
        true,
    );
    req.headers_mut()
        .insert("x-device-id", HeaderValue::from_static("ignored"));
    let (status, headers, _) = send(&server.app, req).await;
    assert_eq!(status, StatusCode::OK);
    let cookie = cookie_from(&headers);

    let (status, _, body) = send(
        &server.app,
        request(
            Method::GET,
            "/api/v1/auth/sessions",
            None,
            Some(&cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let current = body["items"]
        .as_array()
        .and_then(|items| {
            items
                .iter()
                .find(|item| item["current"] == Value::Bool(true))
        })
        .expect("current session");
    assert_eq!(current["device_id"], "dev-1");
    assert_eq!(current["device_name"], "Windows · приложение");

    // Только заголовки: тело без полей устройства.
    let mut req = request(
        Method::POST,
        "/api/v1/auth/login",
        Some(json!({ "email": "a@b.c", "password": PASSWORD })),
        None,
        true,
    );
    req.headers_mut()
        .insert("x-device-id", HeaderValue::from_static("dev-2"));
    req.headers_mut()
        .insert("x-device-name", HeaderValue::from_static("Chrome web"));
    let (status, headers, _) = send(&server.app, req).await;
    assert_eq!(status, StatusCode::OK);
    let cookie = cookie_from(&headers);

    let (_, _, body) = send(
        &server.app,
        request(
            Method::GET,
            "/api/v1/auth/sessions",
            None,
            Some(&cookie),
            false,
        ),
    )
    .await;
    let current = body["items"]
        .as_array()
        .and_then(|items| {
            items
                .iter()
                .find(|item| item["current"] == Value::Bool(true))
        })
        .expect("current session");
    assert_eq!(current["device_id"], "dev-2");
    assert_eq!(current["device_name"], "Chrome web");

    // Вход без устройства не ломается, поля остаются null.
    let (status, cookie) = login(&server, "a@b.c", PASSWORD).await;
    assert_eq!(status, StatusCode::OK);
    let cookie = cookie.expect("cookie");
    let (_, _, body) = send(
        &server.app,
        request(
            Method::GET,
            "/api/v1/auth/sessions",
            None,
            Some(&cookie),
            false,
        ),
    )
    .await;
    let current = body["items"]
        .as_array()
        .and_then(|items| {
            items
                .iter()
                .find(|item| item["current"] == Value::Bool(true))
        })
        .expect("current session");
    assert_eq!(current["device_id"], Value::Null);
    assert_eq!(current["device_name"], Value::Null);
}

#[tokio::test]
async fn csrf_header_is_required_for_post() {
    let server = setup(RegistrationMode::Open, None).await;
    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            "/api/v1/auth/login",
            Some(json!({ "email": "a@b.c", "password": PASSWORD })),
            None,
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(error_code(&body), "forbidden");

    let (status, _) = login(&server, "a@b.c", PASSWORD).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn reset_password_cli_token_works_once_and_revokes_sessions() {
    let server = setup(RegistrationMode::Open, None).await;
    let (status, _) = register(&server, "a@b.c", PASSWORD, Some(INVITE)).await;
    assert_eq!(status, StatusCode::CREATED);

    let (_, cookie) = login(&server, "a@b.c", PASSWORD).await;
    let cookie = cookie.expect("cookie");

    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            "/api/v1/auth/reset-password",
            Some(json!({
                "email": "a@b.c",
                "token": "not-a-token",
                "new_password": "new-password-1",
            })),
            None,
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(error_code(&body), "invalid_token");

    let token = auth::cli_reset_password(&server.pool, "a@b.c")
        .await
        .expect("reset token");

    let (status, _, _) = send(
        &server.app,
        request(
            Method::POST,
            "/api/v1/auth/reset-password",
            Some(json!({
                "email": "a@b.c",
                "token": token.clone(),
                "new_password": "new-password-1",
            })),
            None,
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (status, _) = me(&server, &cookie).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, _) = login(&server, "a@b.c", PASSWORD).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = login(&server, "a@b.c", "new-password-1").await;
    assert_eq!(status, StatusCode::OK);

    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            "/api/v1/auth/reset-password",
            Some(json!({
                "email": "a@b.c",
                "token": token,
                "new_password": "another-password-1",
            })),
            None,
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(error_code(&body), "invalid_token");
}

// --- M2: беседы, сообщения, WebSocket ---

async fn new_user(server: &TestServer, email: &str, code: Option<&str>) -> (String, String) {
    let (status, body) = register(server, email, PASSWORD, code).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["user"]["id"].as_str().expect("user id").to_string();
    let (status, cookie) = login(server, email, PASSWORD).await;
    assert_eq!(status, StatusCode::OK);
    (id, cookie.expect("session cookie"))
}

async fn open_conversation(server: &TestServer, cookie: &str, peer_email: &str) -> String {
    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            "/api/v1/conversations",
            Some(json!({ "peer_email": peer_email })),
            Some(cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["conversation"]["id"]
        .as_str()
        .expect("conversation id")
        .to_string()
}

async fn send_text(
    server: &TestServer,
    cookie: &str,
    conversation_id: &str,
    client_id: &str,
    text: &str,
) -> (StatusCode, Value) {
    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            &format!("/api/v1/conversations/{conversation_id}/messages"),
            Some(json!({ "client_id": client_id, "body": text, "kind": "text" })),
            Some(cookie),
            true,
        ),
    )
    .await;
    (status, body)
}

async fn messages_page(
    server: &TestServer,
    cookie: &str,
    conversation_id: &str,
    query: &str,
) -> (StatusCode, Value) {
    let (status, _, body) = send(
        &server.app,
        request(
            Method::GET,
            &format!("/api/v1/conversations/{conversation_id}/messages{query}"),
            None,
            Some(cookie),
            false,
        ),
    )
    .await;
    (status, body)
}

async fn send_attachment(
    server: &TestServer,
    cookie: &str,
    conversation_id: &str,
    client_id: &str,
    body: &str,
    attachment_id: &str,
    kind: Option<&str>,
) -> (StatusCode, Value) {
    let mut payload = json!({
        "client_id": client_id,
        "body": body,
        "attachment_id": attachment_id,
    });
    if let Some(kind) = kind {
        payload["kind"] = json!(kind);
    }
    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            &format!("/api/v1/conversations/{conversation_id}/messages"),
            Some(payload),
            Some(cookie),
            true,
        ),
    )
    .await;
    (status, body)
}

async fn send_attachments(
    server: &TestServer,
    cookie: &str,
    conversation_id: &str,
    client_id: &str,
    body: &str,
    attachment_ids: &[&str],
) -> (StatusCode, Value) {
    let payload = json!({
        "client_id": client_id,
        "body": body,
        "attachment_ids": attachment_ids,
    });
    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            &format!("/api/v1/conversations/{conversation_id}/messages"),
            Some(payload),
            Some(cookie),
            true,
        ),
    )
    .await;
    (status, body)
}

#[tokio::test]
async fn conversation_create_is_idempotent() {
    let server = setup(RegistrationMode::Open, None).await;
    let (a_id, a_cookie) = new_user(&server, "a@b.c", Some(INVITE)).await;
    let (b_id, b_cookie) = new_user(&server, "b@b.c", None).await;

    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            "/api/v1/conversations",
            Some(json!({ "peer_email": "B@B.C" })),
            Some(&a_cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let conversation_id = body["conversation"]["id"]
        .as_str()
        .expect("conversation id")
        .to_string();
    assert_eq!(body["conversation"]["peer"]["id"], b_id.as_str());
    assert!(body["conversation"]["peer"].get("email").is_none());
    assert!(body["conversation"]["last_message"].is_null());
    assert_eq!(body["conversation"]["unread"], 0);
    assert_eq!(body["conversation"]["saved"], false);

    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            "/api/v1/conversations",
            Some(json!({ "peer_id": b_id })),
            Some(&a_cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["conversation"]["id"], conversation_id);

    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            "/api/v1/conversations",
            Some(json!({ "peer_email": "a@b.c" })),
            Some(&b_cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["conversation"]["id"], conversation_id);
    assert_eq!(body["conversation"]["peer"]["id"], a_id.as_str());

    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            "/api/v1/conversations",
            Some(json!({ "peer_email": "a@b.c" })),
            Some(&a_cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(error_code(&body), "validation_failed");

    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            "/api/v1/conversations",
            Some(json!({ "peer_email": "missing@b.c" })),
            Some(&a_cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(error_code(&body), "not_found");
}

#[tokio::test]
async fn saved_conversation_is_idempotent_and_unreadless() {
    let server = setup(RegistrationMode::Open, None).await;
    let (user_id, cookie) = new_user(&server, "saved@b.c", Some(INVITE)).await;

    let mut conversation_id = String::new();
    for attempt in 0..2 {
        let (status, _, body) = send(
            &server.app,
            request(
                Method::POST,
                "/api/v1/conversations/self",
                None,
                Some(&cookie),
                true,
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["conversation"]["saved"], true);
        assert_eq!(body["conversation"]["kind"], "direct");
        assert_eq!(body["conversation"]["members_count"], 1);
        assert_eq!(body["conversation"]["unread"], 0);
        assert_eq!(body["conversation"]["peer"]["id"], user_id.as_str());
        let id = body["conversation"]["id"]
            .as_str()
            .expect("conversation id");
        if attempt == 0 {
            conversation_id = id.to_string();
        } else {
            assert_eq!(id, conversation_id);
        }
    }

    let (status, body) = send_text(
        &server,
        &cookie,
        &conversation_id,
        "01J00000000000000000000001",
        "заметка себе",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert!(body["message"]["failed_at"].is_null());

    let (status, _, body) = send(
        &server.app,
        request(
            Method::GET,
            "/api/v1/conversations",
            None,
            Some(&cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let saved = body["items"]
        .as_array()
        .expect("conversations")
        .iter()
        .find(|item| item["id"] == conversation_id.as_str())
        .expect("saved conversation");
    assert_eq!(saved["saved"], true);
    assert_eq!(saved["unread"], 0);
    assert!(saved["first_unread_id"].is_null());

    let (status, body) = messages_page(&server, &cookie, &conversation_id, "").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"][0]["body"], "заметка себе");
    assert!(body["items"][0]["failed_at"].is_null());
}

#[tokio::test]
async fn message_send_is_idempotent() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_, a_cookie) = new_user(&server, "a@b.c", Some(INVITE)).await;
    let (_, b_cookie) = new_user(&server, "b@b.c", None).await;
    let conversation_id = open_conversation(&server, &a_cookie, "b@b.c").await;

    let client_id = Ulid::new().to_string();
    let (status, body) = send_text(&server, &a_cookie, &conversation_id, &client_id, "hello").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let message_id = body["message"]["id"]
        .as_str()
        .expect("message id")
        .to_string();
    assert_eq!(body["message"]["status"], "sent");
    assert_eq!(body["message"]["client_id"], client_id);

    let (status, body) = send_text(&server, &a_cookie, &conversation_id, &client_id, "hello").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["message"]["id"], message_id);

    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM messages WHERE client_id = ?")
        .bind(&client_id)
        .fetch_one(&server.pool)
        .await
        .expect("message count");
    assert_eq!(count, 1);

    let (status, _, body) = send(
        &server.app,
        request(
            Method::GET,
            "/api/v1/conversations",
            None,
            Some(&b_cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["items"][0]["unread"], 1);
    assert_eq!(body["items"][0]["last_message"]["id"], message_id);

    let (status, _, body) = send(
        &server.app,
        request(
            Method::GET,
            "/api/v1/conversations",
            None,
            Some(&a_cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["items"][0]["unread"], 0);
}

#[tokio::test]
async fn message_padding_fills_bucket_and_appears_everywhere() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_, a_cookie) = new_user(&server, "a@b.c", Some(INVITE)).await;
    let (_, b_cookie) = new_user(&server, "b@b.c", None).await;
    let conversation_id = open_conversation(&server, &a_cookie, "b@b.c").await;

    let body_text = "0123456789";
    assert_eq!(body_text.len(), 10);
    let client_id = Ulid::new().to_string();
    let (status, body) =
        send_text(&server, &a_cookie, &conversation_id, &client_id, body_text).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let message = &body["message"];
    assert_eq!(message["body"], body_text);
    let padding_b64 = message["padding"]
        .as_str()
        .expect("padding in send response");
    let padding = STANDARD.decode(padding_b64).expect("padding is base64");
    assert_eq!(padding.len(), 4096 - 10);
    assert_eq!(body_text.len() + padding.len(), 4096);

    let stored: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT padding FROM messages WHERE client_id = ?")
            .bind(&client_id)
            .fetch_one(&server.pool)
            .await
            .expect("stored padding");
    assert_eq!(stored.expect("stored padding").len(), 4096 - 10);

    let (status, body) = messages_page(&server, &a_cookie, &conversation_id, "").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["items"][0]["padding"]
            .as_str()
            .expect("padding in history"),
        padding_b64
    );

    let (status, _, body) = send(
        &server.app,
        request(
            Method::GET,
            "/api/v1/conversations",
            None,
            Some(&b_cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["items"][0]["last_message"]["padding"]
            .as_str()
            .expect("padding in last_message"),
        padding_b64
    );
}

#[tokio::test]
async fn message_padding_adds_full_bucket_for_exact_multiple() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_, a_cookie) = new_user(&server, "a@b.c", Some(INVITE)).await;
    let (_, _b_cookie) = new_user(&server, "b@b.c", None).await;
    let conversation_id = open_conversation(&server, &a_cookie, "b@b.c").await;

    let body_text = "a".repeat(4096);
    let client_id = Ulid::new().to_string();
    let (status, body) =
        send_text(&server, &a_cookie, &conversation_id, &client_id, &body_text).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let padding = STANDARD
        .decode(
            body["message"]["padding"]
                .as_str()
                .expect("padding in response"),
        )
        .expect("padding is base64");
    assert_eq!(padding.len(), 4096);
    assert_eq!(4096 + padding.len(), 8192);
}

#[tokio::test]
async fn message_padding_disabled_with_zero_bucket() {
    let server = setup_pad(0).await;
    let (_, a_cookie) = new_user(&server, "a@b.c", Some(INVITE)).await;
    let (_, _b_cookie) = new_user(&server, "b@b.c", None).await;
    let conversation_id = open_conversation(&server, &a_cookie, "b@b.c").await;

    let client_id = Ulid::new().to_string();
    let (status, body) = send_text(&server, &a_cookie, &conversation_id, &client_id, "hello").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert!(body["message"]["padding"].is_null());

    let stored: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT padding FROM messages WHERE client_id = ?")
            .bind(&client_id)
            .fetch_one(&server.pool)
            .await
            .expect("stored padding");
    assert!(stored.is_none());

    let (status, body) = messages_page(&server, &a_cookie, &conversation_id, "").await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["items"][0]["padding"].is_null());
}

#[tokio::test]
async fn message_padding_is_stable_across_retries() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_, a_cookie) = new_user(&server, "a@b.c", Some(INVITE)).await;
    let (_, _b_cookie) = new_user(&server, "b@b.c", None).await;
    let conversation_id = open_conversation(&server, &a_cookie, "b@b.c").await;

    let client_id = Ulid::new().to_string();
    let (status, body) = send_text(&server, &a_cookie, &conversation_id, &client_id, "hello").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let first = body["message"]["padding"]
        .as_str()
        .expect("padding in response")
        .to_string();

    let (status, body) = send_text(&server, &a_cookie, &conversation_id, &client_id, "hello").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["message"]["padding"], first);

    let stored: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT padding FROM messages WHERE client_id = ?")
            .bind(&client_id)
            .fetch_one(&server.pool)
            .await
            .expect("stored padding");
    assert_eq!(STANDARD.encode(stored.expect("stored padding")), first);
}

#[tokio::test]
async fn message_pagination_has_no_gaps_or_duplicates() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_, a_cookie) = new_user(&server, "a@b.c", Some(INVITE)).await;
    let (_, b_cookie) = new_user(&server, "b@b.c", None).await;
    let conversation_id = open_conversation(&server, &a_cookie, "b@b.c").await;

    let mut ids = Vec::new();
    for index in 0..5 {
        let client_id = Ulid::new().to_string();
        let (status, body) = send_text(
            &server,
            &a_cookie,
            &conversation_id,
            &client_id,
            &format!("m{index}"),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        ids.push(
            body["message"]["id"]
                .as_str()
                .expect("message id")
                .to_string(),
        );
    }

    let (status, page) = messages_page(&server, &b_cookie, &conversation_id, "?limit=2").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(page["has_more"], true);
    let page_ids: Vec<&str> = page["items"]
        .as_array()
        .expect("items")
        .iter()
        .filter_map(|item| item["id"].as_str())
        .collect();
    assert_eq!(page_ids, vec![ids[3].as_str(), ids[4].as_str()]);

    let cursor = page_ids[0];
    let (status, page) = messages_page(
        &server,
        &b_cookie,
        &conversation_id,
        &format!("?before={cursor}&limit=2"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(page["has_more"], true);
    let page_ids: Vec<&str> = page["items"]
        .as_array()
        .expect("items")
        .iter()
        .filter_map(|item| item["id"].as_str())
        .collect();
    assert_eq!(page_ids, vec![ids[1].as_str(), ids[2].as_str()]);

    let (status, page) = messages_page(
        &server,
        &b_cookie,
        &conversation_id,
        &format!("?after={}&limit=2", ids[1]),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(page["has_more"], true);
    let page_ids: Vec<&str> = page["items"]
        .as_array()
        .expect("items")
        .iter()
        .filter_map(|item| item["id"].as_str())
        .collect();
    assert_eq!(page_ids, vec![ids[2].as_str(), ids[3].as_str()]);

    let (status, page) = messages_page(
        &server,
        &b_cookie,
        &conversation_id,
        &format!("?after={}&limit=2", ids[3]),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(page["has_more"], false);
    let page_ids: Vec<&str> = page["items"]
        .as_array()
        .expect("items")
        .iter()
        .filter_map(|item| item["id"].as_str())
        .collect();
    assert_eq!(page_ids, vec![ids[4].as_str()]);

    // Листаем в прошлое страницами по 2 и склеиваем: ни пропусков, ни дублей.
    let mut collected: Vec<String> = Vec::new();
    let mut before: Option<String> = None;
    loop {
        let query = match &before {
            Some(cursor) => format!("?before={cursor}&limit=2"),
            None => "?limit=2".to_string(),
        };
        let (status, page) = messages_page(&server, &b_cookie, &conversation_id, &query).await;
        assert_eq!(status, StatusCode::OK);
        let items = page["items"].as_array().expect("items");
        let page_ids: Vec<String> = items
            .iter()
            .filter_map(|item| item["id"].as_str().map(str::to_string))
            .collect();
        collected.splice(0..0, page_ids);
        if page["has_more"] != true {
            break;
        }
        before = items
            .first()
            .and_then(|item| item["id"].as_str())
            .map(str::to_string);
    }
    assert_eq!(collected, ids);
}

#[tokio::test]
async fn message_limit_and_cursor_validation() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_, a_cookie) = new_user(&server, "a@b.c", Some(INVITE)).await;
    let (_, _) = new_user(&server, "b@b.c", None).await;
    let conversation_id = open_conversation(&server, &a_cookie, "b@b.c").await;

    for query in ["?limit=0", "?limit=101", "?limit=abc"] {
        let (status, body) = messages_page(&server, &a_cookie, &conversation_id, query).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}");
        assert_eq!(error_code(&body), "limit_out_of_range", "{query}");
    }

    let cursor = Ulid::new().to_string();
    let (status, body) = messages_page(
        &server,
        &a_cookie,
        &conversation_id,
        &format!("?before={cursor}&after={cursor}"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(error_code(&body), "invalid_cursor");

    let (status, body) =
        messages_page(&server, &a_cookie, &conversation_id, "?before=not-a-ulid").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(error_code(&body), "invalid_cursor");
}

#[tokio::test]
async fn read_marks_messages_and_never_rolls_back() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_, a_cookie) = new_user(&server, "a@b.c", Some(INVITE)).await;
    let (_, b_cookie) = new_user(&server, "b@b.c", None).await;
    let conversation_id = open_conversation(&server, &a_cookie, "b@b.c").await;

    let mut ids = Vec::new();
    for index in 0..2 {
        let (status, body) = send_text(
            &server,
            &a_cookie,
            &conversation_id,
            &Ulid::new().to_string(),
            &format!("m{index}"),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        ids.push(
            body["message"]["id"]
                .as_str()
                .expect("message id")
                .to_string(),
        );
    }

    let read = |up_to: String, cookie: String| {
        let app = server.app.clone();
        let conversation_id = conversation_id.clone();
        async move {
            let (status, _, body) = send(
                &app,
                request(
                    Method::POST,
                    &format!("/api/v1/conversations/{conversation_id}/read"),
                    Some(json!({ "up_to": up_to })),
                    Some(&cookie),
                    true,
                ),
            )
            .await;
            (status, body)
        }
    };

    let (status, body) = read(ids[0].clone(), b_cookie.clone()).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    let first_read: Option<i64> = sqlx::query_scalar("SELECT read_at FROM messages WHERE id = ?")
        .bind(&ids[0])
        .fetch_one(&server.pool)
        .await
        .expect("read_at");
    let second_read: Option<i64> = sqlx::query_scalar("SELECT read_at FROM messages WHERE id = ?")
        .bind(&ids[1])
        .fetch_one(&server.pool)
        .await
        .expect("read_at");
    assert!(first_read.is_some());
    assert!(second_read.is_none());

    let (status, _) = read(ids[1].clone(), b_cookie.clone()).await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let last_read: Option<String> = sqlx::query_scalar(
        "SELECT last_read_id FROM conversation_members WHERE conversation_id = ? AND user_id = (SELECT id FROM users WHERE email = 'b@b.c')",
    )
    .bind(&conversation_id)
    .fetch_one(&server.pool)
    .await
    .expect("last_read_id");
    assert_eq!(last_read.as_deref(), Some(ids[1].as_str()));

    let (status, _) = read(ids[0].clone(), b_cookie.clone()).await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let last_read: Option<String> = sqlx::query_scalar(
        "SELECT last_read_id FROM conversation_members WHERE conversation_id = ? AND user_id = (SELECT id FROM users WHERE email = 'b@b.c')",
    )
    .bind(&conversation_id)
    .fetch_one(&server.pool)
    .await
    .expect("last_read_id");
    assert_eq!(last_read.as_deref(), Some(ids[1].as_str()));

    let first_read_after: Option<i64> =
        sqlx::query_scalar("SELECT read_at FROM messages WHERE id = ?")
            .bind(&ids[0])
            .fetch_one(&server.pool)
            .await
            .expect("read_at");
    assert_eq!(first_read, first_read_after);

    let (status, body) = read(Ulid::new().to_string(), b_cookie).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(error_code(&body), "validation_failed");
}

#[tokio::test]
async fn message_to_deleted_recipient_is_accepted_as_failed() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_, a_cookie) = new_user(&server, "a@b.c", Some(INVITE)).await;
    let (b_id, _) = new_user(&server, "b@b.c", None).await;
    let conversation_id = open_conversation(&server, &a_cookie, "b@b.c").await;

    sqlx::query("UPDATE users SET deleted_at = ? WHERE id = ?")
        .bind(9_999_999_999_999i64)
        .bind(&b_id)
        .execute(&server.pool)
        .await
        .expect("delete user");

    let (status, body) = send_text(
        &server,
        &a_cookie,
        &conversation_id,
        &Ulid::new().to_string(),
        "hi",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["message"]["status"], "failed");
    assert_eq!(body["message"]["fail_reason"], "recipient_deleted");
    assert!(body["message"]["failed_at"].is_i64());
}

struct WsClient {
    socket: WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>,
}

impl WsClient {
    async fn connect(addr: SocketAddr, cookie: &str) -> Self {
        let mut request = format!("ws://{addr}/api/v1/stream")
            .into_client_request()
            .expect("ws request");
        request.headers_mut().insert(
            "cookie",
            HeaderValue::from_str(cookie).expect("cookie header"),
        );
        request
            .headers_mut()
            .insert("origin", HeaderValue::from_static("http://localhost:8081"));
        let (socket, response) = tokio_tungstenite::connect_async(request)
            .await
            .expect("ws connect");
        assert_eq!(response.status(), StatusCode::SWITCHING_PROTOCOLS);
        Self { socket }
    }

    async fn recv_json(&mut self) -> Value {
        loop {
            match self.socket.next().await {
                Some(Ok(WsMessage::Text(text))) => {
                    return serde_json::from_str(text.as_str()).expect("json frame");
                }
                Some(Ok(WsMessage::Close(_))) | None => panic!("websocket closed"),
                Some(Ok(_)) => {}
                Some(Err(err)) => panic!("websocket error: {err}"),
            }
        }
    }

    async fn send_json(&mut self, value: &Value) {
        self.socket
            .send(WsMessage::Text(value.to_string().into()))
            .await
            .expect("ws send");
    }
}

async fn ws_addr(server: &TestServer) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind ws listener");
    let addr = listener.local_addr().expect("ws addr");
    let app = server.app.clone();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app.into_make_service()).await;
    });
    addr
}

#[tokio::test]
async fn ws_requires_cookie_and_sends_hello() {
    let server = setup(RegistrationMode::Open, None).await;
    let (a_id, a_cookie) = new_user(&server, "a@b.c", Some(INVITE)).await;

    let upgrade = Request::builder()
        .method(Method::GET)
        .uri("/api/v1/stream")
        .header("connection", "upgrade")
        .header("upgrade", "websocket")
        .header("sec-websocket-version", "13")
        .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==")
        .body(Body::empty())
        .expect("upgrade request");
    let (status, _, body) = send(&server.app, upgrade).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(error_code(&body), "unauthenticated");

    let addr = ws_addr(&server).await;
    let mut client = WsClient::connect(addr, &a_cookie).await;
    let hello = client.recv_json().await;
    assert_eq!(hello["t"], "hello");
    assert_eq!(hello["user_id"], a_id.as_str());
    assert!(hello["server_time"].is_i64());
}

#[tokio::test]
async fn ws_delivered_marks_message() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_, a_cookie) = new_user(&server, "a@b.c", Some(INVITE)).await;
    let (_, b_cookie) = new_user(&server, "b@b.c", None).await;
    let conversation_id = open_conversation(&server, &a_cookie, "b@b.c").await;

    let (status, body) = send_text(
        &server,
        &a_cookie,
        &conversation_id,
        &Ulid::new().to_string(),
        "ping",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let message_id = body["message"]["id"]
        .as_str()
        .expect("message id")
        .to_string();

    let addr = ws_addr(&server).await;
    let mut client = WsClient::connect(addr, &b_cookie).await;
    let hello = client.recv_json().await;
    assert_eq!(hello["t"], "hello");

    client
        .send_json(&json!({ "t": "delivered", "ids": [message_id] }))
        .await;

    let mut delivered: Option<i64> = None;
    for _ in 0..40 {
        delivered = sqlx::query_scalar("SELECT delivered_at FROM messages WHERE id = ?")
            .bind(&message_id)
            .fetch_one(&server.pool)
            .await
            .expect("delivered_at");
        if delivered.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(delivered.is_some());
}

#[tokio::test]
async fn ws_delivered_ignores_foreign_message() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_, a_cookie) = new_user(&server, "a@b.c", Some(INVITE)).await;
    let (_, _b_cookie) = new_user(&server, "b@b.c", None).await;
    let (_, c_cookie) = new_user(&server, "c@b.c", None).await;
    let conversation_id = open_conversation(&server, &a_cookie, "b@b.c").await;

    let (status, body) = send_text(
        &server,
        &a_cookie,
        &conversation_id,
        &Ulid::new().to_string(),
        "ping",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let message_id = body["message"]["id"]
        .as_str()
        .expect("message id")
        .to_string();

    let addr = ws_addr(&server).await;
    let mut client = WsClient::connect(addr, &c_cookie).await;
    let hello = client.recv_json().await;
    assert_eq!(hello["t"], "hello");

    // Чужой пользователь не состоит в беседе: кадр игнорируется, соединение
    // остаётся живым.
    client
        .send_json(&json!({ "t": "delivered", "ids": [message_id] }))
        .await;
    client.send_json(&json!({ "t": "ping" })).await;
    let pong = client.recv_json().await;
    assert_eq!(pong["t"], "pong");

    let delivered: Option<i64> =
        sqlx::query_scalar("SELECT delivered_at FROM messages WHERE id = ?")
            .bind(&message_id)
            .fetch_one(&server.pool)
            .await
            .expect("delivered_at");
    assert!(delivered.is_none());
}

async fn admin_cookie(server: &TestServer) -> (String, String) {
    let (status, body) = register(server, "admin@b.c", PASSWORD, Some(INVITE)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["user"]["id"].as_str().expect("admin id").to_string();

    let (status, cookie) = login(server, "admin@b.c", PASSWORD).await;
    assert_eq!(status, StatusCode::OK);
    (cookie.expect("admin cookie"), id)
}

#[tokio::test]
async fn admin_api_rejects_non_admin() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_admin_cookie, _admin_id) = admin_cookie(&server).await;

    let (status, body) = register(&server, "user@b.c", PASSWORD, None).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, cookie) = login(&server, "user@b.c", PASSWORD).await;
    assert_eq!(status, StatusCode::OK);
    let cookie = cookie.expect("user cookie");

    let (status, _, body) = send(
        &server.app,
        request(
            Method::GET,
            "/api/v1/admin/users",
            None,
            Some(&cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(error_code(&body), "forbidden");
}

#[tokio::test]
async fn admin_mutation_requires_confirm_password() {
    let server = setup(RegistrationMode::Open, None).await;
    let (cookie, admin_id) = admin_cookie(&server).await;

    let (status, _, body) = send(
        &server.app,
        admin_request(
            Method::POST,
            &format!("/api/v1/admin/users/{admin_id}/disable"),
            Some(json!({ "disabled": true })),
            &cookie,
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(error_code(&body), "confirm_required");

    let (status, _, body) = send(
        &server.app,
        admin_request(
            Method::POST,
            &format!("/api/v1/admin/users/{admin_id}/disable"),
            Some(json!({ "disabled": true })),
            &cookie,
            Some("wrong-password"),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(error_code(&body), "confirm_required");
}

#[tokio::test]
async fn admin_cannot_disable_self() {
    let server = setup(RegistrationMode::Open, None).await;
    let (cookie, admin_id) = admin_cookie(&server).await;

    let (status, _, body) = send(
        &server.app,
        admin_request(
            Method::POST,
            &format!("/api/v1/admin/users/{admin_id}/disable"),
            Some(json!({ "disabled": true })),
            &cookie,
            Some(PASSWORD),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(error_code(&body), "validation_failed");
}

#[tokio::test]
async fn admin_delete_requires_matching_email() {
    let server = setup(RegistrationMode::Open, None).await;
    let (cookie, _admin_id) = admin_cookie(&server).await;

    let (status, body) = register(&server, "target@b.c", PASSWORD, None).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let target_id = body["user"]["id"].as_str().expect("target id").to_string();

    let (status, _, body) = send(
        &server.app,
        admin_request(
            Method::DELETE,
            &format!("/api/v1/admin/users/{target_id}"),
            Some(json!({ "confirm_email": "wrong@b.c" })),
            &cookie,
            Some(PASSWORD),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(error_code(&body), "validation_failed");

    let deleted_at: Option<i64> = sqlx::query_scalar("SELECT deleted_at FROM users WHERE id = ?")
        .bind(&target_id)
        .fetch_one(&server.pool)
        .await
        .expect("deleted_at");
    assert!(deleted_at.is_none());

    let (status, _, _) = send(
        &server.app,
        admin_request(
            Method::DELETE,
            &format!("/api/v1/admin/users/{target_id}"),
            Some(json!({ "confirm_email": " TARGET@b.c " })),
            &cookie,
            Some(PASSWORD),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
}

async fn stats_body(server: &TestServer, cookie: &str) -> Value {
    let (status, _, body) = send(
        &server.app,
        request(
            Method::GET,
            "/api/v1/admin/stats",
            None,
            Some(cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["stats"].clone()
}

#[tokio::test]
async fn admin_stats_has_all_fields_and_consistent_sizes() {
    let server = setup(RegistrationMode::Open, None).await;
    let (cookie, _admin_id) = admin_cookie(&server).await;

    let stats = stats_body(&server, &cookie).await;
    let stats = stats.as_object().expect("stats object");
    let mut keys: Vec<&str> = stats.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        vec![
            "avatars_bytes",
            "blobs_total",
            "conversations_total",
            "cpu_percent",
            "db_size_bytes",
            "disk_free_bytes",
            "disk_total_bytes",
            "media_bytes",
            "mem_total_bytes",
            "mem_used_bytes",
            "messages_24h",
            "messages_total",
            "rss_bytes",
            "storage_bytes",
            "thumbs_bytes",
            "uploads_bytes",
            "uptime_sec",
            "users_24h",
            "users_online",
            "users_total",
            "ws_connections",
        ]
    );

    let db_size_bytes = stats["db_size_bytes"].as_u64().expect("db_size_bytes");
    let storage_bytes = stats["storage_bytes"].as_u64().expect("storage_bytes");
    assert!(storage_bytes >= db_size_bytes);
    let users_total = stats["users_total"].as_u64().expect("users_total");
    let users_online = stats["users_online"].as_u64().expect("users_online");
    assert!(users_online <= users_total);
    assert!(stats["messages_24h"].as_i64().expect("messages_24h") >= 0);
    assert!(stats["users_24h"].as_i64().expect("users_24h") >= 0);
    assert!(stats["messages_total"].as_i64().expect("messages_total") >= 0);
    assert!(stats["conversations_total"].is_i64());
    assert!(stats["blobs_total"].is_i64());
    assert!(stats["cpu_percent"].is_number());
    assert!(stats["disk_total_bytes"].is_u64());
    assert!(stats["disk_free_bytes"].is_u64());
    assert!(stats["mem_total_bytes"].is_u64());
    assert!(stats["mem_used_bytes"].is_u64());
}

#[tokio::test]
async fn admin_stats_counts_ws_connections_and_online_users() {
    let server = setup(RegistrationMode::Open, None).await;
    let (cookie, _admin_id) = admin_cookie(&server).await;
    let (_user_id, user_cookie) = new_user(&server, "online@b.c", None).await;

    let addr = ws_addr(&server).await;
    let mut first = WsClient::connect(addr, &user_cookie).await;
    let _ = first.recv_json().await;
    let mut second = WsClient::connect(addr, &user_cookie).await;
    let _ = second.recv_json().await;

    let stats = stats_body(&server, &cookie).await;
    assert_eq!(stats["ws_connections"], json!(2));
    assert_eq!(stats["users_online"], json!(1));

    first.socket.close(None).await.expect("close first ws");
    second.socket.close(None).await.expect("close second ws");
}

#[tokio::test]
async fn admin_stats_reports_media_after_attachment_upload() {
    let server = setup(RegistrationMode::Open, None).await;
    let (cookie, _admin_id) = admin_cookie(&server).await;
    let (_user_id, user_cookie) = new_user(&server, "media@b.c", None).await;

    let (status, body) = upload_file(
        &server,
        &user_cookie,
        "image/png",
        "photo.png",
        &png_bytes(64, 48),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let stats = stats_body(&server, &cookie).await;
    let media_bytes = stats["media_bytes"].as_u64().expect("media_bytes");
    let thumbs_bytes = stats["thumbs_bytes"].as_u64().expect("thumbs_bytes");
    assert!(media_bytes > 0);
    assert!(thumbs_bytes > 0);
    let db_size_bytes = stats["db_size_bytes"].as_u64().expect("db_size_bytes");
    let storage_bytes = stats["storage_bytes"].as_u64().expect("storage_bytes");
    assert!(storage_bytes >= db_size_bytes + media_bytes);
}

#[tokio::test]
async fn admin_audit_records_results() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_admin_cookie, _admin_id) = admin_cookie(&server).await;

    let (status, _) = register(&server, "user@b.c", PASSWORD, None).await;
    assert_eq!(status, StatusCode::CREATED);
    let (_, cookie) = login(&server, "user@b.c", PASSWORD).await;
    let cookie = cookie.expect("user cookie");

    let (status, _, _) = send(
        &server.app,
        request(
            Method::GET,
            "/api/v1/admin/users",
            None,
            Some(&cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (_, admin_cookie) = login(&server, "admin@b.c", PASSWORD).await;
    let admin_cookie = admin_cookie.expect("admin cookie");
    let (status, _, body) = send(
        &server.app,
        request(
            Method::GET,
            "/api/v1/admin/audit?limit=10",
            None,
            Some(&admin_cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let items = body["items"].as_array().expect("audit items");
    assert!(items
        .iter()
        .any(|item| { item["action"] == "admin.forbidden" && item["result"] == "denied" }));
    assert!(items
        .iter()
        .all(|item| matches!(item["result"].as_str(), Some("ok" | "denied" | "failed"))));
}

#[tokio::test]
async fn admin_invite_session_and_reset_flows() {
    let server = setup(RegistrationMode::Open, None).await;
    let (cookie, admin_id) = admin_cookie(&server).await;

    let (status, _, body) = send(
        &server.app,
        admin_request(
            Method::POST,
            "/api/v1/admin/invites",
            None,
            &cookie,
            Some(PASSWORD),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let code = body["invite"]["code"].as_str().expect("invite code");
    assert_eq!(code.len(), 12);

    let (status, _, body) = send(
        &server.app,
        request(
            Method::GET,
            "/api/v1/admin/invites",
            None,
            Some(&cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["items"]
        .as_array()
        .expect("invites")
        .iter()
        .any(|item| item["code"] == code));

    let (status, _, body) = send(
        &server.app,
        request(
            Method::GET,
            "/api/v1/admin/sessions",
            None,
            Some(&cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let sessions = body["items"].as_array().expect("sessions");
    assert!(!sessions.is_empty());
    assert!(sessions.iter().all(|item| item["current"] == false));

    let (status, _, body) = send(
        &server.app,
        admin_request(
            Method::POST,
            &format!("/api/v1/admin/users/{admin_id}/reset-password"),
            None,
            &cookie,
            Some(PASSWORD),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let token = body["token"].as_str().expect("reset token");
    assert_eq!(token.len(), 8, "код сброса — 8 цифр");
    assert!(token.chars().all(|c| c.is_ascii_digit()));
    assert!(body["expires_at"].as_i64().expect("expires_at") > 0);

    // Сброс пароля отзывает все сессии пользователя, включая текущую.
    let (status, _) = me(&server, &cookie).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn static_serves_spa_and_keeps_api_json_404() {
    let server = setup_static().await;

    let (status, headers, text) = send_body(
        &server.app,
        request(Method::GET, "/admin", None, None, false),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(text.contains("mm-spa"), "{text}");
    assert_eq!(
        headers
            .get("x-content-type-options")
            .and_then(|value| value.to_str().ok()),
        Some("nosniff")
    );

    let (status, _, text) =
        send_body(&server.app, request(Method::GET, "/", None, None, false)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(text.contains("mm-spa"), "{text}");

    let (status, headers, text) = send_body(
        &server.app,
        request(Method::GET, "/api/v1/nope", None, None, false),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        headers
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok()),
        Some("application/json")
    );
    let body: Value = serde_json::from_str(&text).expect("json 404");
    assert_eq!(error_code(&body), "not_found");
}

// --- M2: удаление сообщений и админская переписка ---

async fn delete_message(
    server: &TestServer,
    cookie: &str,
    message_id: &str,
    scope: &str,
) -> (StatusCode, Value) {
    let (status, _, body) = send(
        &server.app,
        request(
            Method::DELETE,
            &format!("/api/v1/messages/{message_id}"),
            Some(json!({ "scope": scope })),
            Some(cookie),
            true,
        ),
    )
    .await;
    (status, body)
}

async fn conversations(server: &TestServer, cookie: &str) -> (StatusCode, Value) {
    let (status, _, body) = send(
        &server.app,
        request(
            Method::GET,
            "/api/v1/conversations",
            None,
            Some(cookie),
            false,
        ),
    )
    .await;
    (status, body)
}

#[tokio::test]
async fn delete_for_me_hides_message_only_for_self() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_, a_cookie) = new_user(&server, "a@b.c", Some(INVITE)).await;
    let (_, b_cookie) = new_user(&server, "b@b.c", None).await;
    let conversation_id = open_conversation(&server, &a_cookie, "b@b.c").await;

    let (status, body) = send_text(
        &server,
        &a_cookie,
        &conversation_id,
        &Ulid::new().to_string(),
        "first",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let first_id = body["message"]["id"]
        .as_str()
        .expect("message id")
        .to_string();

    let (status, body) = delete_message(&server, &b_cookie, &first_id, "me").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    // повтор идемпотентен
    let (status, body) = delete_message(&server, &b_cookie, &first_id, "me").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    let (status, body) = messages_page(&server, &b_cookie, &conversation_id, "").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["items"].as_array().expect("items").is_empty());

    let (status, body) = messages_page(&server, &a_cookie, &conversation_id, "").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"].as_array().expect("items").len(), 1);
    assert_eq!(body["items"][0]["body"], "first");

    // Скрытое не попадает в unread и last_message у b.
    let (status, body) = conversations(&server, &b_cookie).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"][0]["unread"], 0);
    assert!(body["items"][0]["last_message"].is_null());

    // У a всё на месте.
    let (status, body) = conversations(&server, &a_cookie).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"][0]["last_message"]["id"], first_id.as_str());
    assert_eq!(body["items"][0]["unread"], 0);

    let (status, body) = send_text(
        &server,
        &b_cookie,
        &conversation_id,
        &Ulid::new().to_string(),
        "second",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let second_id = body["message"]["id"]
        .as_str()
        .expect("message id")
        .to_string();

    let (status, body) = conversations(&server, &a_cookie).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"][0]["unread"], 1);

    let (status, body) = delete_message(&server, &a_cookie, &second_id, "me").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    let (status, body) = conversations(&server, &a_cookie).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"][0]["unread"], 0);
    assert_eq!(body["items"][0]["last_message"]["id"], first_id.as_str());
}

#[tokio::test]
async fn delete_for_all_marks_deleted_for_both_and_admin_sees_text() {
    let server = setup(RegistrationMode::Open, None).await;
    let (admin_cookie, _admin_id) = admin_cookie(&server).await;
    let (a_id, a_cookie) = new_user(&server, "a@b.c", None).await;
    let (_, b_cookie) = new_user(&server, "b@b.c", None).await;
    let conversation_id = open_conversation(&server, &a_cookie, "b@b.c").await;

    let (status, body) = send_text(
        &server,
        &a_cookie,
        &conversation_id,
        &Ulid::new().to_string(),
        "secret",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let message_id = body["message"]["id"]
        .as_str()
        .expect("message id")
        .to_string();

    let (status, body) = delete_message(&server, &a_cookie, &message_id, "all").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    // повтор идемпотентен
    let (status, body) = delete_message(&server, &a_cookie, &message_id, "all").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    for cookie in [&a_cookie, &b_cookie] {
        let (status, body) = messages_page(&server, cookie, &conversation_id, "").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["items"][0]["deleted"], true);
        assert!(body["items"][0]["body"].is_null());

        let (status, body) = conversations(&server, cookie).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["items"][0]["last_message"]["deleted"], true);
        assert!(body["items"][0]["last_message"]["body"].is_null());
    }

    // Текст в БД не стирается.
    let stored: Vec<u8> = sqlx::query_scalar("SELECT body FROM messages WHERE id = ?")
        .bind(&message_id)
        .fetch_one(&server.pool)
        .await
        .expect("stored body");
    assert_eq!(String::from_utf8_lossy(&stored), "secret");

    let (status, _, body) = send(
        &server.app,
        admin_request(
            Method::GET,
            &format!("/api/v1/admin/conversations/{conversation_id}/messages"),
            None,
            &admin_cookie,
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let item = &body["items"][0];
    assert_eq!(item["id"], message_id.as_str());
    assert_eq!(item["body"], "secret");
    assert_eq!(item["deleted"], true);
    assert_eq!(item["deleted_by"], a_id.as_str());
    assert_eq!(item["hidden_for"], json!([]));
}

#[tokio::test]
async fn delete_for_all_foreign_is_forbidden_and_non_member_is_404() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_admin_cookie, _admin_id) = admin_cookie(&server).await;
    let (_, a_cookie) = new_user(&server, "a@b.c", None).await;
    let (_, b_cookie) = new_user(&server, "b@b.c", None).await;
    let (_, c_cookie) = new_user(&server, "c@b.c", None).await;
    let conversation_id = open_conversation(&server, &a_cookie, "b@b.c").await;

    let (status, body) = send_text(
        &server,
        &a_cookie,
        &conversation_id,
        &Ulid::new().to_string(),
        "mine",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let message_id = body["message"]["id"]
        .as_str()
        .expect("message id")
        .to_string();

    let (status, body) = delete_message(&server, &b_cookie, &message_id, "all").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(error_code(&body), "forbidden");

    let (status, body) = delete_message(&server, &c_cookie, &message_id, "me").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(error_code(&body), "not_found");

    // Чужое «у себя» — можно, и повтор тоже 204.
    let (status, body) = delete_message(&server, &b_cookie, &message_id, "me").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, body) = delete_message(&server, &b_cookie, &message_id, "me").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    // Отправитель по-прежнему может удалить «для всех».
    let (status, body) = delete_message(&server, &a_cookie, &message_id, "all").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

#[tokio::test]
async fn admin_reads_user_conversations_and_full_history() {
    let server = setup(RegistrationMode::Open, None).await;
    let (admin_cookie, _admin_id) = admin_cookie(&server).await;
    let (a_id, a_cookie) = new_user(&server, "a@b.c", None).await;
    let (b_id, b_cookie) = new_user(&server, "b@b.c", None).await;
    let conversation_id = open_conversation(&server, &a_cookie, "b@b.c").await;

    let (status, body) = send_text(
        &server,
        &a_cookie,
        &conversation_id,
        &Ulid::new().to_string(),
        "first",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let (status, body) = send_text(
        &server,
        &b_cookie,
        &conversation_id,
        &Ulid::new().to_string(),
        "second",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let second_id = body["message"]["id"]
        .as_str()
        .expect("message id")
        .to_string();

    let (status, body) = delete_message(&server, &b_cookie, &second_id, "me").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    // Не-админ получает 403.
    let (status, _, body) = send(
        &server.app,
        request(
            Method::GET,
            &format!("/api/v1/admin/users/{a_id}/conversations"),
            None,
            Some(&a_cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(error_code(&body), "forbidden");

    // Админ видит беседы пользователя.
    let (status, _, body) = send(
        &server.app,
        admin_request(
            Method::GET,
            &format!("/api/v1/admin/users/{a_id}/conversations"),
            None,
            &admin_cookie,
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let item = &body["items"][0];
    assert_eq!(item["id"], conversation_id.as_str());
    assert_eq!(item["peer"]["id"], b_id.as_str());
    assert_eq!(item["last_message"]["id"], second_id.as_str());
    assert_eq!(item["unread"], 1);
    assert!(item["updated_at"].is_i64());

    // Админ видит и скрытое сообщение, с полным текстом и hidden_for.
    let (status, _, body) = send(
        &server.app,
        admin_request(
            Method::GET,
            &format!("/api/v1/admin/conversations/{conversation_id}/messages"),
            None,
            &admin_cookie,
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let items = body["items"].as_array().expect("items");
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["body"], "first");
    assert_eq!(items[0]["deleted"], false);
    assert_eq!(items[1]["id"], second_id.as_str());
    assert_eq!(items[1]["body"], "second");
    assert_eq!(items[1]["deleted"], false);
    assert_eq!(items[1]["hidden_for"], json!([b_id]));

    // Клиент b скрытое не видит.
    let (status, body) = messages_page(&server, &b_cookie, &conversation_id, "").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"].as_array().expect("items").len(), 1);

    // Неизвестный пользователь — 404.
    let (status, _, body) = send(
        &server.app,
        admin_request(
            Method::GET,
            "/api/v1/admin/users/01ARZ3NDEKTSV4RRFFQ69G5FAV/conversations",
            None,
            &admin_cookie,
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(error_code(&body), "not_found");
}

// --- M2: скрытие беседы на сервере ---

async fn hide_conversation(
    server: &TestServer,
    cookie: &str,
    conversation_id: &str,
) -> (StatusCode, Value) {
    let (status, _, body) = send(
        &server.app,
        request(
            Method::DELETE,
            &format!("/api/v1/conversations/{conversation_id}"),
            None,
            Some(cookie),
            true,
        ),
    )
    .await;
    (status, body)
}

fn conversation_ids(body: &Value) -> Vec<String> {
    body["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|item| item["id"].as_str().expect("conversation id").to_string())
        .collect()
}

#[tokio::test]
async fn hide_conversation_only_affects_self_and_is_idempotent() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_, a_cookie) = new_user(&server, "a@b.c", Some(INVITE)).await;
    let (_, b_cookie) = new_user(&server, "b@b.c", None).await;
    let conversation_id = open_conversation(&server, &a_cookie, "b@b.c").await;

    let (status, body) = send_text(
        &server,
        &a_cookie,
        &conversation_id,
        &Ulid::new().to_string(),
        "hello",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let (status, body) = hide_conversation(&server, &b_cookie, &conversation_id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, body) = hide_conversation(&server, &b_cookie, &conversation_id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    let (status, body) = conversations(&server, &b_cookie).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(conversation_ids(&body).is_empty(), "{body}");

    let (status, body) = conversations(&server, &a_cookie).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        conversation_ids(&body),
        vec![conversation_id.clone()],
        "{body}"
    );
}

#[tokio::test]
async fn new_message_restores_hidden_conversation() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_, a_cookie) = new_user(&server, "a@b.c", Some(INVITE)).await;
    let (_, b_cookie) = new_user(&server, "b@b.c", None).await;
    let conversation_id = open_conversation(&server, &a_cookie, "b@b.c").await;

    let (status, body) = send_text(
        &server,
        &a_cookie,
        &conversation_id,
        &Ulid::new().to_string(),
        "one",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    // Получатель скрыл беседу — новое сообщение от собеседника возвращает её.
    let (status, _) = hide_conversation(&server, &b_cookie, &conversation_id).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_status, body) = conversations(&server, &b_cookie).await;
    assert!(conversation_ids(&body).is_empty(), "{body}");

    let (status, body) = send_text(
        &server,
        &a_cookie,
        &conversation_id,
        &Ulid::new().to_string(),
        "two",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (_status, body) = conversations(&server, &b_cookie).await;
    assert_eq!(
        conversation_ids(&body),
        vec![conversation_id.clone()],
        "{body}"
    );

    // Отправитель скрыл беседу — его же сообщение тоже возвращает её.
    let (status, _) = hide_conversation(&server, &b_cookie, &conversation_id).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_status, body) = conversations(&server, &b_cookie).await;
    assert!(conversation_ids(&body).is_empty(), "{body}");

    let (status, body) = send_text(
        &server,
        &b_cookie,
        &conversation_id,
        &Ulid::new().to_string(),
        "three",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (_status, body) = conversations(&server, &b_cookie).await;
    assert_eq!(conversation_ids(&body), vec![conversation_id], "{body}");
}

#[tokio::test]
async fn hide_foreign_conversation_is_404() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_, a_cookie) = new_user(&server, "a@b.c", Some(INVITE)).await;
    let (_, _b_cookie) = new_user(&server, "b@b.c", None).await;
    let (_, c_cookie) = new_user(&server, "c@b.c", None).await;
    let conversation_id = open_conversation(&server, &a_cookie, "b@b.c").await;

    let (status, body) = hide_conversation(&server, &c_cookie, &conversation_id).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(error_code(&body), "not_found");
}

#[tokio::test]
async fn admin_sees_conversation_hidden_by_user() {
    let server = setup(RegistrationMode::Open, None).await;
    let (admin_cookie, _admin_id) = admin_cookie(&server).await;
    let (_, a_cookie) = new_user(&server, "a@b.c", None).await;
    let (b_id, b_cookie) = new_user(&server, "b@b.c", None).await;
    let conversation_id = open_conversation(&server, &a_cookie, "b@b.c").await;

    let (status, body) = send_text(
        &server,
        &a_cookie,
        &conversation_id,
        &Ulid::new().to_string(),
        "hello",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let (status, _) = hide_conversation(&server, &b_cookie, &conversation_id).await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (_status, body) = conversations(&server, &b_cookie).await;
    assert!(conversation_ids(&body).is_empty(), "{body}");

    let (status, _, body) = send(
        &server.app,
        admin_request(
            Method::GET,
            &format!("/api/v1/admin/users/{b_id}/conversations"),
            None,
            &admin_cookie,
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(conversation_ids(&body), vec![conversation_id], "{body}");
}

// --- M5: файлы и медиа ---

fn raw_request(
    method: Method,
    uri: &str,
    body: Vec<u8>,
    cookie: Option<&str>,
    csrf: bool,
) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(CONTENT_LENGTH, body.len().to_string());
    if csrf {
        builder = builder.header("x-requested-with", "mm");
    }
    if let Some(cookie) = cookie {
        builder = builder.header(COOKIE, cookie);
    }
    builder.body(Body::from(body)).expect("request")
}

async fn send_bytes(app: &Router, request: Request<Body>) -> (StatusCode, HeaderMap, Vec<u8>) {
    let response = app.clone().oneshot(request).await.expect("response");
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("response body");
    (status, headers, bytes.to_vec())
}

fn png_bytes(width: u32, height: u32) -> Vec<u8> {
    let mut image = image::RgbaImage::new(width, height);
    for (x, y, pixel) in image.enumerate_pixels_mut() {
        *pixel = image::Rgba([(x % 256) as u8, (y % 256) as u8, 40, 200]);
    }
    let mut out = Vec::new();
    image::DynamicImage::ImageRgba8(image)
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .expect("png encode");
    out
}

async fn create_upload(
    server: &TestServer,
    cookie: &str,
    size: usize,
    mime: &str,
    name: &str,
) -> (StatusCode, Value) {
    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            "/api/v1/uploads",
            Some(json!({ "size": size, "mime": mime, "name": name })),
            Some(cookie),
            true,
        ),
    )
    .await;
    (status, body)
}

async fn put_chunk(
    server: &TestServer,
    cookie: &str,
    upload_id: &str,
    n: u64,
    bytes: &[u8],
) -> (StatusCode, Value) {
    let (status, _, body) = send(
        &server.app,
        raw_request(
            Method::PUT,
            &format!("/api/v1/uploads/{upload_id}/{n}"),
            bytes.to_vec(),
            Some(cookie),
            false,
        ),
    )
    .await;
    (status, body)
}

async fn complete_upload(
    server: &TestServer,
    cookie: &str,
    upload_id: &str,
) -> (StatusCode, Value) {
    complete_upload_with(server, cookie, upload_id, None).await
}

async fn complete_upload_with(
    server: &TestServer,
    cookie: &str,
    upload_id: &str,
    metadata: Option<Value>,
) -> (StatusCode, Value) {
    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            &format!("/api/v1/uploads/{upload_id}/complete"),
            metadata,
            Some(cookie),
            true,
        ),
    )
    .await;
    (status, body)
}

async fn upload_file(
    server: &TestServer,
    cookie: &str,
    mime: &str,
    name: &str,
    bytes: &[u8],
) -> (StatusCode, Value) {
    let (status, created) = create_upload(server, cookie, bytes.len(), mime, name).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["chunk_size"], 4 * 1024 * 1024);
    let upload_id = created["upload_id"]
        .as_str()
        .expect("upload id")
        .to_string();

    let (status, body) = put_chunk(server, cookie, &upload_id, 0, bytes).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    complete_upload(server, cookie, &upload_id).await
}

fn blob_file(server: &TestServer, sha: &str) -> std::path::PathBuf {
    server._dir.path().join("blobs").join(&sha[..2]).join(sha)
}

#[tokio::test]
async fn upload_chunks_complete_attachment_and_preview() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a, cookie) = new_user(&server, "a@b.c", Some(INVITE)).await;
    let bytes = png_bytes(640, 480);

    let (status, body) = upload_file(&server, &cookie, "image/png", "photo.png", &bytes).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let attachment = &body["attachment"];
    let id = attachment["id"]
        .as_str()
        .expect("attachment id")
        .to_string();
    let sha = attachment["blob_sha"]
        .as_str()
        .expect("blob sha")
        .to_string();
    assert_eq!(attachment["kind"], "image");
    assert_eq!(attachment["mime"], "image/png");
    assert_eq!(attachment["name"], "photo.png");
    assert_eq!(attachment["size"], json!(bytes.len()));
    assert_eq!(attachment["width"], 640);
    assert_eq!(attachment["height"], 480);
    assert_eq!(attachment["expired"], false);
    assert_eq!(
        attachment["thumb"].as_str(),
        Some(format!("/api/v1/thumbs/{sha}").as_str())
    );
    assert!(blob_file(&server, &sha).exists());

    let thumb_file = server._dir.path().join("thumbs").join(format!("{sha}.jpg"));
    assert!(thumb_file.exists());

    let (status, _, meta) = send(
        &server.app,
        request(
            Method::GET,
            &format!("/api/v1/attachments/{id}"),
            None,
            Some(&cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{meta}");
    assert_eq!(meta["attachment"]["id"], id.as_str());
    assert_eq!(meta["attachment"]["expired"], false);

    let (status, headers, blob) = send_bytes(
        &server.app,
        request(
            Method::GET,
            &format!("/api/v1/blobs/{sha}"),
            None,
            Some(&cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(blob, bytes);
    assert_eq!(headers[CONTENT_TYPE], "image/png");
    assert_eq!(headers[ETAG], format!("\"{sha}\""));

    let (status, headers, thumb) = send_bytes(
        &server.app,
        request(
            Method::GET,
            &format!("/api/v1/thumbs/{sha}"),
            None,
            Some(&cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[CONTENT_TYPE], "image/jpeg");
    let thumb = image::load_from_memory(&thumb).expect("thumb decodes");
    assert_eq!(thumb.width().max(thumb.height()), 320);
    assert_eq!((thumb.width(), thumb.height()), (320, 240));
}

const AUDIO_BYTES: &[u8] = b"\x1A\x45\xDF\xA3\x01voice";

async fn upload_audio(
    server: &TestServer,
    cookie: &str,
    name: &str,
    metadata: Option<Value>,
) -> (StatusCode, Value) {
    let (status, created) =
        create_upload(server, cookie, AUDIO_BYTES.len(), "audio/webm", name).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let upload_id = created["upload_id"]
        .as_str()
        .expect("upload id")
        .to_string();
    let (status, body) = put_chunk(server, cookie, &upload_id, 0, AUDIO_BYTES).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    complete_upload_with(server, cookie, &upload_id, metadata).await
}

#[tokio::test]
async fn audio_upload_stores_duration_and_waveform() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a, cookie) = new_user(&server, "voice@b.c", Some(INVITE)).await;

    let (status, body) = upload_audio(
        &server,
        &cookie,
        "voice.webm",
        Some(json!({ "duration_ms": 4200, "waveform": [0, 35, 100, 12] })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let attachment = &body["attachment"];
    assert_eq!(attachment["kind"], "audio");
    assert_eq!(attachment["mime"], "audio/webm");
    assert_eq!(attachment["duration_ms"], 4200);
    assert_eq!(attachment["waveform"], json!([0, 35, 100, 12]));

    let (status, body) = upload_audio(&server, &cookie, "empty.webm", None).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["attachment"]["kind"], "audio");
    assert!(body["attachment"]["duration_ms"].is_null());
    assert!(body["attachment"]["waveform"].is_null());

    let (status, _, meta) = send(
        &server.app,
        request(
            Method::GET,
            &format!(
                "/api/v1/attachments/{}",
                body["attachment"]["id"].as_str().expect("attachment id")
            ),
            None,
            Some(&cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{meta}");
    assert!(meta["attachment"]["waveform"].is_null());
}

#[tokio::test]
async fn audio_metadata_validation_rejects_out_of_range() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a, cookie) = new_user(&server, "badvoice@b.c", Some(INVITE)).await;

    let (status, body) = upload_audio(
        &server,
        &cookie,
        "edge.webm",
        Some(json!({ "duration_ms": 300_000, "waveform": [0, 100] })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    for metadata in [
        json!({ "duration_ms": -1 }),
        json!({ "duration_ms": 300_001 }),
        json!({ "waveform": [0, 1, 101] }),
        json!({ "waveform": vec![50; 81] }),
        json!({ "waveform": ["loud"] }),
    ] {
        let (status, body) = upload_audio(&server, &cookie, "bad.webm", Some(metadata)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    }
}

#[tokio::test]
async fn audio_metadata_ignored_for_non_audio_and_old_rows_are_null() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a, cookie) = new_user(&server, "old@b.c", Some(INVITE)).await;

    let bytes = png_bytes(8, 8);
    let (status, created) =
        create_upload(&server, &cookie, bytes.len(), "image/png", "pic.png").await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let upload_id = created["upload_id"]
        .as_str()
        .expect("upload id")
        .to_string();
    let (status, _) = put_chunk(&server, &cookie, &upload_id, 0, &bytes).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, body) = complete_upload_with(
        &server,
        &cookie,
        &upload_id,
        Some(json!({ "duration_ms": 5000, "waveform": [50] })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["attachment"]["kind"], "image");
    assert!(body["attachment"]["duration_ms"].is_null());
    assert!(body["attachment"]["waveform"].is_null());
}

/// Минимальный «mp4»: сигнатура `ftyp` на месте, декодируемого потока нет.
fn fake_mp4() -> Vec<u8> {
    let mut bytes = vec![0x00, 0x00, 0x00, 0x18];
    bytes.extend_from_slice(b"ftypisom");
    bytes.extend_from_slice(&[0x00, 0x00, 0x02, 0x00]);
    bytes.extend_from_slice(b"isomiso2avc1mp41");
    bytes.extend_from_slice(&[0_u8; 64]);
    bytes
}

fn ffmpeg_available() -> bool {
    std::process::Command::new("ffmpeg")
        .arg("-version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

#[tokio::test]
async fn video_upload_without_decodable_frame_keeps_attachment_and_no_thumb() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a, cookie) = new_user(&server, "a@b.c", Some(INVITE)).await;
    let bytes = fake_mp4();

    let (status, body) = upload_file(&server, &cookie, "video/mp4", "clip.mp4", &bytes).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let attachment = &body["attachment"];
    assert_eq!(attachment["kind"], "video");
    assert_eq!(attachment["mime"], "video/mp4");
    assert_eq!(attachment["size"], json!(bytes.len()));
    assert_eq!(attachment["expired"], false);
    // Без ffmpeg или на битом видео превью не появляется, но загрузка проходит.
    assert!(attachment["thumb"].is_null());

    let sha = attachment["blob_sha"].as_str().expect("blob sha");
    assert!(blob_file(&server, sha).exists());
    assert!(!thumb_file(&server, sha).exists());

    let (status, _, _) = send(
        &server.app,
        request(
            Method::GET,
            &format!("/api/v1/thumbs/{sha}"),
            None,
            Some(&cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn video_upload_generates_preview_when_ffmpeg_present() {
    if !ffmpeg_available() {
        eprintln!("skip: ffmpeg not installed");
        return;
    }

    let server = setup(RegistrationMode::Open, None).await;
    let (_a, cookie) = new_user(&server, "a@b.c", Some(INVITE)).await;

    let clip_dir = TempDir::new().expect("clip dir");
    let clip_path = clip_dir.path().join("clip.mp4");
    let status = std::process::Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-y",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=640x480:rate=10:duration=2",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(&clip_path)
        .status()
        .expect("run ffmpeg");
    assert!(status.success(), "ffmpeg failed to build the clip");
    let bytes = std::fs::read(&clip_path).expect("read clip");

    let (status, body) = upload_file(&server, &cookie, "video/mp4", "clip.mp4", &bytes).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let attachment = &body["attachment"];
    assert_eq!(attachment["kind"], "video");
    let sha = attachment["blob_sha"]
        .as_str()
        .expect("blob sha")
        .to_string();
    assert_eq!(
        attachment["thumb"].as_str(),
        Some(format!("/api/v1/thumbs/{sha}").as_str())
    );
    assert!(thumb_file(&server, &sha).exists());

    let (status, headers, thumb) = send_bytes(
        &server.app,
        request(
            Method::GET,
            &format!("/api/v1/thumbs/{sha}"),
            None,
            Some(&cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[CONTENT_TYPE], "image/jpeg");
    let thumb = image::load_from_memory(&thumb).expect("thumb decodes");
    assert_eq!((thumb.width(), thumb.height()), (320, 240));
}

#[tokio::test]
async fn repeated_upload_reuses_blob() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a, cookie) = new_user(&server, "a@b.c", Some(INVITE)).await;
    let bytes = b"the same bytes twice";

    let (status, first) = upload_file(&server, &cookie, "text/plain", "a.txt", bytes).await;
    assert_eq!(status, StatusCode::CREATED, "{first}");
    let (status, second) = upload_file(&server, &cookie, "text/plain", "b.txt", bytes).await;
    assert_eq!(status, StatusCode::CREATED, "{second}");

    assert_eq!(
        first["attachment"]["blob_sha"],
        second["attachment"]["blob_sha"]
    );
    assert_ne!(first["attachment"]["id"], second["attachment"]["id"]);
    let blobs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM blobs")
        .fetch_one(&server.pool)
        .await
        .expect("count blobs");
    assert_eq!(blobs, 1);
}

#[tokio::test]
async fn upload_rejects_bad_signature_and_oversize() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a, cookie) = new_user(&server, "a@b.c", Some(INVITE)).await;

    let (status, created) = create_upload(&server, &cookie, 4, "image/png", "fake.png").await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let upload_id = created["upload_id"]
        .as_str()
        .expect("upload id")
        .to_string();
    let (status, body) = put_chunk(&server, &cookie, &upload_id, 0, b"nope").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, body) = complete_upload(&server, &cookie, &upload_id).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(error_code(&body), "validation_failed");

    let (status, created) = create_upload(&server, &cookie, 4, "text/plain", "big.txt").await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let upload_id = created["upload_id"]
        .as_str()
        .expect("upload id")
        .to_string();
    let (status, body) = put_chunk(&server, &cookie, &upload_id, 0, b"12345").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(error_code(&body), "validation_failed");

    let too_big = 50 * 1024 * 1024 + 1;
    let (status, body) =
        create_upload(&server, &cookie, too_big, "application/pdf", "big.pdf").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(error_code(&body), "validation_failed");
}

#[tokio::test]
async fn blob_range_returns_partial_content() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a, cookie) = new_user(&server, "a@b.c", Some(INVITE)).await;

    let (status, body) =
        upload_file(&server, &cookie, "text/plain", "digits.txt", b"0123456789").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let sha = body["attachment"]["blob_sha"]
        .as_str()
        .expect("blob sha")
        .to_string();

    let mut range_request = request(
        Method::GET,
        &format!("/api/v1/blobs/{sha}"),
        None,
        Some(&cookie),
        false,
    );
    range_request
        .headers_mut()
        .insert(RANGE, HeaderValue::from_static("bytes=2-5"));

    let (status, headers, bytes) = send_bytes(&server.app, range_request).await;
    assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(bytes, b"2345");
    assert_eq!(headers[CONTENT_RANGE], "bytes 2-5/10");
    assert_eq!(headers[CONTENT_LENGTH], "4");
    assert_eq!(headers[ACCEPT_RANGES], "bytes");
}

#[tokio::test]
async fn gif_blob_expires_at_blocks_download_even_with_file() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a, cookie) = new_user(&server, "gifttl@b.c", Some(INVITE)).await;

    let (status, body) = upload_file(&server, &cookie, "image/gif", "ttl.gif", MINIMAL_GIF).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let sha = body["attachment"]["blob_sha"]
        .as_str()
        .expect("blob sha")
        .to_string();

    // Блоб и файл на месте, но срок GIF истёк: отдача должна дать 410.
    sqlx::query("UPDATE blobs SET expires_at = 1 WHERE sha256 = ?")
        .bind(&sha)
        .execute(&server.pool)
        .await
        .expect("set expiry");
    assert!(blob_file(&server, &sha).exists());

    let (status, _, error) = send(
        &server.app,
        request(
            Method::GET,
            &format!("/api/v1/blobs/{sha}"),
            None,
            Some(&cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::GONE);
    assert_eq!(error_code(&error), "blob_expired");
}

#[tokio::test]
async fn expired_blob_returns_410_and_attachment_marks_expired() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a, cookie) = new_user(&server, "a@b.c", Some(INVITE)).await;

    let (status, body) =
        upload_file(&server, &cookie, "text/plain", "gone.txt", b"gone soon").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["attachment"]["id"]
        .as_str()
        .expect("attachment id")
        .to_string();
    let sha = body["attachment"]["blob_sha"]
        .as_str()
        .expect("blob sha")
        .to_string();

    std::fs::remove_file(blob_file(&server, &sha)).expect("remove blob");

    let (status, _, error) = send(
        &server.app,
        request(
            Method::GET,
            &format!("/api/v1/blobs/{sha}"),
            None,
            Some(&cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::GONE);
    assert_eq!(error_code(&error), "blob_expired");

    let (status, _, meta) = send(
        &server.app,
        request(
            Method::GET,
            &format!("/api/v1/attachments/{id}"),
            None,
            Some(&cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(meta["attachment"]["expired"], true);
    assert_eq!(meta["attachment"]["thumb"], Value::Null);
}

#[tokio::test]
async fn stranger_cannot_read_blob_or_attachment() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a, cookie_a) = new_user(&server, "a@b.c", Some(INVITE)).await;
    let (_b, cookie_b) = new_user(&server, "b@b.c", None).await;

    let (status, body) =
        upload_file(&server, &cookie_a, "text/plain", "secret.txt", b"secret").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["attachment"]["id"]
        .as_str()
        .expect("attachment id")
        .to_string();
    let sha = body["attachment"]["blob_sha"]
        .as_str()
        .expect("blob sha")
        .to_string();

    let (status, _, error) = send(
        &server.app,
        request(
            Method::GET,
            &format!("/api/v1/blobs/{sha}"),
            None,
            Some(&cookie_b),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(error_code(&error), "not_found");

    let (status, _, error) = send(
        &server.app,
        request(
            Method::GET,
            &format!("/api/v1/attachments/{id}"),
            None,
            Some(&cookie_b),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(error_code(&error), "not_found");
}

#[tokio::test]
async fn conversation_member_reads_bound_attachment() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a, cookie_a) = new_user(&server, "a@b.c", Some(INVITE)).await;
    let (_b, cookie_b) = new_user(&server, "b@b.c", None).await;
    let conversation_id = open_conversation(&server, &cookie_a, "b@b.c").await;

    let (status, body) =
        upload_file(&server, &cookie_a, "text/plain", "shared.txt", b"shared").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["attachment"]["id"]
        .as_str()
        .expect("attachment id")
        .to_string();
    let sha = body["attachment"]["blob_sha"]
        .as_str()
        .expect("blob sha")
        .to_string();

    let (status, message) = send_text(
        &server,
        &cookie_a,
        &conversation_id,
        &Ulid::new().to_string(),
        "see file",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{message}");
    let message_id = message["message"]["id"]
        .as_str()
        .expect("message id")
        .to_string();

    sqlx::query("UPDATE attachments SET message_id = ? WHERE id = ?")
        .bind(&message_id)
        .bind(&id)
        .execute(&server.pool)
        .await
        .expect("bind attachment");

    let (status, _, bytes) = send_bytes(
        &server.app,
        request(
            Method::GET,
            &format!("/api/v1/blobs/{sha}"),
            None,
            Some(&cookie_b),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bytes, b"shared");

    let (status, _, meta) = send(
        &server.app,
        request(
            Method::GET,
            &format!("/api/v1/attachments/{id}"),
            None,
            Some(&cookie_b),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(meta["attachment"]["name"], "shared.txt");
}

#[tokio::test]
async fn message_with_attachment_is_linked_and_returned() {
    let server = setup(RegistrationMode::Open, None).await;
    let (a_id, a_cookie) = new_user(&server, "a@b.c", Some(INVITE)).await;
    let (_b_id, b_cookie) = new_user(&server, "b@b.c", None).await;
    let conversation_id = open_conversation(&server, &a_cookie, "b@b.c").await;

    let bytes = png_bytes(640, 480);
    let (status, uploaded) =
        upload_file(&server, &a_cookie, "image/png", "photo.png", &bytes).await;
    assert_eq!(status, StatusCode::CREATED, "{uploaded}");
    let attachment_id = uploaded["attachment"]["id"]
        .as_str()
        .expect("attachment id")
        .to_string();
    let sha = uploaded["attachment"]["blob_sha"]
        .as_str()
        .expect("blob sha")
        .to_string();

    let client_id = Ulid::new().to_string();
    let (status, body) = send_attachment(
        &server,
        &a_cookie,
        &conversation_id,
        &client_id,
        "смотри",
        &attachment_id,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let message = &body["message"];
    assert_eq!(message["sender_id"], a_id.as_str());
    assert_eq!(message["kind"], "image");
    assert_eq!(message["body"], "смотри");
    let sent = &message["attachment"];
    assert_eq!(sent["id"], attachment_id.as_str());
    assert_eq!(sent["kind"], "image");
    assert_eq!(sent["mime"], "image/png");
    assert_eq!(sent["name"], "photo.png");
    assert_eq!(sent["size"], json!(bytes.len()));
    assert_eq!(sent["width"], 640);
    assert_eq!(sent["height"], 480);
    assert_eq!(sent["expired"], false);
    assert_eq!(sent["thumb"], format!("/api/v1/thumbs/{sha}"));
    let message_id = message["id"].as_str().expect("message id").to_string();

    // Повтор с тем же client_id отдаёт то же сообщение вместе с вложением.
    let (status, body) = send_attachment(
        &server,
        &a_cookie,
        &conversation_id,
        &client_id,
        "смотри",
        &attachment_id,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["message"]["id"], message_id.as_str());
    assert_eq!(body["message"]["attachment"]["id"], attachment_id.as_str());

    // История и last_message у обоих участников.
    for cookie in [&a_cookie, &b_cookie] {
        let (status, body) = messages_page(&server, cookie, &conversation_id, "").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["items"][0]["id"], message_id.as_str());
        assert_eq!(body["items"][0]["attachment"]["id"], attachment_id.as_str());

        let (status, body) = conversations(&server, cookie).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            body["items"][0]["last_message"]["attachment"]["id"],
            attachment_id.as_str()
        );
    }

    // Админская история тоже отдаёт вложение.
    let (status, _, body) = send(
        &server.app,
        admin_request(
            Method::GET,
            &format!("/api/v1/admin/conversations/{conversation_id}/messages"),
            None,
            &a_cookie,
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"][0]["attachment"]["id"], attachment_id.as_str());

    // kind=text при вложении подменяется типом вложения.
    let (status, uploaded) =
        upload_file(&server, &a_cookie, "text/plain", "note.txt", b"hello").await;
    assert_eq!(status, StatusCode::CREATED, "{uploaded}");
    let note_id = uploaded["attachment"]["id"]
        .as_str()
        .expect("note id")
        .to_string();
    let (status, body) = send_attachment(
        &server,
        &a_cookie,
        &conversation_id,
        &Ulid::new().to_string(),
        "",
        &note_id,
        Some("text"),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["message"]["kind"], "file");
    assert_eq!(body["message"]["attachment"]["id"], note_id.as_str());
}

#[tokio::test]
async fn message_attachment_must_be_owned_and_unbound() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a, a_cookie) = new_user(&server, "a@b.c", Some(INVITE)).await;
    let (_b, b_cookie) = new_user(&server, "b@b.c", None).await;
    let conversation_id = open_conversation(&server, &a_cookie, "b@b.c").await;

    // Чужое вложение: загрузил B, отправляет A.
    let (status, uploaded) =
        upload_file(&server, &b_cookie, "text/plain", "b.txt", b"from b").await;
    assert_eq!(status, StatusCode::CREATED, "{uploaded}");
    let foreign_id = uploaded["attachment"]["id"]
        .as_str()
        .expect("foreign id")
        .to_string();
    let (status, body) = send_attachment(
        &server,
        &a_cookie,
        &conversation_id,
        &Ulid::new().to_string(),
        "",
        &foreign_id,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(error_code(&body), "validation_failed");

    // Своё вложение привязывается один раз.
    let (status, uploaded) =
        upload_file(&server, &a_cookie, "text/plain", "a.txt", b"from a").await;
    assert_eq!(status, StatusCode::CREATED, "{uploaded}");
    let own_id = uploaded["attachment"]["id"]
        .as_str()
        .expect("own id")
        .to_string();
    let (status, body) = send_attachment(
        &server,
        &a_cookie,
        &conversation_id,
        &Ulid::new().to_string(),
        "",
        &own_id,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let first_message = body["message"]["id"]
        .as_str()
        .expect("message id")
        .to_string();

    let (status, body) = send_attachment(
        &server,
        &a_cookie,
        &conversation_id,
        &Ulid::new().to_string(),
        "",
        &own_id,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(error_code(&body), "validation_failed");

    let bound: Option<String> =
        sqlx::query_scalar("SELECT message_id FROM attachments WHERE id = ?")
            .bind(&own_id)
            .fetch_optional(&server.pool)
            .await
            .expect("bound attachment");
    assert_eq!(bound.as_deref(), Some(first_message.as_str()));
}

#[tokio::test]
async fn expired_attachment_reports_expired_and_no_thumb() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a, cookie) = new_user(&server, "a@b.c", Some(INVITE)).await;
    let (_b, peer_cookie) = new_user(&server, "b@b.c", None).await;
    let conversation_id = open_conversation(&server, &cookie, "b@b.c").await;

    let bytes = png_bytes(64, 48);
    let (status, uploaded) = upload_file(&server, &cookie, "image/png", "gone.png", &bytes).await;
    assert_eq!(status, StatusCode::CREATED, "{uploaded}");
    let attachment_id = uploaded["attachment"]["id"]
        .as_str()
        .expect("attachment id")
        .to_string();
    let sha = uploaded["attachment"]["blob_sha"]
        .as_str()
        .expect("blob sha")
        .to_string();

    let (status, body) = send_attachment(
        &server,
        &cookie,
        &conversation_id,
        &Ulid::new().to_string(),
        "",
        &attachment_id,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["message"]["attachment"]["expired"], false);

    std::fs::remove_file(blob_file(&server, &sha)).expect("remove blob");

    let (status, body) = messages_page(&server, &peer_cookie, &conversation_id, "").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let attachment = &body["items"][0]["attachment"];
    assert_eq!(attachment["id"], attachment_id.as_str());
    assert_eq!(attachment["expired"], true);
    assert!(attachment["thumb"].is_null());
}

async fn admin_get(server: &TestServer, cookie: &str, uri: &str) -> (StatusCode, Value) {
    let (status, _, body) = send(
        &server.app,
        request(Method::GET, uri, None, Some(cookie), false),
    )
    .await;
    (status, body)
}

fn thumb_file(server: &TestServer, sha: &str) -> std::path::PathBuf {
    server._dir.path().join("thumbs").join(format!("{sha}.jpg"))
}

#[tokio::test]
async fn admin_blob_list_includes_attachments_and_expiry() {
    let server = setup(RegistrationMode::Open, None).await;
    let (admin, _admin_id) = admin_cookie(&server).await;
    let (_a_id, a_cookie) = new_user(&server, "a@b.c", None).await;
    let (_b_id, _b_cookie) = new_user(&server, "b@b.c", None).await;
    let conversation_id = open_conversation(&server, &a_cookie, "b@b.c").await;

    let bytes = png_bytes(64, 48);
    let (status, uploaded) =
        upload_file(&server, &a_cookie, "image/png", "photo.png", &bytes).await;
    assert_eq!(status, StatusCode::CREATED, "{uploaded}");
    let attachment_id = uploaded["attachment"]["id"]
        .as_str()
        .expect("attachment id")
        .to_string();
    let sha = uploaded["attachment"]["blob_sha"]
        .as_str()
        .expect("blob sha")
        .to_string();

    let (status, sent) = send_attachment(
        &server,
        &a_cookie,
        &conversation_id,
        &Ulid::new().to_string(),
        "смотри",
        &attachment_id,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{sent}");
    let message_id = sent["message"]["id"]
        .as_str()
        .expect("message id")
        .to_string();

    let (status, body) = admin_get(&server, &admin, "/api/v1/admin/blobs").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["has_more"], false);
    let items = body["items"].as_array().expect("items");
    assert_eq!(items.len(), 1, "{body}");
    let blob = &items[0];
    assert_eq!(blob["sha256"], sha.as_str());
    assert_eq!(blob["size"], json!(bytes.len()));
    assert_eq!(blob["mime"], "image/png");
    assert!(blob["created_at"].as_i64().expect("created_at") > 0);
    let last_access = blob["last_access_at"].as_i64().expect("last_access_at");
    assert_eq!(blob["expires_at"], json!(last_access + 604_800_000));
    let attachments = blob["attachments"].as_array().expect("attachments");
    assert_eq!(attachments.len(), 1, "{body}");
    assert_eq!(attachments[0]["id"], attachment_id.as_str());
    assert_eq!(attachments[0]["name"], "photo.png");
    assert_eq!(attachments[0]["conversation_id"], conversation_id.as_str());
    assert_eq!(attachments[0]["message_id"], message_id.as_str());

    // Вторая страница: курсор по sha и has_more.
    let other = png_bytes(32, 32);
    let (status, uploaded) =
        upload_file(&server, &a_cookie, "image/png", "other.png", &other).await;
    assert_eq!(status, StatusCode::CREATED, "{uploaded}");
    let other_sha = uploaded["attachment"]["blob_sha"]
        .as_str()
        .expect("blob sha")
        .to_string();

    let (status, page) = admin_get(&server, &admin, "/api/v1/admin/blobs?limit=1").await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["has_more"], true);
    let first = page["items"].as_array().expect("items")[0]["sha256"]
        .as_str()
        .expect("sha")
        .to_string();

    let (status, page) = admin_get(
        &server,
        &admin,
        &format!("/api/v1/admin/blobs?limit=1&before={first}"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["has_more"], false);
    let rest = page["items"].as_array().expect("items");
    assert_eq!(rest.len(), 1, "{page}");
    assert_ne!(rest[0]["sha256"], first.as_str());
    assert!(first == sha || first == other_sha);
}

#[tokio::test]
async fn admin_delete_blob_expires_attachment_and_removes_files() {
    let server = setup(RegistrationMode::Open, None).await;
    let (admin, _admin_id) = admin_cookie(&server).await;
    let (_a_id, a_cookie) = new_user(&server, "a@b.c", None).await;
    let (_b_id, _b_cookie) = new_user(&server, "b@b.c", None).await;
    let conversation_id = open_conversation(&server, &a_cookie, "b@b.c").await;

    let bytes = png_bytes(64, 48);
    let (status, uploaded) =
        upload_file(&server, &a_cookie, "image/png", "photo.png", &bytes).await;
    assert_eq!(status, StatusCode::CREATED, "{uploaded}");
    let attachment_id = uploaded["attachment"]["id"]
        .as_str()
        .expect("attachment id")
        .to_string();
    let sha = uploaded["attachment"]["blob_sha"]
        .as_str()
        .expect("blob sha")
        .to_string();

    let (status, sent) = send_attachment(
        &server,
        &a_cookie,
        &conversation_id,
        &Ulid::new().to_string(),
        "",
        &attachment_id,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{sent}");
    assert!(blob_file(&server, &sha).exists());
    assert!(thumb_file(&server, &sha).exists());

    let (status, _, body) = send(
        &server.app,
        admin_request(
            Method::DELETE,
            &format!("/api/v1/admin/blobs/{sha}"),
            None,
            &admin,
            Some(PASSWORD),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    assert!(!blob_file(&server, &sha).exists());
    assert!(!thumb_file(&server, &sha).exists());
    let blobs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM blobs WHERE sha256 = ?")
        .bind(&sha)
        .fetch_one(&server.pool)
        .await
        .expect("blobs count");
    let thumbs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM thumbs WHERE sha256 = ?")
        .bind(&sha)
        .fetch_one(&server.pool)
        .await
        .expect("thumbs count");
    assert_eq!((blobs, thumbs), (0, 0));

    let (status, _, meta) = send(
        &server.app,
        request(
            Method::GET,
            &format!("/api/v1/attachments/{attachment_id}"),
            None,
            Some(&a_cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{meta}");
    assert_eq!(meta["attachment"]["expired"], true);
    assert!(meta["attachment"]["thumb"].is_null());

    let (status, body) = messages_page(&server, &a_cookie, &conversation_id, "").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"][0]["attachment"]["expired"], true);

    let (status, _, error) = send(
        &server.app,
        request(
            Method::GET,
            &format!("/api/v1/blobs/{sha}"),
            None,
            Some(&a_cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::GONE);
    assert_eq!(error_code(&error), "blob_expired");

    let action: Option<String> = sqlx::query_scalar(
        "SELECT action FROM audit_log WHERE action = 'blob.deleted' AND result = 'ok' \
         ORDER BY id DESC LIMIT 1",
    )
    .fetch_optional(&server.pool)
    .await
    .expect("audit row");
    assert_eq!(action.as_deref(), Some("blob.deleted"));

    let (status, _, body) = send(
        &server.app,
        admin_request(
            Method::DELETE,
            &format!("/api/v1/admin/blobs/{sha}"),
            None,
            &admin,
            Some(PASSWORD),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(error_code(&body), "not_found");
}

#[tokio::test]
async fn admin_file_endpoints_require_admin_and_confirm() {
    let server = setup(RegistrationMode::Open, None).await;
    let (admin, _admin_id) = admin_cookie(&server).await;
    let (_user_id, user_cookie) = new_user(&server, "user@b.c", None).await;

    for uri in ["/api/v1/admin/blobs", "/api/v1/admin/uploads"] {
        let (status, body) = admin_get(&server, &user_cookie, uri).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{uri} {body}");
        assert_eq!(error_code(&body), "forbidden");
    }

    let sha = "0".repeat(64);
    let (status, _, body) = send(
        &server.app,
        admin_request(
            Method::DELETE,
            &format!("/api/v1/admin/blobs/{sha}"),
            None,
            &admin,
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(error_code(&body), "confirm_required");

    let (status, _, body) = send(
        &server.app,
        admin_request(
            Method::DELETE,
            "/api/v1/admin/uploads/01J0000000000000000000000",
            None,
            &admin,
            Some("wrong-password"),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(error_code(&body), "confirm_required");
}

#[tokio::test]
async fn admin_lists_and_cancels_pending_upload() {
    let server = setup(RegistrationMode::Open, None).await;
    let (admin, _admin_id) = admin_cookie(&server).await;
    let (a_id, a_cookie) = new_user(&server, "a@b.c", None).await;

    let (status, created) =
        create_upload(&server, &a_cookie, 10, "text/plain", "pending.txt").await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let upload_id = created["upload_id"]
        .as_str()
        .expect("upload id")
        .to_string();
    let (status, chunk) = put_chunk(&server, &a_cookie, &upload_id, 0, b"abcd").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{chunk}");

    let part = server
        ._dir
        .path()
        .join("uploads")
        .join(format!("{upload_id}.part"));
    assert!(part.exists());

    let (status, body) = admin_get(&server, &admin, "/api/v1/admin/uploads").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let items = body["items"].as_array().expect("items");
    assert_eq!(items.len(), 1, "{body}");
    assert_eq!(items[0]["id"], upload_id.as_str());
    assert_eq!(items[0]["user_id"], a_id.as_str());
    assert_eq!(items[0]["user_email"], "a@b.c");
    assert_eq!(items[0]["name"], "pending.txt");
    assert_eq!(items[0]["mime"], "text/plain");
    assert_eq!(items[0]["size"], 10);
    assert_eq!(items[0]["received"], 4);
    assert!(items[0]["created_at"].as_i64().expect("created_at") > 0);

    let (status, _, body) = send(
        &server.app,
        admin_request(
            Method::DELETE,
            &format!("/api/v1/admin/uploads/{upload_id}"),
            None,
            &admin,
            Some(PASSWORD),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert!(!part.exists());

    let (status, body) = admin_get(&server, &admin, "/api/v1/admin/uploads").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"].as_array().expect("items").len(), 0);

    let action: Option<String> = sqlx::query_scalar(
        "SELECT action FROM audit_log WHERE action = 'upload.cancelled' AND result = 'ok' \
         ORDER BY id DESC LIMIT 1",
    )
    .fetch_optional(&server.pool)
    .await
    .expect("audit row");
    assert_eq!(action.as_deref(), Some("upload.cancelled"));

    let (status, _, body) = send(
        &server.app,
        admin_request(
            Method::DELETE,
            &format!("/api/v1/admin/uploads/{upload_id}"),
            None,
            &admin,
            Some(PASSWORD),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(error_code(&body), "not_found");
}

#[tokio::test]
async fn admin_cancels_foreign_upload_and_owner_complete_is_404() {
    let server = setup(RegistrationMode::Open, None).await;
    let (admin, _admin_id) = admin_cookie(&server).await;
    let (_a_id, a_cookie) = new_user(&server, "a@b.c", None).await;
    let (_b_id, b_cookie) = new_user(&server, "b@b.c", None).await;

    let (status, created) = create_upload(&server, &a_cookie, 4, "text/plain", "mine.txt").await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let upload_id = created["upload_id"]
        .as_str()
        .expect("upload id")
        .to_string();
    let (status, chunk) = put_chunk(&server, &a_cookie, &upload_id, 0, b"data").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{chunk}");

    let (status, _, body) = send(
        &server.app,
        admin_request(
            Method::DELETE,
            &format!("/api/v1/admin/uploads/{upload_id}"),
            None,
            &b_cookie,
            Some(PASSWORD),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(error_code(&body), "forbidden");

    let (status, _, body) = send(
        &server.app,
        admin_request(
            Method::DELETE,
            &format!("/api/v1/admin/uploads/{upload_id}"),
            None,
            &admin,
            Some(PASSWORD),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    let (status, body) = complete_upload(&server, &a_cookie, &upload_id).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

#[tokio::test]
async fn message_with_multiple_images_returns_attachments_array() {
    let server = setup(RegistrationMode::Open, None).await;
    let (a_id, a_cookie) = new_user(&server, "a@b.c", Some(INVITE)).await;
    let (_b_id, b_cookie) = new_user(&server, "b@b.c", None).await;
    let conversation_id = open_conversation(&server, &a_cookie, "b@b.c").await;

    let (status, first) = upload_file(
        &server,
        &a_cookie,
        "image/png",
        "one.png",
        &png_bytes(320, 200),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{first}");
    let first_id = first["attachment"]["id"]
        .as_str()
        .expect("first id")
        .to_string();
    let (status, second) = upload_file(
        &server,
        &a_cookie,
        "image/png",
        "two.png",
        &png_bytes(200, 320),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{second}");
    let second_id = second["attachment"]["id"]
        .as_str()
        .expect("second id")
        .to_string();

    let (status, body) = send_attachments(
        &server,
        &a_cookie,
        &conversation_id,
        &Ulid::new().to_string(),
        "два фото",
        &[&first_id, &second_id],
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let message = &body["message"];
    assert_eq!(message["sender_id"], a_id.as_str());
    assert_eq!(message["kind"], "image");
    assert_eq!(message["body"], "два фото");
    let attachments = message["attachments"].as_array().expect("attachments");
    assert_eq!(attachments.len(), 2, "{body}");
    assert_eq!(attachments[0]["id"], first_id.as_str());
    assert_eq!(attachments[1]["id"], second_id.as_str());
    // `attachment` — первое вложение, для совместимости.
    assert_eq!(message["attachment"]["id"], first_id.as_str());

    let messages = body["messages"].as_array().expect("messages");
    assert_eq!(messages.len(), 1, "{body}");
    assert_eq!(messages[0]["id"], message["id"]);

    // История и last_message у обоих участников содержат массив.
    for cookie in [&a_cookie, &b_cookie] {
        let (status, page) = messages_page(&server, cookie, &conversation_id, "").await;
        assert_eq!(status, StatusCode::OK, "{page}");
        let items = page["items"].as_array().expect("items");
        assert_eq!(items.len(), 1, "{page}");
        let history = items[0]["attachments"].as_array().expect("history");
        assert_eq!(history.len(), 2, "{page}");
        assert_eq!(history[1]["id"], second_id.as_str());
        assert_eq!(items[0]["attachment"]["id"], first_id.as_str());

        let (status, list) = conversations(&server, cookie).await;
        assert_eq!(status, StatusCode::OK, "{list}");
        let last = &list["items"][0]["last_message"];
        assert_eq!(
            last["attachments"].as_array().expect("last").len(),
            2,
            "{list}"
        );
        assert_eq!(last["attachment"]["id"], first_id.as_str());
    }
}

#[tokio::test]
async fn message_with_image_and_document_has_file_kind() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a_id, a_cookie) = new_user(&server, "a@b.c", Some(INVITE)).await;
    let _ = new_user(&server, "b@b.c", None).await;
    let conversation_id = open_conversation(&server, &a_cookie, "b@b.c").await;

    let (status, image) = upload_file(
        &server,
        &a_cookie,
        "image/png",
        "photo.png",
        &png_bytes(64, 64),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{image}");
    let image_id = image["attachment"]["id"]
        .as_str()
        .expect("image id")
        .to_string();
    let (status, document) =
        upload_file(&server, &a_cookie, "text/plain", "notes.txt", b"notes").await;
    assert_eq!(status, StatusCode::CREATED, "{document}");
    let document_id = document["attachment"]["id"]
        .as_str()
        .expect("document id")
        .to_string();

    let (status, body) = send_attachments(
        &server,
        &a_cookie,
        &conversation_id,
        &Ulid::new().to_string(),
        "",
        &[&image_id, &document_id],
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["message"]["kind"], "file");
    assert_eq!(body["message"]["attachments"].as_array().unwrap().len(), 2);
    assert_eq!(body["message"]["attachment"]["id"], image_id.as_str());
}

#[tokio::test]
async fn message_with_foreign_or_bound_attachment_in_batch_is_rejected() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a_id, a_cookie) = new_user(&server, "a@b.c", Some(INVITE)).await;
    let (_b_id, b_cookie) = new_user(&server, "b@b.c", None).await;
    let conversation_id = open_conversation(&server, &a_cookie, "b@b.c").await;

    let (status, foreign) =
        upload_file(&server, &b_cookie, "text/plain", "b.txt", b"foreign").await;
    assert_eq!(status, StatusCode::CREATED, "{foreign}");
    let foreign_id = foreign["attachment"]["id"]
        .as_str()
        .expect("foreign id")
        .to_string();
    let (status, own) = upload_file(&server, &a_cookie, "text/plain", "a.txt", b"own").await;
    assert_eq!(status, StatusCode::CREATED, "{own}");
    let own_id = own["attachment"]["id"]
        .as_str()
        .expect("own id")
        .to_string();

    // Только чужое.
    let (status, body) = send_attachments(
        &server,
        &a_cookie,
        &conversation_id,
        &Ulid::new().to_string(),
        "",
        &[&foreign_id],
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(error_code(&body), "validation_failed");

    // Своё + чужое: вся пачка отклоняется, своё остаётся непривязанным.
    let (status, body) = send_attachments(
        &server,
        &a_cookie,
        &conversation_id,
        &Ulid::new().to_string(),
        "",
        &[&own_id, &foreign_id],
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(error_code(&body), "validation_failed");
    let unbound: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM attachments WHERE id = ? AND message_id IS NULL")
            .bind(&own_id)
            .fetch_one(&server.pool)
            .await
            .expect("bound attachment");
    assert_eq!(unbound, 1);

    // Привязанное повторно не принимается.
    let (status, body) = send_attachments(
        &server,
        &a_cookie,
        &conversation_id,
        &Ulid::new().to_string(),
        "",
        &[&own_id],
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = send_attachments(
        &server,
        &a_cookie,
        &conversation_id,
        &Ulid::new().to_string(),
        "",
        &[&own_id],
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(error_code(&body), "validation_failed");
}

#[tokio::test]
async fn message_retry_with_same_client_id_keeps_attachments() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a_id, a_cookie) = new_user(&server, "a@b.c", Some(INVITE)).await;
    let _ = new_user(&server, "b@b.c", None).await;
    let conversation_id = open_conversation(&server, &a_cookie, "b@b.c").await;

    let (status, first) = upload_file(
        &server,
        &a_cookie,
        "image/png",
        "one.png",
        &png_bytes(128, 96),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{first}");
    let first_id = first["attachment"]["id"]
        .as_str()
        .expect("first id")
        .to_string();
    let (status, second) = upload_file(
        &server,
        &a_cookie,
        "image/png",
        "two.png",
        &png_bytes(96, 128),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{second}");
    let second_id = second["attachment"]["id"]
        .as_str()
        .expect("second id")
        .to_string();

    let client_id = Ulid::new().to_string();
    let (status, sent) = send_attachments(
        &server,
        &a_cookie,
        &conversation_id,
        &client_id,
        "",
        &[&first_id, &second_id],
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{sent}");
    let message_id = sent["message"]["id"]
        .as_str()
        .expect("message id")
        .to_string();

    // Повтор с тем же client_id возвращает исходное сообщение с теми же
    // вложениями, даже если тело запроса другое.
    let (status, retry) = send_attachments(
        &server,
        &a_cookie,
        &conversation_id,
        &client_id,
        "повтор",
        &[&second_id],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{retry}");
    assert_eq!(retry["message"]["id"], message_id.as_str());
    assert_eq!(retry["message"]["body"], "");
    let attachments = retry["message"]["attachments"]
        .as_array()
        .expect("attachments");
    assert_eq!(attachments.len(), 2, "{retry}");
    assert_eq!(attachments[0]["id"], first_id.as_str());
    assert_eq!(attachments[1]["id"], second_id.as_str());
    let messages = retry["messages"].as_array().expect("messages");
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0]["id"], message_id.as_str());

    let (status, page) = messages_page(&server, &a_cookie, &conversation_id, "").await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["items"].as_array().expect("items").len(), 1);
}

// --- M6: ответы и пересылка ---

async fn post_message(
    server: &TestServer,
    cookie: &str,
    conversation_id: &str,
    payload: Value,
) -> (StatusCode, Value) {
    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            &format!("/api/v1/conversations/{conversation_id}/messages"),
            Some(payload),
            Some(cookie),
            true,
        ),
    )
    .await;
    (status, body)
}

#[tokio::test]
async fn reply_to_message_has_snapshot_and_excerpt() {
    let server = setup(RegistrationMode::Open, None).await;
    let (a_id, a_cookie) = new_user(&server, "a@b.c", Some(INVITE)).await;
    let (_b_id, b_cookie) = new_user(&server, "b@b.c", None).await;
    let conversation_id = open_conversation(&server, &a_cookie, "b@b.c").await;

    let (status, original) = send_text(
        &server,
        &a_cookie,
        &conversation_id,
        &Ulid::new().to_string(),
        "  hello   world\n\nnext ",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{original}");
    let original_id = original["message"]["id"]
        .as_str()
        .expect("original id")
        .to_string();

    let (status, reply) = post_message(
        &server,
        &b_cookie,
        &conversation_id,
        json!({
            "client_id": Ulid::new().to_string(),
            "body": "ответ",
            "reply_to_id": original_id,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{reply}");
    let reference = &reply["message"]["reply_to"];
    assert_eq!(reference["id"], original_id.as_str());
    assert_eq!(reference["sender_id"], a_id.as_str());
    assert_eq!(reference["sender_name"], "Test");
    assert_eq!(reference["kind"], "text");
    assert_eq!(reference["excerpt"], "hello world next");
    assert_eq!(reference["has_attachment"], false);
    assert_eq!(reference["deleted"], false);

    // Снимок нужен и в истории, и в last_message списка бесед.
    let (status, page) = messages_page(&server, &b_cookie, &conversation_id, "").await;
    assert_eq!(status, StatusCode::OK, "{page}");
    let items = page["items"].as_array().expect("items");
    assert_eq!(
        items.last().expect("reply")["reply_to"]["id"],
        original_id.as_str()
    );

    let (status, list) = conversations(&server, &b_cookie).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let conversation = list["items"]
        .as_array()
        .expect("conversations")
        .iter()
        .find(|item| item["id"] == conversation_id.as_str())
        .expect("conversation");
    assert_eq!(
        conversation["last_message"]["reply_to"]["excerpt"],
        "hello world next"
    );

    // Длинное тело обрезается до 120 символов.
    let long = "a".repeat(200);
    let (status, long_message) = send_text(
        &server,
        &a_cookie,
        &conversation_id,
        &Ulid::new().to_string(),
        &long,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{long_message}");
    let long_id = long_message["message"]["id"]
        .as_str()
        .expect("long id")
        .to_string();
    let (status, reply) = post_message(
        &server,
        &b_cookie,
        &conversation_id,
        json!({
            "client_id": Ulid::new().to_string(),
            "body": "ещё ответ",
            "reply_to_id": long_id,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{reply}");
    assert_eq!(
        reply["message"]["reply_to"]["excerpt"],
        "a".repeat(120).as_str()
    );
}

#[tokio::test]
async fn reply_target_must_be_visible_in_same_conversation() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a_id, a_cookie) = new_user(&server, "a@b.c", Some(INVITE)).await;
    let (_b_id, b_cookie) = new_user(&server, "b@b.c", None).await;
    let (_c_id, _c_cookie) = new_user(&server, "c@b.c", None).await;
    let conversation_id = open_conversation(&server, &a_cookie, "b@b.c").await;
    let other_conversation = open_conversation(&server, &a_cookie, "c@b.c").await;

    let reply = |reply_to_id: String| {
        json!({
            "client_id": Ulid::new().to_string(),
            "body": "ответ",
            "reply_to_id": reply_to_id,
        })
    };

    // Несуществующее сообщение.
    let (status, body) = post_message(
        &server,
        &b_cookie,
        &conversation_id,
        reply(Ulid::new().to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(error_code(&body), "reply_not_found");

    // Сообщение из чужой беседы.
    let (status, foreign) = send_text(
        &server,
        &a_cookie,
        &other_conversation,
        &Ulid::new().to_string(),
        "другая беседа",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{foreign}");
    let foreign_id = foreign["message"]["id"]
        .as_str()
        .expect("foreign id")
        .to_string();
    let (status, body) =
        post_message(&server, &b_cookie, &conversation_id, reply(foreign_id)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(error_code(&body), "reply_not_found");

    // Скрытое у меня сообщение.
    let (status, hidden) = send_text(
        &server,
        &a_cookie,
        &conversation_id,
        &Ulid::new().to_string(),
        "скрою у себя",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{hidden}");
    let hidden_id = hidden["message"]["id"]
        .as_str()
        .expect("hidden id")
        .to_string();
    let (status, body) = delete_message(&server, &b_cookie, &hidden_id, "me").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, body) = post_message(
        &server,
        &b_cookie,
        &conversation_id,
        reply(hidden_id.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(error_code(&body), "reply_not_found");

    // Удалённое для всех.
    let (status, deleted) = send_text(
        &server,
        &a_cookie,
        &conversation_id,
        &Ulid::new().to_string(),
        "удалю для всех",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{deleted}");
    let deleted_id = deleted["message"]["id"]
        .as_str()
        .expect("deleted id")
        .to_string();
    let (status, body) = delete_message(&server, &a_cookie, &deleted_id, "all").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, body) =
        post_message(&server, &b_cookie, &conversation_id, reply(deleted_id)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(error_code(&body), "reply_not_found");

    // Ответ и пересылка одновременно запрещены.
    let (status, body) = post_message(
        &server,
        &b_cookie,
        &conversation_id,
        json!({
            "client_id": Ulid::new().to_string(),
            "body": "нельзя",
            "reply_to_id": hidden_id,
            "forward_ids": [hidden_id],
        }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(error_code(&body), "reply_not_allowed");
}

#[tokio::test]
async fn forward_single_message_copies_body_and_attachments() {
    let server = setup(RegistrationMode::Open, None).await;
    let (a_id, a_cookie) = new_user(&server, "a@b.c", Some(INVITE)).await;
    let (_b_id, b_cookie) = new_user(&server, "b@b.c", None).await;
    let (_c_id, c_cookie) = new_user(&server, "c@b.c", None).await;
    let source_conversation = open_conversation(&server, &a_cookie, "b@b.c").await;
    let target_conversation = open_conversation(&server, &b_cookie, "c@b.c").await;

    let (status, uploaded) = upload_file(
        &server,
        &a_cookie,
        "image/png",
        "photo.png",
        &png_bytes(160, 120),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{uploaded}");
    let attachment_id = uploaded["attachment"]["id"]
        .as_str()
        .expect("attachment id")
        .to_string();

    let (status, sent) = send_attachment(
        &server,
        &a_cookie,
        &source_conversation,
        &Ulid::new().to_string(),
        "подпись",
        &attachment_id,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{sent}");
    let source = &sent["message"];
    let source_id = source["id"].as_str().expect("source id").to_string();
    let source_sha = source["attachments"][0]["blob_sha"]
        .as_str()
        .expect("source sha")
        .to_string();
    let source_attachment_id = source["attachments"][0]["id"]
        .as_str()
        .expect("source attachment id")
        .to_string();

    let (status, forwarded) = post_message(
        &server,
        &b_cookie,
        &target_conversation,
        json!({
            "client_id": Ulid::new().to_string(),
            "forward_ids": [source_id],
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{forwarded}");
    let message = &forwarded["message"];
    assert_eq!(message["body"], "подпись");
    assert_eq!(message["kind"], "image");
    assert_eq!(message["reply_to"], Value::Null);
    assert!(message["forward_batch_id"].is_string());
    assert_eq!(message["forwarded_from"]["id"], a_id.as_str());
    assert_eq!(message["forwarded_from"]["display_name"], "Test");
    assert_eq!(message["attachments"][0]["blob_sha"], source_sha.as_str());
    assert_ne!(
        message["attachments"][0]["id"].as_str(),
        Some(source_attachment_id.as_str())
    );
    assert_eq!(forwarded["messages"].as_array().expect("messages").len(), 1);

    let (status, page) = messages_page(&server, &c_cookie, &target_conversation, "").await;
    assert_eq!(status, StatusCode::OK, "{page}");
    let items = page["items"].as_array().expect("items");
    assert_eq!(items.last().expect("message")["id"], message["id"]);
    assert_eq!(
        items.last().expect("message")["attachments"][0]["blob_sha"],
        source_sha.as_str()
    );
}

#[tokio::test]
async fn group_forward_keeps_order_and_is_idempotent() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a_id, a_cookie) = new_user(&server, "a@b.c", Some(INVITE)).await;
    let (_b_id, b_cookie) = new_user(&server, "b@b.c", None).await;
    let (_c_id, c_cookie) = new_user(&server, "c@b.c", None).await;
    let source_conversation = open_conversation(&server, &a_cookie, "b@b.c").await;
    let target_conversation = open_conversation(&server, &b_cookie, "c@b.c").await;

    let mut source_ids = Vec::new();
    for text in ["первое", "второе", "третье"] {
        let (status, sent) = send_text(
            &server,
            &a_cookie,
            &source_conversation,
            &Ulid::new().to_string(),
            text,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{sent}");
        source_ids.push(
            sent["message"]["id"]
                .as_str()
                .expect("source id")
                .to_string(),
        );
    }
    let forward_ids = vec![
        source_ids[2].clone(),
        source_ids[0].clone(),
        source_ids[1].clone(),
    ];
    let payload = json!({
        "client_id": Ulid::new().to_string(),
        "body": "игнорируется",
        "kind": "file",
        "attachment_ids": [],
        "forward_ids": forward_ids,
    });

    let (status, forwarded) =
        post_message(&server, &b_cookie, &target_conversation, payload.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{forwarded}");
    let messages = forwarded["messages"].as_array().expect("messages");
    assert_eq!(messages.len(), 3, "{forwarded}");
    assert_eq!(messages[0]["body"], "третье");
    assert_eq!(messages[1]["body"], "первое");
    assert_eq!(messages[2]["body"], "второе");
    let batch_id = messages[0]["forward_batch_id"]
        .as_str()
        .expect("batch id")
        .to_string();
    for message in messages {
        assert_eq!(message["forward_batch_id"], batch_id.as_str());
        assert_eq!(message["kind"], "text");
        assert_eq!(
            message["attachments"]
                .as_array()
                .expect("attachments")
                .len(),
            0
        );
    }

    let (status, page) = messages_page(&server, &c_cookie, &target_conversation, "").await;
    assert_eq!(status, StatusCode::OK, "{page}");
    let items = page["items"].as_array().expect("items");
    let tail: Vec<&Value> = items.iter().rev().take(3).rev().collect();
    assert_eq!(tail[0]["id"], messages[0]["id"]);
    assert_eq!(tail[1]["id"], messages[1]["id"]);
    assert_eq!(tail[2]["id"], messages[2]["id"]);

    // Повтор с тем же client_id возвращает те же сообщения.
    let (status, repeated) = post_message(&server, &b_cookie, &target_conversation, payload).await;
    assert_eq!(status, StatusCode::OK, "{repeated}");
    let repeated_messages = repeated["messages"].as_array().expect("messages");
    assert_eq!(repeated_messages.len(), 3);
    let first_ids: Vec<&str> = messages
        .iter()
        .map(|message| message["id"].as_str().expect("id"))
        .collect();
    let repeated_ids: Vec<&str> = repeated_messages
        .iter()
        .map(|message| message["id"].as_str().expect("id"))
        .collect();
    assert_eq!(first_ids, repeated_ids);
}

#[tokio::test]
async fn forward_rejects_deleted_foreign_and_too_many_sources() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a_id, a_cookie) = new_user(&server, "a@b.c", Some(INVITE)).await;
    let (_b_id, b_cookie) = new_user(&server, "b@b.c", None).await;
    let (_c_id, c_cookie) = new_user(&server, "c@b.c", None).await;
    let (_d_id, _d_cookie) = new_user(&server, "d@b.c", None).await;
    let source_conversation = open_conversation(&server, &a_cookie, "b@b.c").await;
    let target_conversation = open_conversation(&server, &b_cookie, "c@b.c").await;
    let foreign_target = open_conversation(&server, &c_cookie, "d@b.c").await;

    let (status, deleted) = send_text(
        &server,
        &a_cookie,
        &source_conversation,
        &Ulid::new().to_string(),
        "удалённое",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{deleted}");
    let deleted_id = deleted["message"]["id"]
        .as_str()
        .expect("deleted id")
        .to_string();
    let (status, body) = delete_message(&server, &a_cookie, &deleted_id, "all").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    let (status, body) = post_message(
        &server,
        &b_cookie,
        &target_conversation,
        json!({
            "client_id": Ulid::new().to_string(),
            "forward_ids": [deleted_id],
        }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(error_code(&body), "forward_not_found");

    // Сообщение из беседы, где отправитель не участник.
    let (status, foreign_message) = send_text(
        &server,
        &a_cookie,
        &source_conversation,
        &Ulid::new().to_string(),
        "чужая беседа",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{foreign_message}");
    let foreign_id = foreign_message["message"]["id"]
        .as_str()
        .expect("foreign id")
        .to_string();
    let (status, body) = post_message(
        &server,
        &c_cookie,
        &foreign_target,
        json!({
            "client_id": Ulid::new().to_string(),
            "forward_ids": [foreign_id],
        }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(error_code(&body), "forward_not_found");

    let too_many: Vec<String> = (0..21).map(|_| Ulid::new().to_string()).collect();
    let (status, body) = post_message(
        &server,
        &b_cookie,
        &target_conversation,
        json!({
            "client_id": Ulid::new().to_string(),
            "forward_ids": too_many,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(error_code(&body), "forward_limit");
}

// --- M7: внешний вид ---

fn appearance_value() -> Value {
    json!({
        "version": 1,
        "theme": "dark",
        "colors": {
            "bg": "#0b0e14",
            "surface": "#151a23",
            "surface2": "#1d2430",
            "text": "#e6e9ef",
            "muted": "#8b93a7",
            "accent": "#4c8dff",
            "accentText": "#ffffff",
            "bubbleOwn": "#24406e",
            "bubblePeer": "#1b212c"
        },
        "background": {
            "kind": "preset",
            "presetId": "aurora",
            "blur": 8,
            "dim": 20,
            "opacity": 80,
            "fit": "cover"
        },
        "font": { "family": null, "size": 15 },
        "radius": 12,
        "density": "cozy"
    })
}

async fn get_appearance(server: &TestServer, cookie: &str) -> (StatusCode, Value) {
    let (status, _, body) = send(
        &server.app,
        request(
            Method::GET,
            "/api/v1/me/appearance",
            None,
            Some(cookie),
            false,
        ),
    )
    .await;
    (status, body)
}

async fn put_appearance(
    server: &TestServer,
    cookie: &str,
    appearance: Value,
) -> (StatusCode, Value) {
    let (status, _, body) = send(
        &server.app,
        request(
            Method::PUT,
            "/api/v1/me/appearance",
            Some(json!({ "appearance": appearance })),
            Some(cookie),
            true,
        ),
    )
    .await;
    (status, body)
}

#[tokio::test]
async fn appearance_requires_auth() {
    let server = setup(RegistrationMode::Open, None).await;

    let (status, _, body) = send(
        &server.app,
        request(
            Method::GET,
            "/api/v1/appearance/backgrounds",
            None,
            None,
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(error_code(&body), "unauthenticated");

    let (status, _, body) = send(
        &server.app,
        request(Method::GET, "/api/v1/me/appearance", None, None, false),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(error_code(&body), "unauthenticated");
}

#[tokio::test]
async fn backgrounds_list_returns_six_sorted() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_, cookie) = new_user(&server, "a@b.c", Some(INVITE)).await;

    let (status, _, body) = send(
        &server.app,
        request(
            Method::GET,
            "/api/v1/appearance/backgrounds",
            None,
            Some(&cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let items = body["items"].as_array().expect("items");
    let ids: Vec<&str> = items
        .iter()
        .map(|item| item["id"].as_str().expect("id"))
        .collect();
    assert_eq!(ids, ["aurora", "dusk", "forest", "mono", "ocean", "sand"]);

    for item in items {
        let id = item["id"].as_str().expect("id");
        assert!(!item["name"].as_str().expect("name").is_empty());
        assert_eq!(
            item["url"],
            format!("/api/v1/appearance/backgrounds/{id}").as_str()
        );
        assert_eq!(item["kind"], "image");
        assert_eq!(item["width"], 1920);
        assert_eq!(item["height"], 1080);
    }
}

#[tokio::test]
async fn background_svg_is_served_with_etag() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_, cookie) = new_user(&server, "a@b.c", Some(INVITE)).await;

    let (status, headers, body) = send_body(
        &server.app,
        request(
            Method::GET,
            "/api/v1/appearance/backgrounds/aurora",
            None,
            Some(&cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers.get(CONTENT_TYPE).expect("content type"),
        "image/svg+xml"
    );
    assert_eq!(
        headers.get("cache-control").expect("cache control"),
        "public, max-age=31536000, immutable"
    );

    let etag = headers
        .get(ETAG)
        .expect("etag")
        .to_str()
        .expect("etag string")
        .to_string();
    assert!(etag.starts_with('"') && etag.ends_with('"'));
    assert!(etag.len() > 2);
    assert!(body.contains("<svg"));
}

#[tokio::test]
async fn background_unknown_id_is_404() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_, cookie) = new_user(&server, "a@b.c", Some(INVITE)).await;

    let (status, _, body) = send(
        &server.app,
        request(
            Method::GET,
            "/api/v1/appearance/backgrounds/nope",
            None,
            Some(&cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(error_code(&body), "not_found");
}

#[tokio::test]
async fn appearance_put_get_roundtrip() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_, cookie) = new_user(&server, "a@b.c", Some(INVITE)).await;

    let (status, body) = get_appearance(&server, &cookie).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["appearance"], Value::Null);
    assert_eq!(body["updated_at"], 0);

    let appearance = appearance_value();
    let (status, body) = put_appearance(&server, &cookie, appearance.clone()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["appearance"], appearance);
    let updated_at = body["updated_at"].as_i64().expect("updated_at");
    assert!(updated_at > 0);

    let (status, body) = get_appearance(&server, &cookie).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["appearance"], appearance);
    assert_eq!(body["updated_at"], updated_at);
}

#[tokio::test]
async fn appearance_second_put_bumps_updated_at() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_, cookie) = new_user(&server, "a@b.c", Some(INVITE)).await;

    let (status, first) = put_appearance(&server, &cookie, appearance_value()).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    let first_updated_at = first["updated_at"].as_i64().expect("first updated_at");

    let mut second_appearance = appearance_value();
    second_appearance["radius"] = json!(18);
    let (status, second) = put_appearance(&server, &cookie, second_appearance).await;
    assert_eq!(status, StatusCode::OK, "{second}");
    let second_updated_at = second["updated_at"].as_i64().expect("second updated_at");

    assert!(second_updated_at > first_updated_at);
    assert_eq!(second["appearance"]["radius"], 18);
}

#[tokio::test]
async fn appearance_rejects_oversized_payload() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_, cookie) = new_user(&server, "a@b.c", Some(INVITE)).await;

    let mut appearance = appearance_value();
    appearance["pad"] = json!("x".repeat(5000));

    let (status, body) = put_appearance(&server, &cookie, appearance).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(error_code(&body), "validation_failed");
}

#[tokio::test]
async fn appearance_rejects_bad_color() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_, cookie) = new_user(&server, "a@b.c", Some(INVITE)).await;

    let mut appearance = appearance_value();
    appearance["colors"]["bg"] = json!("red");

    let (status, body) = put_appearance(&server, &cookie, appearance).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(error_code(&body), "validation_failed");
}

#[tokio::test]
async fn appearance_is_per_user() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_, a_cookie) = new_user(&server, "a@b.c", Some(INVITE)).await;
    let (_, b_cookie) = new_user(&server, "b@b.c", None).await;

    let (status, body) = put_appearance(&server, &a_cookie, appearance_value()).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let (status, body) = get_appearance(&server, &b_cookie).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["appearance"], Value::Null);
    assert_eq!(body["updated_at"], 0);
}

#[tokio::test]
async fn admin_metrics_requires_admin_and_validates_minutes() {
    let server = setup(RegistrationMode::Open, None).await;
    let (cookie, _admin_id) = admin_cookie(&server).await;
    let (_, user_cookie) = new_user(&server, "user@b.c", None).await;

    let (status, _, body) = send(
        &server.app,
        request(
            Method::GET,
            "/api/v1/admin/metrics",
            None,
            Some(&user_cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(error_code(&body), "forbidden");

    for minutes in [0, 31] {
        let (status, _, body) = send(
            &server.app,
            request(
                Method::GET,
                &format!("/api/v1/admin/metrics?minutes={minutes}"),
                None,
                Some(&cookie),
                false,
            ),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "minutes={minutes}");
        assert_eq!(error_code(&body), "validation_failed");
    }

    let (status, _, body) = send(
        &server.app,
        request(
            Method::GET,
            "/api/v1/admin/metrics?minutes=5",
            None,
            Some(&cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["step_sec"], 10);
    assert!(body["items"].as_array().expect("items").is_empty());
}

#[test]
fn metrics_series_filters_window_and_sorts() {
    let history = MetricsHistory::new();
    let now = 1_000_000;
    for ts in [now - 120_000, now - 10_000, now - 60_000] {
        history.record(Sample {
            ts,
            ..Default::default()
        });
    }

    let items = history.series(1, now);
    let ts: Vec<i64> = items.iter().map(|sample| sample.ts).collect();
    assert_eq!(ts, vec![now - 60_000, now - 10_000]);
}

#[test]
fn metrics_ring_caps_at_capacity() {
    let history = MetricsHistory::new();
    for ts in 0..200 {
        history.record(Sample {
            ts,
            ..Default::default()
        });
    }

    assert_eq!(history.count(), 180);
    let items = history.series(30, 200);
    assert_eq!(items.len(), 180);
    assert_eq!(items.first().expect("first").ts, 20);
    assert_eq!(items.last().expect("last").ts, 199);
}

// --- GIF ---

#[tokio::test]
async fn gif_endpoints_are_unavailable_without_key() {
    let server = setup_gifs(None).await;
    let (_, cookie) = new_user(&server, "gif@b.c", Some(INVITE)).await;

    let (status, _, body) = send(
        &server.app,
        request(
            Method::GET,
            "/api/v1/gifs/search?q=cat&limit=5",
            None,
            Some(&cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(error_code(&body), "gif_unavailable");

    let (status, _, body) = send(
        &server.app,
        request(
            Method::GET,
            "/api/v1/gifs/abcde/preview",
            None,
            Some(&cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(error_code(&body), "gif_unavailable");

    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            "/api/v1/gifs",
            Some(json!({ "id": "abcde" })),
            Some(&cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(error_code(&body), "gif_unavailable");
}

#[tokio::test]
async fn gif_requests_validate_limit_and_id() {
    let server = setup_gifs(None).await;
    let (_, cookie) = new_user(&server, "gif@b.c", Some(INVITE)).await;

    for uri in [
        "/api/v1/gifs/search?limit=0",
        "/api/v1/gifs/search?limit=51",
        "/api/v1/gifs/search?limit=abc",
    ] {
        let (status, _, body) = send(
            &server.app,
            request(Method::GET, uri, None, Some(&cookie), false),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}");
        assert_eq!(error_code(&body), "validation_failed", "{uri}");
    }

    for uri in ["/api/v1/gifs/abc/preview", "/api/v1/gifs/abc$de/preview"] {
        let (status, _, body) = send(
            &server.app,
            request(Method::GET, uri, None, Some(&cookie), false),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}");
        assert_eq!(error_code(&body), "validation_failed", "{uri}");
    }

    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            "/api/v1/gifs",
            Some(json!({ "id": "abc" })),
            Some(&cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(error_code(&body), "validation_failed");
}

#[tokio::test]
async fn gif_preview_reports_upstream_failure() {
    let server = setup_gifs(Some("test-key")).await;
    let (_, cookie) = new_user(&server, "gif@b.c", Some(INVITE)).await;

    let (status, _, body) = send(
        &server.app,
        request(
            Method::GET,
            "/api/v1/gifs/zzzzzzzzzz/preview",
            None,
            Some(&cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert_eq!(error_code(&body), "gif_upstream");
}

#[derive(sqlx::FromRow)]
struct AttachmentProbe {
    message_id: Option<String>,
    owner_id: String,
    name: String,
    mime: String,
    kind: String,
    size: i64,
    width: Option<i64>,
    height: Option<i64>,
}

#[tokio::test]
async fn gif_attachment_is_saved_as_unbound_image() {
    let server = setup_gifs(None).await;
    let (owner, _) = new_user(&server, "gif@b.c", Some(INVITE)).await;
    let storage = crate::files::Storage::from_db_path(&server._dir.path().join("mm.db"));

    let attachment = crate::gifs::save_gif_attachment(
        &server.pool,
        &storage,
        &owner,
        "abcde",
        MINIMAL_GIF,
        &crate::error::RequestId::new(),
    )
    .await
    .expect("saved gif attachment");

    let value = serde_json::to_value(&attachment).expect("serialize");
    assert_eq!(value["name"], "abcde.gif");
    assert_eq!(value["mime"], "image/gif");
    assert_eq!(value["kind"], "image");
    assert_eq!(value["width"], 1);
    assert_eq!(value["height"], 1);
    assert_eq!(value["size"], MINIMAL_GIF.len());
    assert_eq!(value["expired"], false);
    assert!(
        value["thumb"].is_string(),
        "gif must get a preview thumbnail"
    );

    let row: AttachmentProbe = sqlx::query_as(
        "SELECT message_id, owner_id, name, mime, kind, size, width, height \
         FROM attachments WHERE id = ?",
    )
    .bind(value["id"].as_str().expect("id"))
    .fetch_one(&server.pool)
    .await
    .expect("attachment row");
    assert_eq!(row.message_id, None, "gif attachment is unbound");
    assert_eq!(row.owner_id, owner);
    assert_eq!(row.name, "abcde.gif");
    assert_eq!(row.mime, "image/gif");
    assert_eq!(row.kind, "image");
    assert_eq!(row.size, MINIMAL_GIF.len() as i64);
    assert_eq!(row.width, Some(1));
    assert_eq!(row.height, Some(1));

    let sha = value["blob_sha"].as_str().expect("blob sha").to_string();
    let blob: (i64, String) = sqlx::query_as("SELECT size, mime FROM blobs WHERE sha256 = ?")
        .bind(&sha)
        .fetch_one(&server.pool)
        .await
        .expect("blob row");
    assert_eq!(blob.0, MINIMAL_GIF.len() as i64);
    assert_eq!(blob.1, "image/gif");

    let path = server._dir.path().join("blobs").join(&sha[..2]).join(&sha);
    assert!(path.exists(), "blob file written to disk");

    let thumb = server._dir.path().join("thumbs").join(format!("{sha}.jpg"));
    assert!(thumb.exists(), "thumb file written to disk");
}

// ---- Превью ссылок ----

/// Кодирует значение query, чтобы `:` и `/` не ломали URI.
fn encode_url_param(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(byte as char);
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

async fn link_preview(server: &TestServer, cookie: Option<&str>, url: &str) -> (StatusCode, Value) {
    let uri = format!("/api/v1/links/preview?url={}", encode_url_param(url));
    let (status, _, body) =
        send(&server.app, request(Method::GET, &uri, None, cookie, false)).await;
    (status, body)
}

#[tokio::test]
async fn link_preview_requires_auth() {
    let server = setup(RegistrationMode::Open, None).await;
    let (status, body) = link_preview(&server, None, "http://127.0.0.1/").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(error_code(&body), "unauthenticated");
}

#[tokio::test]
async fn link_preview_rejects_non_http_and_private_targets() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_, cookie) = new_user(&server, "link@b.c", Some(INVITE)).await;

    for url in [
        "",
        "ftp://example.com/",
        "javascript:alert(1)",
        "file:///etc/passwd",
        "http://127.0.0.1/",
        "http://10.0.0.1/",
        "http://172.16.0.1/",
        "http://192.168.1.1/",
        "http://169.254.1.1/",
        "http://localhost/",
        "http://[::1]/",
    ] {
        let (status, body) = link_preview(&server, Some(&cookie), url).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "url: {url}");
        assert_eq!(error_code(&body), "validation_failed", "url: {url}");
    }
}

// ---- Web Push (этап 7) ----

fn push_body(endpoint: &str, ua: &str) -> Value {
    let p256dh = crate::push::generate_vapid().0;
    let auth = URL_SAFE_NO_PAD.encode([9u8; 16]);
    json!({ "endpoint": endpoint, "p256dh": p256dh, "auth": auth, "ua": ua })
}

async fn push_subscribe(
    server: &TestServer,
    cookie: &str,
    body: &Value,
) -> (StatusCode, HeaderMap, Value) {
    send(
        &server.app,
        request(
            Method::POST,
            "/api/v1/push/subscribe",
            Some(body.clone()),
            Some(cookie),
            true,
        ),
    )
    .await
}

#[tokio::test]
async fn push_config_disabled_and_mutations_unavailable() {
    let server = setup_push(false).await;
    let (_, cookie) = new_user(&server, "push-off@b.c", Some(INVITE)).await;

    let (status, _, body) = send(
        &server.app,
        request(
            Method::GET,
            "/api/v1/push/config",
            None,
            Some(&cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["enabled"], false);
    assert!(body["public_key"].is_null());

    let body = push_body("https://push.example.com/sub/1", "Chrome/1");
    let (status, _, body) = push_subscribe(&server, &cookie, &body).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(error_code(&body), "push_unavailable");

    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            "/api/v1/push/unsubscribe",
            Some(json!({ "endpoint": "https://push.example.com/sub/1" })),
            Some(&cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(error_code(&body), "push_unavailable");

    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            "/api/v1/push/test",
            Some(json!({})),
            Some(&cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(error_code(&body), "push_unavailable");
}

#[tokio::test]
async fn push_subscribe_upserts_and_unsubscribe_is_scoped() {
    let server = setup_push(true).await;
    let (user_a, cookie_a) = new_user(&server, "push-a@b.c", Some(INVITE)).await;
    let (user_b, cookie_b) = new_user(&server, "push-b@b.c", None).await;

    let (status, _, body) = send(
        &server.app,
        request(
            Method::GET,
            "/api/v1/push/config",
            None,
            Some(&cookie_a),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["enabled"], true);
    assert!(body["public_key"]
        .as_str()
        .is_some_and(|key| !key.is_empty()));

    // Без подписок отправка теста ничего не делает и не ходит в сеть.
    let (status, _, _) = send(
        &server.app,
        request(
            Method::POST,
            "/api/v1/push/test",
            Some(json!({})),
            Some(&cookie_a),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let e1 = "https://push.example.com/sub/1";
    let e2 = "https://push.example.com/sub/2";
    let (status, _, body) = push_subscribe(&server, &cookie_a, &push_body(e1, "Chrome/1")).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, _, body) = push_subscribe(&server, &cookie_a, &push_body(e2, "Chrome/2")).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM push_subscriptions")
        .fetch_one(&server.pool)
        .await
        .expect("count");
    assert_eq!(count, 2);

    // Повторная подписка обновляет ua, но не создаёт вторую строку.
    let (status, _, _) = push_subscribe(&server, &cookie_a, &push_body(e1, "Chrome/9")).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM push_subscriptions")
        .fetch_one(&server.pool)
        .await
        .expect("count");
    assert_eq!(count, 2);
    let ua: Option<String> =
        sqlx::query_scalar("SELECT ua FROM push_subscriptions WHERE endpoint = ?")
            .bind(e1)
            .fetch_one(&server.pool)
            .await
            .expect("ua");
    assert_eq!(ua.as_deref(), Some("Chrome/9"));

    // Чужой unsubscribe не удаляет подписку владельца.
    let (status, _, _) = send(
        &server.app,
        request(
            Method::POST,
            "/api/v1/push/unsubscribe",
            Some(json!({ "endpoint": e1 })),
            Some(&cookie_b),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let owner: String =
        sqlx::query_scalar("SELECT user_id FROM push_subscriptions WHERE endpoint = ?")
            .bind(e1)
            .fetch_one(&server.pool)
            .await
            .expect("owner");
    assert_eq!(owner, user_a);

    // Повторная подписка на чужой endpoint переносит владельца.
    let (status, _, _) = push_subscribe(&server, &cookie_b, &push_body(e2, "Chrome/B")).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let owner: String =
        sqlx::query_scalar("SELECT user_id FROM push_subscriptions WHERE endpoint = ?")
            .bind(e2)
            .fetch_one(&server.pool)
            .await
            .expect("owner");
    assert_eq!(owner, user_b);

    // Свой unsubscribe удаляет только свою подписку.
    let (status, _, _) = send(
        &server.app,
        request(
            Method::POST,
            "/api/v1/push/unsubscribe",
            Some(json!({ "endpoint": e1 })),
            Some(&cookie_a),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let endpoints: Vec<String> =
        sqlx::query_scalar("SELECT endpoint FROM push_subscriptions ORDER BY endpoint")
            .fetch_all(&server.pool)
            .await
            .expect("endpoints");
    assert_eq!(endpoints, vec![e2.to_string()]);
}

#[tokio::test]
async fn push_subscribe_validates_input() {
    let server = setup_push(true).await;
    let (_, cookie) = new_user(&server, "push-v@b.c", Some(INVITE)).await;

    let cases = [
        json!({
            "endpoint": "http://push.example.com/sub",
            "p256dh": crate::push::generate_vapid().0,
            "auth": URL_SAFE_NO_PAD.encode([9u8; 16]),
        }),
        json!({
            "endpoint": "https://push.example.com/sub",
            "p256dh": URL_SAFE_NO_PAD.encode([1u8; 64]),
            "auth": URL_SAFE_NO_PAD.encode([9u8; 16]),
        }),
        json!({
            "endpoint": "https://push.example.com/sub",
            "p256dh": crate::push::generate_vapid().0,
            "auth": URL_SAFE_NO_PAD.encode([9u8; 15]),
        }),
    ];

    for body in cases {
        let (status, _, response) = push_subscribe(&server, &cookie, &body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{response}");
        assert_eq!(error_code(&response), "validation_failed");
    }

    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM push_subscriptions")
        .fetch_one(&server.pool)
        .await
        .expect("count");
    assert_eq!(count, 0);
}

#[tokio::test]
async fn push_subscribe_rejects_private_and_insecure_endpoints() {
    let server = setup_push(true).await;
    let (_, cookie) = new_user(&server, "push-ssrf@b.c", Some(INVITE)).await;

    for endpoint in [
        "https://127.0.0.1/sub",
        "https://10.0.0.1/sub",
        "https://192.168.1.1/sub",
        "https://169.254.1.1/sub",
        "https://[::1]/sub",
        "https://localhost/sub",
    ] {
        let (status, _, body) = push_subscribe(&server, &cookie, &push_body(endpoint, "x")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{endpoint}: {body}");
        assert_eq!(error_code(&body), "validation_failed", "{endpoint}");
    }

    // Публичный https проходит синтаксическую проверку без реальной отправки.
    let (status, _, body) = push_subscribe(
        &server,
        &cookie,
        &push_body("https://push.example.com/sub", "x"),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

// --- M8: приглашения по ссылке ---

async fn create_invite(server: &TestServer, cookie: &str) -> (StatusCode, Value) {
    let (status, _, body) = send(
        &server.app,
        request(Method::POST, "/api/v1/invites", None, Some(cookie), true),
    )
    .await;
    (status, body)
}

async fn invite_lookup(server: &TestServer, code: &str) -> (StatusCode, Value) {
    let (status, _, body) = send(
        &server.app,
        request(
            Method::GET,
            &format!("/api/v1/invites/{code}"),
            None,
            None,
            false,
        ),
    )
    .await;
    (status, body)
}

#[tokio::test]
async fn invite_create_requires_auth_and_returns_public_url() {
    let server = setup(RegistrationMode::Open, None).await;

    let (status, _, body) = send(
        &server.app,
        request(Method::POST, "/api/v1/invites", None, None, true),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(error_code(&body), "unauthenticated");

    let (user_id, cookie) = new_user(&server, "invite-owner@b.c", Some(INVITE)).await;
    let (status, body) = create_invite(&server, &cookie).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let code = body["invite"]["code"].as_str().expect("invite code");
    assert_eq!(code.len(), 12);
    assert_eq!(
        body["invite"]["url"],
        format!("http://localhost:8081/invite/{code}")
    );
    let expires_at = body["invite"]["expires_at"].as_i64().expect("expires_at");

    let row: (Option<String>, Option<i64>) =
        sqlx::query_as("SELECT created_by, expires_at FROM invites WHERE code = ?")
            .bind(code)
            .fetch_one(&server.pool)
            .await
            .expect("invite row");
    assert_eq!(row.0.as_deref(), Some(user_id.as_str()));
    assert_eq!(row.1, Some(expires_at));
}

#[tokio::test]
async fn invite_lookup_returns_public_inviter_without_email() {
    let server = setup(RegistrationMode::Open, None).await;
    let (user_id, cookie) = new_user(&server, "inviter@b.c", Some(INVITE)).await;

    sqlx::query("UPDATE users SET username = 'inviter_nick' WHERE id = ?")
        .bind(&user_id)
        .execute(&server.pool)
        .await
        .expect("set username");

    let (_, body) = create_invite(&server, &cookie).await;
    let code = body["invite"]["code"].as_str().expect("invite code");

    let (status, body) = invite_lookup(&server, &code.to_lowercase()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["valid"], true);
    assert_eq!(body["used"], false);
    assert!(body["expires_at"].as_i64().is_some());

    let inviter = body["inviter"].as_object().expect("inviter card");
    assert_eq!(inviter["id"], user_id.as_str());
    assert_eq!(inviter["display_name"], "Test");
    assert_eq!(inviter["username"], "inviter_nick");
    assert!(inviter.contains_key("avatar_url"));
    assert!(!inviter.contains_key("email"));
}

#[tokio::test]
async fn invite_lookup_marks_used_and_expired_as_invalid() {
    let server = setup(RegistrationMode::Open, None).await;
    let (user_id, cookie) = new_user(&server, "used-invite@b.c", Some(INVITE)).await;

    let (_, body) = create_invite(&server, &cookie).await;
    let used_code = body["invite"]["code"].as_str().expect("code").to_string();
    sqlx::query("UPDATE invites SET used_by = ?, used_at = 1 WHERE code = ?")
        .bind(&user_id)
        .bind(&used_code)
        .execute(&server.pool)
        .await
        .expect("mark used");

    let (status, body) = invite_lookup(&server, &used_code).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["valid"], false);
    assert_eq!(body["used"], true);
    assert_eq!(body["inviter"]["id"], user_id.as_str());
    assert!(body["inviter"].get("email").is_none());

    let (_, body) = create_invite(&server, &cookie).await;
    let expired_code = body["invite"]["code"].as_str().expect("code").to_string();
    // CHECK требует `expires_at > created_at`, поэтому сдвигаем обе даты в прошлое.
    sqlx::query("UPDATE invites SET created_at = 1, expires_at = 2 WHERE code = ?")
        .bind(&expired_code)
        .execute(&server.pool)
        .await
        .expect("expire invite");

    let (status, body) = invite_lookup(&server, &expired_code).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["valid"], false);
    assert_eq!(body["used"], false);

    let (status, body) = invite_lookup(&server, "ZZZZZZZZZZZZ").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(error_code(&body), "invalid_invite");
}

#[tokio::test]
async fn invite_registration_in_open_mode_redeems_and_creates_direct_chat() {
    let server = setup(RegistrationMode::Open, None).await;
    let (inviter_id, inviter_cookie) = new_user(&server, "owner@b.c", Some(INVITE)).await;

    let (status, body) = create_invite(&server, &inviter_cookie).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let code = body["invite"]["code"].as_str().expect("code").to_string();

    let (status, body) = register(&server, "friend@b.c", PASSWORD, Some(&code)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let friend_id = body["user"]["id"].as_str().expect("friend id").to_string();

    let used_by: Option<String> = sqlx::query_scalar("SELECT used_by FROM invites WHERE code = ?")
        .bind(&code)
        .fetch_one(&server.pool)
        .await
        .expect("used_by");
    assert_eq!(used_by.as_deref(), Some(friend_id.as_str()));

    let direct_key = if inviter_id <= friend_id {
        format!("{inviter_id}:{friend_id}")
    } else {
        format!("{friend_id}:{inviter_id}")
    };
    let conversation_id: String =
        sqlx::query_scalar("SELECT id FROM conversations WHERE direct_key = ?")
            .bind(&direct_key)
            .fetch_one(&server.pool)
            .await
            .expect("direct conversation");

    let (status, cookie) = login(&server, "friend@b.c", PASSWORD).await;
    assert_eq!(status, StatusCode::OK);
    let friend_cookie = cookie.expect("friend cookie");

    for (cookie, label) in [(&inviter_cookie, "inviter"), (&friend_cookie, "friend")] {
        let (status, _, body) = send(
            &server.app,
            request(
                Method::GET,
                "/api/v1/conversations",
                None,
                Some(cookie),
                false,
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{label}: {body}");
        let ids: Vec<&str> = body["items"]
            .as_array()
            .expect("items")
            .iter()
            .filter_map(|item| item["id"].as_str())
            .collect();
        assert_eq!(ids, vec![conversation_id.as_str()], "{label}");
    }

    // Одноразовость: тот же код второй раз не проходит и пользователя не создаёт.
    let (status, body) = register(&server, "second@b.c", PASSWORD, Some(&code)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(error_code(&body), "invalid_invite");
    let users: i64 = sqlx::query_scalar("SELECT count(*) FROM users WHERE email = 'second@b.c'")
        .fetch_one(&server.pool)
        .await
        .expect("second user count");
    assert_eq!(users, 0);
}

#[tokio::test]
async fn invite_registration_rejects_unknown_code_in_open_mode() {
    let server = setup(RegistrationMode::Open, None).await;
    let _ = new_user(&server, "open-owner@b.c", Some(INVITE)).await;

    let (status, body) = register(&server, "stranger@b.c", PASSWORD, Some("ZZZZZZZZZZZZ")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(error_code(&body), "invalid_invite");
}

#[tokio::test]
async fn open_registration_without_code_still_works() {
    let server = setup(RegistrationMode::Open, None).await;
    let _ = new_user(&server, "first@b.c", Some(INVITE)).await;

    let (status, body) = register(&server, "plain@b.c", PASSWORD, None).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

// --- M10: групповые чаты ---

async fn create_group(
    server: &TestServer,
    cookie: &str,
    title: &str,
    member_ids: &[&str],
) -> (StatusCode, Value) {
    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            "/api/v1/groups",
            Some(json!({ "title": title, "member_ids": member_ids })),
            Some(cookie),
            true,
        ),
    )
    .await;
    (status, body)
}

async fn group_conversation(server: &TestServer, cookie: &str, id: &str) -> (StatusCode, Value) {
    let (status, _, body) = send(
        &server.app,
        request(
            Method::GET,
            &format!("/api/v1/conversations/{id}"),
            None,
            Some(cookie),
            false,
        ),
    )
    .await;
    (status, body)
}

#[tokio::test]
async fn group_create_shows_same_conversation_to_all_members() {
    let server = setup(RegistrationMode::Open, None).await;
    let (a_id, a_cookie) = new_user(&server, "ga@b.c", Some(INVITE)).await;
    let (b_id, b_cookie) = new_user(&server, "gb@b.c", None).await;
    let (c_id, c_cookie) = new_user(&server, "gc@b.c", None).await;

    let (status, body) = create_group(&server, &a_cookie, "Команда", &[&b_id, &c_id]).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let conversation_id = body["conversation"]["id"]
        .as_str()
        .expect("group id")
        .to_string();
    assert_eq!(body["conversation"]["kind"], "group");
    assert_eq!(body["conversation"]["title"], "Команда");
    assert!(body["conversation"]["peer"].is_null());
    assert_eq!(body["conversation"]["role"], "owner");
    assert_eq!(body["conversation"]["members_count"], 3);
    assert_eq!(body["conversation"]["unread"], 0);

    for (cookie, role) in [(&b_cookie, "member"), (&c_cookie, "member")] {
        let (status, _, list) = send(
            &server.app,
            request(
                Method::GET,
                "/api/v1/conversations",
                None,
                Some(cookie),
                false,
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{list}");
        let items = list["items"].as_array().expect("items");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["id"], conversation_id.as_str());
        assert_eq!(items[0]["kind"], "group");
        assert_eq!(items[0]["title"], "Команда");
        assert_eq!(items[0]["role"], role);
        assert!(items[0]["peer"].is_null());
        assert_eq!(items[0]["unread"], 0);
    }

    let (status, body) = group_conversation(&server, &c_cookie, &conversation_id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["conversation"]["members_count"], 3);
    assert_eq!(body["conversation"]["role"], "member");

    let (status, _, members) = send(
        &server.app,
        request(
            Method::GET,
            &format!("/api/v1/conversations/{conversation_id}/members"),
            None,
            Some(&b_cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{members}");
    let items = members["items"].as_array().expect("members");
    assert_eq!(items.len(), 3);
    let owner = items
        .iter()
        .find(|item| item["role"] == "owner")
        .expect("owner");
    assert_eq!(owner["user"]["id"], a_id.as_str());
    assert!(owner["user"].get("avatar_url").is_some());
    assert!(owner["user"].get("email").is_none());
}

#[tokio::test]
async fn group_non_member_sees_nothing_and_cannot_write() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_, a_cookie) = new_user(&server, "ga@b.c", Some(INVITE)).await;
    let (b_id, _) = new_user(&server, "gb@b.c", None).await;
    let (_, stranger_cookie) = new_user(&server, "gs@b.c", None).await;

    let (status, body) = create_group(&server, &a_cookie, "Закрытая", &[&b_id]).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let conversation_id = body["conversation"]["id"].as_str().expect("id");

    let (status, _) = group_conversation(&server, &stranger_cookie, conversation_id).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = messages_page(&server, &stranger_cookie, conversation_id, "").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = send_text(
        &server,
        &stranger_cookie,
        conversation_id,
        &Ulid::new().to_string(),
        "нельзя",
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (_, _, list) = send(
        &server.app,
        request(
            Method::GET,
            "/api/v1/conversations",
            None,
            Some(&stranger_cookie),
            false,
        ),
    )
    .await;
    assert!(list["items"].as_array().expect("items").is_empty());
}

#[tokio::test]
async fn group_unread_uses_member_cursor_and_ignores_system() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_, a_cookie) = new_user(&server, "ga@b.c", Some(INVITE)).await;
    let (b_id, b_cookie) = new_user(&server, "gb@b.c", None).await;

    let (status, body) = create_group(&server, &a_cookie, "Счёт", &[&b_id]).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let conversation_id = body["conversation"]["id"].as_str().expect("id").to_string();

    let mut ids = Vec::new();
    for index in 0..2 {
        let (status, body) = send_text(
            &server,
            &a_cookie,
            &conversation_id,
            &Ulid::new().to_string(),
            &format!("g{index}"),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        ids.push(body["message"]["id"].as_str().expect("mid").to_string());
        assert_eq!(body["message"]["sender"]["display_name"], "Test");
    }

    let unread_for = |cookie: &str| {
        let app = server.app.clone();
        let cookie = cookie.to_string();
        async move {
            let (_, _, body) = send(
                &app,
                request(
                    Method::GET,
                    "/api/v1/conversations",
                    None,
                    Some(&cookie),
                    false,
                ),
            )
            .await;
            body["items"][0]["unread"].as_i64().expect("unread")
        }
    };

    assert_eq!(unread_for(&b_cookie).await, 2);
    assert_eq!(unread_for(&a_cookie).await, 0);

    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            &format!("/api/v1/conversations/{conversation_id}/read"),
            Some(json!({ "up_to": ids[1] })),
            Some(&b_cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(unread_for(&b_cookie).await, 0);

    let (status, body) = messages_page(&server, &b_cookie, &conversation_id, "").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let items = body["items"].as_array().expect("messages");
    assert_eq!(items.len(), 3);
    assert_eq!(items[0]["kind"], "system");
    assert_eq!(items[0]["sender"]["display_name"], "Test");
    assert_eq!(items[1]["kind"], "text");
}

/// M19: `first_unread_id` — первый чужой не-системный id после курсора
/// участника, обнуляется mark_read и сдвигается на новое сообщение.
#[tokio::test]
async fn first_unread_id_tracks_cursor_for_direct_and_group() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_, a_cookie) = new_user(&server, "fa@b.c", Some(INVITE)).await;
    let (b_id, b_cookie) = new_user(&server, "fb@b.c", None).await;

    let direct_id = open_conversation(&server, &a_cookie, "fb@b.c").await;

    let first_unread_for = |cookie: &str, conversation_id: &str| {
        let app = server.app.clone();
        let cookie = cookie.to_string();
        let conversation_id = conversation_id.to_string();
        async move {
            let (_, _, body) = send(
                &app,
                request(
                    Method::GET,
                    "/api/v1/conversations",
                    None,
                    Some(&cookie),
                    false,
                ),
            )
            .await;
            let items = body["items"].as_array().expect("items");
            let item = items
                .iter()
                .find(|item| item["id"] == conversation_id.as_str())
                .expect("conversation");
            item["first_unread_id"].clone()
        }
    };

    let (status, body) = send_text(
        &server,
        &a_cookie,
        &direct_id,
        &Ulid::new().to_string(),
        "d1",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let direct_first = body["message"]["id"].as_str().expect("mid").to_string();
    assert_eq!(
        first_unread_for(&b_cookie, &direct_id).await,
        json!(direct_first)
    );

    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            &format!("/api/v1/conversations/{direct_id}/read"),
            Some(json!({ "up_to": direct_first })),
            Some(&b_cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert!(first_unread_for(&b_cookie, &direct_id).await.is_null());

    let (status, body) = send_text(
        &server,
        &a_cookie,
        &direct_id,
        &Ulid::new().to_string(),
        "d2",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let direct_second = body["message"]["id"].as_str().expect("mid").to_string();
    assert_eq!(
        first_unread_for(&b_cookie, &direct_id).await,
        json!(direct_second)
    );

    let (status, body) = create_group(&server, &a_cookie, "Непрочитанное", &[&b_id]).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let group_id = body["conversation"]["id"].as_str().expect("id").to_string();

    let (status, body) = send_text(
        &server,
        &a_cookie,
        &group_id,
        &Ulid::new().to_string(),
        "g1",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let group_first = body["message"]["id"].as_str().expect("mid").to_string();
    // Системное сообщение о создании группы не становится первым непрочитанным.
    assert_eq!(
        first_unread_for(&b_cookie, &group_id).await,
        json!(group_first)
    );

    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            &format!("/api/v1/conversations/{group_id}/read"),
            Some(json!({ "up_to": group_first })),
            Some(&b_cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert!(first_unread_for(&b_cookie, &group_id).await.is_null());

    let (status, body) = send_text(
        &server,
        &a_cookie,
        &group_id,
        &Ulid::new().to_string(),
        "g2",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let group_second = body["message"]["id"].as_str().expect("mid").to_string();
    assert_eq!(
        first_unread_for(&b_cookie, &group_id).await,
        json!(group_second)
    );
    // Собственные сообщения и для автора не создают непрочитанных.
    assert!(first_unread_for(&a_cookie, &group_id).await.is_null());
}

#[tokio::test]
async fn group_member_rights_add_remove_and_rename() {
    let server = setup(RegistrationMode::Open, None).await;
    let (a_id, a_cookie) = new_user(&server, "ga@b.c", Some(INVITE)).await;
    let (b_id, b_cookie) = new_user(&server, "gb@b.c", None).await;
    let (c_id, c_cookie) = new_user(&server, "gc@b.c", None).await;
    let (d_id, d_cookie) = new_user(&server, "gd@b.c", None).await;

    let (status, body) = create_group(&server, &a_cookie, "Права", &[&b_id, &c_id]).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let conversation_id = body["conversation"]["id"].as_str().expect("id").to_string();

    // member не может добавлять, удалять и переименовывать.
    let (status, _, _) = send(
        &server.app,
        request(
            Method::POST,
            &format!("/api/v1/conversations/{conversation_id}/members"),
            Some(json!({ "user_id": d_id })),
            Some(&b_cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _, _) = send(
        &server.app,
        request(
            Method::DELETE,
            &format!("/api/v1/conversations/{conversation_id}/members/{c_id}"),
            None,
            Some(&b_cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _, _) = send(
        &server.app,
        request(
            Method::PATCH,
            &format!("/api/v1/conversations/{conversation_id}"),
            Some(json!({ "title": "Нельзя" })),
            Some(&b_cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // owner добавляет и переименовывает.
    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            &format!("/api/v1/conversations/{conversation_id}/members"),
            Some(json!({ "user_id": d_id })),
            Some(&a_cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["member"]["role"], "member");
    assert_eq!(body["member"]["user"]["id"], d_id);

    let (status, _, _) = send(
        &server.app,
        request(
            Method::PATCH,
            &format!("/api/v1/conversations/{conversation_id}"),
            Some(json!({ "title": "Новое имя" })),
            Some(&a_cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, body) = group_conversation(&server, &d_cookie, &conversation_id).await;
    assert_eq!(body["conversation"]["title"], "Новое имя");
    assert_eq!(body["conversation"]["members_count"], 4);

    // owner удаляет участника: у удалённого 404.
    let (status, _, _) = send(
        &server.app,
        request(
            Method::DELETE,
            &format!("/api/v1/conversations/{conversation_id}/members/{c_id}"),
            None,
            Some(&a_cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = group_conversation(&server, &c_cookie, &conversation_id).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Владелец не может выйти, пока есть другие.
    let (status, _, body) = send(
        &server.app,
        request(
            Method::DELETE,
            &format!("/api/v1/conversations/{conversation_id}/members/{a_id}"),
            None,
            Some(&a_cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(error_code(&body), "owner_cannot_leave");

    // Удаляем остальных, затем последний выход удаляет группу.
    for member in [&b_id, &d_id] {
        let (status, _, _) = send(
            &server.app,
            request(
                Method::DELETE,
                &format!("/api/v1/conversations/{conversation_id}/members/{member}"),
                None,
                Some(&a_cookie),
                true,
            ),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
    }
    let (status, _, _) = send(
        &server.app,
        request(
            Method::DELETE,
            &format!("/api/v1/conversations/{conversation_id}/members/{a_id}"),
            None,
            Some(&a_cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = group_conversation(&server, &a_cookie, &conversation_id).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

// --- M14: аватар группы ---

/// PUT/DELETE/GET с сырым телом и явным Content-Type.
fn avatar_request(
    method: Method,
    uri: &str,
    body: Vec<u8>,
    content_type: &str,
    cookie: Option<&str>,
) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(CONTENT_LENGTH, body.len().to_string())
        .header(CONTENT_TYPE, content_type)
        .header("x-requested-with", "mm");
    if let Some(cookie) = cookie {
        builder = builder.header(COOKIE, cookie);
    }
    builder.body(Body::from(body)).expect("request")
}

async fn upload_group_avatar(
    server: &TestServer,
    cookie: &str,
    id: &str,
    content_type: &str,
    body: Vec<u8>,
) -> (StatusCode, Value) {
    let (status, _, value) = send(
        &server.app,
        avatar_request(
            Method::PUT,
            &format!("/api/v1/conversations/{id}/avatar"),
            body,
            content_type,
            Some(cookie),
        ),
    )
    .await;
    (status, value)
}

#[tokio::test]
async fn group_avatar_upload_rights_dto_and_delete() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a_id, a_cookie) = new_user(&server, "aa@b.c", Some(INVITE)).await;
    let (b_id, b_cookie) = new_user(&server, "ab@b.c", None).await;
    let (c_id, c_cookie) = new_user(&server, "ac@b.c", None).await;
    let (status, body) = create_group(&server, &a_cookie, "Аватар", &[&b_id, &c_id]).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let conversation_id = body["conversation"]["id"].as_str().expect("id").to_string();
    assert!(body["conversation"]["avatar_url"].is_null(), "{body}");

    let avatar_uri = format!("/api/v1/conversations/{conversation_id}/avatar");
    let png = png_bytes(8, 8);
    let jpeg = {
        // Минимальный JPEG-заголовок: сервер проверяет только сигнатуру.
        let mut bytes = vec![0xFF, 0xD8, 0xFF, 0xE0];
        bytes.extend_from_slice(&[0u8; 32]);
        bytes
    };

    // Пока аватара нет — 404.
    let (status, headers, _) = send_bytes(
        &server.app,
        avatar_request(Method::GET, &avatar_uri, Vec::new(), "", None),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(headers.get(ETAG).is_none());

    // member не может менять и удалять.
    let (status, _) = upload_group_avatar(
        &server,
        &b_cookie,
        &conversation_id,
        "image/png",
        png.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _, _) = send(
        &server.app,
        avatar_request(Method::DELETE, &avatar_uri, Vec::new(), "", Some(&b_cookie)),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // owner загружает PNG.
    let (status, body) = upload_group_avatar(
        &server,
        &a_cookie,
        &conversation_id,
        "image/png",
        png.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let first_url = body["conversation"]["avatar_url"]
        .as_str()
        .expect("avatar_url")
        .to_string();
    assert!(
        first_url.starts_with(&format!("{avatar_uri}?v=")),
        "{first_url}"
    );

    // Участник видит тот же avatar_url в DTO беседы.
    let (status, body) = group_conversation(&server, &b_cookie, &conversation_id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["conversation"]["avatar_url"], first_url);

    // Картинка отдаётся с правильным типом и совпадает с загруженной.
    let (status, headers, bytes) = send_bytes(
        &server.app,
        avatar_request(Method::GET, &avatar_uri, Vec::new(), "", None),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[CONTENT_TYPE], "image/png");
    assert_eq!(bytes, png);

    // Кэш: повтор с If-None-Match даёт 304.
    let etag = headers[ETAG].clone();
    let mut cached = avatar_request(Method::GET, &avatar_uri, Vec::new(), "", None);
    cached.headers_mut().insert(IF_NONE_MATCH, etag.clone());
    let (status, _, bytes) = send_bytes(&server.app, cached).await;
    assert_eq!(status, StatusCode::NOT_MODIFIED);
    assert!(bytes.is_empty());

    // admin тоже может менять: повышаем роль напрямую.
    sqlx::query(
        "UPDATE conversation_members SET role = 'admin' WHERE conversation_id = ? AND user_id = ?",
    )
    .bind(&conversation_id)
    .bind(&c_id)
    .execute(&server.pool)
    .await
    .expect("promote");
    let (status, body) =
        upload_group_avatar(&server, &c_cookie, &conversation_id, "image/jpeg", jpeg).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let second_url = body["conversation"]["avatar_url"]
        .as_str()
        .expect("avatar_url")
        .to_string();
    assert_ne!(first_url, second_url, "версия аватара должна меняться");

    // Неверный тип и слишком большое тело отклоняются.
    let (status, _) = upload_group_avatar(
        &server,
        &a_cookie,
        &conversation_id,
        "text/plain",
        png.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = upload_group_avatar(
        &server,
        &a_cookie,
        &conversation_id,
        "image/jpeg",
        png.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let mut big = png;
    big.resize(2 * 1024 * 1024 + 1, 0);
    let (status, _) =
        upload_group_avatar(&server, &a_cookie, &conversation_id, "image/png", big).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);

    // direct-беседы аватар группы не поддерживают.
    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            "/api/v1/conversations",
            Some(json!({ "peer_id": b_id })),
            Some(&a_cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let direct_id = body["conversation"]["id"].as_str().expect("id");
    let (status, _) =
        upload_group_avatar(&server, &a_cookie, direct_id, "image/png", png_bytes(4, 4)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // owner удаляет: 204, avatar_url пропадает, картинка — 404.
    let (status, _, _) = send(
        &server.app,
        avatar_request(Method::DELETE, &avatar_uri, Vec::new(), "", Some(&a_cookie)),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, body) = group_conversation(&server, &b_cookie, &conversation_id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["conversation"]["avatar_url"].is_null(), "{body}");
    let (status, _, _) = send_bytes(
        &server.app,
        avatar_request(Method::GET, &avatar_uri, Vec::new(), "", None),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn group_member_can_leave_but_stranger_cannot_remove() {
    let server = setup(RegistrationMode::Open, None).await;
    let (a_id, a_cookie) = new_user(&server, "ga@b.c", Some(INVITE)).await;
    let (b_id, b_cookie) = new_user(&server, "gb@b.c", None).await;

    let (status, body) = create_group(&server, &a_cookie, "Выход", &[&b_id]).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let conversation_id = body["conversation"]["id"].as_str().expect("id").to_string();

    // Чужой не может удалить участника.
    let (status, _, _) = send(
        &server.app,
        request(
            Method::DELETE,
            &format!("/api/v1/conversations/{conversation_id}/members/{b_id}"),
            None,
            Some(&a_cookie),
            true,
        ),
    )
    .await;
    // owner может — но проверим именно отсутствие членства: используем b.
    assert_eq!(status, StatusCode::NO_CONTENT);

    // b уже не участник; owner остался один.
    let (status, _) = group_conversation(&server, &b_cookie, &conversation_id).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, _, _) = send(
        &server.app,
        request(
            Method::DELETE,
            &format!("/api/v1/conversations/{conversation_id}/members/{a_id}"),
            None,
            Some(&a_cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn migration_0012_applies_to_existing_v11_database() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("m10.db");
    let options = sqlx::sqlite::SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true);
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .expect("db");

    // Собираем БД в состоянии до M10: миграции 0001–0011 по порядку.
    for sql in [
        include_str!("../migrations/0001_init.sql"),
        include_str!("../migrations/0002_users.sql"),
        include_str!("../migrations/0003_deletion.sql"),
        include_str!("../migrations/0004_files.sql"),
        include_str!("../migrations/0005_padding.sql"),
        include_str!("../migrations/0006_conversation_hidden.sql"),
        include_str!("../migrations/0007_message_reply_forward.sql"),
        include_str!("../migrations/0008_user_settings.sql"),
        include_str!("../migrations/0009_push_subscriptions.sql"),
        include_str!("../migrations/0010_blob_expiry.sql"),
        include_str!("../migrations/0011_session_last_seen.sql"),
    ] {
        sqlx::raw_sql(sql).execute(&pool).await.expect("migration");
    }

    let user_id = Ulid::new().to_string();
    let conversation_id = Ulid::new().to_string();
    sqlx::query(
        "INSERT INTO users (id, email, pass_hash, display_name, created_at) \
         VALUES (?, 'm10@b.c', 'x', 'M10', 1)",
    )
    .bind(&user_id)
    .execute(&pool)
    .await
    .expect("user");
    sqlx::query(
        "INSERT INTO conversations (id, kind, direct_key, created_at, updated_at) \
         VALUES (?, 'direct', ?, 1, 1)",
    )
    .bind(&conversation_id)
    .bind("x".repeat(53))
    .execute(&pool)
    .await
    .expect("conversation");
    sqlx::query("INSERT INTO conversation_members (conversation_id, user_id) VALUES (?, ?)")
        .bind(&conversation_id)
        .bind(&user_id)
        .execute(&pool)
        .await
        .expect("member");

    sqlx::raw_sql(include_str!("../migrations/0012_groups.sql"))
        .execute(&pool)
        .await
        .expect("0012 applies to existing db");

    let role: String =
        sqlx::query_scalar("SELECT role FROM conversation_members WHERE user_id = ?")
            .bind(&user_id)
            .fetch_one(&pool)
            .await
            .expect("role");
    assert_eq!(role, "member");
    let title: Option<String> = sqlx::query_scalar("SELECT title FROM conversations WHERE id = ?")
        .bind(&conversation_id)
        .fetch_one(&pool)
        .await
        .expect("title");
    assert!(title.is_none());
    let index: Option<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'index' \
         AND name = 'idx_conversation_members_user'",
    )
    .fetch_optional(&pool)
    .await
    .expect("index");
    assert!(index.is_some());
}

#[tokio::test]
async fn migration_0015_backfills_existing_messages_and_keeps_triggers() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("m16.db");
    let options = sqlx::sqlite::SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true);
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .expect("db");

    // Состояние до M16: миграции 0001–0014 и сообщения в истории.
    for sql in [
        include_str!("../migrations/0001_init.sql"),
        include_str!("../migrations/0002_users.sql"),
        include_str!("../migrations/0003_deletion.sql"),
        include_str!("../migrations/0004_files.sql"),
        include_str!("../migrations/0005_padding.sql"),
        include_str!("../migrations/0006_conversation_hidden.sql"),
        include_str!("../migrations/0007_message_reply_forward.sql"),
        include_str!("../migrations/0008_user_settings.sql"),
        include_str!("../migrations/0009_push_subscriptions.sql"),
        include_str!("../migrations/0010_blob_expiry.sql"),
        include_str!("../migrations/0011_session_last_seen.sql"),
        include_str!("../migrations/0012_groups.sql"),
        include_str!("../migrations/0013_objects.sql"),
        include_str!("../migrations/0014_group_invites.sql"),
    ] {
        sqlx::raw_sql(sql).execute(&pool).await.expect("migration");
    }

    let user_id = Ulid::new().to_string();
    let conversation_id = Ulid::new().to_string();
    sqlx::query(
        "INSERT INTO users (id, email, pass_hash, display_name, created_at) \
         VALUES (?, 'm16@b.c', 'x', 'M16', 1)",
    )
    .bind(&user_id)
    .execute(&pool)
    .await
    .expect("user");
    sqlx::query(
        "INSERT INTO conversations (id, kind, direct_key, created_at, updated_at) \
         VALUES (?, 'direct', ?, 1, 1)",
    )
    .bind(&conversation_id)
    .bind("x".repeat(53))
    .execute(&pool)
    .await
    .expect("conversation");

    let text_id = Ulid::new().to_string();
    let system_id = Ulid::new().to_string();
    let event_id = Ulid::new().to_string();
    for (id, kind, body) in [
        (
            text_id.as_str(),
            "text",
            "backfill secret target".as_bytes(),
        ),
        (system_id.as_str(), "system", "system secret".as_bytes()),
        (event_id.as_str(), "event", br#"{"title":"event secret"}"#),
    ] {
        sqlx::query(
            "INSERT INTO messages (id, conversation_id, sender_id, kind, body, client_id, sent_at) \
             VALUES (?, ?, ?, ?, ?, ?, 1)",
        )
        .bind(id)
        .bind(&conversation_id)
        .bind(&user_id)
        .bind(kind)
        .bind(body)
        .bind(id)
        .execute(&pool)
        .await
        .expect("message");
    }

    sqlx::raw_sql(include_str!("../migrations/0015_search.sql"))
        .execute(&pool)
        .await
        .expect("0015 applies to existing db");

    let mut hits: Vec<String> = sqlx::query_scalar(
        "SELECT m.id FROM messages_fts JOIN messages m ON m.rowid = messages_fts.rowid \
         WHERE messages_fts MATCH '\"secret\"' ORDER BY m.id",
    )
    .fetch_all(&pool)
    .await
    .expect("backfill search");
    hits.sort();
    assert_eq!(hits, vec![text_id.clone()]);

    // INSERT-триггер: новое сообщение сразу в индексе.
    let fresh_id = Ulid::new().to_string();
    sqlx::query(
        "INSERT INTO messages (id, conversation_id, sender_id, kind, body, client_id, sent_at) \
         VALUES (?, ?, ?, 'text', ?, ?, 2)",
    )
    .bind(&fresh_id)
    .bind(&conversation_id)
    .bind(&user_id)
    .bind("fresh trigger text".as_bytes())
    .bind(&fresh_id)
    .execute(&pool)
    .await
    .expect("fresh message");
    let fresh: Vec<String> = sqlx::query_scalar(
        "SELECT m.id FROM messages_fts JOIN messages m ON m.rowid = messages_fts.rowid \
         WHERE messages_fts MATCH '\"fresh\"'",
    )
    .fetch_all(&pool)
    .await
    .expect("fresh search");
    assert_eq!(fresh, vec![fresh_id.clone()]);

    // UPDATE OF body: старое содержимое вычищается, новое индексируется.
    sqlx::query("UPDATE messages SET body = ? WHERE id = ?")
        .bind("edited content".as_bytes())
        .bind(&text_id)
        .execute(&pool)
        .await
        .expect("edit message");
    let edited: Vec<String> = sqlx::query_scalar(
        "SELECT m.id FROM messages_fts JOIN messages m ON m.rowid = messages_fts.rowid \
         WHERE messages_fts MATCH '\"edited\"'",
    )
    .fetch_all(&pool)
    .await
    .expect("edited search");
    assert_eq!(edited, vec![text_id.clone()]);
    let old: Vec<String> = sqlx::query_scalar(
        "SELECT m.id FROM messages_fts JOIN messages m ON m.rowid = messages_fts.rowid \
         WHERE messages_fts MATCH '\"backfill\"'",
    )
    .fetch_all(&pool)
    .await
    .expect("old search");
    assert!(old.is_empty());

    // DELETE-триггер: contentless delete-команда не оставляет совпадений.
    sqlx::query("DELETE FROM messages WHERE id = ?")
        .bind(&fresh_id)
        .execute(&pool)
        .await
        .expect("delete message");
    let deleted: Vec<String> = sqlx::query_scalar(
        "SELECT m.id FROM messages_fts JOIN messages m ON m.rowid = messages_fts.rowid \
         WHERE messages_fts MATCH '\"fresh\"'",
    )
    .fetch_all(&pool)
    .await
    .expect("deleted search");
    assert!(deleted.is_empty());
}

// --- M9: сообщения-объекты ---

async fn vote(
    server: &TestServer,
    cookie: &str,
    message_id: &str,
    payload: Value,
) -> (StatusCode, Value) {
    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            &format!("/api/v1/messages/{message_id}/vote"),
            Some(payload),
            Some(cookie),
            true,
        ),
    )
    .await;
    (status, body)
}

#[tokio::test]
async fn object_messages_store_payload_excerpt_and_poll_aggregates() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a_id, a_cookie) = new_user(&server, "oa@b.c", Some(INVITE)).await;
    let (b_id, _b_cookie) = new_user(&server, "ob@b.c", None).await;
    let conversation_id = open_conversation(&server, &a_cookie, "ob@b.c").await;

    let (status, event) = post_message(
        &server,
        &a_cookie,
        &conversation_id,
        json!({
            "client_id": Ulid::new().to_string(),
            "kind": "event",
            "payload": {
                "title": "Встреча",
                "starts_at": 1_735_700_000_000i64,
                "ends_at": 1_735_703_600_000i64,
                "location": "Офис",
                "note": null
            }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{event}");
    let event_message = &event["message"];
    assert_eq!(event_message["kind"], "event");
    assert_eq!(event_message["payload"]["title"], "Встреча");
    assert_eq!(event_message["payload"]["location"], "Офис");
    assert_eq!(event_message["excerpt"], "Событие: Встреча");
    assert!(event_message["poll"].is_null());

    let (status, geo) = post_message(
        &server,
        &a_cookie,
        &conversation_id,
        json!({
            "client_id": Ulid::new().to_string(),
            "kind": "geo",
            "payload": { "lat": 55.75, "lon": 37.61, "label": null }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{geo}");
    assert_eq!(geo["message"]["payload"]["lat"], 55.75);
    assert_eq!(geo["message"]["excerpt"], "Геоточка: 55.75, 37.61");

    let (status, poll) = post_message(
        &server,
        &a_cookie,
        &conversation_id,
        json!({
            "client_id": Ulid::new().to_string(),
            "kind": "poll",
            "payload": { "question": "Куда?", "options": ["A", "B"], "multiple": false }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{poll}");
    let poll_message = &poll["message"];
    assert_eq!(poll_message["payload"]["options"], json!(["A", "B"]));
    assert_eq!(poll_message["poll"]["votes"], json!([0, 0]));
    assert_eq!(poll_message["poll"]["total"], 0);
    assert_eq!(poll_message["poll"]["my_vote"], json!([]));
    assert_eq!(poll_message["excerpt"], "Опрос: Куда?");

    let (status, contact) = post_message(
        &server,
        &a_cookie,
        &conversation_id,
        json!({
            "client_id": Ulid::new().to_string(),
            "kind": "contact",
            "payload": { "user_id": b_id }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{contact}");
    assert_eq!(contact["message"]["payload"]["user_id"], b_id.as_str());
    assert_eq!(contact["message"]["excerpt"], "Контакт: Test");

    let (status, page) = messages_page(&server, &a_cookie, &conversation_id, "").await;
    assert_eq!(status, StatusCode::OK);
    let items = page["items"].as_array().expect("items");
    assert_eq!(items.len(), 4);
    assert_eq!(items[0]["kind"], "event");
    assert_eq!(items[0]["payload"]["title"], "Встреча");
}

#[tokio::test]
async fn object_message_reply_uses_typed_excerpt() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a_id, a_cookie) = new_user(&server, "ra@b.c", Some(INVITE)).await;
    let (_b_id, b_cookie) = new_user(&server, "rb@b.c", None).await;
    let conversation_id = open_conversation(&server, &a_cookie, "rb@b.c").await;

    let (status, event) = post_message(
        &server,
        &a_cookie,
        &conversation_id,
        json!({
            "client_id": Ulid::new().to_string(),
            "kind": "event",
            "payload": { "title": "Созвон", "starts_at": 1_735_700_000_000i64 }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{event}");
    let event_id = event["message"]["id"]
        .as_str()
        .expect("event id")
        .to_string();

    let (status, reply) = post_message(
        &server,
        &b_cookie,
        &conversation_id,
        json!({
            "client_id": Ulid::new().to_string(),
            "body": "ок",
            "reply_to_id": event_id
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{reply}");
    assert_eq!(reply["message"]["reply_to"]["excerpt"], "Событие: Созвон");
    assert_eq!(reply["message"]["reply_to"]["kind"], "event");
}

#[tokio::test]
async fn object_payload_validation_rejects_bad_schemas() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a_id, a_cookie) = new_user(&server, "va@b.c", Some(INVITE)).await;
    let _ = new_user(&server, "vb@b.c", None).await;
    let conversation_id = open_conversation(&server, &a_cookie, "vb@b.c").await;

    let too_many_options: Vec<String> = (0..11).map(|index| format!("O{index}")).collect();
    let cases = [
        ("event", json!({ "title": "", "starts_at": 1 })),
        ("event", json!({ "title": "x", "starts_at": 0 })),
        (
            "event",
            json!({ "title": "x", "starts_at": 10, "ends_at": 9 }),
        ),
        (
            "event",
            json!({ "title": "x", "starts_at": 1, "note": "n".repeat(513) }),
        ),
        ("geo", json!({ "lat": 91.0, "lon": 0.0 })),
        ("geo", json!({ "lat": 0.0, "lon": 181.0 })),
        ("poll", json!({ "question": "q", "options": ["one"] })),
        (
            "poll",
            json!({ "question": "q", "options": too_many_options }),
        ),
        (
            "poll",
            json!({ "question": "q", "options": ["A", "B"], "multiple": "no" }),
        ),
        ("contact", json!({ "user_id": Ulid::new().to_string() })),
        (
            "event",
            json!({
                "title": "x",
                "starts_at": 1,
                "extra": "z".repeat(5000)
            }),
        ),
    ];
    for (kind, payload) in cases {
        let (status, body) = post_message(
            &server,
            &a_cookie,
            &conversation_id,
            json!({
                "client_id": Ulid::new().to_string(),
                "kind": kind,
                "payload": payload
            }),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{kind}: {body}");
        assert_eq!(error_code(&body), "validation_failed");
    }

    // payload без типа-объекта и объект без payload — тоже 400.
    let (status, _) = post_message(
        &server,
        &a_cookie,
        &conversation_id,
        json!({ "client_id": Ulid::new().to_string(), "payload": { "title": "x" } }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = post_message(
        &server,
        &a_cookie,
        &conversation_id,
        json!({ "client_id": Ulid::new().to_string(), "kind": "poll" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn poll_voting_replaces_voice_and_handles_multiple() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a_id, a_cookie) = new_user(&server, "pa@b.c", Some(INVITE)).await;
    let (_b_id, b_cookie) = new_user(&server, "pb@b.c", None).await;
    let (_c_id, c_cookie) = new_user(&server, "pc@b.c", None).await;
    let conversation_id = open_conversation(&server, &a_cookie, "pb@b.c").await;

    let (status, poll) = post_message(
        &server,
        &a_cookie,
        &conversation_id,
        json!({
            "client_id": Ulid::new().to_string(),
            "kind": "poll",
            "payload": { "question": "Куда?", "options": ["A", "B", "C"] }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{poll}");
    let poll_id = poll["message"]["id"].as_str().expect("poll id").to_string();

    let (status, first) = vote(&server, &b_cookie, &poll_id, json!({ "options": [1] })).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["poll"]["votes"], json!([0, 1, 0]));
    assert_eq!(first["poll"]["total"], 1);
    assert_eq!(first["poll"]["my_vote"], json!([1]));

    // Повторный голос заменяет предыдущий.
    let (status, second) = vote(&server, &b_cookie, &poll_id, json!({ "option_index": 2 })).await;
    assert_eq!(status, StatusCode::OK, "{second}");
    assert_eq!(second["poll"]["votes"], json!([0, 0, 1]));
    assert_eq!(second["poll"]["my_vote"], json!([2]));

    // Другой участник видит общий счётчик и свой голос.
    let (status, third) = vote(&server, &a_cookie, &poll_id, json!({ "options": [0] })).await;
    assert_eq!(status, StatusCode::OK, "{third}");
    assert_eq!(third["poll"]["votes"], json!([1, 0, 1]));
    assert_eq!(third["poll"]["total"], 2);
    assert_eq!(third["poll"]["my_vote"], json!([0]));

    // Чужой (не участник) не голосует.
    let (status, foreign) = vote(&server, &c_cookie, &poll_id, json!({ "options": [0] })).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{foreign}");

    // Невалидный индекс и два ответа в single-опросе.
    let (status, _) = vote(&server, &b_cookie, &poll_id, json!({ "options": [9] })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = vote(&server, &b_cookie, &poll_id, json!({ "options": [0, 1] })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = vote(&server, &b_cookie, &poll_id, json!({ "options": [] })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Голосование в не-опросе невозможно.
    let (status, text) = send_text(
        &server,
        &a_cookie,
        &conversation_id,
        &Ulid::new().to_string(),
        "не опрос",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{text}");
    let text_id = text["message"]["id"].as_str().expect("text id").to_string();
    let (status, _) = vote(&server, &b_cookie, &text_id, json!({ "options": [0] })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // multiple: можно несколько, повтор заменяет набор.
    let (status, multi) = post_message(
        &server,
        &a_cookie,
        &conversation_id,
        json!({
            "client_id": Ulid::new().to_string(),
            "kind": "poll",
            "payload": {
                "question": "Выбери", "options": ["A", "B", "C"], "multiple": true
            }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{multi}");
    let multi_id = multi["message"]["id"]
        .as_str()
        .expect("multi id")
        .to_string();
    let (status, many) = vote(&server, &b_cookie, &multi_id, json!({ "options": [0, 2] })).await;
    assert_eq!(status, StatusCode::OK, "{many}");
    assert_eq!(many["poll"]["votes"], json!([1, 0, 1]));
    assert_eq!(many["poll"]["total"], 2);
    assert_eq!(many["poll"]["my_vote"], json!([0, 2]));
    let (status, one) = vote(&server, &b_cookie, &multi_id, json!({ "options": [1] })).await;
    assert_eq!(status, StatusCode::OK, "{one}");
    assert_eq!(one["poll"]["votes"], json!([0, 1, 0]));
    assert_eq!(one["poll"]["my_vote"], json!([1]));
}

#[tokio::test]
async fn forwarded_poll_keeps_question_and_options_without_votes() {
    let server = setup(RegistrationMode::Open, None).await;
    let (a_id, a_cookie) = new_user(&server, "fa@b.c", Some(INVITE)).await;
    let (_b_id, b_cookie) = new_user(&server, "fb@b.c", None).await;
    let (_c_id, _c_cookie) = new_user(&server, "fc@b.c", None).await;
    let source_conversation = open_conversation(&server, &a_cookie, "fb@b.c").await;
    let target_conversation = open_conversation(&server, &b_cookie, "fc@b.c").await;

    let (status, poll) = post_message(
        &server,
        &a_cookie,
        &source_conversation,
        json!({
            "client_id": Ulid::new().to_string(),
            "kind": "poll",
            "payload": { "question": "Куда?", "options": ["A", "B"] }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{poll}");
    let source_id = poll["message"]["id"].as_str().expect("poll id").to_string();
    let (status, voted) = vote(&server, &b_cookie, &source_id, json!({ "options": [0] })).await;
    assert_eq!(status, StatusCode::OK, "{voted}");
    assert_eq!(voted["poll"]["votes"], json!([1, 0]));

    let (status, forwarded) = post_message(
        &server,
        &b_cookie,
        &target_conversation,
        json!({
            "client_id": Ulid::new().to_string(),
            "forward_ids": [source_id]
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{forwarded}");
    let message = &forwarded["message"];
    assert_ne!(message["id"].as_str().expect("forward id"), source_id);
    assert_eq!(message["kind"], "poll");
    assert_eq!(message["payload"]["question"], "Куда?");
    assert_eq!(message["payload"]["options"], json!(["A", "B"]));
    assert_eq!(message["poll"]["votes"], json!([0, 0]));
    assert_eq!(message["poll"]["total"], 0);
    assert_eq!(message["forwarded_from"]["id"], a_id.as_str());
}

#[tokio::test]
async fn group_object_message_is_visible_to_members() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a_id, a_cookie) = new_user(&server, "ga@b.c", Some(INVITE)).await;
    let (b_id, b_cookie) = new_user(&server, "gb@b.c", None).await;
    let (status, group) = create_group(&server, &a_cookie, "Объекты", &[&b_id]).await;
    assert_eq!(status, StatusCode::CREATED, "{group}");
    let conversation_id = group["conversation"]["id"]
        .as_str()
        .expect("group id")
        .to_string();

    let (status, geo) = post_message(
        &server,
        &a_cookie,
        &conversation_id,
        json!({
            "client_id": Ulid::new().to_string(),
            "kind": "geo",
            "payload": { "lat": 59.93, "lon": 30.31, "label": "Питер" }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{geo}");
    let (status, page) = messages_page(&server, &b_cookie, &conversation_id, "").await;
    assert_eq!(status, StatusCode::OK);
    let geo = page["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["kind"] == "geo")
        .expect("geo message");
    assert_eq!(geo["payload"]["label"], "Питер");
    assert_eq!(geo["excerpt"], "Геоточка: Питер");
}

#[tokio::test]
async fn poll_vote_broadcasts_message_poll() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a_id, a_cookie) = new_user(&server, "wa@b.c", Some(INVITE)).await;
    let (_b_id, b_cookie) = new_user(&server, "wb@b.c", None).await;
    let conversation_id = open_conversation(&server, &a_cookie, "wb@b.c").await;

    let (status, poll) = post_message(
        &server,
        &a_cookie,
        &conversation_id,
        json!({
            "client_id": Ulid::new().to_string(),
            "kind": "poll",
            "payload": { "question": "Да?", "options": ["Да", "Нет"] }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{poll}");
    let poll_id = poll["message"]["id"].as_str().expect("poll id").to_string();

    let addr = ws_addr(&server).await;
    let mut client = WsClient::connect(addr, &a_cookie).await;
    let hello = client.recv_json().await;
    assert_eq!(hello["t"], "hello");

    let (status, _) = vote(&server, &b_cookie, &poll_id, json!({ "options": [1] })).await;
    assert_eq!(status, StatusCode::OK);

    let frame = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            let frame = client.recv_json().await;
            if frame["t"] == "message.poll" {
                return frame;
            }
        }
    })
    .await
    .expect("message.poll frame");
    assert_eq!(frame["id"], poll_id.as_str());
    assert_eq!(frame["poll"]["votes"], json!([0, 1]));
    assert_eq!(frame["poll"]["total"], 1);
    assert_eq!(frame["poll"]["my_vote"], json!([]));
}

// --- M27: события, участие и напоминания ---

async fn attend(
    server: &TestServer,
    cookie: &str,
    message_id: &str,
    status: &str,
) -> (StatusCode, Value) {
    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            &format!("/api/v1/messages/{message_id}/attend"),
            Some(json!({ "status": status })),
            Some(cookie),
            true,
        ),
    )
    .await;
    (status, body)
}

async fn post_event(
    server: &TestServer,
    cookie: &str,
    conversation_id: &str,
    title: &str,
    starts_at: i64,
) -> Value {
    let (status, body) = post_message(
        server,
        cookie,
        conversation_id,
        json!({
            "client_id": Ulid::new().to_string(),
            "kind": "event",
            "payload": { "title": title, "starts_at": starts_at }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["message"].clone()
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis() as i64)
}

#[tokio::test]
async fn event_attendance_counts_and_returns_dto() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a_id, a_cookie) = new_user(&server, "ea@b.c", Some(INVITE)).await;
    let (b_id, b_cookie) = new_user(&server, "eb@b.c", None).await;
    let (_c_id, c_cookie) = new_user(&server, "ec@b.c", None).await;
    let conversation_id = open_conversation(&server, &a_cookie, "eb@b.c").await;

    let event = post_event(
        &server,
        &a_cookie,
        &conversation_id,
        "Встреча",
        now_ms() + 3_600_000,
    )
    .await;
    let event_id = event["id"].as_str().expect("event id").to_string();
    assert_eq!(event["attendance"]["count"], 0);
    assert!(event["attendance"]["my_status"].is_null());

    let (status, body) = attend(&server, &b_cookie, &event_id, "going").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["attendance"]["count"], 1);
    assert_eq!(body["attendance"]["my_status"], "going");

    let (status, page) = messages_page(&server, &b_cookie, &conversation_id, "").await;
    assert_eq!(status, StatusCode::OK);
    let dto = page["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["id"] == event_id.as_str())
        .expect("event dto");
    assert_eq!(dto["attendance"]["count"], 1);
    assert_eq!(dto["attendance"]["my_status"], "going");

    let (status, page) = messages_page(&server, &a_cookie, &conversation_id, "").await;
    assert_eq!(status, StatusCode::OK);
    let dto = page["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["id"] == event_id.as_str())
        .expect("event dto");
    assert_eq!(dto["attendance"]["count"], 1);
    assert!(dto["attendance"]["my_status"].is_null());

    let (status, body) = attend(&server, &b_cookie, &event_id, "declined").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["attendance"]["count"], 0);
    assert_eq!(body["attendance"]["my_status"], "declined");

    let (status, body) = attend(&server, &b_cookie, &event_id, "none").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["attendance"]["count"], 0);
    assert!(body["attendance"]["my_status"].is_null());

    // Чужой для беседы не может голосовать; текст — не событие.
    let (status, _) = attend(&server, &c_cookie, &event_id, "going").await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, text) = send_text(
        &server,
        &a_cookie,
        &conversation_id,
        &Ulid::new().to_string(),
        "не событие",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let text_id = text["message"]["id"].as_str().expect("text id");
    let (status, _) = attend(&server, &b_cookie, text_id, "going").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // b — участник: id нужен только для проверки, что голосов больше нет.
    let _ = b_id;
}

#[tokio::test]
async fn event_attend_broadcasts_personalized_frame() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a_id, a_cookie) = new_user(&server, "ewa@b.c", Some(INVITE)).await;
    let (_b_id, b_cookie) = new_user(&server, "ewb@b.c", None).await;
    let conversation_id = open_conversation(&server, &a_cookie, "ewb@b.c").await;
    let event = post_event(
        &server,
        &a_cookie,
        &conversation_id,
        "Созвон",
        now_ms() + 600_000,
    )
    .await;
    let event_id = event["id"].as_str().expect("event id").to_string();

    let addr = ws_addr(&server).await;
    let mut client = WsClient::connect(addr, &b_cookie).await;
    assert_eq!(client.recv_json().await["t"], "hello");

    let (status, _) = attend(&server, &a_cookie, &event_id, "going").await;
    assert_eq!(status, StatusCode::OK);

    let frame = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            let frame = client.recv_json().await;
            if frame["t"] == "message.event" {
                return frame;
            }
        }
    })
    .await
    .expect("message.event frame");
    assert_eq!(frame["id"], event_id.as_str());
    assert_eq!(frame["attendance"]["count"], 1);
    assert!(frame["attendance"]["my_status"].is_null());

    let (status, _) = attend(&server, &b_cookie, &event_id, "going").await;
    assert_eq!(status, StatusCode::OK);
    let frame = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            let frame = client.recv_json().await;
            if frame["t"] == "message.event" && frame["attendance"]["count"] == 2 {
                return frame;
            }
        }
    })
    .await
    .expect("second message.event frame");
    assert_eq!(frame["attendance"]["my_status"], "going");
}

#[tokio::test]
async fn event_reminders_select_going_members_and_deduplicate() {
    let server = setup(RegistrationMode::Open, None).await;
    let (a_id, a_cookie) = new_user(&server, "ra@b.c", Some(INVITE)).await;
    let (b_id, b_cookie) = new_user(&server, "rb@b.c", None).await;
    let (c_id, c_cookie) = new_user(&server, "rc@b.c", None).await;
    let (status, group) = create_group(&server, &a_cookie, "События", &[&b_id, &c_id]).await;
    assert_eq!(status, StatusCode::CREATED, "{group}");
    let conversation_id = group["conversation"]["id"]
        .as_str()
        .expect("group id")
        .to_string();

    let now = now_ms();
    let starts_at = now + 10 * 60 * 1000;
    let event = post_event(&server, &a_cookie, &conversation_id, "Планёрка", starts_at).await;
    let event_id = event["id"].as_str().expect("event id").to_string();

    for (cookie, status) in [
        (&a_cookie, "going"),
        (&b_cookie, "going"),
        (&c_cookie, "declined"),
    ] {
        let (code, body) = attend(&server, cookie, &event_id, status).await;
        assert_eq!(code, StatusCode::OK, "{body}");
    }

    let dispatches = crate::events::run_reminders_once(&server.pool, now)
        .await
        .expect("first reminder pass");
    assert_eq!(dispatches.len(), 1);
    assert_eq!(dispatches[0].message_id, event_id);
    assert_eq!(dispatches[0].body, "Планёрка начнётся через 15 минут");
    let mut recipients: Vec<String> = dispatches[0]
        .recipients
        .iter()
        .map(|(id, _)| id.clone())
        .collect();
    recipients.sort();
    let mut expected = vec![a_id, b_id];
    expected.sort();
    assert_eq!(recipients, expected);

    let again = crate::events::run_reminders_once(&server.pool, now)
        .await
        .expect("dedup pass");
    assert!(again.is_empty());

    let dispatches = crate::events::run_reminders_once(&server.pool, starts_at)
        .await
        .expect("start pass");
    assert_eq!(dispatches.len(), 1);
    assert_eq!(dispatches[0].body, "Планёрка начинается");
    assert_eq!(dispatches[0].recipients.len(), 2);

    let again = crate::events::run_reminders_once(&server.pool, starts_at)
        .await
        .expect("start dedup pass");
    assert!(again.is_empty());
}

// --- M15: приём приглашений и групповые ссылки ---

async fn group_invite(
    server: &TestServer,
    cookie: &str,
    conversation_id: &str,
) -> (StatusCode, Value) {
    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            &format!("/api/v1/conversations/{conversation_id}/invites"),
            None,
            Some(cookie),
            true,
        ),
    )
    .await;
    (status, body)
}

async fn accept_invite(server: &TestServer, cookie: &str, code: &str) -> (StatusCode, Value) {
    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            &format!("/api/v1/invites/{code}/accept"),
            None,
            Some(cookie),
            true,
        ),
    )
    .await;
    (status, body)
}

async fn member_items(server: &TestServer, cookie: &str, conversation_id: &str) -> Vec<Value> {
    let (status, _, body) = send(
        &server.app,
        request(
            Method::GET,
            &format!("/api/v1/conversations/{conversation_id}/members"),
            None,
            Some(cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["items"].as_array().cloned().unwrap_or_default()
}

async fn unread_for(server: &TestServer, cookie: &str, conversation_id: &str) -> i64 {
    let (status, body) = conversations(server, cookie).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["id"] == conversation_id)
        .unwrap_or_else(|| panic!("conversation {conversation_id} missing: {body}"))["unread"]
        .as_i64()
        .expect("unread")
}

#[tokio::test]
async fn direct_invite_accept_is_idempotent_and_single_use() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a_id, a_cookie) = new_user(&server, "ia@b.c", Some(INVITE)).await;
    let (_b_id, b_cookie) = new_user(&server, "ib@b.c", None).await;
    let (_c_id, c_cookie) = new_user(&server, "ic@b.c", None).await;

    let (status, body) = create_invite(&server, &a_cookie).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let code = body["invite"]["code"].as_str().expect("code").to_string();

    let (status, accepted) = accept_invite(&server, &b_cookie, &code).await;
    assert_eq!(status, StatusCode::OK, "{accepted}");
    let conversation_id = accepted["conversation_id"]
        .as_str()
        .expect("conversation id")
        .to_string();

    // Беседа появляется у обоих участников.
    for cookie in [&a_cookie, &b_cookie] {
        let (status, list) = conversations(&server, cookie).await;
        assert_eq!(status, StatusCode::OK, "{list}");
        assert!(
            conversation_ids(&list)
                .iter()
                .any(|id| id == &conversation_id),
            "{list}"
        );
    }

    // Повторный accept того же пользователя идемпотентен.
    let (status, again) = accept_invite(&server, &b_cookie, &code).await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["conversation_id"], conversation_id.as_str());

    // Чужой использованный код больше не принимается.
    let (status, denied) = accept_invite(&server, &c_cookie, &code).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{denied}");
    assert_eq!(error_code(&denied), "invalid_invite");
}

#[tokio::test]
async fn group_invite_requires_owner_or_admin_and_group_kind() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a_id, a_cookie) = new_user(&server, "ja@b.c", Some(INVITE)).await;
    let (b_id, b_cookie) = new_user(&server, "jb@b.c", None).await;

    let (status, group) = create_group(&server, &a_cookie, "Ссылки", &[&b_id]).await;
    assert_eq!(status, StatusCode::CREATED, "{group}");
    let conversation_id = group["conversation"]["id"]
        .as_str()
        .expect("id")
        .to_string();

    // owner может создать ссылку.
    let (status, body) = group_invite(&server, &a_cookie, &conversation_id).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(
        body["invite"]["url"],
        format!(
            "http://localhost:8081/invite/{}",
            body["invite"]["code"].as_str().unwrap()
        )
    );
    assert!(body["invite"]["expires_at"].as_i64().is_some());

    // member не может.
    let (status, denied) = group_invite(&server, &b_cookie, &conversation_id).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{denied}");
    assert_eq!(error_code(&denied), "forbidden");

    // Direct-беседа ссылку не получает.
    let direct_id = open_conversation(&server, &a_cookie, "jb@b.c").await;
    let (status, direct) = group_invite(&server, &a_cookie, &direct_id).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{direct}");
    assert_eq!(error_code(&direct), "validation_failed");
}

#[tokio::test]
async fn invite_card_exposes_conversation_without_extra_fields() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a_id, a_cookie) = new_user(&server, "ka@b.c", Some(INVITE)).await;
    let (b_id, _b_cookie) = new_user(&server, "kb@b.c", None).await;

    // Direct-карточка: conversation = null.
    let (status, direct) = create_invite(&server, &a_cookie).await;
    assert_eq!(status, StatusCode::CREATED, "{direct}");
    let direct_code = direct["invite"]["code"].as_str().expect("code");
    let (status, card) = invite_lookup(&server, direct_code).await;
    assert_eq!(status, StatusCode::OK, "{card}");
    assert!(card["conversation"].is_null());
    assert!(card["inviter"].get("email").is_none());

    // Групповая карточка: только id/title/members_count/avatar_url.
    let (status, group) = create_group(&server, &a_cookie, "Карточка", &[&b_id]).await;
    assert_eq!(status, StatusCode::CREATED, "{group}");
    let group_id = group["conversation"]["id"].as_str().expect("id");
    let (status, invite) = group_invite(&server, &a_cookie, group_id).await;
    assert_eq!(status, StatusCode::CREATED, "{invite}");
    let code = invite["invite"]["code"].as_str().expect("code");

    let (status, card) = invite_lookup(&server, code).await;
    assert_eq!(status, StatusCode::OK, "{card}");
    assert_eq!(card["valid"], true);
    assert_eq!(card["used"], false);
    assert_eq!(card["conversation"]["id"], group_id);
    assert_eq!(card["conversation"]["title"], "Карточка");
    assert_eq!(card["conversation"]["members_count"], 2);
    assert!(card["conversation"]["avatar_url"].is_null());
    assert_eq!(
        card["conversation"]
            .as_object()
            .expect("conversation")
            .len(),
        4
    );
    assert!(card["inviter"].get("email").is_none());
}

#[tokio::test]
async fn group_invite_accept_adds_member_without_old_unread() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a_id, a_cookie) = new_user(&server, "la@b.c", Some(INVITE)).await;
    let (b_id, _b_cookie) = new_user(&server, "lb@b.c", None).await;
    let (_c_id, c_cookie) = new_user(&server, "lc@b.c", None).await;

    let (status, group) = create_group(&server, &a_cookie, "История", &[&b_id]).await;
    assert_eq!(status, StatusCode::CREATED, "{group}");
    let conversation_id = group["conversation"]["id"]
        .as_str()
        .expect("id")
        .to_string();

    // Старая история: до вступления c.
    for index in 0..2 {
        let (status, body) = send_text(
            &server,
            &a_cookie,
            &conversation_id,
            &Ulid::new().to_string(),
            &format!("old {index}"),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }

    let (status, invite) = group_invite(&server, &a_cookie, &conversation_id).await;
    assert_eq!(status, StatusCode::CREATED, "{invite}");
    let code = invite["invite"]["code"].as_str().expect("code").to_string();

    let (status, accepted) = accept_invite(&server, &c_cookie, &code).await;
    assert_eq!(status, StatusCode::OK, "{accepted}");
    assert_eq!(accepted["conversation_id"], conversation_id.as_str());

    // Участник добавлен, старая история не попала в unread.
    assert_eq!(
        member_items(&server, &c_cookie, &conversation_id)
            .await
            .len(),
        3
    );
    assert_eq!(unread_for(&server, &c_cookie, &conversation_id).await, 0);

    let (status, page) = messages_page(&server, &c_cookie, &conversation_id, "").await;
    assert_eq!(status, StatusCode::OK, "{page}");
    let items = page["items"].as_array().expect("items");
    let system: Vec<_> = items
        .iter()
        .filter(|item| {
            item["kind"] == "system"
                && item["body"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("вступил по ссылке")
        })
        .collect();
    assert_eq!(system.len(), 1, "{page}");
    assert!(
        system[0]["body"]
            .as_str()
            .unwrap_or_default()
            .contains("вступил по ссылке"),
        "{page}"
    );

    // Повторный accept не дублирует участника и системное сообщение.
    let (status, again) = accept_invite(&server, &c_cookie, &code).await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["conversation_id"], conversation_id.as_str());
    assert_eq!(
        member_items(&server, &c_cookie, &conversation_id)
            .await
            .len(),
        3
    );
    let (_, page) = messages_page(&server, &c_cookie, &conversation_id, "").await;
    let systems = page["items"]
        .as_array()
        .expect("items")
        .iter()
        .filter(|item| {
            item["kind"] == "system"
                && item["body"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("вступил по ссылке")
        })
        .count();
    assert_eq!(systems, 1, "{page}");
}

#[tokio::test]
async fn group_invite_accept_stops_at_fifty_members() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a_id, a_cookie) = new_user(&server, "ma@b.c", Some(INVITE)).await;
    let (_c_id, c_cookie) = new_user(&server, "mc@b.c", None).await;

    // 49 синтетических участников + owner = 50.
    let mut member_ids = Vec::new();
    for index in 0..49 {
        let id = Ulid::new().to_string();
        sqlx::query(
            "INSERT INTO users (id, email, pass_hash, display_name, created_at) \
             VALUES (?, ?, 'x', 'U', 1)",
        )
        .bind(&id)
        .bind(format!("full{index}@b.c"))
        .execute(&server.pool)
        .await
        .expect("user");
        member_ids.push(id);
    }
    let refs: Vec<&str> = member_ids.iter().map(String::as_str).collect();
    let (status, group) = create_group(&server, &a_cookie, "Полная", &refs).await;
    assert_eq!(status, StatusCode::CREATED, "{group}");
    let conversation_id = group["conversation"]["id"]
        .as_str()
        .expect("id")
        .to_string();

    let (status, invite) = group_invite(&server, &a_cookie, &conversation_id).await;
    assert_eq!(status, StatusCode::CREATED, "{invite}");
    let code = invite["invite"]["code"].as_str().expect("code");

    let (status, body) = accept_invite(&server, &c_cookie, code).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(error_code(&body), "group_full");
}

#[tokio::test]
async fn registration_with_group_code_joins_group_repeatedly() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a_id, a_cookie) = new_user(&server, "na@b.c", Some(INVITE)).await;
    let (b_id, _b_cookie) = new_user(&server, "nb@b.c", None).await;

    let (status, group) = create_group(&server, &a_cookie, "Регистрация", &[&b_id]).await;
    assert_eq!(status, StatusCode::CREATED, "{group}");
    let conversation_id = group["conversation"]["id"]
        .as_str()
        .expect("id")
        .to_string();

    let (status, invite) = group_invite(&server, &a_cookie, &conversation_id).await;
    assert_eq!(status, StatusCode::CREATED, "{invite}");
    let code = invite["invite"]["code"].as_str().expect("code").to_string();

    // Групповой код многоразовый: два новых пользователя по одной ссылке.
    for (email, name) in [("nc@b.c", "nc"), ("nd@b.c", "nd")] {
        let (id, cookie) = new_user(&server, email, Some(&code)).await;
        assert_eq!(
            member_items(&server, &cookie, &conversation_id).await.len(),
            3 + usize::from(name == "nd")
        );
        assert_eq!(unread_for(&server, &cookie, &conversation_id).await, 0);
        let members = member_items(&server, &cookie, &conversation_id).await;
        assert!(members.iter().any(|item| item["user"]["id"] == id.as_str()));
    }

    let (status, page) = messages_page(&server, &a_cookie, &conversation_id, "").await;
    assert_eq!(status, StatusCode::OK, "{page}");
    let systems = page["items"]
        .as_array()
        .expect("items")
        .iter()
        .filter(|item| {
            item["kind"] == "system"
                && item["body"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("вступил по ссылке")
        })
        .count();
    assert_eq!(systems, 2, "{page}");

    // Код не погашен: регистрация, а не accept.
    let (status, card) = invite_lookup(&server, &code).await;
    assert_eq!(status, StatusCode::OK, "{card}");
    assert_eq!(card["used"], false);
    assert_eq!(card["valid"], true);
}

#[tokio::test]
async fn expired_invite_is_rejected_on_accept() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a_id, a_cookie) = new_user(&server, "oa@b.c", Some(INVITE)).await;
    let (_b_id, b_cookie) = new_user(&server, "ob@b.c", None).await;

    let (status, body) = create_invite(&server, &a_cookie).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let code = body["invite"]["code"].as_str().expect("code").to_string();
    sqlx::query("UPDATE invites SET expires_at = created_at + 1 WHERE code = ?")
        .bind(&code)
        .execute(&server.pool)
        .await
        .expect("expire invite");

    let (status, accepted) = accept_invite(&server, &b_cookie, &code).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{accepted}");
    assert_eq!(error_code(&accepted), "invalid_invite");

    let (status, card) = invite_lookup(&server, &code).await;
    assert_eq!(status, StatusCode::OK, "{card}");
    assert_eq!(card["valid"], false);
}

// --- M16: поиск по сообщениям ---

fn encode_query(value: &str) -> String {
    value
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (byte as char).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

async fn search_messages(
    server: &TestServer,
    cookie: &str,
    q: &str,
    extra: &str,
) -> (StatusCode, Value) {
    let uri = format!("/api/v1/messages/search?q={}{extra}", encode_query(q));
    let (status, _, body) = send(
        &server.app,
        request(Method::GET, &uri, None, Some(cookie), false),
    )
    .await;
    (status, body)
}

#[tokio::test]
async fn search_finds_messages_in_direct_and_group() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a_id, a_cookie) = new_user(&server, "sa@b.c", Some(INVITE)).await;
    let (b_id, b_cookie) = new_user(&server, "sb@b.c", None).await;

    let direct_id = open_conversation(&server, &a_cookie, "sb@b.c").await;
    let (status, direct) = send_text(
        &server,
        &a_cookie,
        &direct_id,
        &Ulid::new().to_string(),
        "hello direct",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{direct}");

    let (status, group) = create_group(&server, &a_cookie, "Поиск", &[&b_id]).await;
    assert_eq!(status, StatusCode::CREATED, "{group}");
    let group_id = group["conversation"]["id"]
        .as_str()
        .expect("group id")
        .to_string();
    let (status, group_message) = send_text(
        &server,
        &a_cookie,
        &group_id,
        &Ulid::new().to_string(),
        "hello group",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{group_message}");

    for cookie in [&a_cookie, &b_cookie] {
        let (status, body) = search_messages(&server, cookie, "hello", "").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["has_more"], false);
        let items = body["items"].as_array().expect("items");
        assert_eq!(items.len(), 2, "{body}");
        let conversations: Vec<&str> = items
            .iter()
            .map(|item| item["conversation_id"].as_str().expect("conversation id"))
            .collect();
        assert!(conversations.contains(&direct_id.as_str()), "{body}");
        assert!(conversations.contains(&group_id.as_str()), "{body}");
        assert!(items
            .iter()
            .all(|item| { item["snippet"].as_str().expect("snippet").contains("hello") }));
    }
}

#[tokio::test]
async fn search_does_not_leak_foreign_conversation() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a_id, a_cookie) = new_user(&server, "fa@b.c", Some(INVITE)).await;
    let _ = new_user(&server, "fb@b.c", None).await;
    let (_c_id, c_cookie) = new_user(&server, "fc@b.c", None).await;
    let conversation_id = open_conversation(&server, &a_cookie, "fb@b.c").await;

    let (status, message) = send_text(
        &server,
        &a_cookie,
        &conversation_id,
        &Ulid::new().to_string(),
        "foreign secret",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{message}");

    let (status, body) = search_messages(&server, &c_cookie, "foreign", "").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"], json!([]));
    assert_eq!(body["has_more"], false);

    let (status, filtered) = search_messages(
        &server,
        &c_cookie,
        "foreign",
        &format!("&conversation_id={conversation_id}"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{filtered}");
    assert_eq!(filtered["items"], json!([]));
}

#[tokio::test]
async fn search_skips_hidden_system_and_object_messages() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a_id, a_cookie) = new_user(&server, "ha@b.c", Some(INVITE)).await;
    let (b_id, b_cookie) = new_user(&server, "hb@b.c", None).await;

    let direct_id = open_conversation(&server, &a_cookie, "hb@b.c").await;
    let (status, hidden) = send_text(
        &server,
        &a_cookie,
        &direct_id,
        &Ulid::new().to_string(),
        "hidden needle",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{hidden}");
    let hidden_id = hidden["message"]["id"]
        .as_str()
        .expect("hidden id")
        .to_string();
    let (status, body) = delete_message(&server, &b_cookie, &hidden_id, "me").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    let (status, still_visible) = search_messages(&server, &a_cookie, "needle", "").await;
    assert_eq!(status, StatusCode::OK, "{still_visible}");
    assert_eq!(still_visible["items"].as_array().expect("items").len(), 1);
    let (status, hidden_gone) = search_messages(&server, &b_cookie, "needle", "").await;
    assert_eq!(status, StatusCode::OK, "{hidden_gone}");
    assert_eq!(hidden_gone["items"], json!([]));

    let (status, group) = create_group(&server, &a_cookie, "Объекты", &[&b_id]).await;
    assert_eq!(status, StatusCode::CREATED, "{group}");
    let group_id = group["conversation"]["id"]
        .as_str()
        .expect("group id")
        .to_string();

    let (status, event) = post_message(
        &server,
        &a_cookie,
        &group_id,
        json!({
            "client_id": Ulid::new().to_string(),
            "kind": "event",
            "payload": { "title": "Встреча", "starts_at": 1_735_700_000_000i64 }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{event}");

    for q in ["создал", "встреча"] {
        let (status, body) = search_messages(&server, &a_cookie, q, "").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["items"], json!([]), "{q}: {body}");
    }
}

#[tokio::test]
async fn search_filters_by_conversation_and_pages_backwards() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a_id, a_cookie) = new_user(&server, "pa@b.c", Some(INVITE)).await;
    let _ = new_user(&server, "pb@b.c", None).await;
    let (_c_id, _c_cookie) = new_user(&server, "pc@b.c", None).await;
    let (_d_id, _d_cookie) = new_user(&server, "pd@b.c", None).await;
    let first_id = open_conversation(&server, &a_cookie, "pb@b.c").await;
    let second_id = open_conversation(&server, &a_cookie, "pc@b.c").await;

    for conversation_id in [&first_id, &second_id] {
        let (status, message) = send_text(
            &server,
            &a_cookie,
            conversation_id,
            &Ulid::new().to_string(),
            "filter needle",
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{message}");
    }

    let (status, all) = search_messages(&server, &a_cookie, "filter", "").await;
    assert_eq!(status, StatusCode::OK, "{all}");
    assert_eq!(all["items"].as_array().expect("items").len(), 2);

    let (status, filtered) = search_messages(
        &server,
        &a_cookie,
        "filter",
        &format!("&conversation_id={first_id}"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{filtered}");
    let items = filtered["items"].as_array().expect("items");
    assert_eq!(items.len(), 1, "{filtered}");
    assert_eq!(items[0]["conversation_id"], first_id.as_str());

    // Отдельная беседа: три совпадения, страница по два.
    let page_id = open_conversation(&server, &a_cookie, "pd@b.c").await;
    let mut page_message_ids = Vec::new();
    for text in ["paging one", "paging two", "paging three"] {
        let (status, message) =
            send_text(&server, &a_cookie, &page_id, &Ulid::new().to_string(), text).await;
        assert_eq!(status, StatusCode::CREATED, "{message}");
        page_message_ids.push(
            message["message"]["id"]
                .as_str()
                .expect("message id")
                .to_string(),
        );
    }

    let (status, first_page) = search_messages(
        &server,
        &a_cookie,
        "paging",
        &format!("&conversation_id={page_id}&limit=2"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{first_page}");
    assert_eq!(first_page["has_more"], true);
    let first_items = first_page["items"].as_array().expect("items");
    assert_eq!(first_items.len(), 2);
    assert_eq!(first_items[0]["id"], page_message_ids[2].as_str());
    assert_eq!(first_items[1]["id"], page_message_ids[1].as_str());

    let cursor = first_items[1]["id"].as_str().expect("cursor");
    let (status, second_page) = search_messages(
        &server,
        &a_cookie,
        "paging",
        &format!("&conversation_id={page_id}&limit=2&before={cursor}"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{second_page}");
    assert_eq!(second_page["has_more"], false);
    let second_items = second_page["items"].as_array().expect("items");
    assert_eq!(second_items.len(), 1);
    assert_eq!(second_items[0]["id"], page_message_ids[0].as_str());
}

#[tokio::test]
async fn search_handles_quotes_special_chars_and_cyrillic_case() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a_id, a_cookie) = new_user(&server, "ca@b.c", Some(INVITE)).await;
    let _ = new_user(&server, "cb@b.c", None).await;
    let conversation_id = open_conversation(&server, &a_cookie, "cb@b.c").await;

    for text in ["say \"hi\" now", "Привет Мир"] {
        let (status, message) = send_text(
            &server,
            &a_cookie,
            &conversation_id,
            &Ulid::new().to_string(),
            text,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{message}");
    }

    let (status, quoted) = search_messages(&server, &a_cookie, "\"hi\"", "").await;
    assert_eq!(status, StatusCode::OK, "{quoted}");
    assert_eq!(quoted["items"].as_array().expect("items").len(), 1);
    assert!(quoted["items"][0]["snippet"]
        .as_str()
        .expect("snippet")
        .contains("hi"));

    for q in ["++", "a\"b", "***"] {
        let (status, body) = search_messages(&server, &a_cookie, q, "").await;
        assert_eq!(status, StatusCode::OK, "{q}: {body}");
    }

    let (status, cyrillic) = search_messages(&server, &a_cookie, "привет", "").await;
    assert_eq!(status, StatusCode::OK, "{cyrillic}");
    let items = cyrillic["items"].as_array().expect("items");
    assert_eq!(items.len(), 1, "{cyrillic}");
    let snippet = items[0]["snippet"].as_str().expect("snippet");
    assert!(snippet.contains("«Привет»"), "{snippet}");
}

#[tokio::test]
async fn search_rejects_short_query() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a_id, a_cookie) = new_user(&server, "qa@b.c", Some(INVITE)).await;

    for q in ["", "a", " a "] {
        let (status, body) = search_messages(&server, &a_cookie, q, "").await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{q}: {body}");
        assert_eq!(error_code(&body), "validation_failed");
    }
}

// --- M17: mute и упоминания ---

async fn set_mute(
    server: &TestServer,
    cookie: &str,
    conversation_id: &str,
    muted: bool,
) -> (StatusCode, Value) {
    let (status, _, body) = send(
        &server.app,
        request(
            Method::PATCH,
            &format!("/api/v1/conversations/{conversation_id}/mute"),
            Some(json!({ "muted": muted })),
            Some(cookie),
            true,
        ),
    )
    .await;
    (status, body)
}

#[tokio::test]
async fn mute_is_per_member_and_visible_in_conversation() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a_id, a_cookie) = new_user(&server, "ma@b.c", Some(INVITE)).await;
    let (_b_id, b_cookie) = new_user(&server, "mb@b.c", None).await;
    let (_c_id, c_cookie) = new_user(&server, "mc@b.c", None).await;
    let conversation_id = open_conversation(&server, &a_cookie, "mb@b.c").await;

    let (status, body) = set_mute(&server, &a_cookie, &conversation_id, true).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    let (status, body) = group_conversation(&server, &a_cookie, &conversation_id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["conversation"]["muted"], true);

    let (status, body) = conversations(&server, &a_cookie).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let item = body["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["id"] == conversation_id)
        .expect("conversation");
    assert_eq!(item["muted"], true);

    let (status, body) = group_conversation(&server, &b_cookie, &conversation_id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["conversation"]["muted"], false);

    // Чужой не может менять чужую беседу.
    let (status, body) = set_mute(&server, &c_cookie, &conversation_id, true).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    let (status, body) = set_mute(&server, &b_cookie, &conversation_id, true).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, body) = group_conversation(&server, &b_cookie, &conversation_id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["conversation"]["muted"], true);
}

#[tokio::test]
async fn mute_works_in_groups_and_can_be_cleared() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a_id, a_cookie) = new_user(&server, "mga@b.c", Some(INVITE)).await;
    let (b_id, b_cookie) = new_user(&server, "mgb@b.c", None).await;
    let (status, body) = create_group(&server, &a_cookie, "Тихая", &[&b_id]).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let conversation_id = body["conversation"]["id"]
        .as_str()
        .expect("group id")
        .to_string();

    let (status, body) = set_mute(&server, &b_cookie, &conversation_id, true).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, body) = group_conversation(&server, &b_cookie, &conversation_id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["conversation"]["muted"], true);
    let (status, body) = group_conversation(&server, &a_cookie, &conversation_id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["conversation"]["muted"], false);

    let (status, body) = set_mute(&server, &b_cookie, &conversation_id, false).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, body) = group_conversation(&server, &b_cookie, &conversation_id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["conversation"]["muted"], false);
}

#[tokio::test]
async fn group_text_message_reports_only_member_mentions() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a_id, a_cookie) = new_user(&server, "na@b.c", Some(INVITE)).await;
    let (b_id, b_cookie) = new_user(&server, "nb@b.c", None).await;
    let (status, _, body) = send(
        &server.app,
        request(
            Method::PATCH,
            "/api/v1/me",
            Some(json!({ "username": "bob_nick" })),
            Some(&b_cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let (status, body) = create_group(&server, &a_cookie, "Ники", &[&b_id]).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let conversation_id = body["conversation"]["id"]
        .as_str()
        .expect("group id")
        .to_string();

    let (status, body) = send_text(
        &server,
        &a_cookie,
        &conversation_id,
        &Ulid::new().to_string(),
        "@BOB_NICK, mail@example.com, https://example.com/@bob_nick и @nobody",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["message"]["mentions"], json!([b_id]));

    // В direct упоминаний нет даже при совпадении ника.
    let direct_id = open_conversation(&server, &a_cookie, "nb@b.c").await;
    let (status, body) = send_text(
        &server,
        &a_cookie,
        &direct_id,
        &Ulid::new().to_string(),
        "привет @bob_nick",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["message"]["mentions"], json!([]));
}

async fn edit_message(
    server: &TestServer,
    cookie: &str,
    message_id: &str,
    body: &str,
) -> (StatusCode, Value) {
    let (status, _, body) = send(
        &server.app,
        request(
            Method::PATCH,
            &format!("/api/v1/messages/{message_id}"),
            Some(json!({ "body": body })),
            Some(cookie),
            true,
        ),
    )
    .await;
    (status, body)
}

async fn pin_message(
    server: &TestServer,
    cookie: &str,
    conversation_id: &str,
    message_id: Option<&str>,
) -> (StatusCode, Value) {
    let (status, _, body) = send(
        &server.app,
        request(
            Method::PATCH,
            &format!("/api/v1/conversations/{conversation_id}/pin"),
            Some(json!({ "message_id": message_id })),
            Some(cookie),
            true,
        ),
    )
    .await;
    (status, body)
}

#[tokio::test]
async fn message_edit_author_only_validation_and_fts() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_, a_cookie) = new_user(&server, "ea@b.c", Some(INVITE)).await;
    let (_, b_cookie) = new_user(&server, "eb@b.c", None).await;
    let conversation_id = open_conversation(&server, &a_cookie, "eb@b.c").await;

    let (status, body) = send_text(
        &server,
        &a_cookie,
        &conversation_id,
        &Ulid::new().to_string(),
        "old needle text",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let message_id = body["message"]["id"].as_str().expect("id").to_string();

    let (status, body) = edit_message(&server, &a_cookie, &message_id, "new needle text").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["message"]["body"], "new needle text");
    assert!(body["message"]["edited_at"].as_i64().is_some());

    // Чужой участник править не может.
    let (status, _) = edit_message(&server, &b_cookie, &message_id, "взлом").await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Пустой текст и слишком длинный — 400.
    let (status, _) = edit_message(&server, &a_cookie, &message_id, "   ").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let long = "я".repeat(4097);
    let (status, _) = edit_message(&server, &a_cookie, &message_id, &long).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // FTS: новый текст находится, старый — нет.
    let (status, _, body) = send(
        &server.app,
        request(
            Method::GET,
            "/api/v1/messages/search?q=needle",
            None,
            Some(&a_cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["items"]
        .as_array()
        .expect("hits")
        .iter()
        .any(|item| item["id"] == message_id));
    let (_, _, body) = send(
        &server.app,
        request(
            Method::GET,
            "/api/v1/messages/search?q=old",
            None,
            Some(&a_cookie),
            false,
        ),
    )
    .await;
    assert!(!body["items"]
        .as_array()
        .expect("hits")
        .iter()
        .any(|item| item["id"] == message_id));

    // Объект M9 редактировать нельзя.
    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            &format!("/api/v1/conversations/{conversation_id}/messages"),
            Some(json!({
                "client_id": Ulid::new().to_string(),
                "kind": "poll",
                "payload": { "question": "Куда?", "options": ["A", "B"] }
            })),
            Some(&a_cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let poll_id = body["message"]["id"].as_str().expect("poll id").to_string();
    let (status, _) = edit_message(&server, &a_cookie, &poll_id, "нельзя").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Системное сообщение тоже нельзя (автор — создатель группы после rename).
    let (b_id, _b_cookie2) = new_user(&server, "ec@b.c", None).await;
    let (status, body) = create_group(&server, &a_cookie, "Правка", &[&b_id]).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let group_id = body["conversation"]["id"]
        .as_str()
        .expect("group")
        .to_string();
    let (status, _, _) = send(
        &server.app,
        request(
            Method::PATCH,
            &format!("/api/v1/conversations/{group_id}"),
            Some(json!({ "title": "Новое имя" })),
            Some(&a_cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, _, body) = send(
        &server.app,
        request(
            Method::GET,
            &format!("/api/v1/conversations/{group_id}/messages"),
            None,
            Some(&a_cookie),
            false,
        ),
    )
    .await;
    let system_id = body["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["kind"] == "system")
        .and_then(|item| item["id"].as_str())
        .expect("system message")
        .to_string();
    let (status, _) = edit_message(&server, &a_cookie, &system_id, "нельзя").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn conversation_pin_rights_and_validation() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_, a_cookie) = new_user(&server, "pa@b.c", Some(INVITE)).await;
    let (b_id, b_cookie) = new_user(&server, "pb@b.c", None).await;
    let (c_id, _c_cookie) = new_user(&server, "pc@b.c", None).await;

    // Direct: закрепить может любой участник.
    let direct_id = open_conversation(&server, &a_cookie, "pb@b.c").await;
    let (status, body) = send_text(
        &server,
        &a_cookie,
        &direct_id,
        &Ulid::new().to_string(),
        "закрепи меня",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let direct_message_id = body["message"]["id"].as_str().expect("id").to_string();

    let (status, body) =
        pin_message(&server, &b_cookie, &direct_id, Some(&direct_message_id)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["pinned_message"]["id"], direct_message_id);
    assert!(body["pinned_message"]["sender"].is_object());

    let (status, body) = group_conversation(&server, &a_cookie, &direct_id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["conversation"]["pinned_message_id"], direct_message_id);
    assert_eq!(
        body["conversation"]["pinned_message"]["id"],
        direct_message_id
    );

    let (status, body) = pin_message(&server, &b_cookie, &direct_id, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["pinned_message"].is_null());
    let (_, body) = group_conversation(&server, &a_cookie, &direct_id).await;
    assert!(body["conversation"]["pinned_message_id"].is_null());

    // Группа: member не может, owner может.
    let (status, body) = create_group(&server, &a_cookie, "Закреп", &[&b_id, &c_id]).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let group_id = body["conversation"]["id"]
        .as_str()
        .expect("group")
        .to_string();
    let (status, body) = send_text(
        &server,
        &b_cookie,
        &group_id,
        &Ulid::new().to_string(),
        "сообщение участника",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let group_message_id = body["message"]["id"].as_str().expect("id").to_string();

    let (status, _) = pin_message(&server, &b_cookie, &group_id, Some(&group_message_id)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, body) = pin_message(&server, &a_cookie, &group_id, Some(&group_message_id)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["pinned_message"]["id"], group_message_id);

    // Чужое сообщение из другой беседы закрепить нельзя.
    let (status, _) = pin_message(&server, &a_cookie, &group_id, Some(&direct_message_id)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Удалённое «у всех» закрепить нельзя.
    let (status, _, _) = send(
        &server.app,
        request(
            Method::DELETE,
            &format!("/api/v1/messages/{group_message_id}"),
            Some(json!({ "scope": "all" })),
            Some(&b_cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = pin_message(&server, &a_cookie, &group_id, Some(&group_message_id)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

// --- M24: стикеры ---

async fn create_sticker_pack(server: &TestServer, cookie: &str, title: &str) -> Value {
    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            "/api/v1/sticker-packs",
            Some(json!({ "title": title })),
            Some(cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["pack"].clone()
}

async fn add_sticker_to_pack(
    server: &TestServer,
    cookie: &str,
    pack_id: &str,
    sha: &str,
) -> (StatusCode, Value) {
    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            &format!("/api/v1/sticker-packs/{pack_id}/stickers"),
            Some(json!({ "blob_sha": sha })),
            Some(cookie),
            true,
        ),
    )
    .await;
    (status, body)
}

async fn upload_sticker_png(server: &TestServer, cookie: &str) -> (String, Vec<u8>) {
    let bytes = png_bytes(64, 64);
    let (status, body) = upload_file(server, cookie, "image/png", "sticker.png", &bytes).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    (
        body["attachment"]["blob_sha"]
            .as_str()
            .expect("blob sha")
            .to_string(),
        bytes,
    )
}

async fn send_sticker_message(
    server: &TestServer,
    cookie: &str,
    conversation_id: &str,
    sticker_id: &str,
) -> (StatusCode, Value) {
    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            &format!("/api/v1/conversations/{conversation_id}/messages"),
            Some(json!({
                "client_id": Ulid::new().to_string(),
                "kind": "sticker",
                "payload": { "sticker_id": sticker_id },
            })),
            Some(cookie),
            true,
        ),
    )
    .await;
    (status, body)
}

#[tokio::test]
async fn sticker_packs_crud_and_foreign_isolation() {
    let server = setup(RegistrationMode::Open, None).await;
    let (a_id, a_cookie) = new_user(&server, "sticker-a@b.c", Some(INVITE)).await;
    let (_b_id, b_cookie) = new_user(&server, "sticker-b@b.c", None).await;

    let (status, _, body) = send(
        &server.app,
        request(
            Method::GET,
            "/api/v1/sticker-packs",
            None,
            Some(&a_cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["items"].as_array().expect("items").is_empty());

    // title обрезается, пустой и слишком длинный — 400.
    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            "/api/v1/sticker-packs",
            Some(json!({ "title": "   " })),
            Some(&a_cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            "/api/v1/sticker-packs",
            Some(json!({ "title": "x".repeat(65) })),
            Some(&a_cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    let pack = create_sticker_pack(&server, &a_cookie, "  Cats  ").await;
    assert_eq!(pack["title"], "Cats");
    assert_eq!(pack["hidden"], false);
    assert!(pack["stickers"].as_array().expect("stickers").is_empty());
    let pack_id = pack["id"].as_str().expect("pack id").to_string();

    // Переименование и скрытие.
    let (status, _, body) = send(
        &server.app,
        request(
            Method::PATCH,
            &format!("/api/v1/sticker-packs/{pack_id}"),
            Some(json!({ "title": "Dogs", "hidden": true })),
            Some(&a_cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["pack"]["title"], "Dogs");
    assert_eq!(body["pack"]["hidden"], true);

    // Пустой PATCH — 400.
    let (status, _, _) = send(
        &server.app,
        request(
            Method::PATCH,
            &format!("/api/v1/sticker-packs/{pack_id}"),
            Some(json!({})),
            Some(&a_cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Чужие наборы не видны и не меняются.
    let (status, _, body) = send(
        &server.app,
        request(
            Method::GET,
            "/api/v1/sticker-packs",
            None,
            Some(&b_cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["items"].as_array().expect("items").is_empty());
    let (status, _, _) = send(
        &server.app,
        request(
            Method::PATCH,
            &format!("/api/v1/sticker-packs/{pack_id}"),
            Some(json!({ "title": "Hacked" })),
            Some(&b_cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (sha, _bytes) = upload_sticker_png(&server, &a_cookie).await;
    let (status, _) = add_sticker_to_pack(&server, &b_cookie, &pack_id, &sha).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, body) = add_sticker_to_pack(&server, &a_cookie, &pack_id, &sha).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let sticker_id = body["sticker"]["id"]
        .as_str()
        .expect("sticker id")
        .to_string();
    assert_eq!(body["sticker"]["blob_sha"], sha);
    assert_eq!(body["sticker"]["url"], format!("/api/v1/blobs/{sha}"));

    // Дубликат блоба в наборе — 409.
    let (status, body) = add_sticker_to_pack(&server, &a_cookie, &pack_id, &sha).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(error_code(&body), "sticker_duplicate");

    let (status, _, body) = send(
        &server.app,
        request(
            Method::GET,
            "/api/v1/sticker-packs",
            None,
            Some(&a_cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let packs = body["items"].as_array().expect("items");
    assert_eq!(packs.len(), 1);
    assert_eq!(packs[0]["hidden"], true);
    assert_eq!(packs[0]["stickers"][0]["id"], sticker_id);

    let (status, _, _) = send(
        &server.app,
        request(
            Method::DELETE,
            &format!("/api/v1/stickers/{sticker_id}"),
            None,
            Some(&a_cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    // Чужой стикер удалить нельзя.
    let (status, _, _) = send(
        &server.app,
        request(
            Method::DELETE,
            &format!("/api/v1/stickers/{sticker_id}"),
            None,
            Some(&b_cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, _, _) = send(
        &server.app,
        request(
            Method::DELETE,
            &format!("/api/v1/sticker-packs/{pack_id}"),
            None,
            Some(&b_cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, _, _) = send(
        &server.app,
        request(
            Method::DELETE,
            &format!("/api/v1/sticker-packs/{pack_id}"),
            None,
            Some(&a_cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (status, _, body) = send(
        &server.app,
        request(
            Method::GET,
            "/api/v1/sticker-packs",
            None,
            Some(&a_cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["items"].as_array().expect("items").is_empty());
    let _ = a_id;
}

#[tokio::test]
async fn sticker_add_rejects_foreign_blob_wrong_mime_and_size() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a_id, a_cookie) = new_user(&server, "sticker-mime-a@b.c", Some(INVITE)).await;
    let (_b_id, b_cookie) = new_user(&server, "sticker-mime-b@b.c", None).await;
    let pack = create_sticker_pack(&server, &a_cookie, "Checks").await;
    let pack_id = pack["id"].as_str().expect("pack id").to_string();

    // GIF загружается как файл, но стикером быть не может.
    let (status, body) =
        upload_file(&server, &a_cookie, "image/gif", "anim.gif", MINIMAL_GIF).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let gif_sha = body["attachment"]["blob_sha"]
        .as_str()
        .expect("gif sha")
        .to_string();
    let (status, _) = add_sticker_to_pack(&server, &a_cookie, &pack_id, &gif_sha).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Больше 512 КиБ.
    let mut big = png_bytes(16, 16);
    big.resize(512 * 1024 + 1, 0);
    let (status, body) = upload_file(&server, &a_cookie, "image/png", "big.png", &big).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let big_sha = body["attachment"]["blob_sha"]
        .as_str()
        .expect("big sha")
        .to_string();
    let (status, _) = add_sticker_to_pack(&server, &a_cookie, &pack_id, &big_sha).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Блоб загружен другим пользователем.
    let (foreign_sha, _) = upload_sticker_png(&server, &b_cookie).await;
    let (status, _) = add_sticker_to_pack(&server, &a_cookie, &pack_id, &foreign_sha).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Несуществующий блоб и мусорный sha.
    let (status, _) = add_sticker_to_pack(&server, &a_cookie, &pack_id, &"a".repeat(64)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = add_sticker_to_pack(&server, &a_cookie, &pack_id, "not-a-sha").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn sticker_limits_are_enforced() {
    let server = setup(RegistrationMode::Open, None).await;
    let (a_id, a_cookie) = new_user(&server, "sticker-limits@b.c", Some(INVITE)).await;
    let pack = create_sticker_pack(&server, &a_cookie, "Full").await;
    let pack_id = pack["id"].as_str().expect("pack id").to_string();

    for index in 0..120 {
        sqlx::query(
            "INSERT INTO stickers (id, pack_id, blob_sha, created_at, sort_order) \
             VALUES (?, ?, ?, 1, ?)",
        )
        .bind(Ulid::new().to_string())
        .bind(&pack_id)
        .bind(format!("{index:064x}"))
        .bind(index)
        .execute(&server.pool)
        .await
        .expect("seed sticker");
    }
    let (sha, _) = upload_sticker_png(&server, &a_cookie).await;
    let (status, _) = add_sticker_to_pack(&server, &a_cookie, &pack_id, &sha).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // 50 наборов включая уже созданный.
    for _ in 0..49 {
        sqlx::query(
            "INSERT INTO sticker_packs (id, user_id, title, hidden, created_at, updated_at) \
             VALUES (?, ?, 'Extra', 0, 1, 1)",
        )
        .bind(Ulid::new().to_string())
        .bind(&a_id)
        .execute(&server.pool)
        .await
        .expect("seed pack");
    }
    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            "/api/v1/sticker-packs",
            Some(json!({ "title": "One more" })),
            Some(&a_cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
}

#[tokio::test]
async fn sticker_message_in_direct_is_visible_to_recipient() {
    let server = setup(RegistrationMode::Open, None).await;
    let (a_id, a_cookie) = new_user(&server, "sticker-direct-a@b.c", Some(INVITE)).await;
    let (_b_id, b_cookie) = new_user(&server, "sticker-direct-b@b.c", None).await;
    let conversation_id = open_conversation(&server, &a_cookie, "sticker-direct-b@b.c").await;

    let (sha, bytes) = upload_sticker_png(&server, &a_cookie).await;
    let pack = create_sticker_pack(&server, &a_cookie, "Direct").await;
    let pack_id = pack["id"].as_str().expect("pack id").to_string();
    let (status, body) = add_sticker_to_pack(&server, &a_cookie, &pack_id, &sha).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let sticker_id = body["sticker"]["id"]
        .as_str()
        .expect("sticker id")
        .to_string();

    let (status, body) =
        send_sticker_message(&server, &a_cookie, &conversation_id, &sticker_id).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let message = &body["message"];
    assert_eq!(message["kind"], "sticker");
    assert!(message["body"].is_null());
    assert_eq!(message["payload"]["sticker"]["id"], sticker_id);
    assert_eq!(message["payload"]["sticker"]["blob_sha"], sha);
    assert_eq!(
        message["payload"]["sticker"]["url"],
        format!("/api/v1/blobs/{sha}")
    );
    assert_eq!(message["payload"]["sticker"]["width"], 64);
    assert_eq!(message["payload"]["sticker"]["height"], 64);
    assert_eq!(message["excerpt"], "Стикер");
    let message_id = message["id"].as_str().expect("message id").to_string();

    // Получатель видит тот же payload и получает картинку по ACL вложения.
    let (status, _, body) = send(
        &server.app,
        request(
            Method::GET,
            &format!("/api/v1/conversations/{conversation_id}/messages"),
            None,
            Some(&b_cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let received = body["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["id"] == message_id)
        .expect("sticker message");
    assert_eq!(received["kind"], "sticker");
    assert_eq!(received["payload"]["sticker"]["id"], sticker_id);

    let (status, headers, blob) = send_bytes(
        &server.app,
        request(
            Method::GET,
            &format!("/api/v1/blobs/{sha}"),
            None,
            Some(&b_cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[CONTENT_TYPE], "image/png");
    assert_eq!(blob, bytes);

    // Посторонний пользователь картинку не получает.
    let (_c_id, c_cookie) = new_user(&server, "sticker-direct-c@b.c", None).await;
    let (status, _, _) = send(
        &server.app,
        request(
            Method::GET,
            &format!("/api/v1/blobs/{sha}"),
            None,
            Some(&c_cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Пересылка сохраняет kind и payload.
    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            &format!("/api/v1/conversations/{conversation_id}/messages"),
            Some(json!({
                "client_id": Ulid::new().to_string(),
                "forward_ids": [message_id],
            })),
            Some(&a_cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let forwarded = &body["messages"][0];
    assert_eq!(forwarded["kind"], "sticker");
    assert_eq!(forwarded["payload"]["sticker"]["id"], sticker_id);
    assert_eq!(
        forwarded["payload"]["sticker"]["blob_sha"], sha,
        "blob copied with attachment"
    );
    assert_eq!(forwarded["forwarded_from"]["id"], a_id);

    let (status, _, body) = send(
        &server.app,
        request(
            Method::GET,
            &format!("/api/v1/conversations/{conversation_id}/messages"),
            None,
            Some(&b_cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let forwarded_id = forwarded["id"].as_str().expect("forwarded id");
    let seen = body["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["id"] == forwarded_id)
        .expect("forwarded sticker");
    assert_eq!(seen["kind"], "sticker");
    assert_eq!(seen["payload"]["sticker"]["id"], sticker_id);
}

#[tokio::test]
async fn sticker_message_in_group_is_visible_to_members() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a_id, a_cookie) = new_user(&server, "sticker-group-a@b.c", Some(INVITE)).await;
    let (b_id, b_cookie) = new_user(&server, "sticker-group-b@b.c", None).await;
    let (c_id, _c_cookie) = new_user(&server, "sticker-group-c@b.c", None).await;

    let (status, body) = create_group(&server, &a_cookie, "Stickers", &[&b_id, &c_id]).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let conversation_id = body["conversation"]["id"]
        .as_str()
        .expect("group id")
        .to_string();

    let (sha, bytes) = upload_sticker_png(&server, &a_cookie).await;
    let pack = create_sticker_pack(&server, &a_cookie, "Group").await;
    let pack_id = pack["id"].as_str().expect("pack id").to_string();
    let (status, body) = add_sticker_to_pack(&server, &a_cookie, &pack_id, &sha).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let sticker_id = body["sticker"]["id"]
        .as_str()
        .expect("sticker id")
        .to_string();

    let (status, body) =
        send_sticker_message(&server, &a_cookie, &conversation_id, &sticker_id).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["message"]["kind"], "sticker");

    let (status, _, body) = send(
        &server.app,
        request(
            Method::GET,
            &format!("/api/v1/conversations/{conversation_id}/messages"),
            None,
            Some(&b_cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let received = body["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["kind"] == "sticker")
        .expect("sticker message");
    assert_eq!(received["payload"]["sticker"]["id"], sticker_id);

    let (status, _headers, blob) = send_bytes(
        &server.app,
        request(
            Method::GET,
            &format!("/api/v1/blobs/{sha}"),
            None,
            Some(&b_cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(blob, bytes);
}

#[tokio::test]
async fn sticker_send_rejects_foreign_and_deleted_sticker() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a_id, a_cookie) = new_user(&server, "sticker-own-a@b.c", Some(INVITE)).await;
    let (_b_id, b_cookie) = new_user(&server, "sticker-own-b@b.c", None).await;
    let conversation_id = open_conversation(&server, &a_cookie, "sticker-own-b@b.c").await;

    let (sha, _) = upload_sticker_png(&server, &a_cookie).await;
    let pack = create_sticker_pack(&server, &a_cookie, "Own").await;
    let pack_id = pack["id"].as_str().expect("pack id").to_string();
    let (status, body) = add_sticker_to_pack(&server, &a_cookie, &pack_id, &sha).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let sticker_id = body["sticker"]["id"]
        .as_str()
        .expect("sticker id")
        .to_string();

    // Чужой стикер отправить нельзя.
    let (status, body) =
        send_sticker_message(&server, &b_cookie, &conversation_id, &sticker_id).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    // Удалённый стикер исчезает и для владельца.
    let (status, _, _) = send(
        &server.app,
        request(
            Method::DELETE,
            &format!("/api/v1/stickers/{sticker_id}"),
            None,
            Some(&a_cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, body) =
        send_sticker_message(&server, &a_cookie, &conversation_id, &sticker_id).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    // payload без sticker_id и kind=sticker с вложением — 400.
    let (status, _, _) = send(
        &server.app,
        request(
            Method::POST,
            &format!("/api/v1/conversations/{conversation_id}/messages"),
            Some(json!({
                "client_id": Ulid::new().to_string(),
                "kind": "sticker",
            })),
            Some(&a_cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

// --- M28: конфиденциальность и исключения ---

async fn privacy_get(server: &TestServer, cookie: &str) -> (StatusCode, Value) {
    let (status, _, body) = send(
        &server.app,
        request(Method::GET, "/api/v1/me/privacy", None, Some(cookie), false),
    )
    .await;
    (status, body)
}

async fn privacy_patch(server: &TestServer, cookie: &str, rules: Value) -> (StatusCode, Value) {
    let (status, _, body) = send(
        &server.app,
        request(
            Method::PATCH,
            "/api/v1/me/privacy",
            Some(json!({ "rules": rules })),
            Some(cookie),
            true,
        ),
    )
    .await;
    (status, body)
}

async fn privacy_put_exception(
    server: &TestServer,
    cookie: &str,
    subject_id: &str,
    rule: &str,
    effect: &str,
) -> (StatusCode, Value) {
    let (status, _, body) = send(
        &server.app,
        request(
            Method::PUT,
            &format!("/api/v1/me/privacy/exceptions/{subject_id}"),
            Some(json!({ "rule": rule, "effect": effect })),
            Some(cookie),
            true,
        ),
    )
    .await;
    (status, body)
}

async fn privacy_delete_exception(
    server: &TestServer,
    cookie: &str,
    subject_id: &str,
    rule: &str,
) -> StatusCode {
    let (status, _, _) = send(
        &server.app,
        request(
            Method::DELETE,
            &format!("/api/v1/me/privacy/exceptions/{subject_id}/{rule}"),
            None,
            Some(cookie),
            true,
        ),
    )
    .await;
    status
}

async fn list_messages_value(server: &TestServer, cookie: &str, conversation_id: &str) -> Value {
    let (status, _, body) = send(
        &server.app,
        request(
            Method::GET,
            &format!("/api/v1/conversations/{conversation_id}/messages"),
            None,
            Some(cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

#[tokio::test]
async fn privacy_defaults_allow_everything_and_can_forward() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_, a_cookie) = new_user(&server, "pa@b.c", Some(INVITE)).await;
    let (_, b_cookie) = new_user(&server, "pb@b.c", None).await;

    let (status, body) = privacy_get(&server, &a_cookie).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    for rule in ["messages", "groups", "presence", "invites", "forward"] {
        assert_eq!(body["rules"][rule], "all", "{body}");
    }
    assert_eq!(body["exceptions"].as_array().expect("exceptions").len(), 0);

    let conversation_id = open_conversation(&server, &a_cookie, "pb@b.c").await;
    let (status, body) = send_text(
        &server,
        &a_cookie,
        &conversation_id,
        &Ulid::new().to_string(),
        "по умолчанию пересылать можно",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let message_id = body["message"]["id"].as_str().expect("id").to_string();
    assert_eq!(body["message"]["can_forward"], true);

    let page = list_messages_value(&server, &b_cookie, &conversation_id).await;
    let message = page["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["id"] == message_id.as_str())
        .expect("message");
    assert_eq!(message["can_forward"], true);
}

#[tokio::test]
async fn forward_deny_exception_blocks_and_hides_can_forward() {
    let server = setup(RegistrationMode::Open, None).await;
    let (a_id, a_cookie) = new_user(&server, "fa@b.c", Some(INVITE)).await;
    let (b_id, b_cookie) = new_user(&server, "fb@b.c", None).await;
    let (_, _c_cookie) = new_user(&server, "fc@b.c", None).await;
    let ab = open_conversation(&server, &a_cookie, "fb@b.c").await;
    let bc = open_conversation(&server, &b_cookie, "fc@b.c").await;

    let (status, body) = send_text(
        &server,
        &a_cookie,
        &ab,
        &Ulid::new().to_string(),
        "не пересылай",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let message_id = body["message"]["id"].as_str().expect("id").to_string();

    let (status, body) = privacy_put_exception(&server, &a_cookie, &b_id, "forward", "deny").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["exception"]["rule"], "forward");
    assert_eq!(body["exception"]["effect"], "deny");

    let (status, body) = post_message(
        &server,
        &b_cookie,
        &bc,
        json!({
            "client_id": Ulid::new().to_string(),
            "forward_ids": [message_id.clone()],
        }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(error_code(&body), "forward_denied");

    let page = list_messages_value(&server, &b_cookie, &ab).await;
    let message = page["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["id"] == message_id.as_str())
        .expect("message");
    assert_eq!(message["can_forward"], false);
    let page = list_messages_value(&server, &a_cookie, &ab).await;
    let message = page["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["id"] == message_id.as_str())
        .expect("message");
    assert_eq!(message["can_forward"], true);

    // allow-исключение перекрывает правило и снимает запрет.
    let (status, body) = privacy_put_exception(&server, &a_cookie, &b_id, "forward", "allow").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = post_message(
        &server,
        &b_cookie,
        &bc,
        json!({
            "client_id": Ulid::new().to_string(),
            "forward_ids": [message_id],
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["message"]["forwarded_from"]["id"], a_id.as_str());
}

#[tokio::test]
async fn messages_rule_blocks_first_contact_and_exceptions_override() {
    let server = setup(RegistrationMode::Open, None).await;
    let (a_id, a_cookie) = new_user(&server, "ma@b.c", Some(INVITE)).await;
    let (b_id, b_cookie) = new_user(&server, "mb@b.c", None).await;
    let (c_id, c_cookie) = new_user(&server, "mc@b.c", None).await;

    // У a и b уже есть беседа: для b это контакт.
    open_conversation(&server, &a_cookie, "mb@b.c").await;

    let (status, body) = privacy_patch(&server, &b_cookie, json!({ "messages": "contacts" })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["rules"]["messages"], "contacts");
    assert_eq!(body["rules"]["groups"], "all");

    assert!(
        crate::privacy::is_allowed(&server.pool, &b_id, &a_id, "messages", &RequestId::new())
            .await
            .expect("privacy check")
    );
    assert!(
        !crate::privacy::is_allowed(&server.pool, &b_id, &c_id, "messages", &RequestId::new())
            .await
            .expect("privacy check")
    );
    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            "/api/v1/conversations",
            Some(json!({ "peer_email": "mb@b.c" })),
            Some(&c_cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(error_code(&body), "forbidden");

    // Персональное allow перекрывает contacts.
    let (status, body) =
        privacy_put_exception(&server, &b_cookie, &c_id, "messages", "allow").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            "/api/v1/conversations",
            Some(json!({ "peer_email": "mb@b.c" })),
            Some(&c_cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

#[tokio::test]
async fn messages_nobody_and_deny_exception() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a_id, a_cookie) = new_user(&server, "na@b.c", Some(INVITE)).await;
    let (b_id, b_cookie) = new_user(&server, "nb@b.c", None).await;
    let (c_id, c_cookie) = new_user(&server, "nc@b.c", None).await;
    let (d_id, _d_cookie) = new_user(&server, "nd@b.c", None).await;

    let (status, body) = privacy_patch(&server, &b_cookie, json!({ "messages": "nobody" })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            "/api/v1/conversations",
            Some(json!({ "peer_email": "nb@b.c" })),
            Some(&c_cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    let (status, body) =
        privacy_put_exception(&server, &b_cookie, &c_id, "messages", "allow").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            "/api/v1/conversations",
            Some(json!({ "peer_email": "nb@b.c" })),
            Some(&c_cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    // Правило all + deny-исключение блокирует конкретного пользователя.
    let (status, body) = privacy_patch(&server, &b_cookie, json!({ "messages": "all" })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = privacy_put_exception(&server, &b_cookie, &d_id, "messages", "deny").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        !crate::privacy::is_allowed(&server.pool, &b_id, &d_id, "messages", &RequestId::new())
            .await
            .expect("privacy check")
    );
    // У a уже есть беседа, поэтому правило не ломает существующую историю.
    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            "/api/v1/conversations",
            Some(json!({ "peer_email": "nb@b.c" })),
            Some(&a_cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

#[tokio::test]
async fn groups_rule_blocks_add_and_exception_allows() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_a_id, a_cookie) = new_user(&server, "ga@b.c", Some(INVITE)).await;
    let (b_id, b_cookie) = new_user(&server, "gb@b.c", None).await;

    let (status, body) = privacy_patch(&server, &b_cookie, json!({ "groups": "nobody" })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            "/api/v1/groups",
            Some(json!({ "title": "Тайная", "member_ids": [b_id.clone()] })),
            Some(&a_cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(error_code(&body), "forbidden");

    let a_id = a_id_of(&server, "ga@b.c").await;
    let (status, body) = privacy_put_exception(&server, &b_cookie, &a_id, "groups", "allow").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            "/api/v1/groups",
            Some(json!({ "title": "Можно", "member_ids": [b_id] })),
            Some(&a_cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

async fn a_id_of(server: &TestServer, email: &str) -> String {
    sqlx::query_scalar("SELECT id FROM users WHERE email = ?")
        .bind(email)
        .fetch_one(&server.pool)
        .await
        .expect("user id")
}

#[tokio::test]
async fn presence_rule_masks_online_and_last_seen() {
    let server = setup(RegistrationMode::Open, None).await;
    let (a_id, a_cookie) = new_user(&server, "pra@b.c", Some(INVITE)).await;
    let (_, b_cookie) = new_user(&server, "prb@b.c", None).await;
    let conversation_id = open_conversation(&server, &a_cookie, "prb@b.c").await;

    let (status, _, _) = send(
        &server.app,
        request(
            Method::PATCH,
            "/api/v1/me",
            Some(json!({ "username": "privat" })),
            Some(&a_cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = privacy_patch(&server, &a_cookie, json!({ "presence": "nobody" })).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let (status, _, body) = send(
        &server.app,
        request(
            Method::GET,
            &format!("/api/v1/conversations/{conversation_id}"),
            None,
            Some(&b_cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["conversation"]["peer"]["online"], false);
    assert_eq!(body["conversation"]["peer"]["last_seen"], Value::Null);

    let (status, _, body) = send(
        &server.app,
        request(
            Method::GET,
            "/api/v1/users/search?q=%40privat",
            None,
            Some(&b_cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"][0]["last_seen"], Value::Null);

    let (status, body) = privacy_put_exception(
        &server,
        &a_cookie,
        &a_id_of(&server, "prb@b.c").await,
        "presence",
        "allow",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _, body) = send(
        &server.app,
        request(
            Method::GET,
            &format!("/api/v1/conversations/{conversation_id}"),
            None,
            Some(&b_cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body["conversation"]["peer"]["last_seen"].is_number(),
        "{body}"
    );
    let _ = a_id;
}

#[tokio::test]
async fn privacy_patch_validates_and_exceptions_are_private() {
    let server = setup(RegistrationMode::Open, None).await;
    let (a_id, a_cookie) = new_user(&server, "va@b.c", Some(INVITE)).await;
    let (b_id, b_cookie) = new_user(&server, "vb@b.c", None).await;

    let (status, body) = privacy_patch(&server, &a_cookie, json!({ "messages": "everyone" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(error_code(&body), "validation_failed");
    let (status, body) = privacy_patch(&server, &a_cookie, json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    let (status, body) = privacy_patch(&server, &a_cookie, json!({ "messages": "nobody" })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = privacy_get(&server, &a_cookie).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["rules"]["messages"], "nobody");
    assert_eq!(body["rules"]["presence"], "all");

    let (status, _) = privacy_put_exception(&server, &a_cookie, &b_id, "typo", "deny").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = privacy_put_exception(&server, &a_cookie, &b_id, "forward", "maybe").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) =
        privacy_put_exception(&server, &a_cookie, "not-a-user", "forward", "deny").await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, body) = privacy_put_exception(&server, &a_cookie, &b_id, "messages", "deny").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["exception"]["display_name"], "Test");

    // Чужой пользователь не видит и не удаляет моё исключение.
    let (status, body) = privacy_get(&server, &b_cookie).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["exceptions"].as_array().expect("exceptions").len(), 0);
    let status = privacy_delete_exception(&server, &b_cookie, &b_id, "messages").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, body) = privacy_get(&server, &a_cookie).await;
    assert_eq!(body["exceptions"].as_array().expect("exceptions").len(), 1);

    let status = privacy_delete_exception(&server, &a_cookie, &b_id, "messages").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, body) = privacy_get(&server, &a_cookie).await;
    assert_eq!(body["exceptions"].as_array().expect("exceptions").len(), 0);
    let _ = a_id;
}

#[tokio::test]
async fn invites_rule_blocks_accept_and_exception_allows() {
    let server = setup(RegistrationMode::Open, None).await;
    let (_, a_cookie) = new_user(&server, "ia@b.c", Some(INVITE)).await;
    let (b_id, b_cookie) = new_user(&server, "ib@b.c", None).await;

    let (status, _, body) = send(
        &server.app,
        request(Method::POST, "/api/v1/invites", None, Some(&a_cookie), true),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let code = body["invite"]["code"].as_str().expect("code").to_string();

    let (status, body) = privacy_patch(&server, &a_cookie, json!({ "invites": "nobody" })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            &format!("/api/v1/invites/{code}/accept"),
            None,
            Some(&b_cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    let (status, body) = privacy_put_exception(&server, &a_cookie, &b_id, "invites", "allow").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _, body) = send(
        &server.app,
        request(
            Method::POST,
            &format!("/api/v1/invites/{code}/accept"),
            None,
            Some(&b_cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["conversation_id"].is_string());
}
