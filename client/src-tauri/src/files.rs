//! Файлы: чанковая загрузка, локальный кэш, скачивание и открытие.
//!
//! Контракт — [[SPEC-FILES|SPEC-FILES]] §4, §8, §9. Тело файла адресуется
//! sha256: `%LOCALAPPDATA%\ManeMessenger\files\<sha>`. Один и тот же блоб
//! лежит на диске один раз, повторное скачивание возвращает готовый путь.
//!
//! Прогресс уходит окну событиями `upload:progress` и `download:progress`;
//! UI не опрашивает команды.

use std::fs::{self, File};
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use mm_api::{Attachment, Client, ErrorEnvelope, SESSION_COOKIE};
use reqwest::StatusCode;
use reqwest::header::COOKIE;
use serde::Serialize;
use tauri::{AppHandle, Emitter, State};

use crate::auth::AppError;
use crate::commands::AppState;
use crate::model;

/// Лимит файла из SPEC-FILES §6.
pub const FILE_LIMIT: u64 = 50 * 1024 * 1024;
/// Скачивание большого файла не должно упираться в таймаут обычного запроса.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(300);

/// Корень локального кэша файлов.
pub fn files_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);

    base.join("ManeMessenger").join("files")
}

fn valid_sha(sha: &str) -> bool {
    sha.len() == 64 && sha.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Путь кэша для блоба. `sha` — ровно 64 hex-символа: имя файла не может
/// выйти за пределы каталога кэша.
fn cache_file(root: &Path, sha: &str) -> Result<PathBuf, AppError> {
    if !valid_sha(sha) {
        return Err(AppError::validation("Некорректный sha256"));
    }
    Ok(root.join(sha))
}

/// Готовый файл в кэше: существует и не пуст.
fn cache_hit(root: &Path, sha: &str) -> Option<PathBuf> {
    let path = cache_file(root, sha).ok()?;
    match fs::metadata(&path) {
        Ok(meta) if meta.is_file() && meta.len() > 0 => Some(path),
        _ => None,
    }
}

/// Границы чанков: `(offset, len)`. Последний чанк короче, пустой файл — без
/// чанков. Используется загрузкой и тестами границ.
pub fn chunk_ranges(len: u64, chunk_size: u64) -> Vec<(u64, u64)> {
    if chunk_size == 0 {
        return Vec::new();
    }

    let mut ranges = Vec::new();
    let mut offset = 0;
    while offset < len {
        let take = (len - offset).min(chunk_size);
        ranges.push((offset, take));
        offset += take;
    }
    ranges
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct UploadProgress {
    upload_id: String,
    sent: u64,
    total: u64,
}

#[derive(Clone, Serialize)]
struct DownloadProgress {
    sha: String,
    received: u64,
    total: u64,
}

/// Читает поток чанками, шлёт на сервер и возвращает собранное вложение.
async fn upload_stream<R: Read + Send>(
    app: &AppHandle,
    client: &Client,
    mut reader: R,
    size: u64,
    mime: &str,
    name: &str,
) -> Result<Attachment, AppError> {
    let ticket = client
        .upload_begin(size as i64, mime, name)
        .await
        .map_err(AppError::from)?;

    let chunk_size = ticket.chunk_size.max(1);
    let ranges = chunk_ranges(size, chunk_size);
    let mut sent = 0;

    for (offset, len) in ranges {
        let mut buffer = vec![0u8; len as usize];
        reader
            .read_exact(&mut buffer)
            .map_err(|err| AppError::internal(format!("Не удалось прочитать файл: {err}")))?;

        let index = offset / chunk_size;
        if let Err(err) = client.upload_chunk(&ticket.upload_id, index, buffer).await {
            let _ = client.upload_cancel(&ticket.upload_id).await;
            return Err(err.into());
        }

        sent += len;
        let _ = app.emit(
            "upload:progress",
            UploadProgress {
                upload_id: ticket.upload_id.clone(),
                sent,
                total: size,
            },
        );
    }

    match client.upload_complete(&ticket.upload_id).await {
        Ok(attachment) => Ok(attachment),
        Err(err) => {
            let _ = client.upload_cancel(&ticket.upload_id).await;
            Err(err.into())
        }
    }
}

/// `attachment_upload`: файл с диска → чанки → `complete`.
#[tauri::command]
pub async fn attachment_upload(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
    name: String,
    mime: String,
) -> Result<model::Attachment, AppError> {
    let meta = fs::metadata(&path)
        .map_err(|err| AppError::validation(format!("Не удалось открыть файл: {err}")))?;

    if !meta.is_file() {
        return Err(AppError::validation("Это не файл"));
    }

    let size = meta.len();
    if size == 0 {
        return Err(AppError::validation("Файл пустой"));
    }
    if size > FILE_LIMIT {
        return Err(AppError::new(
            "payload_too_large",
            "Файл больше 50 МБ",
        ));
    }

    let name = if name.trim().is_empty() {
        Path::new(&path)
            .file_name()
            .map(|value| value.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file".to_string())
    } else {
        name
    };

    let file = File::open(&path)
        .map_err(|err| AppError::validation(format!("Не удалось открыть файл: {err}")))?;

    let client = state.client();
    let attachment = upload_stream(&app, &client, file, size, &mime, &name).await?;
    Ok(attachment.into())
}

/// Запасной путь для браузерного `<input type=file>`: байты приходят из UI.
///
/// Основная команда — `attachment_upload` с путём; эта нужна, когда файл
/// выбран в webview и пути на диске у JS нет.
#[tauri::command]
pub async fn attachment_upload_bytes(
    app: AppHandle,
    state: State<'_, AppState>,
    name: String,
    mime: String,
    base64: String,
) -> Result<model::Attachment, AppError> {
    use base64::Engine as _;

    let bytes = base64::engine::general_purpose::STANDARD
        .decode(base64.as_bytes())
        .map_err(|err| AppError::validation(format!("Некорректный base64: {err}")))?;

    if bytes.is_empty() {
        return Err(AppError::validation("Файл пустой"));
    }
    if bytes.len() as u64 > FILE_LIMIT {
        return Err(AppError::new(
            "payload_too_large",
            "Файл больше 50 МБ",
        ));
    }

    let size = bytes.len() as u64;
    let client = state.client();
    let attachment = upload_stream(&app, &client, Cursor::new(bytes), size, &mime, &name).await?;
    Ok(attachment.into())
}

/// `attachment_path`: путь кэша, если файл уже скачан.
#[tauri::command]
pub fn attachment_path(sha: String) -> Option<String> {
    cache_hit(&files_dir(), &sha).map(|path| path.to_string_lossy().into_owned())
}

fn part_path(dest: &Path) -> PathBuf {
    let name = dest
        .file_name()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|| "blob".to_string());

    dest.with_file_name(format!("{name}.part-{}", ulid::Ulid::new()))
}

async fn response_error(status: StatusCode, response: reqwest::Response) -> AppError {
    let body = response.text().await.unwrap_or_default();

    if let Ok(envelope) = serde_json::from_str::<ErrorEnvelope>(&body) {
        return AppError::api(
            envelope.error.code,
            envelope.error.message,
            envelope.error.request_id,
        );
    }

    if status == StatusCode::GONE {
        return AppError::new("blob_expired", "Файл больше не хранится на сервере");
    }
    if status == StatusCode::NOT_FOUND {
        return AppError::new("not_found", "Файл не найден");
    }

    AppError::new("internal", format!("HTTP {}", status.as_u16()))
}

/// Качает тело блоба или превью в `dest` через временный файл.
///
/// `endpoint` — `blobs` или `thumbs`. Файл появляется целиком: недокачанный
/// `.part-*` не считается кэшем.
async fn download_to(
    app: &AppHandle,
    client: &Client,
    endpoint: &str,
    sha: &str,
    dest: &Path,
    progress: bool,
) -> Result<(), AppError> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)
            .map_err(|err| AppError::internal(format!("Не удалось создать каталог: {err}")))?;
    }

    let token = client
        .token()
        .ok_or_else(|| AppError::new("unauthenticated", "Нужно войти"))?;
    let url = format!("{}/api/v1/{endpoint}/{sha}", client.base_url());

    let http = reqwest::Client::builder()
        .timeout(DOWNLOAD_TIMEOUT)
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());

    let response = http
        .get(url)
        .header(COOKIE, format!("{SESSION_COOKIE}={token}"))
        .send()
        .await
        .map_err(|err| AppError::network(format!("Нет связи с сервером: {err}")))?;

    if !response.status().is_success() {
        return Err(response_error(response.status(), response).await);
    }

    let total = response.content_length().unwrap_or(0);
    let part = part_path(dest);
    let mut file = File::create(&part)
        .map_err(|err| AppError::internal(format!("Не удалось создать файл: {err}")))?;

    let mut response = response;
    let mut received = 0u64;

    loop {
        let chunk = match response.chunk().await {
            Ok(Some(chunk)) => chunk,
            Ok(None) => break,
            Err(err) => {
                drop(file);
                let _ = fs::remove_file(&part);
                return Err(AppError::network(format!("Обрыв загрузки: {err}")));
            }
        };

        if let Err(err) = file.write_all(&chunk) {
            drop(file);
            let _ = fs::remove_file(&part);
            return Err(AppError::internal(format!("Не удалось записать файл: {err}")));
        }

        received += chunk.len() as u64;
        if progress {
            let _ = app.emit(
                "download:progress",
                DownloadProgress {
                    sha: sha.to_string(),
                    received,
                    total,
                },
            );
        }
    }

    file.flush()
        .map_err(|err| AppError::internal(format!("Не удалось записать файл: {err}")))?;
    drop(file);

    if dest.exists() {
        fs::remove_file(dest)
            .map_err(|err| AppError::internal(format!("Не удалось заменить файл: {err}")))?;
    }

    fs::rename(&part, dest).map_err(|err| {
        let _ = fs::remove_file(&part);
        AppError::internal(format!("Не удалось сохранить файл: {err}"))
    })?;

    if progress {
        let _ = app.emit(
            "download:progress",
            DownloadProgress {
                sha: sha.to_string(),
                received,
                total: total.max(received),
            },
        );
    }

    Ok(())
}

