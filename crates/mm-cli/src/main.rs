use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use clap::{Parser, Subcommand, ValueEnum};
use futures_util::{SinkExt, StreamExt};
use mm_api::{AuthConfig, Client, Error, Message, MessageStatus, User, UserPublic};
use serde::{Deserialize, Serialize};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::header::{HeaderValue, COOKIE};
use tokio_tungstenite::tungstenite::Message as WsMessage;

/// Коды выхода из контракта §17 / SPEC-CLI §5.
const EXIT_OK: i32 = 0;
const EXIT_ERROR: i32 = 1;
const EXIT_UNAUTHENTICATED: i32 = 3;
const EXIT_FORBIDDEN: i32 = 4;
const EXIT_NOT_FOUND: i32 = 5;
const EXIT_RATE_LIMITED: i32 = 6;
const EXIT_NETWORK: i32 = 7;

const DEFAULT_SERVER: &str = "https://mane-messanger.duckdns.org:9443";

#[derive(Parser)]
#[command(
    name = "mm-cli",
    version,
    about = "Клиент мессенджера из командной строки"
)]
struct Cli {
    /// Адрес сервера (по умолчанию из файла сессии или MM_SERVER_URL)
    #[arg(long, global = true, env = "MM_SERVER_URL")]
    server: Option<String>,

    /// Токен сессии на один вызов
    #[arg(long, env = "MM_TOKEN")]
    token: Option<String>,

    /// Альтернативный файл сессии
    #[arg(long, global = true)]
    token_file: Option<PathBuf>,

    /// Машиночитаемый вывод
    #[arg(long, global = true)]
    json: bool,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Проверить, что сервер отвечает
    Health,
    /// Показать настройки регистрации
    Config,
    /// Создать аккаунт и сразу войти
    Register {
        /// Email (логин)
        #[arg(long)]
        email: String,
        /// Пароль, 10–128 символов
        #[arg(long)]
        password: String,
        /// Отображаемое имя, 1–64 символа
        #[arg(long)]
        name: String,
        /// Код приглашения или MM_SIGNUP_CODE
        #[arg(long)]
        code: Option<String>,
    },
    /// Войти и сохранить сессию
    Login {
        /// Email (логин)
        #[arg(long)]
        email: String,
        /// Пароль
        #[arg(long)]
        password: String,
    },
    /// Выйти и удалить сохранённую сессию
    Logout,
    /// Показать текущего пользователя
    Me,
    /// Управление паролем
    Password {
        #[command(subcommand)]
        command: PasswordCommand,
    },
    /// Диалоги
    Conv {
        #[command(subcommand)]
        command: ConvCommand,
    },
    /// Отправить сообщение
    Send {
        /// Email или @ник получателя
        #[arg(long)]
        to: String,
        /// Текст сообщения
        #[arg(long, conflicts_with = "stdin")]
        text: Option<String>,
        /// Читать сообщения из stdin, по одному на строку
        #[arg(long)]
        stdin: bool,
        /// ULID идемпотентности для повторной отправки
        #[arg(long)]
        client_id: Option<String>,
        /// Дождаться статуса delivered или read
        #[arg(long, value_enum)]
        wait: Option<WaitTarget>,
        /// Таймаут ожидания в секундах
        #[arg(long, default_value_t = 15)]
        timeout: u64,
    },
    /// История сообщений с собеседником
    History {
        /// Email или @ник собеседника
        #[arg(long = "with")]
        peer: String,
        /// Размер страницы, 1–100
        #[arg(long)]
        limit: Option<u32>,
        /// Листать в прошлое от сообщения
        #[arg(long)]
        before: Option<String>,
        /// Догнать сообщения новее указанного
        #[arg(long)]
        after: Option<String>,
    },
    /// Отметить сообщения прочитанными
    Read {
        /// ID беседы
        #[arg(long = "conv")]
        conv: String,
        /// Отметить прочитанным до этого сообщения включительно
        #[arg(long = "up-to")]
        up_to: String,
    },
    /// Поток событий через WebSocket
    Watch,
    /// Контакты: поиск по нику или коду
    Contacts {
        #[command(subcommand)]
        command: ContactsCommand,
    },
}

#[derive(Subcommand)]
enum ConvCommand {
    /// Список диалогов
    Ls,
    /// Открыть диалог (создать, если его нет)
    Open {
        /// Email или @ник собеседника
        #[arg(long)]
        peer: String,
    },
}

#[derive(Subcommand)]
enum ContactsCommand {
    /// Добавить контакт: @ник или код из 6 символов
    Add {
        /// @ник или код
        target: String,
    },
    /// Создать код контакта
    Code,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum WaitTarget {
    Delivered,
    Read,
}

struct SendArgs {
    to: String,
    text: Option<String>,
    stdin: bool,
    client_id: Option<String>,
    wait: Option<WaitTarget>,
    timeout: u64,
}

#[derive(Subcommand)]
enum PasswordCommand {
    /// Сменить пароль по одноразовому токену (без сессии)
    Reset {
        /// Email (логин)
        #[arg(long)]
        email: String,
        /// Одноразовый токен сброса
        #[arg(long)]
        token: String,
        /// Новый пароль
        #[arg(long = "new-password")]
        new_password: String,
    },
}

/// Файл сессии SPEC-CLI §3.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct SessionFile {
    server: String,
    token: String,
    #[serde(default)]
    email: Option<String>,
    saved_at: i64,
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    std::process::exit(run(cli).await);
}

