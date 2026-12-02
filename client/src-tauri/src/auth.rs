//! Хранение токена сессии в Windows Credential Manager и конверт ошибок IPC.
//!
//! Токен живёт только в Rust-ядре: в JS он не сериализуется и в файлы не
//! пишется. Команды вызываются из UI через `invoke`.

use serde::Serialize;

/// Имя службы в Credential Manager (SPEC-CLIENT §5).
const KEYRING_SERVICE: &str = "ManeMessenger";
/// Имя записи с токеном.
const KEYRING_ACCOUNT: &str = "mm_session";

/// Ошибка команды в формате конверта контракта §11.
#[derive(Debug, Serialize)]
pub struct AppError {
    pub error: ErrorBody,
}

/// Тело конверта ошибки.
#[derive(Debug, Serialize)]
pub struct ErrorBody {
    pub code: String,
    pub message: String,
    pub request_id: Option<String>,
}

impl AppError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            error: ErrorBody {
                code: code.into(),
                message: message.into(),
                request_id: None,
            },
        }
    }

    pub fn validation(message: impl Into<String>) -> Self {
        Self::new("validation_failed", message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new("internal", message)
    }

    /// Нет соединения с сервером (`local.network`).
    pub fn network(message: impl Into<String>) -> Self {
        Self::new("local.network", message)
    }

    /// Конверт с серверным кодом и `request_id`.
    pub fn api(
        code: impl Into<String>,
        message: impl Into<String>,
        request_id: Option<String>,
    ) -> Self {
        Self {
            error: ErrorBody {
                code: code.into(),
                message: message.into(),
                request_id,
            },
        }
    }

    /// Транспортная ошибка: `local.network` считается повторяемой.
    pub fn is_network(&self) -> bool {
        self.error.code == "local.network"
    }

    pub fn storage(message: impl Into<String>) -> Self {
        Self::new("local.storage", message)
    }

    fn keyring(err: keyring::Error) -> Self {
        Self::storage(err.to_string())
    }

    fn from_api(error: mm_api::ApiError) -> Self {
        Self {
            error: ErrorBody {
                code: error.code,
                message: error.message,
                request_id: error.request_id,
            },
        }
    }
}

impl From<mm_api::Error> for AppError {
    fn from(err: mm_api::Error) -> Self {
        match err {
            mm_api::Error::Api { error, .. } => Self::from_api(error),
            mm_api::Error::HttpStatus { status } => {
                Self::new(status_code(status), format!("HTTP {status}"))
            }
            mm_api::Error::Network(_) => {
                Self::new("local.network", "Не удалось соединиться с сервером")
            }
            mm_api::Error::Decode(_) => Self::new("internal", "Некорректный ответ сервера"),
            mm_api::Error::MissingToken => Self::new("internal", "Сервер не выдал токен сессии"),
            #[allow(unreachable_patterns)]
            other => Self::new("internal", other.to_string()),
        }
    }
}

fn status_code(status: u16) -> &'static str {
    match status {
        401 => "unauthenticated",
        403 => "forbidden",
        404 => "not_found",
        413 => "payload_too_large",
        429 => "rate_limited",
        _ => "internal",
    }
}

fn entry() -> Result<keyring::Entry, AppError> {
    keyring::Entry::new(KEYRING_SERVICE, KEYRING_ACCOUNT).map_err(AppError::keyring)
}

/// Сохраняет токен сессии в Credential Manager.
pub fn store_token(token: &str) -> Result<(), AppError> {
    entry()?.set_password(token).map_err(AppError::keyring)
}

/// Читает токен сессии. `None` — записи нет, это не ошибка.
pub fn read_token() -> Result<Option<String>, AppError> {
    match entry()?.get_password() {
        Ok(token) => Ok(Some(token)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(err) => Err(AppError::keyring(err)),
    }
}

/// Удаляет запись токена. Отсутствие записи ошибкой не считается.
pub fn delete_token() -> Result<(), AppError> {
    match entry()?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(err) => Err(AppError::keyring(err)),
    }
}

/// Сохраняет токен сессии в Credential Manager.
#[tauri::command]
pub async fn auth_save_token(token: String) -> Result<(), AppError> {
    store_token(&token)
}

/// Читает токен сессии. `None` — записи нет, это не ошибка.
#[tauri::command]
pub async fn auth_load_token() -> Result<Option<String>, AppError> {
    read_token()
}

/// Удаляет токен сессии.
#[tauri::command]
pub async fn auth_clear_token() -> Result<(), AppError> {
    delete_token()
}
