//! Каталоги данных приложения.
//!
//! На desktop сохраняем прежние пути (`%APPDATA%\ManeMessenger` и
//! `%LOCALAPPDATA%\ManeMessenger`), чтобы обновление не потеряло настройки и
//! кэш. На Android каталоги выдаёт Tauri: они лежат внутри песочницы
//! приложения и недоступны другим программам.

#[cfg(not(target_os = "android"))]
use std::path::PathBuf;

#[cfg(not(target_os = "android"))]
fn app_dir(variable: &str) -> PathBuf {
    let base = std::env::var_os(variable)
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("ManeMessenger")
}

/// Постоянные данные: настройки, токен, база.
#[cfg(not(target_os = "android"))]
pub fn data_dir() -> PathBuf {
    app_dir("APPDATA")
}

/// Локальные данные: кэш файлов и SQLite.
#[cfg(not(target_os = "android"))]
pub fn local_dir() -> PathBuf {
    app_dir("LOCALAPPDATA")
}

/// Временные файлы: загрузка APK и прочее, что можно потерять.
#[cfg(not(target_os = "android"))]
pub fn cache_dir() -> PathBuf {
    local_dir().join("cache")
}

#[cfg(not(target_os = "android"))]
pub fn init(_app: &tauri::AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    Ok(())
}

#[cfg(target_os = "android")]
mod android {
    use std::path::PathBuf;
    use std::sync::OnceLock;

    use tauri::Manager;

    static DATA: OnceLock<PathBuf> = OnceLock::new();
    static LOCAL: OnceLock<PathBuf> = OnceLock::new();
    static CACHE: OnceLock<PathBuf> = OnceLock::new();

    pub fn init(app: &tauri::AppHandle) -> Result<(), Box<dyn std::error::Error>> {
        let paths = app.path();
        let data = paths.app_data_dir()?;
        let local = paths.app_local_data_dir()?;
        let cache = paths.app_cache_dir()?;
        let _ = DATA.set(data);
        let _ = LOCAL.set(local);
        let _ = CACHE.set(cache);
        Ok(())
    }

    fn dir(cell: &OnceLock<PathBuf>, fallback: &str) -> PathBuf {
        cell.get()
            .cloned()
            .unwrap_or_else(|| std::env::temp_dir().join(fallback))
    }

    pub fn data_dir() -> PathBuf {
        dir(&DATA, "ManeMessenger")
    }

    pub fn local_dir() -> PathBuf {
        dir(&LOCAL, "ManeMessenger")
    }

    pub fn cache_dir() -> PathBuf {
        dir(&CACHE, "cache")
    }
}

#[cfg(target_os = "android")]
pub use android::{cache_dir, data_dir, init, local_dir};
