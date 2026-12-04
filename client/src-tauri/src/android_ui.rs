//! Android-мост для полноэкранного видео: ориентация и системные бары.

use std::sync::OnceLock;

use serde::Serialize;
use tauri::{
    Wry,
    plugin::{Builder, PluginHandle, TauriPlugin},
};

use crate::auth::AppError;

static HANDLE: OnceLock<PluginHandle<Wry>> = OnceLock::new();

pub fn plugin() -> TauriPlugin<Wry> {
    Builder::new("android-ui")
        .setup(|_app, api| {
            let handle =
                api.register_android_plugin("com.amarokmane.manemessenger", "AndroidUiPlugin")?;
            let _ = HANDLE.set(handle);
            Ok(())
        })
        .build()
}

fn handle() -> Result<&'static PluginHandle<Wry>, AppError> {
    HANDLE
        .get()
        .ok_or_else(|| AppError::storage("Android UI ещё не готов"))
}

fn map(err: tauri::plugin::mobile::PluginInvokeError) -> AppError {
    AppError::storage(format!("Android UI: {err}"))
}

#[derive(Serialize)]
struct FullscreenArgs {
    enter: bool,
}

#[derive(Serialize)]
struct InstallArgs<'a> {
    path: &'a str,
}

pub fn set_video_fullscreen(enter: bool) -> Result<(), AppError> {
    handle()?
        .run_mobile_plugin::<()>("setVideoFullscreen", FullscreenArgs { enter })
        .map_err(map)
}

pub fn install_apk(path: &str) -> Result<(), AppError> {
    handle()?
        .run_mobile_plugin::<()>("installApk", InstallArgs { path })
        .map_err(|err| {
            let text = err.to_string();
            if text.contains("install_permission") {
                AppError::new(
                    "install_permission",
                    "Разрешите установку из этого источника и повторите",
                )
            } else {
                AppError::storage(format!("Установщик APK: {text}"))
            }
        })
}