async fn ensure_cached(
    app: &AppHandle,
    state: &AppState,
    sha: &str,
) -> Result<PathBuf, AppError> {
    let root = files_dir();
    if let Some(path) = cache_hit(&root, sha) {
        return Ok(path);
    }

    let dest = cache_file(&root, sha)?;
    let client = state.client();
    download_to(app, &client, "blobs", sha, &dest, true).await?;
    Ok(dest)
}

/// `attachment_download`: качает блоб в кэш, если его там нет.
#[tauri::command]
pub async fn attachment_download(
    app: AppHandle,
    state: State<'_, AppState>,
    sha: String,
) -> Result<String, AppError> {
    let path = ensure_cached(&app, state.inner(), &sha).await?;
    Ok(path.to_string_lossy().into_owned())
}

/// `attachment_thumb`: превью 320px в отдельном подкаталоге кэша.
#[tauri::command]
pub async fn attachment_thumb(
    app: AppHandle,
    state: State<'_, AppState>,
    sha: String,
) -> Result<String, AppError> {
    let root = files_dir().join("thumbs");
    if let Some(path) = cache_hit(&root, &sha) {
        return Ok(path.to_string_lossy().into_owned());
    }

    let dest = cache_file(&root, &sha)?;
    let client = state.client();
    download_to(&app, &client, "thumbs", &sha, &dest, false).await?;
    Ok(dest.to_string_lossy().into_owned())
}

