//! Ошибки API и идентификатор запроса.

use axum::{
    http::{header::RETRY_AFTER, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde::Serialize;
use ulid::Ulid;

/// ULID текущего HTTP-запроса.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestId(String);

impl RequestId {
    pub fn new() -> Self {
        Self(Ulid::new().to_string())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Default for RequestId {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Display for RequestId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Ошибка, сериализуемая в тело `{"error":{"code","message","request_id"}}`.
#[derive(Debug, Clone)]
pub struct AppError {
    status: StatusCode,
    code: &'static str,
    message: &'static str,
    request_id: RequestId,
    retry_after: Option<u64>,
}

impl AppError {
    fn new(
        status: StatusCode,
        code: &'static str,
        message: &'static str,
        request_id: RequestId,
    ) -> Self {
        Self {
            status,
            code,
            message,
            request_id,
            retry_after: None,
        }
    }

    fn with_retry_after(mut self, seconds: u64) -> Self {
        self.retry_after = Some(seconds);
        self
    }

    pub fn validation_failed(request_id: RequestId) -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            "validation_failed",
            "validation failed",
            request_id,
        )
    }

    pub fn invalid_cursor(request_id: RequestId) -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            "invalid_cursor",
            "invalid cursor",
            request_id,
        )
    }

    pub fn reply_not_found(request_id: RequestId) -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            "reply_not_found",
            "reply target not found",
            request_id,
        )
    }

    pub fn reply_not_allowed(request_id: RequestId) -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            "reply_not_allowed",
            "reply and forward are mutually exclusive",
            request_id,
        )
    }

    pub fn forward_not_found(request_id: RequestId) -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            "forward_not_found",
            "forward source not found",
            request_id,
        )
    }

    pub fn forward_limit(request_id: RequestId) -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            "forward_limit",
            "too many messages to forward",
            request_id,
        )
    }

    pub fn forward_denied(request_id: RequestId) -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            "forward_denied",
            "forwarding these messages is not allowed",
            request_id,
        )
    }

    pub fn limit_out_of_range(request_id: RequestId) -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            "limit_out_of_range",
            "limit out of range",
            request_id,
        )
    }

    pub fn sticker_duplicate(request_id: RequestId) -> Self {
        Self::new(
            StatusCode::CONFLICT,
            "sticker_duplicate",
            "sticker already in pack",
            request_id,
        )
    }

    pub fn payload_too_large(request_id: RequestId) -> Self {
        Self::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "payload_too_large",
            "payload too large",
            request_id,
        )
    }

    /// Лимит участников группы (50) достигнут: 409, чтобы клиент показал
    /// отдельное сообщение, а не общую ошибку валидации.
    pub fn group_full(request_id: RequestId) -> Self {
        Self::new(
            StatusCode::CONFLICT,
            "group_full",
            "group is full",
            request_id,
        )
    }

    pub fn invalid_invite(request_id: RequestId) -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            "invalid_invite",
            "invalid invite code",
            request_id,
        )
    }

    /// Неизвестный код: 404, но с уже существующим кодом ошибки `invalid_invite`.
    pub fn invite_missing(request_id: RequestId) -> Self {
        Self::new(
            StatusCode::NOT_FOUND,
            "invalid_invite",
            "invalid invite code",
            request_id,
        )
    }

    /// Лимит активных приглашений: код ошибки остаётся `validation_failed`.
    pub fn invite_limit(request_id: RequestId) -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            "validation_failed",
            "invite limit reached",
            request_id,
        )
    }

    pub fn invalid_token(request_id: RequestId) -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            "invalid_token",
            "invalid reset token",
            request_id,
        )
    }

    pub fn invalid_credentials(request_id: RequestId) -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "invalid_credentials",
            "invalid email or password",
            request_id,
        )
    }

    pub fn invalid_password(request_id: RequestId) -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            "invalid_password",
            "current password is incorrect",
            request_id,
        )
    }

    pub fn unauthenticated(request_id: RequestId) -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "unauthenticated",
            "authentication required",
            request_id,
        )
    }

    pub fn forbidden(request_id: RequestId) -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            "forbidden",
            "request forbidden",
            request_id,
        )
    }

    /// Владелец группы не может выйти, пока в ней есть другие участники:
    /// сначала нужно удалить их (передача владения в MVP не поддерживается).
    pub fn owner_cannot_leave(request_id: RequestId) -> Self {
        Self::new(
            StatusCode::CONFLICT,
            "owner_cannot_leave",
            "owner must remove other members before leaving",
            request_id,
        )
    }

    pub fn account_disabled(request_id: RequestId) -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            "account_disabled",
            "account is disabled",
            request_id,
        )
    }

    pub fn account_deleted(request_id: RequestId) -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            "account_deleted",
            "account is deleted",
            request_id,
        )
    }

    pub fn registration_closed(request_id: RequestId) -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            "registration_closed",
            "registration is closed",
            request_id,
        )
    }

    pub fn invalid_signup_code(request_id: RequestId) -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            "invalid_signup_code",
            "invalid signup code",
            request_id,
        )
    }

    pub fn email_taken(request_id: RequestId) -> Self {
        Self::new(
            StatusCode::CONFLICT,
            "email_taken",
            "email is already registered",
            request_id,
        )
    }

    pub fn too_many_attempts(request_id: RequestId, retry_after: u64) -> Self {
        Self::new(
            StatusCode::TOO_MANY_REQUESTS,
            "too_many_attempts",
            "too many attempts",
            request_id,
        )
        .with_retry_after(retry_after)
    }

    pub fn rate_limited(request_id: RequestId, retry_after: u64) -> Self {
        Self::new(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limited",
            "rate limit exceeded",
            request_id,
        )
        .with_retry_after(retry_after)
    }

    pub fn not_found(request_id: RequestId) -> Self {
        Self::new(
            StatusCode::NOT_FOUND,
            "not_found",
            "resource not found",
            request_id,
        )
    }

    pub fn blob_expired(request_id: RequestId) -> Self {
        Self::new(
            StatusCode::GONE,
            "blob_expired",
            "blob is no longer stored",
            request_id,
        )
    }

    pub fn storage_full(request_id: RequestId) -> Self {
        Self::new(
            StatusCode::INSUFFICIENT_STORAGE,
            "storage_full",
            "not enough storage for blobs",
            request_id,
        )
    }

    pub fn gif_unavailable(request_id: RequestId) -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "gif_unavailable",
            "gif service unavailable",
            request_id,
        )
    }

    pub fn gif_upstream(request_id: RequestId) -> Self {
        Self::new(
            StatusCode::BAD_GATEWAY,
            "gif_upstream",
            "gif upstream failed",
            request_id,
        )
    }

    pub fn push_unavailable(request_id: RequestId) -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "push_unavailable",
            "push service unavailable",
            request_id,
        )
    }

    pub fn busy(request_id: RequestId) -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "internal",
            "server is busy",
            request_id,
        )
    }

    pub fn internal(request_id: RequestId) -> Self {
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "internal server error",
            request_id,
        )
    }
}

impl std::fmt::Display for AppError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message)
    }
}

impl std::error::Error for AppError {}

#[derive(Serialize)]
struct ErrorEnvelope {
    error: ErrorBody,
}

#[derive(Serialize)]
struct ErrorBody {
    code: &'static str,
    message: &'static str,
    request_id: String,
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let body = ErrorEnvelope {
            error: ErrorBody {
                code: self.code,
                message: self.message,
                request_id: self.request_id.0,
            },
        };
        let mut response = (self.status, Json(body)).into_response();
        if let Some(seconds) = self.retry_after {
            if let Ok(value) = HeaderValue::from_str(&seconds.to_string()) {
                response.headers_mut().insert(RETRY_AFTER, value);
            }
        }
        response
    }
}