async fn run(cli: Cli) -> i32 {
    let session_path = session_path(cli.token_file.as_deref());
    let saved = load_session(&session_path);

    let server = cli
        .server
        .clone()
        .or_else(|| saved.as_ref().map(|s| s.server.clone()))
        .unwrap_or_else(|| DEFAULT_SERVER.to_string());

    let token = cli
        .token
        .clone()
        .or_else(|| saved.as_ref().map(|s| s.token.clone()));

    let client = make_client(&server, token);
    let json = cli.json;

    match cli.command {
        Command::Health => match client.health().await {
            Ok(data) => {
                if json {
                    print_ok(&data)
                } else {
                    println!("сервер отвечает: {}", client.base_url());
                    EXIT_OK
                }
            }
            Err(err) => fail(json, &err),
        },
        Command::Config => match client.config().await {
            Ok(config) => {
                if json {
                    print_ok(&config)
                } else {
                    print_config(&config);
                    EXIT_OK
                }
            }
            Err(err) => fail(json, &err),
        },
        Command::Register {
            email,
            password,
            name,
            code,
        } => match client
            .register(&email, &password, &name, code.as_deref())
            .await
        {
            // Контракт §5.3: cookie при регистрации не выдаётся, поэтому
            // сразу логинимся, чтобы получить сессию.
            Ok(_) => match client.login(&email, &password).await {
                Ok(user) => persist_login(
                    &session_path,
                    &server,
                    &user,
                    &client,
                    json,
                    "зарегистрирован",
                ),
                Err(err) => fail(json, &err),
            },
            Err(err) => {
                if let Some(hint) = code_hint(&err) {
                    eprintln!("{hint}");
                }
                fail(json, &err)
            }
        },
        Command::Login { email, password } => match client.login(&email, &password).await {
            Ok(user) => persist_login(
                &session_path,
                &server,
                &user,
                &client,
                json,
                "вход выполнен",
            ),
            Err(err) => fail(json, &err),
        },
        Command::Logout => {
            let had_token = client.token().is_some();
            let result = if had_token {
                client.logout().await
            } else {
                client.clear_token();
                Ok(())
            };
            let _ = fs::remove_file(&session_path);

            match result {
                Ok(()) => {
                    if !json {
                        println!("выход выполнен");
                    }
                    if json {
                        print_void()
                    } else {
                        EXIT_OK
                    }
                }
                // Локальная сессия уже удалена: выход состоялся даже без сети.
                Err(err) => {
                    if !json {
                        eprintln!("предупреждение: сервер не ответил: {err}");
                        println!("выход выполнен");
                    }
                    if json {
                        print_void()
                    } else {
                        EXIT_OK
                    }
                }
            }
        }
        Command::Me => {
            if client.token().is_none() {
                return fail_local(json, "unauthenticated", "нет сохранённой сессии");
            }
            match client.me().await {
                Ok(user) => {
                    if json {
                        print_ok(&user)
                    } else {
                        println!(
                            "{} <{}> ({})",
                            user.display_name,
                            user.email,
                            match user.role {
                                mm_api::Role::Admin => "admin",
                                mm_api::Role::User => "user",
                            }
                        );
                        EXIT_OK
                    }
                }
                Err(err) => fail(json, &err),
            }
        }
        Command::Password { command } => match command {
            PasswordCommand::Reset {
                email,
                token,
                new_password,
            } => match client.reset_password(&email, &token, &new_password).await {
                Ok(()) => {
                    if json {
                        print_void()
                    } else {
                        println!("пароль изменён");
                        EXIT_OK
                    }
                }
                Err(err) => fail(json, &err),
            },
        },
        Command::Conv { command } => run_conv(&client, command, json).await,
        Command::Send {
            to,
            text,
            stdin,
            client_id,
            wait,
            timeout,
        } => {
            run_send(
                &client,
                SendArgs {
                    to,
                    text,
                    stdin,
                    client_id,
                    wait,
                    timeout,
                },
                json,
            )
            .await
        }
        Command::History {
            peer,
            limit,
            before,
            after,
        } => run_history(&client, &peer, limit, before, after, json).await,
        Command::Read { conv, up_to } => match client.conversation_read(&conv, &up_to).await {
            Ok(()) => {
                if json {
                    print_void()
                } else {
                    println!("прочитано до {up_to}");
                    EXIT_OK
                }
            }
            Err(err) => fail(json, &err),
        },
        Command::Watch => run_watch(&client, json).await,
        Command::Contacts { command } => run_contacts(&client, command, json).await,
    }
}

fn make_client(server: &str, token: Option<String>) -> Client {
    let client = Client::new(server);
    if let Some(token) = token {
        client.set_token(Some(token));
    }
    client
}

// ---------------------------------------------------------------------------
// Диалоги и сообщения (SPEC-CLI §6.2)
// ---------------------------------------------------------------------------