fn open_path(path: &Path) -> Result<(), AppError> {
    #[cfg(target_os = "windows")]
    let mut command = {
        let mut command = std::process::Command::new("cmd");
        command.args(["/C", "start", ""]);
        command.arg(path);
        command
    };

    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = std::process::Command::new("open");
        command.arg(path);
        command
    };

    #[cfg(all(unix, not(target_os = "macos")))]
    let mut command = {
        let mut command = std::process::Command::new("xdg-open");
        command.arg(path);
        command
    };

    let status = command
        .status()
        .map_err(|err| AppError::internal(format!("Не удалось открыть файл: {err}")))?;

    if !status.success() {
        return Err(AppError::internal("Система не открыла файл"));
    }

    Ok(())
}

/// `attachment_open`: открывает системной программой, при необходимости качает.
#[tauri::command]
pub async fn attachment_open(
    app: AppHandle,
    state: State<'_, AppState>,
    sha: String,
) -> Result<(), AppError> {
    let path = ensure_cached(&app, state.inner(), &sha).await?;
    open_path(&path)
}

/// `attachment_save_as`: копирует из кэша или качает сразу в `dest`.
#[tauri::command]
pub async fn attachment_save_as(
    app: AppHandle,
    state: State<'_, AppState>,
    sha: String,
    dest: String,
) -> Result<(), AppError> {
    if dest.trim().is_empty() {
        return Err(AppError::validation("Укажите путь для сохранения"));
    }

    save_to(&app, &state, &sha, PathBuf::from(dest)).await
}

