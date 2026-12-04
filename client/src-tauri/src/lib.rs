mod admin;
#[cfg(target_os = "android")]
mod android_files;
#[cfg(target_os = "android")]
mod android_ui;
mod android_update;
mod api;
mod auth;
mod commands;
mod files;
mod model;
mod paths;
#[cfg(target_os = "android")]
mod secure_store;
mod settings;
mod store;
mod stream;

#[cfg(desktop)]
mod tray;

use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_notification::NotificationExt;

/// На desktop поднимает окно из трея, на mobile просто будит интерфейс.
#[cfg(desktop)]
fn show_main(app: &AppHandle) {
    tray::show_main(app);
}

#[cfg(mobile)]
fn show_main(app: &AppHandle) {
    let _ = app.emit("window:shown", ());
}

/// Убирает браузерное меню WebView2; DevTools остаются только в debug.
#[cfg(target_os = "windows")]
fn harden_webview(app: &AppHandle) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };

    let _ = window.as_ref().with_webview(|webview| unsafe {
        let controller = webview.controller();
        let Ok(core) = controller.CoreWebView2() else {
            return;
        };
        let Ok(settings) = core.Settings() else {
            return;
        };
        let _ = settings.SetAreDefaultContextMenusEnabled(false);
        let _ = settings.SetAreDevToolsEnabled(cfg!(debug_assertions));
    });
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let mut builder = tauri::Builder::default();

    // Обязан быть первым: второй экземпляр поднимает окно первого и выходит.
    #[cfg(desktop)]
    {
        builder = builder
            .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
                show_main(app);
            }))
            .plugin(tauri_plugin_process::init())
            .plugin(tauri_plugin_autostart::init(
                tauri_plugin_autostart::MacosLauncher::LaunchAgent,
                None,
            ))
            .plugin(tauri_plugin_updater::Builder::new().build());
    }

    // Должен идти после single-instance: на Windows/Linux второй экземпляр
    // передаёт URL первому через уже поднятое приложение.
    #[cfg(target_os = "android")]
    {
        builder = builder
            .plugin(secure_store::plugin())
            .plugin(android_files::plugin())
            .plugin(android_ui::plugin());
    }

    builder = builder
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_opener::init());

    builder
        .invoke_handler(tauri::generate_handler![
            auth::auth_clear_token,
            commands::auth_config,
            commands::auth_login,
            commands::auth_register,
            commands::auth_reset_password,
            commands::auth_logout,
            commands::auth_me,
            commands::me_update,
            commands::auth_restore,
            commands::settings_get,
            commands::settings_set_server_url,
            commands::appearance_get,
            commands::appearance_put,
            commands::backgrounds_list,
            commands::background_url,
            commands::privacy_get,
            commands::privacy_update,
            commands::privacy_set_exception,
            commands::privacy_delete_exception,
            commands::push_config,
            commands::push_subscribe,
            commands::push_unsubscribe,
            commands::push_test,
            commands::gifs_search,
            commands::gif_attachment,
            commands::gif_preview,
            commands::sticker_packs,
            commands::sticker_pack_create,
            commands::sticker_pack_update,
            commands::sticker_pack_delete,
            commands::sticker_add,
            commands::sticker_delete,
            commands::link_preview,
            commands::open_url,
            commands::set_video_fullscreen,
            android_update::android_update_check,
            android_update::android_update_download,
            android_update::android_update_install,
            commands::conversations_list,
            commands::conversation_open,
            commands::conversation_self,
            commands::conversation_get,
            commands::conversation_mute,
            commands::conversation_pin,
            commands::group_create,
            commands::group_members,
            commands::group_member_add,
            commands::group_member_remove,
            commands::group_rename,
            commands::group_avatar_set,
            commands::group_avatar_remove,
            commands::messages_page,
            commands::messages_search,
            commands::message_send,
            commands::message_edit,
            commands::poll_vote,
            commands::message_attend,
            commands::conversation_read,
            commands::conversation_delete,
            commands::message_delete,
            commands::avatar_upload,
            files::attachment_upload,
            files::attachment_upload_bytes,
            files::attachment_path,
            files::attachment_download,
            files::attachment_thumb,
            files::attachment_open,
            files::attachment_save_dialog,
            commands::users_search,
            commands::contact_code_create,
            commands::contact_code_resolve,
            commands::invite_create,
            commands::invite_info,
            commands::invite_accept,
            commands::group_invite_create,
            commands::stream_start,
            commands::stream_stop,
            commands::stream_typing,
            commands::stream_delivered,
            commands::password_change,
            commands::sessions_list,
            commands::session_revoke,
            commands::prepare_update_restart,
            admin::admin_users,
            admin::admin_user_disable,
            admin::admin_user_reset_password,
            admin::admin_user_delete,
            admin::admin_sessions,
            admin::admin_session_revoke,
            admin::admin_invites,
            admin::admin_invite_create,
            admin::admin_stats,
            admin::admin_metrics,
            admin::admin_audit,
            admin::admin_user_conversations,
            admin::admin_conversation_messages,
            admin::admin_blobs,
            admin::admin_blob_delete,
            admin::admin_uploads,
            admin::admin_upload_cancel
        ])
        .on_window_event(|window, event| {
            if window.label() != "main" {
                return;
            }

            // Пути из drag&drop запоминаем: attachment_upload примет только их.
            if let tauri::WindowEvent::DragDrop(tauri::DragDropEvent::Drop { paths, .. }) = event {
                window
                    .state::<commands::AppState>()
                    .allow_dropped_paths(paths.clone());
            }

            // Крестик скрывает окно в трей; процесс и соединение продолжают жить.
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
                let _ = window.emit("window:hidden", ());
            }
        })
        .setup(|app| {
            paths::init(app.handle())?;

            let settings = settings::load();
            let client = mm_api::Client::new(settings.server_url.clone());

            // Недокачанные хвосты прошлых запусков не должны занимать место.
            files::cleanup_parts();
            app.manage(commands::AppState::new(client, settings));

            #[cfg(desktop)]
            {
                tray::create(app)?;
            }

            #[cfg(target_os = "windows")]
            harden_webview(app.handle());

            // В dev схема не прописана установщиком — регистрируем на лету.
            #[cfg(all(desktop, debug_assertions))]
            {
                use tauri_plugin_deep_link::DeepLinkExt;
                let _ = app.deep_link().register_all();
            }

            if cfg!(debug_assertions) {
                app.handle().plugin(
                    tauri_plugin_log::Builder::default()
                        .level(log::LevelFilter::Info)
                        .build(),
                )?;
            }

            // Клик по тосту: поднять окно и открыть беседу в UI.
            let handle = app.handle().clone();
            app.notification().on_action(move |performed| {
                if performed.action_id() != "tap" {
                    return;
                }

                let action_key = performed
                    .notification()
                    .and_then(|notification| notification.extra().get("actionKey"))
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_string();

                show_main(&handle);

                let _ = handle.emit("notification-action", action_key);
            })?;

            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while building tauri application");
}