async fn run_conv(client: &Client, command: ConvCommand, json: bool) -> i32 {
    match command {
        ConvCommand::Ls => match client.conversations_list().await {
            Ok(items) => {
                if json {
                    print_ok(&serde_json::json!({ "items": items }))
                } else {
                    print_conversations(&items);
                    EXIT_OK
                }
            }
            Err(err) => fail(json, &err),
        },
        ConvCommand::Open { peer } => match client.conversation_open(&peer).await {
            Ok(conversation) => {
                if json {
                    print_ok(&conversation)
                } else {
                    println!("{}", conversation.id);
                    EXIT_OK
                }
            }
            Err(err) => fail(json, &err),
        },
    }
}

async fn run_send(client: &Client, args: SendArgs, json: bool) -> i32 {
    let SendArgs {
        to,
        text,
        stdin,
        client_id,
        wait,
        timeout,
    } = args;
    let bodies = match read_bodies(text, stdin) {
        Ok(bodies) => bodies,
        Err(message) => return fail_local(json, "invalid_arguments", message),
    };
    if bodies.is_empty() {
        return fail_local(json, "invalid_arguments", "пустой текст сообщения");
    }
    if client_id.is_some() && bodies.len() > 1 {
        return fail_local(
            json,
            "invalid_arguments",
            "--client-id допустим только для одного сообщения",
        );
    }
    if wait.is_some() && bodies.len() > 1 {
        return fail_local(
            json,
            "invalid_arguments",
            "--wait допустим только для одного сообщения",
        );
    }

    let conversation = match client.conversation_open(&to).await {
        Ok(conversation) => conversation,
        Err(err) => return fail(json, &err),
    };

    let mut last = None;
    for body in bodies {
        let cid = client_id
            .clone()
            .unwrap_or_else(|| ulid::Ulid::new().to_string());
        match client
            .message_send(&conversation.id, &cid, &body, "text", &[], None, &[])
            .await
        {
            Ok(batch) => {
                for message in &batch {
                    if !json {
                        println!(
                            "отправлено {} ({})",
                            message.id,
                            status_label(message.status)
                        );
                    }
                }
                if let Some(message) = batch.into_iter().last() {
                    last = Some(message);
                }
            }
            Err(err) => return fail(json, &err),
        }
    }

    let Some(mut message) = last else {
        return fail_local(json, "invalid_arguments", "нечего отправлять");
    };

    if let Some(target) = wait {
        match wait_for_status(
            client,
            &conversation.id,
            &message.id,
            target,
            Duration::from_secs(timeout),
        )
        .await
        {
            WaitOutcome::Reached(updated) => message = updated,
            WaitOutcome::TimedOut(current) => {
                let status = current
                    .as_ref()
                    .map(|message| status_label(message.status))
                    .unwrap_or("unknown");
                return fail_local(json, "timeout", &format!("статус: {status}"));
            }
            WaitOutcome::Error(err) => return fail(json, &err),
        }
    }

    if message.status == MessageStatus::Failed {
        if json {
            let _ = print_ok(&message);
        }
        return EXIT_ERROR;
    }
    if wait.is_some() && !json {
        println!("статус: {}", status_label(message.status));
    }

    if json {
        print_ok(&message)
    } else {
        EXIT_OK
    }
}

async fn run_history(
    client: &Client,
    peer: &str,
    limit: Option<u32>,
    before: Option<String>,
    after: Option<String>,
    json: bool,
) -> i32 {
    if before.is_some() && after.is_some() {
        return fail_local(json, "invalid_cursor", "before и after взаимоисключающи");
    }

    let conversation = match client.conversation_open(peer).await {
        Ok(conversation) => conversation,
        Err(err) => return fail(json, &err),
    };

    match client
        .messages_page(&conversation.id, before.as_deref(), after.as_deref(), limit)
        .await
    {
        Ok(page) => {
            if json {
                print_ok(&page)
            } else {
                print_messages(&page);
                EXIT_OK
            }
        }
        Err(err) => fail(json, &err),
    }
}

fn read_bodies(text: Option<String>, stdin: bool) -> Result<Vec<String>, &'static str> {
    if stdin {
        let mut raw = String::new();
        std::io::stdin()
            .read_to_string(&mut raw)
            .map_err(|_| "не удалось прочитать stdin")?;
        return Ok(raw
            .lines()
            .map(str::to_string)
            .filter(|line| !line.is_empty())
            .collect());
    }

    match text {
        Some(text) if !text.is_empty() => Ok(vec![text]),
        Some(_) => Err("пустой текст сообщения"),
        None => Err("нужен --text или --stdin"),
    }
}

enum WaitOutcome {
    Reached(Message),
    TimedOut(Option<Message>),
    Error(Error),
}