/// `attachment_save_dialog`: системный диалог «Сохранить как», затем копирование.
#[tauri::command]
pub async fn attachment_save_dialog(
    app: AppHandle,
    state: State<'_, AppState>,
    sha: String,
    name: String,
) -> Result<Option<String>, AppError> {
    let picked = rfd::AsyncFileDialog::new()
        .set_file_name(&name)
        .save_file()
        .await;

    let Some(handle) = picked else {
        return Ok(None);
    };

    let dest = handle.path().to_path_buf();
    save_to(&app, &state, &sha, dest.clone()).await?;
    Ok(Some(dest.to_string_lossy().to_string()))
}

async fn save_to(
    app: &AppHandle,
    state: &AppState,
    sha: &str,
    dest: PathBuf,
) -> Result<(), AppError> {
    if let Some(cached) = cache_hit(&files_dir(), sha) {
        if let Some(parent) = dest.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)
                .map_err(|err| AppError::internal(format!("Не удалось создать каталог: {err}")))?;
        }

        fs::copy(&cached, &dest)
            .map_err(|err| AppError::internal(format!("Не удалось сохранить файл: {err}")))?;
        return Ok(());
    }

    let client = state.client();
    download_to(app, &client, "blobs", sha, &dest, true).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(name: &str) -> PathBuf {
        let unique = format!("{}-{}", name, ulid::Ulid::new());
        let root = std::env::temp_dir().join("mm-files-tests").join(unique);
        fs::create_dir_all(&root).expect("temp dir");
        root
    }

    #[test]
    fn chunk_ranges_cover_boundaries() {
        assert!(chunk_ranges(0, 4).is_empty());
        assert_eq!(chunk_ranges(4, 4), vec![(0, 4)]);
        assert_eq!(chunk_ranges(8, 4), vec![(0, 4), (4, 4)]);
        assert_eq!(chunk_ranges(10, 4), vec![(0, 4), (4, 4), (8, 2)]);
        assert_eq!(chunk_ranges(5, 0), Vec::<(u64, u64)>::new());
    }

    #[test]
    fn cache_path_is_sha_under_root() {
        let root = temp_root("path");
        let sha = "a".repeat(64);
        let path = cache_file(&root, &sha).expect("path");
        assert_eq!(path, root.join(&sha));
        assert!(cache_file(&root, "../escape").is_err());
        assert!(cache_file(&root, "short").is_err());
        assert!(cache_file(&root, &"z".repeat(64)).is_err());
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn cache_hit_returns_file_only_when_present() {
        let root = temp_root("hit");
        let sha = "b".repeat(64);

        assert!(cache_hit(&root, &sha).is_none());

        let path = cache_file(&root, &sha).expect("path");
        fs::write(&path, b"payload").expect("write");

        assert_eq!(cache_hit(&root, &sha).as_deref(), Some(path.as_path()));
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn repeated_download_does_not_duplicate_file() {
        let root = temp_root("repeat");
        let sha = "c".repeat(64);
        let path = cache_file(&root, &sha).expect("path");

        fs::write(&path, b"first").expect("write");
        let hit = cache_hit(&root, &sha).expect("cached");

        // Второе «скачивание» видит готовый файл и не пишет ещё одну копию.
        assert_eq!(fs::read(&hit).expect("read"), b"first");
        assert_eq!(fs::read_dir(&root).expect("dir").count(), 1);

        fs::remove_dir_all(root).ok();
    }
}
