//! Обновления Android через GitHub Releases.
//!
//! Стабильный канал читает `releases/latest/download/android.json`, бета —
//! список релизов через GitHub API и берёт prerelease с максимальным
//! `versionCode`. Автоустановки нет: приложение только скачивает APK и
//! запускает системный установщик по команде пользователя.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter};

use crate::auth::AppError;

const STABLE_MANIFEST: &str =
    "https://github.com/Amarokmane/mane-messenger/releases/latest/download/android.json";
const RELEASES_API: &str =
    "https://api.github.com/repos/Amarokmane/mane-messenger/releases?per_page=20";
const MAX_APK_BYTES: u64 = 300 * 1024 * 1024;

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AndroidUpdate {
    pub version: String,
    pub version_code: u64,
    pub url: String,
    pub sha256: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub notes: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Release {
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Debug, Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}

fn client() -> Result<reqwest::Client, AppError> {
    reqwest::Client::builder()
        .user_agent("ManeMessenger-Android")
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|err| AppError::network(format!("HTTP-клиент: {err}")))
}

fn version_code(version: &str) -> u64 {
    let mut parts = version
        .trim()
        .trim_start_matches('v')
        .split('-')
        .next()
        .unwrap_or_default()
        .split('.')
        .map(|part| part.parse::<u64>().unwrap_or(0));

    let major = parts.next().unwrap_or(0);
    let minor = parts.next().unwrap_or(0);
    let patch = parts.next().unwrap_or(0);
    major
        .saturating_mul(1_000_000)
        .saturating_add(minor.saturating_mul(1_000))
        .saturating_add(patch)
}

fn valid_apk_url(url: &str) -> bool {
    url.starts_with("https://github.com/Amarokmane/mane-messenger/releases/")
        || url.starts_with("https://objects.githubusercontent.com/")
}

fn valid_sha(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn validate(update: &AndroidUpdate) -> Result<(), AppError> {
    if update.version.trim().is_empty() {
        return Err(AppError::internal("В манифесте нет версии"));
    }
    if !valid_apk_url(&update.url) {
        return Err(AppError::internal("Недопустимый адрес APK"));
    }
    if !valid_sha(&update.sha256) {
        return Err(AppError::internal("Некорректный sha256 APK"));
    }
    if update.size > MAX_APK_BYTES {
        return Err(AppError::internal("APK слишком большой"));
    }
    Ok(())
}

async fn fetch_manifest(
    client: &reqwest::Client,
    url: &str,
) -> Result<Option<AndroidUpdate>, AppError> {
    let response = client
        .get(url)
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|err| AppError::network(format!("Манифест обновления: {err}")))?;

    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !response.status().is_success() {
        return Err(AppError::network(format!(
            "Манифест обновления: HTTP {}",
            response.status().as_u16()
        )));
    }

    response
        .json::<AndroidUpdate>()
        .await
        .map(Some)
        .map_err(|err| AppError::internal(format!("Некорректный android.json: {err}")))
}

async fn beta_manifest(client: &reqwest::Client) -> Result<Option<AndroidUpdate>, AppError> {
    let releases = client
        .get(RELEASES_API)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|err| AppError::network(format!("GitHub releases: {err}")))?;

    if !releases.status().is_success() {
        return Err(AppError::network(format!(
            "GitHub releases: HTTP {}",
            releases.status().as_u16()
        )));
    }

    let releases = releases
        .json::<Vec<Release>>()
        .await
        .map_err(|err| AppError::internal(format!("Ответ GitHub releases: {err}")))?;

    let mut best: Option<AndroidUpdate> = None;
    for release in releases.into_iter().filter(|release| release.prerelease) {
        let Some(asset) = release
            .assets
            .iter()
            .find(|asset| asset.name == "android.json")
        else {
            continue;
        };

        let Some(candidate) = fetch_manifest(client, &asset.browser_download_url).await? else {
            continue;
        };

        if best
            .as_ref()
            .is_none_or(|current| candidate.version_code > current.version_code)
        {
            best = Some(candidate);
        }
    }

    Ok(best)
}