async fn wait_for_status(
    client: &Client,
    conversation_id: &str,
    message_id: &str,
    target: WaitTarget,
    timeout: Duration,
) -> WaitOutcome {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        match client
            .messages_page(conversation_id, None, None, Some(50))
            .await
        {
            Ok(page) => {
                let message = page
                    .items
                    .into_iter()
                    .find(|message| message.id == message_id);
                if let Some(message) = &message {
                    if reached(message.status, target) || message.status == MessageStatus::Failed {
                        return WaitOutcome::Reached(message.clone());
                    }
                }
                if tokio::time::Instant::now() >= deadline {
                    return WaitOutcome::TimedOut(message);
                }
            }
            Err(err) => return WaitOutcome::Error(err),
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
}

fn reached(status: MessageStatus, target: WaitTarget) -> bool {
    match target {
        WaitTarget::Delivered => matches!(status, MessageStatus::Delivered | MessageStatus::Read),
        WaitTarget::Read => status == MessageStatus::Read,
    }
}

fn status_label(status: MessageStatus) -> &'static str {
    match status {
        MessageStatus::Sent => "sent",
        MessageStatus::Delivered => "delivered",
        MessageStatus::Read => "read",
        MessageStatus::Failed => "failed",
    }
}

fn print_conversations(items: &[mm_api::Conversation]) {
    if items.is_empty() {
        println!("диалогов нет");
        return;
    }
    for conversation in items {
        let preview = conversation
            .last_message
            .as_ref()
            .map(|message| message.body.as_deref().unwrap_or("(удалено)"))
            .unwrap_or("");
        println!(
            "{}  {}  непрочитанных: {}  {}",
            conversation.id,
            peer_label(&conversation.peer),
            conversation.unread,
            preview
        );
    }
}

fn print_messages(page: &mm_api::MessagesPage) {
    if page.items.is_empty() {
        println!("сообщений нет");
        return;
    }
    for message in &page.items {
        println!(
            "{}  {}  {}  {}",
            fmt_time(message.sent_at),
            message.id,
            status_label(message.status),
            message.body.as_deref().unwrap_or("(удалено)")
        );
    }
    if page.has_more {
        println!("… есть ещё");
    }
}

fn peer_label(user: &UserPublic) -> String {
    match user.username.as_deref() {
        Some(username) => format!("@{} ({})", username, user.display_name),
        None => user.display_name.clone(),
    }
}

fn fmt_time(ms: i64) -> String {
    use time::format_description::well_known::Rfc3339;
    time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000)
        .ok()
        .and_then(|instant| instant.format(&Rfc3339).ok())
        .unwrap_or_else(|| ms.to_string())
}

// ---------------------------------------------------------------------------
// Контакты (SPEC-CLI §6.2, ADR-036)
// ---------------------------------------------------------------------------

async fn run_contacts(client: &Client, command: ContactsCommand, json: bool) -> i32 {
    match command {
        ContactsCommand::Code => match client.contact_code_create().await {
            Ok(code) => {
                if json {
                    print_ok(&code)
                } else {
                    println!("{}", code.code);
                    EXIT_OK
                }
            }
            Err(err) => fail(json, &err),
        },
        ContactsCommand::Add { target } => {
            let user = match resolve_target(client, &target).await {
                Ok(user) => user,
                Err(err) => return fail(json, &err),
            };

            let peer = match user.username.as_deref() {
                Some(username) => format!("@{username}"),
                None => user.id.clone(),
            };

            match client.conversation_open(&peer).await {
                Ok(conversation) => {
                    if json {
                        print_ok(&serde_json::json!({
                            "user": user,
                            "conversation": conversation,
                        }))
                    } else {
                        println!(
                            "контакт: {} — диалог {}",
                            peer_label(&user),
                            conversation.id
                        );
                        EXIT_OK
                    }
                }
                Err(err) => fail(json, &err),
            }
        }
    }
}

async fn resolve_target(client: &Client, target: &str) -> Result<UserPublic, Error> {
    if let Some(username) = target.strip_prefix('@') {
        let users = client.users_search(target).await?;
        pick_user(users, username)
            .ok_or_else(|| Error::NotFound(format!("пользователь @{username} не найден")))
    } else {
        client.contact_code_resolve(target).await
    }
}

