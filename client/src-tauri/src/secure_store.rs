//! Android Keystore для токена сессии.
//!
//! AES-GCM-ключ создаётся и хранится в Android Keystore; в SharedPreferences
//! лежит только шифротекст и IV. На desktop этот модуль не компилируется:
//! там токен хранится в Credential Manager.

use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use tauri::{
    Wry,
    plugin::{Builder, PluginHandle, TauriPlugin},
};

use crate::auth::AppError;

static HANDLE: OnceLock<PluginHandle<Wry>> = OnceLock::new();

/// Регистрирует Kotlin-плагин `SecureStorePlugin`.
pub fn plugin() -> TauriPlugin<Wry> {
    Builder::new("secure-store")
        .setup(|_app, api| {
            let handle =
                api.register_android_plugin("com.amarokmane.manemessenger", "SecureStorePlugin")?;
            let _ = HANDLE.set(handle);
            Ok(())
        })
        .build()
}

fn handle() -> Result<&'static PluginHandle<Wry>, AppError> {
    HANDLE
        .get()
        .ok_or_else(|| AppError::storage("Android Keystore ещё не готов"))
}

fn map(err: tauri::plugin::mobile::PluginInvokeError) -> AppError {
    AppError::storage(format!("Android Keystore: {err}"))
}

#[derive(Serialize)]
struct SetArgs<'a> {
    value: &'a str,
}

#[derive(Deserialize, Default)]
struct Value {
    #[serde(default)]
    value: Option<String>,
}

pub fn set(value: &str) -> Result<(), AppError> {
    handle()?
        .run_mobile_plugin::<()>("set", SetArgs { value })
        .map_err(map)
}

pub fn get() -> Result<Option<String>, AppError> {
    let value = handle()?
        .run_mobile_plugin::<Value>("get", serde_json::json!({}))
        .map_err(map)?;
    Ok(value.value)
}

pub fn delete() -> Result<(), AppError> {
    handle()?
        .run_mobile_plugin::<()>("delete", serde_json::json!({}))
        .map_err(map)
}
