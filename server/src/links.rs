//! Серверное превью ссылок (OpenGraph) с защитой от SSRF.
//!
//! Контракт: Docs/CONTRACT.md §5 «Превью ссылок». Клиент не ходит в интернет
//! за метаданными — только этот эндпоинт. Хост резолвится и проверяется до
//! запроса; редиректы не следуются автоматически, каждый шаг проверяется.

use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::Mutex,
    time::{Duration, Instant},
};

use axum::{
    extract::{Query, State},
    http::{
        header::{CONTENT_TYPE, LOCATION},
        StatusCode,
    },
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use reqwest::Url;
use serde::{Deserialize, Serialize};

use crate::{auth::AuthUser, error::AppError, http::AppState};

/// Кэш превью: 1 час.
const CACHE_TTL: Duration = Duration::from_secs(60 * 60);
/// Предохранитель от неограниченного роста кэша.
const CACHE_MAX_ENTRIES: usize = 256;
/// Таймаут одного запроса (включая чтение тела).
const FETCH_TIMEOUT: Duration = Duration::from_secs(5);
/// Предел тела ответа.
const MAX_BODY_BYTES: usize = 512 * 1024;
/// Сколько редиректов разрешено пройти вручную.
const MAX_REDIRECTS: usize = 2;
/// Разумный предел входного URL.
const MAX_URL_CHARS: usize = 2048;
/// Пределы извлекаемых полей.
const MAX_TITLE_CHARS: usize = 300;
const MAX_DESCRIPTION_CHARS: usize = 600;
const MAX_SITE_CHARS: usize = 100;
const MAX_IMAGE_CHARS: usize = 2048;
/// User-Agent исходящих запросов.
const USER_AGENT: &str = "mm-server/link-preview";

/// Превью ссылки (Docs/CONTRACT.md §5).
#[derive(Debug, Clone, Serialize)]
pub(crate) struct LinkPreview {
    url: String,
    site_name: String,
    title: String,
    description: String,
    image_url: Option<String>,
}

#[derive(Debug, Serialize)]
struct PreviewResponse {
    preview: LinkPreview,
}

#[derive(Debug, Deserialize)]
struct PreviewParams {
    url: Option<String>,
}

struct CacheEntry {
    expires: Instant,
    preview: LinkPreview,
}

/// Кэш успешных превью в памяти по исходному URL.
#[derive(Default)]
pub(crate) struct PreviewCache {
    entries: Mutex<HashMap<String, CacheEntry>>,
}

impl PreviewCache {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    fn get(&self, key: &str) -> Option<LinkPreview> {
        let now = Instant::now();
        let mut entries = self.entries.lock().unwrap_or_else(|err| err.into_inner());
        match entries.get(key) {
            Some(entry) if entry.expires > now => Some(entry.preview.clone()),
            Some(_) => {
                entries.remove(key);
                None
            }
            None => None,
        }
    }

    fn put(&self, key: String, preview: LinkPreview) {
        let now = Instant::now();
        let mut entries = self.entries.lock().unwrap_or_else(|err| err.into_inner());
        if entries.len() >= CACHE_MAX_ENTRIES {
            entries.retain(|_, entry| entry.expires > now);
            if entries.len() >= CACHE_MAX_ENTRIES {
                entries.clear();
            }
        }
        entries.insert(
            key,
            CacheEntry {
                expires: now + CACHE_TTL,
                preview,
            },
        );
    }
}

/// Маршруты превью ссылок.
pub fn routes() -> Router<AppState> {
    Router::new().route("/api/v1/links/preview", get(preview))
}

/// `GET /api/v1/links/preview?url=<http(s)>`.
async fn preview(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(params): Query<PreviewParams>,
) -> Result<Response, AppError> {
    let rid = &auth.request_id;
    let raw = params
        .url
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| AppError::validation_failed(rid.clone()))?;
    if raw.len() > MAX_URL_CHARS {
        return Err(AppError::validation_failed(rid.clone()));
    }

    let url = Url::parse(raw).map_err(|_| AppError::validation_failed(rid.clone()))?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(AppError::validation_failed(rid.clone()));
    }

    if let Some(preview) = state.link_cache.get(raw) {
        return Ok(Json(PreviewResponse { preview }).into_response());
    }

    let (final_url, html) = match fetch_html(url).await {
        Ok(found) => found,
        Err(TargetError::Blocked) => {
            return Err(AppError::validation_failed(rid.clone()));
        }
        Err(TargetError::Unavailable) => return Ok(StatusCode::NO_CONTENT.into_response()),
    };

    let Some(preview) = parse_preview(&html, &final_url) else {
        return Ok(StatusCode::NO_CONTENT.into_response());
    };

    state.link_cache.put(raw.to_string(), preview.clone());
    Ok(Json(PreviewResponse { preview }).into_response())
}