#[tauri::command]
pub async fn android_update_check(
    current_version: String,
    channel: Option<String>,
) -> Result<Option<AndroidUpdate>, AppError> {
    let client = client()?;
    let beta = channel.as_deref() == Some("beta");

    let manifest = if beta {
        match beta_manifest(&client).await? {
            Some(update) => Some(update),
            None => fetch_manifest(&client, STABLE_MANIFEST).await?,
        }
    } else {
        fetch_manifest(&client, STABLE_MANIFEST).await?
    };

    let Some(update) = manifest else {
        return Ok(None);
    };
    validate(&update)?;

    if update.version_code <= version_code(&current_version) {
        return Ok(None);
    }

    Ok(Some(update))
}

#[tauri::command]
pub async fn android_update_download(
    app: AppHandle,
    update: AndroidUpdate,
) -> Result<String, AppError> {
    use tokio::io::AsyncWriteExt;

    validate(&update)?;

    let dir = crate::paths::cache_dir().join("updates");
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|err| AppError::storage(format!("Каталог обновлений: {err}")))?;
    let dest = dir.join("ManeMessenger_update.apk");
    let part = dir.join("ManeMessenger_update.apk.part");

    let client = reqwest::Client::builder()
        .user_agent("ManeMessenger-Android")
        .timeout(std::time::Duration::from_secs(600))
        .build()
        .map_err(|err| AppError::network(format!("HTTP-клиент: {err}")))?;

    let mut response = client
        .get(&update.url)
        .send()
        .await
        .map_err(|err| AppError::network(format!("Скачивание APK: {err}")))?;

    if !response.status().is_success() {
        return Err(AppError::network(format!(
            "Скачивание APK: HTTP {}",
            response.status().as_u16()
        )));
    }

    let total = response.content_length().unwrap_or(update.size);
    let mut file = tokio::fs::File::create(&part)
        .await
        .map_err(|err| AppError::storage(format!("Не удалось создать APK: {err}")))?;
    let mut hasher = Sha256::new();
    let mut received = 0u64;

    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|err| AppError::network(format!("Чтение APK: {err}")))?
    {
        file.write_all(&chunk)
            .await
            .map_err(|err| AppError::storage(format!("Запись APK: {err}")))?;
        hasher.update(&chunk);
        received = received.saturating_add(chunk.len() as u64);
        if received > MAX_APK_BYTES {
            let _ = tokio::fs::remove_file(&part).await;
            return Err(AppError::internal("APK слишком большой"));
        }
        let _ = app.emit(
            "android-update:progress",
            serde_json::json!({ "received": received, "total": total.max(received) }),
        );
    }

    file.flush()
        .await
        .map_err(|err| AppError::storage(format!("Запись APK: {err}")))?;
    drop(file);

    if update.size > 0 && received != update.size {
        let _ = tokio::fs::remove_file(&part).await;
        return Err(AppError::internal(format!(
            "Размер APK не совпал: {received} вместо {}",
            update.size
        )));
    }

    let digest = hasher.finalize();
    let mut actual = String::with_capacity(64);
    for byte in digest {
        actual.push_str(&format!("{byte:02x}"));
    }
    if actual != update.sha256.to_ascii_lowercase() {
        let _ = tokio::fs::remove_file(&part).await;
        return Err(AppError::internal("sha256 APK не совпал"));
    }

    tokio::fs::rename(&part, &dest)
        .await
        .map_err(|err| AppError::storage(format!("Не удалось сохранить APK: {err}")))?;

    Ok(dest.to_string_lossy().into_owned())
}

#[tauri::command]
pub fn android_update_install(path: String) -> Result<(), AppError> {
    #[cfg(target_os = "android")]
    {
        crate::android_ui::install_apk(&path)
    }

    #[cfg(not(target_os = "android"))]
    {
        let _ = path;
        Ok(())
    }
}
