//! Клиентские настройки: `%APPDATA%\ManeMessenger\settings.json`.
//!
//! Файл общий для клиента; модуль меняет только `server_url` и сохраняет
//! остальные ключи, которые туда положат другие подсистемы.

use std::fs;
use std::path::PathBuf;

use serde::Serialize;
use serde_json::{Value, json};

use crate::auth::AppError;

pub const DEFAULT_SERVER_URL: &str = "https://mane-messanger.duckdns.org:9443";
const LEGACY_SERVER_URL: &str = "http://localhost:8081";

#[derive(Debug, Clone)]
pub struct Settings {
    pub server_url: String,
}

/// Ответ `settings_get` и `settings_set_server_url`.
#[derive(Debug, Serialize)]
pub struct SettingsView {
    pub server_url: String,
    pub connected: bool,
    pub session_cleared: bool,
}

pub fn path() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);

    base.join("ManeMessenger").join("settings.json")
}

fn read_root() -> Option<Value> {
    let raw = fs::read_to_string(path()).ok()?;
    serde_json::from_str::<Value>(&raw).ok()
}

/// Читает настройки; повреждённый или отсутствующий файл — значения по умолчанию.
pub fn load() -> Settings {
    let stored = read_root()
        .as_ref()
        .and_then(|root| root.get("server_url"))
        .and_then(Value::as_str)
        .and_then(|url| normalize(url).ok());

    // Старый адрес по умолчанию больше не актуален: переводим на текущий.
    let server_url = match stored.as_deref() {
        Some(LEGACY_SERVER_URL) | None => DEFAULT_SERVER_URL.to_string(),
        Some(url) => url.to_string(),
    };

    Settings { server_url }
}

/// Проверяет адрес и убирает хвостовой `/`.
pub fn normalize(url: &str) -> Result<String, AppError> {
    let trimmed = url.trim().trim_end_matches('/');

    if trimmed.is_empty() {
        return Err(AppError::validation("Укажите адрес сервера"));
    }

    if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
        return Err(AppError::validation(
            "Адрес должен начинаться с http:// или https://",
        ));
    }

    Ok(trimmed.to_string())
}

/// Пишет `server_url`, сохраняя остальные ключи файла.
pub fn save_server_url(url: &str) -> Result<(), AppError> {
    let path = path();

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|err| AppError::storage(err.to_string()))?;
    }

    let mut root = read_root().unwrap_or_else(|| json!({}));
    if !root.is_object() {
        root = json!({});
    }

    root["server_url"] = Value::String(url.to_string());

    let body =
        serde_json::to_vec_pretty(&root).map_err(|err| AppError::storage(err.to_string()))?;
    fs::write(&path, body).map_err(|err| AppError::storage(err.to_string()))
}