/// Почему не удалось получить страницу.
pub(crate) enum TargetError {
    /// Адрес запрещён политикой SSRF.
    Blocked,
    /// Сеть, статус, тип содержимого и т.п.
    Unavailable,
}

/// Загружает HTML, вручную проходя до [`MAX_REDIRECTS`] редиректов.
async fn fetch_html(start: Url) -> Result<(Url, String), TargetError> {
    let mut current = start;
    let mut redirects = 0;

    loop {
        if !matches!(current.scheme(), "http" | "https")
            || !current.username().is_empty()
            || current.password().is_some()
        {
            return Err(TargetError::Unavailable);
        }

        let host = current
            .host_str()
            .ok_or(TargetError::Unavailable)?
            .to_string();
        let port = current
            .port_or_known_default()
            .ok_or(TargetError::Unavailable)?;
        let addrs = resolve_target(&host, port).await?;

        let client = build_client(&host, addrs[0]).ok_or(TargetError::Unavailable)?;
        let response = client
            .get(current.clone())
            .timeout(FETCH_TIMEOUT)
            .send()
            .await
            .map_err(|err| {
                tracing::warn!(error = %err.without_url(), "link preview request failed");
                TargetError::Unavailable
            })?;

        let status = response.status();
        if status.is_redirection() {
            if redirects >= MAX_REDIRECTS {
                return Err(TargetError::Unavailable);
            }
            let location = response
                .headers()
                .get(LOCATION)
                .and_then(|value| value.to_str().ok())
                .ok_or(TargetError::Unavailable)?;
            current = current
                .join(location)
                .map_err(|_| TargetError::Unavailable)?;
            redirects += 1;
            continue;
        }

        if !status.is_success() {
            return Err(TargetError::Unavailable);
        }

        if !is_html(&response) {
            return Err(TargetError::Unavailable);
        }

        let html = read_body(response).await?;
        return Ok((current, html));
    }
}

/// Клиент на один шаг: без прокси и авторедиректов, DNS прибит к проверенному IP.
fn build_client(host: &str, addr: SocketAddr) -> Option<reqwest::Client> {
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    let mut builder = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .connect_timeout(FETCH_TIMEOUT)
        .timeout(FETCH_TIMEOUT)
        .user_agent(USER_AGENT);
    if bare.parse::<IpAddr>().is_err() {
        builder = builder.resolve(bare, addr);
    }
    builder.build().ok()
}

fn is_html(response: &reqwest::Response) -> bool {
    response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value
                .split(';')
                .next()
                .unwrap_or("")
                .trim()
                .eq_ignore_ascii_case("text/html")
        })
}