fn pick_user(users: Vec<UserPublic>, username: &str) -> Option<UserPublic> {
    if let Some(exact) = users.iter().find(|user| {
        user.username
            .as_deref()
            .is_some_and(|name| name.eq_ignore_ascii_case(username))
    }) {
        return Some(exact.clone());
    }
    if users.len() == 1 {
        users.into_iter().next()
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// WebSocket (SPEC-PROTOCOL §5.16, §9)
// ---------------------------------------------------------------------------

async fn run_watch(client: &Client, json: bool) -> i32 {
    let Some(token) = client.token() else {
        return fail_local(json, "unauthenticated", "нужен токен сессии");
    };
    let url = match ws_url(client.base_url()) {
        Ok(url) => url,
        Err(message) => return fail_local(json, "invalid_arguments", message),
    };

    let mut request = match url.into_client_request() {
        Ok(request) => request,
        Err(err) => return fail_local(json, "invalid_arguments", &err.to_string()),
    };
    let cookie = match HeaderValue::from_str(&format!("mm_session={token}")) {
        Ok(cookie) => cookie,
        Err(_) => return fail_local(json, "unauthenticated", "некорректный токен сессии"),
    };
    request.headers_mut().insert(COOKIE, cookie);

    let mut backoff = Duration::from_secs(1);
    loop {
        match tokio_tungstenite::connect_async(request.clone()).await {
            Ok((mut socket, _)) => {
                backoff = Duration::from_secs(1);

                // Догон: подтверждаем доставку того, что пришло, пока нас не было.
                let mut my_id: Option<String> = None;
                let mut pending: Vec<String> = Vec::new();
                if let Ok(me) = client.me().await {
                    if let Ok(conversations) = client.conversations_list().await {
                        for conversation in conversations {
                            if let Ok(page) = client
                                .messages_page(&conversation.id, None, None, Some(100))
                                .await
                            {
                                for message in page.items {
                                    if message.sender_id != me.id && message.delivered_at.is_none()
                                    {
                                        pending.push(message.id);
                                    }
                                }
                            }
                        }
                    }
                    my_id = Some(me.id);
                }
                if !pending.is_empty() {
                    let frame = serde_json::json!({"t": "delivered", "ids": pending});
                    let _ = socket.send(WsMessage::Text(frame.to_string().into())).await;
                }

                let _ = socket
                    .send(WsMessage::Text(
                        r#"{"t":"hello","last_seen_id":null}"#.into(),
                    ))
                    .await;

                let mut ping = tokio::time::interval(Duration::from_secs(25));
                ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

                loop {
                    tokio::select! {
                        _ = tokio::signal::ctrl_c() => {
                            let _ = socket.close(None).await;
                            return EXIT_OK;
                        }
                        _ = ping.tick() => {
                            if socket
                                .send(WsMessage::Text(r#"{"t":"ping"}"#.into()))
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                        frame = socket.next() => match frame {
                            Some(Ok(WsMessage::Text(text))) => {
                                let text = text.as_str();
                                if is_ping(text) {
                                    let _ = socket
                                        .send(WsMessage::Text(r#"{"t":"pong"}"#.into()))
                                        .await;
                                    continue;
                                }
                                print_frame(text, json);
                                if let Some(frame) = delivered_frame(text, my_id.as_deref()) {
                                    let _ = socket.send(WsMessage::Text(frame.into())).await;
                                }
                            }
                            Some(Ok(WsMessage::Ping(payload))) => {
                                let _ = socket.send(WsMessage::Pong(payload)).await;
                            }
                            Some(Ok(WsMessage::Close(_))) | None => break,
                            Some(Ok(_)) => {}
                            Some(Err(err)) => {
                                if !json {
                                    eprintln!("соединение разорвано: {err}");
                                }
                                break;
                            }
                        }
                    }
                }
            }
            Err(err) => {
                if !json {
                    eprintln!("не удалось подключиться: {err}");
                }
            }
        }

        tokio::select! {
            _ = tokio::signal::ctrl_c() => return EXIT_OK,
            _ = tokio::time::sleep(backoff) => {}
        }
        backoff = (backoff * 2).min(Duration::from_secs(30));
    }
}

fn ws_url(base: &str) -> Result<String, &'static str> {
    let base = base.trim_end_matches('/');
    let rest = if let Some(rest) = base.strip_prefix("http://") {
        format!("ws://{rest}")
    } else if let Some(rest) = base.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if base.starts_with("ws://") || base.starts_with("wss://") {
        base.to_string()
    } else {
        return Err("адрес сервера должен начинаться с http:// или https://");
    };
    Ok(format!("{rest}/api/v1/stream"))
}

fn is_ping(text: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .is_some_and(|frame| frame.get("t").and_then(serde_json::Value::as_str) == Some("ping"))
}

/// Подтверждение доставки для чужого `message.new`; собственное эхо пропускаем.
fn delivered_frame(text: &str, my_id: Option<&str>) -> Option<String> {
    let frame: serde_json::Value = serde_json::from_str(text).ok()?;
    if frame.get("t")?.as_str()? != "message.new" {
        return None;
    }
    let message = frame.get("message")?;
    let sender = message.get("sender_id")?.as_str()?;
    if Some(sender) == my_id {
        return None;
    }
    let id = message.get("id")?.as_str()?;
    Some(serde_json::json!({ "t": "delivered", "ids": [id] }).to_string())
}

fn print_frame(text: &str, json: bool) {
    if json {
        println!("{text}");
        return;
    }
    match serde_json::from_str::<serde_json::Value>(text) {
        Ok(frame) => {
            let kind = frame
                .get("t")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("?");
            if kind == "pong" {
                return;
            }
            println!("{kind}  {text}");
        }
        Err(_) => println!("{text}"),
    }
}

fn persist_login(
    path: &Path,
    server: &str,
    user: &User,
    client: &Client,
    json: bool,
    human_prefix: &str,
) -> i32 {
    let Some(token) = client.token() else {
        return fail_local(json, "missing_token", "сервер не выдал сессионную cookie");
    };

    let session = SessionFile {
        server: server.to_string(),
        token,
        email: Some(user.email.clone()),
        saved_at: now_ms(),
    };

    if let Err(err) = save_session(path, &session) {
        if json {
            println!(
                "{}",
                error_json(
                    "local.storage",
                    &format!("не удалось сохранить сессию: {err}"),
                    None
                )
            );
        } else {
            eprintln!("ошибка: не удалось сохранить сессию: {err}");
        }
        return EXIT_ERROR;
    }

    if json {
        print_ok(user)
    } else {
        println!("{human_prefix}: {} <{}>", user.display_name, user.email);
        EXIT_OK
    }
}

fn print_config(config: &AuthConfig) {
    println!("регистрация: {}", config.registration);
    println!(
        "код регистрации: {}",
        if config.signup_code_required {
            "требуется"
        } else {
            "не требуется"
        }
    );
    println!(
        "первый аккаунт: {}",
        if config.bootstrap_required {
            "нужен bootstrap-инвайт"
        } else {
            "уже создан"
        }
    );
}

// ---------------------------------------------------------------------------
// Вывод
// ---------------------------------------------------------------------------

/// Печатает `{"ok":true,"data":…}`; порядок ключей фиксирован вручную.
fn print_ok<T: Serialize>(data: &T) -> i32 {
    match ok_json(data) {
        Ok(line) => {
            println!("{line}");
            EXIT_OK
        }
        Err(err) => {
            eprintln!("ошибка сериализации: {err}");
            EXIT_ERROR
        }
    }
}

fn print_void() -> i32 {
    println!(r#"{{"ok":true,"data":{{}}}}"#);
    EXIT_OK
}

fn ok_json<T: Serialize>(data: &T) -> Result<String, serde_json::Error> {
    Ok(format!(
        r#"{{"ok":true,"data":{}}}"#,
        serde_json::to_string(data)?
    ))
}

fn error_json(code: &str, message: &str, request_id: Option<&str>) -> String {
    let body = serde_json::json!({
        "code": code,
        "message": message,
        "request_id": request_id,
    });
    let body = serde_json::to_string(&body).unwrap_or_else(|_| "{}".to_string());
    format!(r#"{{"ok":false,"error":{body}}}"#)
}

fn fail(json: bool, err: &Error) -> i32 {
    if json {
        let (code, message, request_id) = describe(err);
        println!("{}", error_json(&code, &message, request_id.as_deref()));
    } else {
        eprintln!("{}", human_error(err));
    }
    exit_code(err)
}

fn fail_local(json: bool, code: &str, message: &str) -> i32 {
    if json {
        println!("{}", error_json(code, message, None));
    } else {
        eprintln!("ошибка: {message} ({code})");
    }
    exit_for_code(code)
}

fn human_error(err: &Error) -> String {
    match err {
        Error::Api { error, .. } => format!("ошибка: {} ({})", error.message, error.code),
        _ => format!("ошибка: {err}"),
    }
}

fn describe(err: &Error) -> (String, String, Option<String>) {
    match err {
        Error::Api { error, .. } => (
            error.code.clone(),
            error.message.clone(),
            error.request_id.clone(),
        ),
        Error::HttpStatus { status } => ("http_error".to_string(), format!("HTTP {status}"), None),
        Error::Network(cause) => ("network_error".to_string(), cause.to_string(), None),
        Error::Decode(cause) => ("invalid_response".to_string(), cause.to_string(), None),
        Error::MissingToken => (
            "missing_token".to_string(),
            "сервер не выдал сессионную cookie".to_string(),
            None,
        ),
        Error::InvalidCursor(message) => ("invalid_cursor".to_string(), message.clone(), None),
        Error::NotFound(message) => ("not_found".to_string(), message.clone(), None),
        Error::EmptyMessage => (
            "invalid_response".to_string(),
            "сервер вернул пустой ответ на отправку".to_string(),
            None,
        ),
    }
}

/// Подсказка при ошибке кода регистрации (SPEC-CLI §6.1).
fn code_hint(err: &Error) -> Option<&'static str> {
    match err.api_error().map(|error| error.code.as_str()) {
        Some("invalid_signup_code" | "invalid_invite") => {
            Some("подсказка: сервер требует код регистрации — передайте его через --code <код>")
        }
        _ => None,
    }
}

fn exit_for_code(code: &str) -> i32 {
    match code {
        "unauthenticated" | "invalid_credentials" => EXIT_UNAUTHENTICATED,
        "forbidden"
        | "confirm_required"
        | "account_disabled"
        | "account_deleted"
        | "registration_closed"
        | "invalid_signup_code"
        | "invalid_invite" => EXIT_FORBIDDEN,
        "not_found" => EXIT_NOT_FOUND,
        "rate_limited" | "too_many_attempts" => EXIT_RATE_LIMITED,
        _ => EXIT_ERROR,
    }
}

fn exit_code(err: &Error) -> i32 {
    match err {
        Error::Api { status, error } => {
            let mapped = exit_for_code(&error.code);
            if mapped != EXIT_ERROR {
                mapped
            } else {
                exit_for_http_status(*status)
            }
        }
        Error::HttpStatus { status } => exit_for_http_status(*status),
        Error::Network(_) => EXIT_NETWORK,
        Error::Decode(_) | Error::MissingToken | Error::InvalidCursor(_) | Error::EmptyMessage => {
            EXIT_ERROR
        }
        Error::NotFound(_) => EXIT_NOT_FOUND,
    }
}

fn exit_for_http_status(status: u16) -> i32 {
    match status {
        401 => EXIT_UNAUTHENTICATED,
        403 => EXIT_FORBIDDEN,
        404 => EXIT_NOT_FOUND,
        429 => EXIT_RATE_LIMITED,
        _ => EXIT_ERROR,
    }
}

// ---------------------------------------------------------------------------
// Файл сессии
// ---------------------------------------------------------------------------

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn session_path(explicit: Option<&Path>) -> PathBuf {
    if let Some(path) = explicit {
        return path.to_path_buf();
    }
    default_session_path()
}

#[cfg(windows)]
fn default_session_path() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .map(|dir| dir.join("ManeMessenger").join("cli-session.json"))
        .unwrap_or_else(|| PathBuf::from("cli-session.json"))
}

#[cfg(unix)]
fn default_session_path() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .map(|dir| {
            dir.join(".config")
                .join("mane-messenger")
                .join("session.json")
        })
        .unwrap_or_else(|| PathBuf::from("session.json"))
}

#[cfg(not(any(windows, unix)))]
fn default_session_path() -> PathBuf {
    PathBuf::from("session.json")
}

fn load_session(path: &Path) -> Option<SessionFile> {
    let data = fs::read(path).ok()?;
    serde_json::from_slice(&data).ok()
}

fn save_session(path: &Path, session: &SessionFile) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let mut data = serde_json::to_vec(session).map_err(std::io::Error::other)?;
    data.push(b'\n');
    fs::write(path, data)?;
    restrict_permissions(path);
    Ok(())
}

/// Права только для владельца; на Windows — best effort через `icacls`.
#[cfg(windows)]
fn restrict_permissions(path: &Path) {
    use std::process::Command;

    let Some(mut grant) = std::env::var_os("USERNAME") else {
        return;
    };
    grant.push(":F");
    let _ = Command::new("icacls")
        .arg(path)
        .arg("/inheritance:r")
        .arg("/grant:r")
        .arg(grant)
        .output();
}

#[cfg(unix)]
fn restrict_permissions(path: &Path) {
    use std::os::unix::fs::PermissionsExt;

    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
}

#[cfg(not(any(windows, unix)))]
fn restrict_permissions(_path: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Cli {
        Cli::try_parse_from(args).expect("args should parse")
    }

    #[test]
    fn parses_global_flags_before_subcommand() {
        let cli = parse(&[
            "mm-cli",
            "--json",
            "--server",
            "http://127.0.0.1:9000",
            "me",
        ]);
        assert!(cli.json);
        assert_eq!(cli.server.as_deref(), Some("http://127.0.0.1:9000"));
        assert!(matches!(cli.command, Command::Me));
    }

    #[test]
    fn parses_login() {
        let cli = parse(&[
            "mm-cli",
            "login",
            "--email",
            "a@b.c",
            "--password",
            "0123456789",
        ]);
        match cli.command {
            Command::Login { email, password } => {
                assert_eq!(email, "a@b.c");
                assert_eq!(password, "0123456789");
            }
            _ => panic!("expected login"),
        }
    }

    #[test]
    fn parses_register_with_and_without_code() {
        let cli = parse(&[
            "mm-cli",
            "register",
            "--email",
            "a@b.c",
            "--password",
            "0123456789",
            "--name",
            "A",
            "--code",
            "7K3M9QX2AB4C",
        ]);
        match cli.command {
            Command::Register { code, name, .. } => {
                assert_eq!(code.as_deref(), Some("7K3M9QX2AB4C"));
                assert_eq!(name, "A");
            }
            _ => panic!("expected register"),
        }

        let cli = parse(&[
            "mm-cli",
            "register",
            "--email",
            "a@b.c",
            "--password",
            "0123456789",
            "--name",
            "A",
        ]);
        match cli.command {
            Command::Register { code, .. } => assert!(code.is_none()),
            _ => panic!("expected register"),
        }
    }

    #[test]
    fn parses_password_reset_token_separately_from_session_token() {
        let cli = parse(&[
            "mm-cli",
            "password",
            "reset",
            "--email",
            "a@b.c",
            "--token",
            "reset-token",
            "--new-password",
            "0123456789",
        ]);
        assert!(cli.token.is_none());
        match cli.command {
            Command::Password {
                command:
                    PasswordCommand::Reset {
                        email,
                        token,
                        new_password,
                    },
            } => {
                assert_eq!(email, "a@b.c");
                assert_eq!(token, "reset-token");
                assert_eq!(new_password, "0123456789");
            }
            _ => panic!("expected password reset"),
        }
    }

    #[test]
    fn parses_session_token_before_subcommand() {
        let cli = parse(&["mm-cli", "--token", "session-token", "me"]);
        assert_eq!(cli.token.as_deref(), Some("session-token"));
    }

    #[test]
    fn rejects_password_reset_without_new_password() {
        assert!(Cli::try_parse_from([
            "mm-cli", "password", "reset", "--email", "a@b.c", "--token", "t",
        ])
        .is_err());
    }

    #[test]
    fn formats_ok_envelope() {
        let line = ok_json(&serde_json::json!({"items": []})).unwrap();
        assert_eq!(line, r#"{"ok":true,"data":{"items":[]}}"#);
    }

    #[test]
    fn formats_error_envelope() {
        let line = error_json("unauthenticated", "нет сессии", Some("req-1"));
        assert_eq!(
            line,
            r#"{"ok":false,"error":{"code":"unauthenticated","message":"нет сессии","request_id":"req-1"}}"#
        );
    }

    #[test]
    fn maps_error_codes_to_exit_codes() {
        assert_eq!(exit_for_code("unauthenticated"), 3);
        assert_eq!(exit_for_code("invalid_credentials"), 3);
        assert_eq!(exit_for_code("forbidden"), 4);
        assert_eq!(exit_for_code("account_deleted"), 4);
        assert_eq!(exit_for_code("invalid_invite"), 4);
        assert_eq!(exit_for_code("not_found"), 5);
        assert_eq!(exit_for_code("rate_limited"), 6);
        assert_eq!(exit_for_code("too_many_attempts"), 6);
        assert_eq!(exit_for_code("email_taken"), 1);
        assert_eq!(exit_for_code("validation_failed"), 1);
    }

    #[test]
    fn session_file_has_contract_shape() {
        let session = SessionFile {
            server: "http://localhost:8081".to_string(),
            token: "abc".to_string(),
            email: Some("a@b.c".to_string()),
            saved_at: 1735700000000,
        };
        let value = serde_json::to_value(&session).unwrap();
        assert_eq!(value["server"], "http://localhost:8081");
        assert_eq!(value["token"], "abc");
        assert_eq!(value["email"], "a@b.c");
        assert_eq!(value["saved_at"], 1735700000000i64);
    }

    #[test]
    fn parses_conv_commands() {
        let cli = parse(&["mm-cli", "conv", "ls"]);
        assert!(matches!(
            cli.command,
            Command::Conv {
                command: ConvCommand::Ls
            }
        ));

        let cli = parse(&["mm-cli", "conv", "open", "--peer", "@b"]);
        match cli.command {
            Command::Conv {
                command: ConvCommand::Open { peer },
            } => assert_eq!(peer, "@b"),
            _ => panic!("expected conv open"),
        }
    }

    #[test]
    fn parses_send_with_wait_and_stdin() {
        let cli = parse(&[
            "mm-cli",
            "send",
            "--to",
            "@b",
            "--text",
            "hi",
            "--wait",
            "read",
            "--timeout",
            "5",
        ]);
        match cli.command {
            Command::Send {
                to,
                text,
                stdin,
                wait,
                timeout,
                ..
            } => {
                assert_eq!(to, "@b");
                assert_eq!(text.as_deref(), Some("hi"));
                assert!(!stdin);
                assert_eq!(wait, Some(WaitTarget::Read));
                assert_eq!(timeout, 5);
            }
            _ => panic!("expected send"),
        }

        let cli = parse(&["mm-cli", "send", "--to", "a@b.c", "--stdin"]);
        match cli.command {
            Command::Send { stdin, text, .. } => {
                assert!(stdin);
                assert!(text.is_none());
            }
            _ => panic!("expected send"),
        }
    }

    #[test]
    fn rejects_send_with_text_and_stdin() {
        assert!(Cli::try_parse_from([
            "mm-cli", "send", "--to", "a@b.c", "--text", "hi", "--stdin",
        ])
        .is_err());
    }

    #[test]
    fn parses_history_and_read() {
        let cli = parse(&[
            "mm-cli", "history", "--with", "@b", "--limit", "20", "--before", "01B",
        ]);
        match cli.command {
            Command::History {
                peer,
                limit,
                before,
                after,
            } => {
                assert_eq!(peer, "@b");
                assert_eq!(limit, Some(20));
                assert_eq!(before.as_deref(), Some("01B"));
                assert!(after.is_none());
            }
            _ => panic!("expected history"),
        }

        let cli = parse(&["mm-cli", "read", "--conv", "01C", "--up-to", "01M"]);
        match cli.command {
            Command::Read { conv, up_to } => {
                assert_eq!(conv, "01C");
                assert_eq!(up_to, "01M");
            }
            _ => panic!("expected read"),
        }
    }

    #[test]
    fn parses_contacts_commands() {
        let cli = parse(&["mm-cli", "contacts", "add", "@b"]);
        match cli.command {
            Command::Contacts {
                command: ContactsCommand::Add { target },
            } => assert_eq!(target, "@b"),
            _ => panic!("expected contacts add"),
        }

        let cli = parse(&["mm-cli", "contacts", "code"]);
        assert!(matches!(
            cli.command,
            Command::Contacts {
                command: ContactsCommand::Code
            }
        ));
    }

    #[test]
    fn builds_stream_url() {
        assert_eq!(
            ws_url("http://localhost:8081/").unwrap(),
            "ws://localhost:8081/api/v1/stream"
        );
        assert_eq!(
            ws_url("https://m.example").unwrap(),
            "wss://m.example/api/v1/stream"
        );
        assert!(ws_url("localhost:8081").is_err());
    }

    #[test]
    fn maps_local_error_variants_to_exit_codes() {
        assert_eq!(
            exit_code(&Error::NotFound("нет".to_string())),
            EXIT_NOT_FOUND
        );
        assert_eq!(
            exit_code(&Error::InvalidCursor("курсор".to_string())),
            EXIT_ERROR
        );
    }
}
