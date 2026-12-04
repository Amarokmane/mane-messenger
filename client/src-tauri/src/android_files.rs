//! Android-мост для файлов: MediaStore (скачивание) и FileProvider (открытие).

use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use tauri::{
    Wry,
    plugin::{Builder, PluginHandle, TauriPlugin},
};

use crate::auth::AppError;

static HANDLE: OnceLock<PluginHandle<Wry>> = OnceLock::new();

pub fn plugin() -> TauriPlugin<Wry> {
    Builder::new("android-files")
        .setup(|_app, api| {
            let handle =
                api.register_android_plugin("com.amarokmane.manemessenger", "AndroidFilesPlugin")?;
            let _ = HANDLE.set(handle);
            Ok(())
        })
        .build()
}

fn handle() -> Result<&'static PluginHandle<Wry>, AppError> {
    HANDLE
        .get()
        .ok_or_else(|| AppError::storage("Android-файлы ещё не готовы"))
}

fn map(err: tauri::plugin::mobile::PluginInvokeError) -> AppError {
    AppError::storage(format!("Android-файлы: {err}"))
}

#[derive(Serialize)]
struct SaveArgs<'a> {
    path: &'a str,
    name: &'a str,
    mime: &'a str,
}

#[derive(Serialize)]
struct FileArgs<'a> {
    path: &'a str,
    mime: &'a str,
}

#[derive(Deserialize, Default)]
struct Saved {
    #[serde(default)]
    location: Option<String>,
}

pub fn save_downloads(path: &str, name: &str, mime: &str) -> Result<Option<String>, AppError> {
    let saved = handle()?
        .run_mobile_plugin::<Saved>("saveToDownloads", SaveArgs { path, name, mime })
        .map_err(map)?;
    Ok(saved.location)
}

pub fn open_file(path: &str, mime: &str) -> Result<(), AppError> {
    handle()?
        .run_mobile_plugin::<()>("openFile", FileArgs { path, mime })
        .map_err(map)
}

#[allow(dead_code)]
pub fn share_file(path: &str, mime: &str) -> Result<(), AppError> {
    handle()?
        .run_mobile_plugin::<()>("shareFile", FileArgs { path, mime })
        .map_err(map)
}