/// Читает тело не больше [`MAX_BODY_BYTES`], лишнее отбрасывает.
async fn read_body(mut response: reqwest::Response) -> Result<String, TargetError> {
    let mut buf = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| TargetError::Unavailable)?
    {
        let remaining = MAX_BODY_BYTES.saturating_sub(buf.len());
        if chunk.len() >= remaining {
            buf.extend_from_slice(&chunk[..remaining]);
            break;
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

/// Проверяет URL и резолвит хост; запрещает loopback, приватные и прочие
/// служебные адреса (SSRF).
pub(crate) async fn resolve_target(host: &str, port: u16) -> Result<Vec<SocketAddr>, TargetError> {
    let bare = host.trim_start_matches('[').trim_end_matches(']');

    if is_localhost_name(bare) {
        return Err(TargetError::Blocked);
    }

    if let Ok(ip) = bare.parse::<IpAddr>() {
        if is_blocked_ip(&ip) {
            return Err(TargetError::Blocked);
        }
        return Ok(vec![SocketAddr::new(ip, port)]);
    }

    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((bare, port))
        .await
        .map_err(|_| TargetError::Unavailable)?
        .collect();
    if addrs.is_empty() {
        return Err(TargetError::Unavailable);
    }
    if addrs.iter().any(|addr| is_blocked_ip(&addr.ip())) {
        return Err(TargetError::Blocked);
    }
    Ok(addrs)
}

pub(crate) fn is_localhost_name(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    host == "localhost" || host.ends_with(".localhost")
}

/// Запрещённые адреса: loopback, приватные, link-local, multicast, broadcast.
pub(crate) fn is_blocked_ip(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_blocked_v4(v4),
        IpAddr::V6(v6) => is_blocked_v6(v6),
    }
}

fn is_blocked_v4(ip: &Ipv4Addr) -> bool {
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_unspecified()
        // 0.0.0.0/8 — «эта сеть», не маршрутизируется.
        || ip.octets()[0] == 0
        // 100.64.0.0/10 — CGNAT.
        || (ip.octets()[0] == 100 && (64..=127).contains(&ip.octets()[1]))
        // 192.0.2.0/24, 198.51.100.0/24, 203.0.113.0/24 — документация.
        || (ip.octets()[0] == 192 && ip.octets()[1] == 0 && ip.octets()[2] == 2)
        || (ip.octets()[0] == 198 && ip.octets()[1] == 51 && ip.octets()[2] == 100)
        || (ip.octets()[0] == 203 && ip.octets()[1] == 0 && ip.octets()[2] == 113)
        // 198.18.0.0/15 — бенчмарки.
        || (ip.octets()[0] == 198 && (ip.octets()[1] == 18 || ip.octets()[1] == 19))
        // 240.0.0.0/4 — зарезервировано.
        || ip.octets()[0] >= 240
}

fn is_blocked_v6(ip: &Ipv6Addr) -> bool {
    if ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() {
        return true;
    }
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_blocked_v4(&v4);
    }
    let segments = ip.segments();
    // fc00::/7 — unique local, fe80::/10 — link local.
    (segments[0] & 0xfe00) == 0xfc00
        || (segments[0] & 0xffc0) == 0xfe80
        // 2001:db8::/32 — документация.
        || (segments[0] == 0x2001 && segments[1] == 0x0db8)
}

/// Извлекает OpenGraph/Twitter/`<title>` из HTML.
fn parse_preview(html: &str, base: &Url) -> Option<LinkPreview> {
    let meta = meta_values(html);

    let title = pick(&meta, &["og:title", "twitter:title"]).or_else(|| html_title(html));
    let description = pick(&meta, &["og:description", "twitter:description"]);
    let site_name = pick(&meta, &["og:site_name", "twitter:site"]);
    let image = pick(
        &meta,
        &[
            "og:image",
            "og:image:url",
            "twitter:image",
            "twitter:image:src",
        ],
    )
    .and_then(|value| absolute_http_url(base, &value));

    if title.is_none() && description.is_none() && site_name.is_none() && image.is_none() {
        return None;
    }

    Some(LinkPreview {
        url: base.to_string(),
        site_name: limit_text(site_name, MAX_SITE_CHARS),
        title: limit_text(title, MAX_TITLE_CHARS),
        description: limit_text(description, MAX_DESCRIPTION_CHARS),
        image_url: image.map(|value| value.chars().take(MAX_IMAGE_CHARS).collect()),
    })
}

