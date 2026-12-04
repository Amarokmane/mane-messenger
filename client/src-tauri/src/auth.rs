//! Хранение токена сессии в Windows Credential Manager и конверт ошибок IPC.
//!
//! Токен живёт только в Rust-ядре: в JS он не сериализуется и в файлы не
//! пишется. Команды вызываются из UI через `invoke`.

use serde::Serialize;

/// Имя службы в Credential Manager (SPEC-CLIENT §5).
#[cfg(not(target_os = "android"))]
const KEYRING_SERVICE: &str = "ManeMessenger";
/// Имя записи с токеном.
#[cfg(not(target_os = "android"))]
const KEYRING_ACCOUNT: &str = "mm_session";

/// Ошибка команды в формате конверта контракта §11.
#[derive(Debug, Serialize)]
pub struct AppError {
    pub error: ErrorBody,
    /// HTTP-статус для классификации повторов. В UI не сериализуется.
    #[serde(skip)]
    pub http_status: Option<u16>,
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
            http_status: None,
        }
    }

    /// Дополняет ошибку HTTP-статусом.
    pub fn with_status(mut self, status: u16) -> Self {
        self.http_status = Some(status);
        self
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
            http_status: None,
        }
    }

    /// Транспортная ошибка: `local.network` считается повторяемой.
    pub fn is_network(&self) -> bool {
        self.error.code == "local.network"
    }

    pub fn storage(message: impl Into<String>) -> Self {
        Self::new("local.storage", message)
    }

    /// Явная серверная 4xx, после которой повтор бессмысленен.
    pub fn is_client_rejection(&self) -> bool {
        matches!(self.http_status, Some(status) if (400..500).contains(&status))
            && !matches!(self.http_status, Some(408 | 429))
    }

    #[cfg(not(target_os = "android"))]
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
            http_status: None,
        }
    }
}

impl From<mm_api::Error> for AppError {
    fn from(err: mm_api::Error) -> Self {
        match err {
            mm_api::Error::Api { error, .. } => Self::from_api(error),
            mm_api::Error::HttpStatus { status } => {
                Self::new(status_code(status), format!("HTTP {status}")).with_status(status)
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

/// 403, после которого сессия действительно мертва. Остальные 403 —
/// недостаток прав на конкретный запрос, токен сохраняем.
pub fn is_account_blocked(code: &str) -> bool {
    matches!(code, "account_disabled" | "account_deleted")
}

#[cfg(not(target_os = "android"))]
fn entry() -> Result<keyring::Entry, AppError> {
    keyring::Entry::new(KEYRING_SERVICE, KEYRING_ACCOUNT).map_err(AppError::keyring)
}

/// Сохраняет токен сессии в Credential Manager.
#[cfg(not(target_os = "android"))]
pub fn store_token(token: &str) -> Result<(), AppError> {
    entry()?.set_password(token).map_err(AppError::keyring)
}

/// Читает токен сессии. `None` — записи нет, это не ошибка.
#[cfg(not(target_os = "android"))]
pub fn read_token() -> Result<Option<String>, AppError> {
    match entry()?.get_password() {
        Ok(token) => Ok(Some(token)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(err) => Err(AppError::keyring(err)),
    }
}

/// Удаляет запись токена. Отсутствие записи ошибкой не считается.
#[cfg(not(target_os = "android"))]
pub fn delete_token() -> Result<(), AppError> {
    match entry()?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(err) => Err(AppError::keyring(err)),
    }
}

/// Удаляет токен сессии.
#[tauri::command]
pub async fn auth_clear_token() -> Result<(), AppError> {
    delete_token()
}

// Android: токен шифруется ключом Android Keystore (см. `secure_store.rs`).
// Файл `session.token` остаётся только для миграции с первой debug-сборки.
#[cfg(target_os = "android")]
fn token_path() -> std::path::PathBuf {
    crate::paths::data_dir().join("session.token")
}

#[cfg(target_os = "android")]
pub fn store_token(token: &str) -> Result<(), AppError> {
    crate::secure_store::set(token)?;
    // Токен из старой сборки больше не нужен.
    let _ = std::fs::remove_file(token_path());
    Ok(())
}

#[cfg(target_os = "android")]
pub fn read_token() -> Result<Option<String>, AppError> {
    if let Some(token) = crate::secure_store::get()? {
        return Ok(Some(token));
    }

    // Миграция с первой debug-сборки, где токен лежал в файле.
    match std::fs::read_to_string(token_path()) {
        Ok(token) => {
            crate::secure_store::set(&token)?;
            let _ = std::fs::remove_file(token_path());
            Ok(Some(token))
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(AppError::storage(format!(
            "Не удалось прочитать сессию: {err}"
        ))),
    }
}

#[cfg(target_os = "android")]
pub fn delete_token() -> Result<(), AppError> {
    crate::secure_store::delete()?;
    match std::fs::remove_file(token_path()) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(AppError::storage(format!(
            "Не удалось удалить сессию: {err}"
        ))),
    }
}
