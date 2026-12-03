//! Загрузка конфигурации из окружения.
//!
//! Имена и значения по умолчанию — Docs/CONTRACT.md §13.

use std::{env, fmt, net::SocketAddr, path::PathBuf};

/// Формат логов.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogFormat {
    Pretty,
    Json,
}

/// Режим самостоятельной регистрации.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegistrationMode {
    Open,
    Invite,
    Closed,
}

/// Конфигурация сервера.
#[derive(Debug, Clone)]
pub struct Config {
    pub db_path: PathBuf,
    pub bind: SocketAddr,
    pub public_url: String,
    pub invite: String,
    pub log: String,
    pub log_format: LogFormat,
    pub cookie_secure: bool,
    pub trust_proxy: bool,
    pub registration: RegistrationMode,
    pub signup_code: Option<String>,
    /// Ключ Giphy API; без него GIF-эндпоинты отвечают `503`.
    pub giphy_api_key: Option<String>,
    /// Публичный VAPID-ключ (base64url uncompressed point); пара с приватным.
    pub vapid_public_key: Option<String>,
    /// Приватный VAPID-ключ (base64url 32-байтовый скаляр). Не логируется.
    pub vapid_private_key: Option<String>,
    /// Контакт VAPID, обычно `mailto:`.
    pub vapid_subject: String,
    /// Размер бакета паддинга сообщений в байтах; `0` отключает паддинг.
    pub pad_bucket: usize,
}

impl Config {
    /// Читает переменные окружения.
    ///
    /// # Panics
    ///
    /// Паникует, если переменная задана с невалидным значением или
    /// отсутствует обязательная `MM_INVITE`.
    pub fn from_env() -> Self {
        Self {
            db_path: db_path_from_env(),
            bind: parse_socket_addr("MM_BIND", "0.0.0.0:8080"),
            public_url: public_url(),
            invite: required("MM_INVITE", ""),
            log: required("MM_LOG", "info"),
            log_format: parse_log_format(),
            cookie_secure: parse_bool("MM_COOKIE_SECURE", false),
            trust_proxy: parse_bool("MM_TRUST_PROXY", false),
            registration: parse_registration(),
            signup_code: optional("MM_SIGNUP_CODE"),
            giphy_api_key: optional("GIPHY_API_KEY"),
            vapid_public_key: optional("MM_VAPID_PUBLIC_KEY"),
            vapid_private_key: optional("MM_VAPID_PRIVATE_KEY"),
            vapid_subject: required("MM_VAPID_SUBJECT", "mailto:admin@localhost"),
            pad_bucket: parse_pad_bucket(),
        }
    }
}

/// Путь к базе для CLI-режима: остальные переменные серверу не нужны.
pub fn db_path_from_env() -> PathBuf {
    PathBuf::from(required("MM_DB", "./data/mm.db"))
}

fn env_value(name: &str) -> Option<String> {
    match env::var(name) {
        Ok(value) => Some(value),
        Err(env::VarError::NotPresent) => None,
        Err(env::VarError::NotUnicode(_)) => {
            panic!("{name} must be valid UTF-8");
        }
    }
}

fn required(name: &str, default: &str) -> String {
    match env_value(name) {
        Some(value) if !value.trim().is_empty() => value,
        Some(_) => panic!("{name} must not be empty"),
        None if !default.is_empty() => default.to_string(),
        None => panic!("{name} is required"),
    }
}

fn optional(name: &str) -> Option<String> {
    env_value(name).and_then(|value| {
        let value = value.trim();
        if value.is_empty() {
            None
        } else {
            Some(value.to_string())
        }
    })
}

fn public_url() -> String {
    let value = required("MM_PUBLIC_URL", "http://localhost:8081");
    if !value.starts_with("http://") && !value.starts_with("https://") {
        panic!("MM_PUBLIC_URL must start with http:// or https://, got {value:?}");
    }
    value.trim_end_matches('/').to_string()
}

fn parse_socket_addr(name: &str, default: &str) -> SocketAddr {
    let value = required(name, default);
    value.parse().unwrap_or_else(|err| {
        panic!("{name} must be host:port, got {value:?}: {err}");
    })
}

fn parse_bool(name: &str, default: bool) -> bool {
    match env_value(name) {
        None => default,
        Some(value) => match value.trim().to_ascii_lowercase().as_str() {
            "true" => true,
            "false" => false,
            other => panic!("{name} must be true or false, got {other:?}"),
        },
    }
}

fn parse_log_format() -> LogFormat {
    match env_value("MM_LOG_FORMAT") {
        None => LogFormat::Pretty,
        Some(value) => match value.trim().to_ascii_lowercase().as_str() {
            "pretty" => LogFormat::Pretty,
            "json" => LogFormat::Json,
            other => panic!("MM_LOG_FORMAT must be pretty or json, got {other:?}"),
        },
    }
}

fn parse_registration() -> RegistrationMode {
    match env_value("MM_REGISTRATION") {
        None => RegistrationMode::Open,
        Some(value) => match value.trim().to_ascii_lowercase().as_str() {
            "open" => RegistrationMode::Open,
            "invite" => RegistrationMode::Invite,
            "closed" => RegistrationMode::Closed,
            other => panic!("MM_REGISTRATION must be open, invite or closed, got {other:?}"),
        },
    }
}

fn parse_pad_bucket() -> usize {
    match env_value("MM_PAD_BUCKET") {
        None => 4096,
        Some(value) => value.trim().parse().unwrap_or_else(|err| {
            panic!("MM_PAD_BUCKET must be a non-negative integer, got {value:?}: {err}");
        }),
    }
}

impl fmt::Display for RegistrationMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let value = match self {
            Self::Open => "open",
            Self::Invite => "invite",
            Self::Closed => "closed",
        };
        f.write_str(value)
    }
}