/// Все пары `property|name` → `content` из `<meta>`, первое значение выигрывает.
fn meta_values(html: &str) -> HashMap<String, String> {
    let lower = html.to_ascii_lowercase();
    let mut values = HashMap::new();
    let mut from = 0;

    while let Some(offset) = lower[from..].find("<meta") {
        let start = from + offset;
        let after = start + "<meta".len();
        let boundary = lower[after..]
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_whitespace() || ch == '/' || ch == '>');
        if !boundary {
            from = after;
            continue;
        }
        let Some(offset_end) = lower[after..].find('>') else {
            break;
        };
        let end = after + offset_end;
        let tag = &html[start..end];

        let mut key = None;
        let mut content = None;
        for (name, value) in parse_attributes(tag) {
            match name.as_str() {
                "property" | "name" => key = Some(value.trim().to_ascii_lowercase()),
                "content" => content = Some(value),
                _ => {}
            }
        }
        if let (Some(key), Some(content)) = (key, content) {
            let value = collapse_whitespace(&decode_entities(content.trim()));
            if !value.is_empty() {
                values.entry(key).or_insert(value);
            }
        }
        from = end + 1;
    }

    values
}

/// Разбор атрибутов тега без внешних зависимостей.
fn parse_attributes(tag: &str) -> Vec<(String, String)> {
    let bytes = tag.as_bytes();
    let mut attrs = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        let loop_start = index;
        while index < bytes.len() && (bytes[index].is_ascii_whitespace() || bytes[index] == b'/') {
            index += 1;
        }
        if index >= bytes.len() || bytes[index] == b'>' {
            break;
        }

        let name_start = index;
        while index < bytes.len()
            && !bytes[index].is_ascii_whitespace()
            && bytes[index] != b'='
            && bytes[index] != b'>'
        {
            index += 1;
        }
        let name = tag[name_start..index].to_ascii_lowercase();

        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }

        let mut value = String::new();
        if index < bytes.len() && bytes[index] == b'=' {
            index += 1;
            while index < bytes.len() && bytes[index].is_ascii_whitespace() {
                index += 1;
            }
            if index < bytes.len() && (bytes[index] == b'"' || bytes[index] == b'\'') {
                let quote = bytes[index];
                index += 1;
                let value_start = index;
                while index < bytes.len() && bytes[index] != quote {
                    index += 1;
                }
                value = tag[value_start..index].to_string();
                if index < bytes.len() {
                    index += 1;
                }
            } else {
                let value_start = index;
                while index < bytes.len()
                    && !bytes[index].is_ascii_whitespace()
                    && bytes[index] != b'>'
                {
                    index += 1;
                }
                value = tag[value_start..index].to_string();
            }
        }

        if !name.is_empty() {
            attrs.push((name, value));
        }
        if index == loop_start {
            index += 1;
        }
    }
    attrs
}

fn pick(values: &HashMap<String, String>, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| values.get(*key).cloned())
}

fn html_title(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let start = lower.find("<title")?;
    let after = start + "<title".len();
    let boundary = lower[after..]
        .chars()
        .next()
        .is_some_and(|ch| ch.is_ascii_whitespace() || ch == '>');
    if !boundary {
        return None;
    }
    let text_start = after + lower[after..].find('>')? + 1;
    let text_end = text_start + lower[text_start..].find("</title")?;
    let value = collapse_whitespace(&decode_entities(html[text_start..text_end].trim()));
    (!value.is_empty()).then_some(value)
}

fn absolute_http_url(base: &Url, value: &str) -> Option<String> {
    let joined = base.join(value).ok()?;
    matches!(joined.scheme(), "http" | "https").then(|| joined.to_string())
}

fn limit_text(value: Option<String>, max: usize) -> String {
    value
        .map(|text| text.chars().take(max).collect())
        .unwrap_or_default()
}

