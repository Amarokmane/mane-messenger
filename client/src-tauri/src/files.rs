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
use sha2::{Digest, Sha256};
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
    crate::paths::local_dir().join("files")
}

#[cfg(target_os = "android")]
fn mime_for(path: &Path) -> String {
    mime_guess::from_path(path)
        .first_or_octet_stream()
        .essence_str()
        .to_string()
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
#[allow(clippy::too_many_arguments)]
async fn upload_stream<R: Read + Send>(
    app: &AppHandle,
    client: &Client,
    mut reader: R,
    size: u64,
    mime: &str,
    name: &str,
    duration_ms: Option<i64>,
    waveform: Option<&[i64]>,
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

    match client
        .upload_complete(&ticket.upload_id, duration_ms, waveform)
        .await
    {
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
    duration_ms: Option<i64>,
    waveform: Option<Vec<i64>>,
) -> Result<model::Attachment, AppError> {
    // Только файлы из нативного drag&drop: UI не может подсунуть любой путь.
    let canonical = std::fs::canonicalize(&path)
        .map_err(|err| AppError::validation(format!("Не удалось открыть файл: {err}")))?;

    if !state.is_dropped_path(&canonical) {
        return Err(AppError::validation(
            "Файл не добавлен перетаскиванием. Перетащите его в окно чата.",
        ));
    }

    let meta = fs::metadata(&canonical)
        .map_err(|err| AppError::validation(format!("Не удалось открыть файл: {err}")))?;

    if !meta.is_file() {
        return Err(AppError::validation("Это не файл"));
    }

    let size = meta.len();
    if size == 0 {
        return Err(AppError::validation("Файл пустой"));
    }
    if size > FILE_LIMIT {
        return Err(AppError::new("payload_too_large", "Файл больше 50 МБ"));
    }

    let name = if name.trim().is_empty() {
        canonical
            .file_name()
            .map(|value| value.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file".to_string())
    } else {
        name
    };

    let file = File::open(&canonical)
        .map_err(|err| AppError::validation(format!("Не удалось открыть файл: {err}")))?;

    let client = state.client();
    let attachment = upload_stream(
        &app,
        &client,
        file,
        size,
        &mime,
        &name,
        duration_ms,
        waveform.as_deref(),
    )
    .await?;

    // Повторно тот же путь без нового drop уже не разрешён.
    state.forget_dropped_path(&canonical);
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
    duration_ms: Option<i64>,
    waveform: Option<Vec<i64>>,
) -> Result<model::Attachment, AppError> {
    use base64::Engine as _;

    let bytes = base64::engine::general_purpose::STANDARD
        .decode(base64.as_bytes())
        .map_err(|err| AppError::validation(format!("Некорректный base64: {err}")))?;

    if bytes.is_empty() {
        return Err(AppError::validation("Файл пустой"));
    }
    if bytes.len() as u64 > FILE_LIMIT {
        return Err(AppError::new("payload_too_large", "Файл больше 50 МБ"));
    }

    let size = bytes.len() as u64;
    let client = state.client();
    let attachment = upload_stream(
        &app,
        &client,
        Cursor::new(bytes),
        size,
        &mime,
        &name,
        duration_ms,
        waveform.as_deref(),
    )
    .await?;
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

/// Убирает недокачанные `.part-*` из кэша (включая превью).
pub fn cleanup_parts() {
    let root = files_dir();

    for dir in [root.clone(), root.join("thumbs")] {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };

        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.contains(".part-")
                && let Err(err) = fs::remove_file(entry.path())
            {
                log::warn!("cleanup part {}: {err}", entry.path().display());
            }
        }
    }
}

/// Расширения, которые нельзя запускать из кэша вложений.
fn dangerous_extension(path: &Path) -> bool {
    const BLOCKED: &[&str] = &[
        "exe", "lnk", "bat", "cmd", "ps1", "scr", "msi", "com", "js", "vbs", "hta", "reg",
    ];

    path.extension()
        .and_then(|value| value.to_str())
        .map(|value| value.to_ascii_lowercase())
        .is_some_and(|value| BLOCKED.contains(&value.as_str()))
}

/// PE-файл по сигнатуре: кэш хранит блобы без расширения, поэтому одной
/// проверки имени недостаточно.
fn looks_like_pe(path: &Path) -> bool {
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let mut magic = [0u8; 2];
    file.read_exact(&mut magic).is_ok() && &magic == b"MZ"
}

/// Заменяет `dest` готовым `part`. Старый файл не трогаем до успешной записи.
fn replace_file(part: &Path, dest: &Path) -> Result<(), AppError> {
    if fs::rename(part, dest).is_ok() {
        return Ok(());
    }

    if !dest.exists() {
        let _ = fs::remove_file(part);
        return Err(AppError::internal("Не удалось сохранить файл"));
    }

    // Windows не переименовывает поверх существующего: откладываем старый.
    let backup = part.with_extension("old");
    let _ = fs::remove_file(&backup);
    fs::rename(dest, &backup)
        .map_err(|err| AppError::internal(format!("Не удалось заменить файл: {err}")))?;

    match fs::rename(part, dest) {
        Ok(()) => {
            let _ = fs::remove_file(&backup);
            Ok(())
        }
        Err(err) => {
            let _ = fs::rename(&backup, dest);
            let _ = fs::remove_file(part);
            Err(AppError::internal(format!(
                "Не удалось сохранить файл: {err}"
            )))
        }
    }
}

/// Mark-of-the-Web для скачанного файла (Windows ADS).
fn mark_of_the_web(path: &Path) -> Result<(), AppError> {
    #[cfg(target_os = "windows")]
    {
        let mut ads = path.as_os_str().to_os_string();
        ads.push(":Zone.Identifier");
        fs::write(PathBuf::from(ads), "[ZoneTransfer]\r\nZoneId=3\r\n")
            .map_err(|err| AppError::internal(format!("Не удалось пометить файл: {err}")))?;
    }

    #[cfg(not(target_os = "windows"))]
    let _ = path;

    Ok(())
}

async fn response_error(status: StatusCode, response: reqwest::Response) -> AppError {
    let body = response.text().await.unwrap_or_default();

    if let Ok(envelope) = serde_json::from_str::<ErrorEnvelope>(&body) {
        return AppError::api(
            envelope.error.code,
            envelope.error.message,
            envelope.error.request_id,
        )
        .with_status(status.as_u16());
    }

    if status == StatusCode::GONE {
        return AppError::new("blob_expired", "Файл больше не хранится на сервере")
            .with_status(status.as_u16());
    }
    if status == StatusCode::NOT_FOUND {
        return AppError::new("not_found", "Файл не найден").with_status(status.as_u16());
    }

    AppError::new("internal", format!("HTTP {}", status.as_u16())).with_status(status.as_u16())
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
    mark_web: bool,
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

    // Размер проверяем до чтения тела: огромный ответ не начинаем качать.
    let total = response.content_length().unwrap_or(0);
    if total > FILE_LIMIT {
        return Err(AppError::new("payload_too_large", "Файл больше 50 МБ"));
    }

    let part = part_path(dest);
    let mut file = File::create(&part)
        .map_err(|err| AppError::internal(format!("Не удалось создать файл: {err}")))?;

    let mut response = response;
    let mut received = 0u64;
    let mut hasher = Sha256::new();
    // У превью (`thumbs`) sha относится к оригиналу, поэтому не сверяем.
    let verify_sha = endpoint == "blobs";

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

        if received + chunk.len() as u64 > FILE_LIMIT {
            drop(file);
            let _ = fs::remove_file(&part);
            return Err(AppError::new("payload_too_large", "Файл больше 50 МБ"));
        }

        if let Err(err) = file.write_all(&chunk) {
            drop(file);
            let _ = fs::remove_file(&part);
            return Err(AppError::internal(format!(
                "Не удалось записать файл: {err}"
            )));
        }

        hasher.update(&chunk);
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

    if verify_sha {
        let digest = hasher.finalize();
        let actual = digest
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();

        if !actual.eq_ignore_ascii_case(sha) {
            let _ = fs::remove_file(&part);
            return Err(AppError::internal(
                "Скачанный файл повреждён: sha256 не совпал",
            ));
        }
    }

    replace_file(&part, dest)?;

    if mark_web {
        mark_of_the_web(dest)?;
    }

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

async fn ensure_cached(app: &AppHandle, state: &AppState, sha: &str) -> Result<PathBuf, AppError> {
    let root = files_dir();
    if let Some(path) = cache_hit(&root, sha) {
        return Ok(path);
    }

    let dest = cache_file(&root, sha)?;
    let client = state.client();
    download_to(app, &client, "blobs", sha, &dest, true, false).await?;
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
    download_to(&app, &client, "thumbs", &sha, &dest, false, false).await?;
    Ok(dest.to_string_lossy().into_owned())
}

fn open_path(path: &Path) -> Result<(), AppError> {
    #[cfg(target_os = "android")]
    {
        let mime = mime_for(path);
        crate::android_files::open_file(path.to_string_lossy().as_ref(), &mime)?;
        return Ok(());
    }

    #[cfg(not(target_os = "android"))]
    {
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
}

/// `attachment_open`: открывает системной программой, при необходимости качает.
#[tauri::command]
pub async fn attachment_open(
    app: AppHandle,
    state: State<'_, AppState>,
    sha: String,
) -> Result<(), AppError> {
    let path = ensure_cached(&app, state.inner(), &sha).await?;

    if dangerous_extension(&path) || looks_like_pe(&path) {
        return Err(AppError::validation(
            "Исполняемые файлы нельзя открыть из чата",
        ));
    }

    open_path(&path)
}

/// `attachment_save_dialog`: системный диалог «Сохранить как», затем копирование.
#[tauri::command]
pub async fn attachment_save_dialog(
    app: AppHandle,
    state: State<'_, AppState>,
    sha: String,
    name: String,
) -> Result<Option<String>, AppError> {
    #[cfg(target_os = "android")]
    {
        let path = ensure_cached(&app, state.inner(), &sha).await?;
        let mime = mime_for(Path::new(&name));
        return crate::android_files::save_downloads(path.to_string_lossy().as_ref(), &name, &mime);
    }

    #[cfg(not(target_os = "android"))]
    {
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
}

#[cfg(not(target_os = "android"))]
async fn save_to(
    app: &AppHandle,
    state: &AppState,
    sha: &str,
    dest: PathBuf,
) -> Result<(), AppError> {
    if let Some(parent) = dest.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|err| AppError::internal(format!("Не удалось создать каталог: {err}")))?;
    }

    if let Some(cached) = cache_hit(&files_dir(), sha) {
        let part = part_path(&dest);
        if let Err(err) = fs::copy(&cached, &part) {
            let _ = fs::remove_file(&part);
            return Err(AppError::internal(format!(
                "Не удалось сохранить файл: {err}"
            )));
        }

        if let Err(err) = replace_file(&part, &dest) {
            let _ = fs::remove_file(&part);
            return Err(err);
        }

        mark_of_the_web(&dest)?;
        return Ok(());
    }

    let client = state.client();
    download_to(app, &client, "blobs", sha, &dest, true, true).await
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