fn collapse_whitespace(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Декодирует базовые HTML-энтити, включая числовые.
fn decode_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;

    while let Some(position) = rest.find('&') {
        out.push_str(&rest[..position]);
        let tail = &rest[position..];
        let decoded = tail.find(';').filter(|end| *end <= 10).and_then(|end| {
            let entity = &tail[1..end];
            let ch = match entity {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                _ => entity.strip_prefix('#').and_then(|number| {
                    let code = number
                        .strip_prefix('x')
                        .or_else(|| number.strip_prefix('X'))
                        .map_or_else(
                            || number.parse::<u32>().ok(),
                            |hex| u32::from_str_radix(hex, 16).ok(),
                        );
                    code.and_then(char::from_u32)
                }),
            };
            ch.map(|ch| (ch, end))
        });

        match decoded {
            Some((ch, end)) => {
                out.push(ch);
                rest = &tail[end + 1..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }

    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Url {
        Url::parse("https://example.com/news/post").expect("base url")
    }

    #[test]
    fn parses_open_graph_and_entities() {
        let html = r#"<html><head>
            <meta property="og:site_name" content="Example &amp; Co">
            <meta property="og:title" content="Tom &amp; Jerry &#39;show&#39;">
            <meta property="og:description" content="Line one
                line two &quot;quoted&quot;">
            <meta property="og:image" content="/img/cover.png">
            <title>Fallback</title>
        </head></html>"#;

        let preview = parse_preview(html, &base()).expect("preview");
        assert_eq!(preview.url, "https://example.com/news/post");
        assert_eq!(preview.site_name, "Example & Co");
        assert_eq!(preview.title, "Tom & Jerry 'show'");
        assert_eq!(preview.description, "Line one line two \"quoted\"");
        assert_eq!(
            preview.image_url.as_deref(),
            Some("https://example.com/img/cover.png")
        );
    }

    #[test]
    fn falls_back_to_title_and_twitter() {
        let html = r#"<html><head>
            <meta name="twitter:description" content="Tweet text">
            <meta name="twitter:image" content="https://cdn.example.com/x.jpg">
            <title> Just a title </title>
        </head></html>"#;

        let preview = parse_preview(html, &base()).expect("preview");
        assert_eq!(preview.title, "Just a title");
        assert_eq!(preview.description, "Tweet text");
        assert_eq!(
            preview.image_url.as_deref(),
            Some("https://cdn.example.com/x.jpg")
        );
    }

    #[test]
    fn empty_html_has_no_preview() {
        assert!(parse_preview("<html><body>hi</body></html>", &base()).is_none());
    }

    #[test]
    fn entity_decoder_handles_known_and_unknown() {
        assert_eq!(
            decode_entities("a &amp; b &#x41; &#66; &unknown;"),
            "a & b A B &unknown;"
        );
    }

    #[test]
    fn blocked_addresses_cover_private_ranges() {
        for raw in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.1",
            "169.254.1.1",
            "0.0.0.0",
            "0.1.2.3",
            "100.64.0.1",
            "224.0.0.1",
            "255.255.255.255",
            "::1",
            "::",
            "fc00::1",
            "fd12::1",
            "fe80::1",
            "ff02::1",
            "::ffff:127.0.0.1",
        ] {
            let ip: IpAddr = raw.parse().expect("ip");
            assert!(is_blocked_ip(&ip), "{raw} must be blocked");
        }
        for raw in ["8.8.8.8", "1.1.1.1", "2606:4700::1111"] {
            let ip: IpAddr = raw.parse().expect("ip");
            assert!(!is_blocked_ip(&ip), "{raw} must be allowed");
        }
        assert!(is_localhost_name("LOCALHOST"));
        assert!(is_localhost_name("app.localhost"));
        assert!(is_localhost_name("localhost."));
        assert!(!is_localhost_name("localhost.example.com"));
    }

    #[test]
    fn cache_serves_same_preview_on_repeat() {
        let cache = PreviewCache::new();
        let preview = LinkPreview {
            url: "https://example.com/".to_string(),
            site_name: "Example".to_string(),
            title: "Title".to_string(),
            description: "Desc".to_string(),
            image_url: None,
        };

        assert!(cache.get("https://example.com/").is_none());
        cache.put("https://example.com/".to_string(), preview);
        let first = cache.get("https://example.com/").expect("cached");
        let second = cache.get("https://example.com/").expect("cached again");
        assert_eq!(first.title, second.title);
        assert_eq!(first.title, "Title");
    }
}
