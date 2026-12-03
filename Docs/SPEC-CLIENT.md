---
title: Клиент Windows
type: spec
status: draft
tags: [tauri, svelte, client, windows]
created: 2026-12-02
updated: 2026-12-03
---

# Клиент Windows

Соответствует контракту v3.

Спецификация нативного клиента: Tauri 2 + Rust-ядро + Svelte 5 (runes) + Vite + Tailwind 4, поставка `.msi` на Windows 11 (WebView2 158, MSVC VS 18) — [[CONTRACT|Контракт]], §1–2. Визуальные требования — [[DESIGN|Визуальный стиль]], схема кэша — [[SPEC-DATA|Данные]], §5, эндпоинты и кадры — [[SPEC-PROTOCOL|Протокол API]].

Клиент не содержит бизнес-логики сервера: всё, что можно проверить на сервере, проверяется на сервере. Клиент отвечает за транспорт, локальный кэш, машину состояний соединения и отображение.

## 1. Процессная модель

| Слой | Где исполняется | Отвечает за |
|---|---|---|
| `ManeMessenger.exe` (Rust-ядро) | процесс приложения, `main.rs` | HTTP-клиент к `/api/v1`, WebSocket-клиент, SQLite-кэш и outbox, Windows Credential Manager, трей, автозапуск, тосты, single-instance |
| WebView2 (рендерер) | дочерние процессы ОС, как у Chromium | Svelte-приложение, DOM, ввод, анимации |
| Мост Tauri IPC | между ними | `invoke` (UI → Rust) и `emit` (Rust → UI), только JSON |

Rust-ядро — основной процесс приложения; WebView2 живёт в отдельных процессах ОС. Сеть и БД не блокируются рендерером и не зависят от того, отрисовался ли UI.

### 1.1 Инвариант: UI не ходит в сеть

В клиенте нет и не может быть HTTP-запросов из JavaScript: ни `fetch`, ни `XMLHttpRequest`, ни `WebSocket`, ни `EventSource`. Единственный способ получить данные — `invoke` в Rust-команду.

Почему это инвариант, а не соглашение:

1. Токен сессии лежит в Windows Credential Manager и подставляется заголовком `Cookie` в Rust ([[CONTRACT|Контракт]], §4). JavaScript токена не видит, поэтому XSS в рендерере не может украсть сессию.
2. У UI нет ни адреса сервера, ни cookie — даже при полном захвате рендерера запрос к API собрать нечем. Максимум, что может XSS, — вызвать `invoke` с уже разрешённым набором команд.
3. CORS не включается нигде ([[CONTRACT|Контракт]], §2): браузер ходит только на свой origin, HTTP выполняет Rust-ядро. Отсутствие CORS — не недоработка, а следствие §1.1.
4. Проверяется механически: CSP в `tauri.conf.json` (`default-src 'self'; connect-src 'none'`), линт-правило, запрещающее `fetch|XMLHttpRequest|WebSocket|EventSource` в `client/src`, и обзор сборки на отсутствие сетевых вызовов кроме `invoke`.

Админ-панель — отдельный бандл, который отдаёт сервер ([[CONTRACT|Контракт]], §1); в `.msi` он не входит. Там браузер работает с cookie штатно, и этот документ на неё не распространяется.

## 2. Структура файлов и модулей

```
client/
  src-tauri/
    Cargo.toml
    tauri.conf.json
    src/
      main.rs          # builder, плагины, трей, single-instance, autostart, регистрация команд
      commands.rs      # #[tauri::command] — тонкие обёртки: валидация входа, маппинг ошибок
      transport.rs     # HTTP-клиент: базовый URL, Cookie, X-Requested-With: mm, разбор ошибок
      stream.rs        # WS-клиент, backoff, ping/pong, delivered, догон, эмиссия событий
      store.rs         # SQLite-кэш + outbox (sqlx/sqlite), миграции
      settings.rs      # MM_SERVER_URL, переопределение, применение без пересборки
      error.rs         # AppError: enum → JSON-конверт {code,message,request_id}
  src/
    main.ts            # монтирование App, bootstrap сессии
    App.svelte         # маршруты /chats | /settings | /profile, Login/Register, оффлайн-баннер
    routes/
      Login.svelte
      Register.svelte  # email, display_name, password, необязательный code
      Chats.svelte     # рейка + список диалогов + полотно
      Settings.svelte
      Profile.svelte
    lib/
      transport.ts     # интерфейс Transport; единственная реализация — TauriTransport
      api.ts           # типизированные вызовы поверх Transport, User/Conversation/Message
      stores/
        session.svelte.ts
        conversations.svelte.ts
        messages.svelte.ts
        connection.svelte.ts
        outbox.svelte.ts
        layout.svelte.ts   # активная вкладка, ширина окна, режим «список свёрнут»
      components/
        RailNav.svelte     # рейка 64px: Чаты, Настройки, Профиль
        Avatar.svelte
        ConversationList.svelte
        ConversationRow.svelte
        ChatHeader.svelte
        MessageList.svelte
        MessageBubble.svelte
        DateDivider.svelte
        StatusIcon.svelte
        Composer.svelte
        SettingsRow.svelte # подпись + контрол, высота 48px
        Toggle.svelte      # переключатель 36×20
        Skeleton.svelte
        Empty.svelte
        ErrorRetry.svelte
        OfflineBanner.svelte
```

Границы ответственности:

| Модуль | Не делает |
|---|---|
| `transport.rs` | не знает про UI-состояния, не хранит токен в памяти дольше одного запроса |
| `stream.rs` | не пишет в БД напрямую — отдаёт события в `store.rs` через канал |
| `store.rs` | не ходит в сеть |
| `settings.rs` | не читает и не пишет токен |
| `commands.rs` | не содержит SQL, не содержит HTTP-клиента |
| `lib/api.ts` | не знает про `invoke` — работает только через `Transport` |
| `src/**` | не делает ни одного сетевого вызова (§1.1) |

## 3. Транспорт: один путь через IPC

Интерфейс существует не ради двух реализаций, а чтобы стор-тесты подставляли мок и чтобы `invoke` не расползался по компонентам.

```ts
export type User = {
  id: string; email: string; display_name: string; role: 'admin' | 'user';
  disabled: boolean; deleted_at: number | null;
  created_at: number; last_seen: number | null;
};
export type MessageKind = 'text' | 'system';
/** sending существует только на клиенте и в API не приходит ([[CONTRACT|Контракт]], §10). */
export type MessageStatus = 'sending' | 'sent' | 'delivered' | 'read' | 'failed';
export type FailReason = 'recipient_deleted' | 'recipient_disabled';export type Message = {
  id: string; conversation_id: string; sender_id: string; kind: MessageKind;
  body: string; client_id: string; status: MessageStatus;
  sent_at: number; delivered_at: number | null; read_at: number | null;
  failed_at: number | null; fail_reason: FailReason | null;
};
export type Conversation = {
  id: string; kind: 'direct' | 'group'; peer: User;
  last_message: Message | null; unread: number; updated_at: number;
};
export type Session = {
  id: string; user_id: string; ua: string | null; ip: string | null;
  created_at: number; expires_at: number; current: boolean;
};

export interface MessagePage { items: Message[]; has_more: boolean }
export interface AppInfo { version: string; server_url: string; mode: 'desktop' }

export type Cursor =
  | { before: string }
  | { after: string }
  | Record<string, never>;

export interface RegisterInput {
  email: string; display_name: string; password: string; code?: string;
}

/** Ответ публичного GET /api/v1/auth/config — без сессии. */
export interface AuthConfig {
  registration: 'open' | 'invite' | 'closed';
  signup_code_required: boolean;
  bootstrap_required: boolean;
}

export interface Settings {
  server_url: string;
  server_url_source: 'build' | 'override';
  autostart: boolean;
  notifications: boolean;
  sound: boolean;
  window: { w: number; h: number; x: number; y: number };
}

export interface Transport {
  authConfig(): Promise<AuthConfig>;
  register(input: RegisterInput): Promise<User>;
  login(email: string, password: string): Promise<User>;
  logout(): Promise<void>;
  me(): Promise<User>;
  listConversations(): Promise<Conversation[]>;
  openConversation(peerEmail: string): Promise<Conversation>;
  pageMessages(conversationId: string, cursor: Cursor, limit?: number): Promise<MessagePage>;
  sendMessage(conversationId: string, body: string): Promise<Message>;
  markRead(conversationId: string, upTo: string): Promise<void>;
  settings(): Promise<Settings>;
  updateSettings(patch: Partial<Pick<Settings, 'server_url' | 'autostart' | 'notifications' | 'sound'>>): Promise<{ settings: Settings; cache_reset: boolean }>;
  sessions(): Promise<{ items: Session[] }>;
  revokeSession(id: string): Promise<void>;
  changePassword(currentPassword: string, newPassword: string): Promise<void>;
  onEvent(handler: (event: ServerEvent) => void): () => void;
  info(): Promise<AppInfo>;
}
```

| Реализация | Файл | Когда |
|---|---|---|
| `TauriTransport` | `lib/transport.ts` | всегда; каждая команда — один `invoke`, события — `listen('stream:event')` |
| мок | тесты сторов | только unit-тесты, в сборку не попадает |

Запрещено:

- добавлять в `Transport` метод, который делает `fetch` — таких реализаций нет по §1.1;
- обращаться к `invoke` из компонентов и сторов: только через `Transport`.

`ServerEvent` — объединение по полю `t`: `hello | message.new | message.delivered | message.read | message.failed | presence | typing | ping | pong` ([[CONTRACT|Контракт]], §7).

## 4. IPC-команды Rust ↔ UI

Все команды: `async`, `Result<T, AppError>`. `AppError` сериализуется как конверт ошибки контракта (`{"error":{code,message,request_id}}`) — этот же объект приходит в reject `invoke`.

Серверные коды передаются дословно, без переименования. Локальные (транспортные) коды имеют префикс `local.`: `local.network` (нет соединения), `local.storage` (keyring/файл настроек), `local.transport` (UI запущен вне Tauri). 401 от сервера всегда приходит как `unauthenticated` или `invalid_credentials`.

| Команда | Вход | Выход | Ошибки |
|---|---|---|---|
| `auth_config` | — | `{registration: "open"\|"invite"\|"closed", signup_code_required: bool, bootstrap_required: bool}` | `local.network`, `internal`; сессия не нужна |
| `auth_register` | `{email, display_name, password, code?}` | `user` | `registration_closed` (403), `invalid_signup_code` (403), `email_taken` (409), `validation_failed`, `too_many_attempts` / `rate_limited`, `local.network` |
| `auth_reset_password` | `{email, token, new_password}` | `null` | `invalid_token` (400), `validation_failed`, `too_many_attempts` / `rate_limited`, `local.network`; сессия не нужна |
| `auth_login` | `{email, password}` | `user` | `invalid_credentials`, `too_many_attempts`, `account_disabled`, `account_deleted`, `validation_failed`, `internal`, `local.network` |
| `auth_logout` | — | `null` | всегда успех: сессия и токен чистятся локально даже при ошибке сети |
| `auth_me` | — | `user` | `unauthenticated`, `account_disabled`, `account_deleted`, `local.network` |
| `auth_restore` | — | `user \| null` | `local.storage`, `local.network`, `account_disabled`, `account_deleted`; `null` — токена нет или он мёртв (401) |
| `conversations_list` | — | `{items: conversation[]}` | `unauthenticated`, `account_disabled`, `local.network`, `internal` |
| `conversation_open` | `{peer_email}` | `conversation` | `validation_failed`, `not_found`, `forbidden`, `account_deleted`, `unauthenticated` |
| `messages_page` | `{conversation_id, before?, after?, limit?}` | `{items, has_more}` | `invalid_cursor`, `limit_out_of_range`, `not_found`, `forbidden`, `unauthenticated` |
| `message_send` | `{conversation_id, body}` | `message` | `validation_failed` (4096 байт), `forbidden`, `not_found`, `unauthenticated`, `local.network` |
| `conversation_read` | `{conversation_id, up_to}` | `null` | `invalid_cursor`, `not_found`, `forbidden`, `unauthenticated` |
| `stream_start` | — | `{state: ConnectionState}` | `local.no_session`; идемпотентна |
| `stream_stop` | — | `null` | — |
| `app_info` | — | `{version, server_url, cache_path, mode:"desktop"}` | `local.storage` |
| `settings_get` | — | `{server_url, connected, session_cleared: false}` (M1; остальные поля — M2) | `local.storage` |
| `settings_set_server_url` | `{url}` | `{server_url, connected, session_cleared}` | `validation_failed` (не http/https), `local.storage` |
| `sessions_list` | — | `{items: session[]}` | `unauthenticated`, `local.network`; `session.current=true` только у текущей |
| `session_revoke` | `{id}` | `null` | `not_found` (чужая/нет), `unauthenticated`, `local.network` |
| `password_change` | `{current_password, new_password}` | `null` | `invalid_password` (400), `validation_failed`, `unauthenticated`, `local.network` |

Детали, обязательные к соблюдению:

1. `message_send` не принимает `client_id`: ULID генерируется в Rust в момент постановки в outbox и возвращается в `message.client_id`. UI не создаёт идентификаторы.
2. `messages_page` передаёт **либо** `before`, **либо** `after`, **либо** ничего. Оба сразу — `invalid_cursor` без похода в сеть ([[CONTRACT|Контракт]], §5). `limit` вне 1–100 отсекается локально с `limit_out_of_range`, дефолт 50.
3. `conversation_read` — единственный способ отметить прочитанное: `POST /api/v1/conversations/{id}/read {up_to}`. Отдельного эндпоинта на сообщение нет.
4. `body` валидируется по байтам UTF-8: `body.as_bytes().len() <= 4096` ([[CONTRACT|Контракт]], §14).
5. `delivered` не имеет отдельной команды: кадр отправляет `stream.rs` (§7.4). UI не может «подтвердить доставку» вручную.
6. `settings_set_server_url` с новым адресом пересоздаёт `mm_api::Client`, пишет `settings.json` и очищает токен в памяти и keyring — данные одного сервера не отправляются другому. Кэш появится в M2; тогда при смене адреса он сравнивается с `meta.server_url` и очищается (§12). Остальные настройки (тема, автозапуск, уведомления) в M1 живут в UI/`localStorage`, `settings.json` их не перезаписывает.
7. `account_deleted` приходит и на Login: удалённый аккаунт видит «Аккаунт удалён» на форме входа, а не «неверный пароль».
8. `auth_register` — самостоятельная регистрация. При открытии экрана `Register.svelte` до отрисовки формы вызывается `auth_config` (публичный `GET /api/v1/auth/config`, без сессии) и только по его ответу решается состав полей. Пока конфиг не пришёл — skeleton формы, кнопка disabled.
9. По `auth_config`:
   - `registration = "closed"` → форма не показывается вовсе; вместо неё плашка «Регистрация закрыта» (13/400 `--muted`), поле кода не выводится;
   - `signup_code_required = true`, `bootstrap_required = true` или `registration = "invite"` → поле «Код» показано сразу при открытии. Первый аккаунт на пустой БД всегда попадает в этот случай (`bootstrap_required`), код — `MM_INVITE`; в режиме `invite` — персональный инвайт;
   - иначе поле скрыто, отправка идёт без `code`.
10. Ошибки раскладываются по месту: `invalid_signup_code` — под полем кода (поле при этом остаётся раскрытым, даже если было скрыто), `registration_closed` — плашкой вместо формы, `email_taken` — под полем email, `validation_failed` — под соответствующим полем. Общий тост не используется.
11. Клиент валидирует те же лимиты, что и сервер: email 254, `display_name` 1–64, `password` 10–128 ([[CONTRACT|Контракт]], §14).
12. `message.failed` не ретраится и не удаляется из истории: `store.rs` обновляет `failed_at`/`fail_reason`, UI красит статус в `--danger` с подписью «Не доставлено» (§9.1), причина — «Получатель удалён» / «Получатель отключён».
13. `auth_register` по контракту не выдаёт `Set-Cookie`. После успешной регистрации ядро сразу вызывает `login` тем же email/паролем и сохраняет токен. Если сервер всё же прислал cookie на регистрации, используется она, повторный `login` не выполняется.

События Rust → UI (`emit`):

| Событие | Payload |
|---|---|
| `stream:state` | `{state: ConnectionState}` |
| `stream:event` | JSON-строка кадра как есть: `{"t":"message.new",…}`; UI разбирает её сам |
| `stream:synced` | `{conversations: number, messages: number}` — догон завершён |
| `outbox:changed` | `{client_id, status: "sending"\|"sent"\|"failed", message_id?, fail_reason?}` |
| `session:expired` | `{reason: "unauthenticated"\|"account_disabled"\|"account_deleted"}` |
| `app:focus` | `{focused: boolean}` — для тостов |

## 5. Хранение токена

- Хранилище: Windows Credential Manager через крейт `keyring` (generic credential), не файл и не реестр в открытом виде.
- Ключи: `service = "ManeMessenger"`, `account = "mm_session"`. Значение — ровно то, что пришло в `Set-Cookie`: base64url без padding, 43 символа ([[CONTRACT|Контракт]], §4, §9).
- В БД сервера лежит SHA-256 от токена; клиент этого не использует и знать не должен.
- Токен живёт в `mm_api::Client` внутри `AppState`; в JS не сериализуется и в `localStorage`/`IndexedDB`/файлы не пишется. Клиент подставляет его в `Cookie: mm_session=<token>` перед запросом.
- Флаг `Secure` выставляет сервер (`MM_COOKIE_SECURE`); клиент хранит только значение, атрибуты cookie ему не нужны.
- `auth_login` разбирает `Set-Cookie`, извлекает значение и пишет в keyring; ошибка записи → `local.storage`, вход не считается успешным, токен из клиента убирается.
- `auth_register`: сервер cookie не выдаёт, поэтому после успешной регистрации ядро вызывает `login` и сохраняет полученный токен. Если регистрация всё же вернула `Set-Cookie`, повторный вход не выполняется.
- `auth_restore` при старте: читает токен из keyring; записи нет → `null` и экран входа, `me` не вызывается. Токен есть → ставит его в клиент и вызывает `me`. 401 `unauthenticated` → удаляет запись и возвращает `null`. 403 `account_disabled`/`account_deleted` → запись тоже удаляется, ошибка возвращается в UI.
- `auth_logout`: `POST /api/v1/auth/logout`; ошибка сети игнорируется, затем удаляется запись из keyring и токен из клиента. Локальный выход выполняется всегда.
- Крейт `keyring` обязан быть собран с фичей `windows-native`; без неё v3 использует in-memory mock и токен не переживает перезапуск процесса.
- Одно устройство на аккаунт ([[CONTRACT|Контракт]], §3); вытеснение старой сессии при новом входе контрактом не предусмотрено — обе сессии живут до истечения.

## 6. Локальный кэш

Файл: `%LOCALAPPDATA%\ManeMessenger\cache.db`. Таблицы `conversations`, `messages`, `outbox`, `meta`, их поля и `messages.state` (`synced | sending | failed`) заданы в [[SPEC-DATA|Данные]], §5. Клиент схему не расширяет и не переименовывает.

- `body` хранится как пришло: UTF-8 для `kind="text"`, base64 для остальных ([[CONTRACT|Контракт]], §6).
- Шифрования кэша нет: E2E вне MVP, сервер читает текст ([[CONTRACT|Контракт]], §1).
- `meta.last_seen_id` = максимальный `messages.id` в кэше; уходит в `hello`.
- `meta.server_url` = адрес, с которого наполнялся кэш; участвует в проверке принадлежности (§12).
- `conversations.peer_email`/`peer_name` — копия `peer` из ответа, чтобы список и шапка рисовались без сети.
- `failed_at`/`fail_reason` у сообщения нужны, чтобы статус `failed` пережил перезапуск; `status` локально не хранится и выводится по правилу [[CONTRACT|Контракт]], §10. Столбцы синхронизируются с [[SPEC-DATA|Данные]], §5.
- Кэш не чистится автоматически: ни по размеру, ни по возрасту, ни по сроку. Удаление — только при смене адреса сервера (§12), по явному действию пользователя.

Порядок «сначала кэш, потом сеть»:

1. Старт: читаются `meta.user_id`/`meta.server_url`; если сервер другой — кэш не показывается, идёт полная перезапись ([[SPEC-DATA|Данные]], §5).
2. `conversations_list` → строки из `conversations` рисуются сразу, последнее сообщение и `unread` — из локальных таблиц.
3. Параллельно уходит запрос к серверу; ответ замещает строки кэша, UI обновляется через стор. Ошибка сети не стирает уже показанное.
4. `messages_page(conversation_id)` → 50 строк из кэша по `id DESC`; затем тот же запрос к серверу, слияние по `id`.
5. Сеть недоступна → отдаётся кэш, `has_more` считается локально (`EXISTS` более старых строк), в UI — оффлайн-баннер.

Пагинация из кэша при оффлайне:

| Ситуация | Поведение |
|---|---|
| В кэше `>= limit` старых строк | обычная страница, `has_more` по наличию более старых |
| Кэш кончился | `has_more: false`; догрузка возобновится после восстановления сети |
| Сообщение отправлено в оффлайне | лежит в `outbox`, в списке — с часами |

## 7. WebSocket-клиент в Rust

Крейт: `tokio-tungstenite` поверх TLS из `rustls`; HTTP-клиент — `reqwest`.

### 7.1 Подключение

1. URL: `{ws_base}/api/v1/stream`, тот же хост, что у HTTP API, схемы `ws`/`wss`.
2. Рукопожатие собирается вручную (`ClientRequest`) с `Cookie: mm_session=<token>`. Нативный клиент не шлёт `Origin` — это разрешено ([[CONTRACT|Контракт]], §4).
3. 401 до апгрейда → `unauthenticated`: токен удаляется, `session:expired`, автоповтор не выполняется.
4. 403 `account_disabled` или `account_deleted` до апгрейда (если сервер их вернул) → соответствующий `session:expired`, автоповтор не выполняется.
5. После апгрейда — `{"t":"hello","last_seen_id":"<max id>"}`; при пустом кэше `"last_seen_id": null` ([[CONTRACT|Контракт]], §7).

### 7.2 Ограничения канала

| Что | Предел | Поведение клиента |
|---|---|---|
| Размер WS-фрейма | 64 КиБ ([[CONTRACT|Контракт]], §14) | исходящий клиент не превышает по построению; входящий больше — сервер закрывает соединение кодом `1009` ([[CONTRACT|Контракт]], §7), клиент пишет в лог и переподключается по backoff |
| Частота кадров | 20/с | клиент держит темп сам: `typing` не чаще 1/2 с, `delivered` — батчами; при превышении сервер закрывает кодом `1008`, клиент считает это собственным дефектом, логирует и переподключается |
| HTTP-тело запроса | 64 КиБ | превышение даёт 413 `payload_too_large`; клиент такое тело не формирует — текст ≤ 4096 байт |

### 7.3 Пинг

| Параметр | Значение |
|---|---|
| `ping` каждой стороны | каждые 25 с |
| Ответ на `ping` | `pong` немедленно |
| Мёртвое соединение | 60 с без **любого** кадра |
| Backoff | 1 → 2 → 4 → 8 → 16 → 30 с, далее 30 с |
| Jitter | ±20 % к каждой задержке |

Таймер «60 с» сбрасывается любым входящим кадром, а не только `pong`.

### 7.4 Подтверждение доставки (`delivered`)

`delivered` — единственный источник `delivered_at` ([[CONTRACT|Контракт]], §7, §10). Правила:

1. Получен `message.new` от собеседника → сразу отправить `{"t":"delivered","ids":["<message.id>"]}`. В пределах одного тика несколько id объединяются в один кадр.
2. Завершён догон истории (§7.5) → отправить `delivered` со всеми id сообщений собеседника, полученными в догоне.
3. Свои сообщения в `delivered` не включаются: `ids` содержит только `message.sender_id != me`.
4. Пришедший `message.new` дедуплицируется по `message.id` до записи в кэш и эмиссии; повторный `delivered` для того же id безвреден (сервер заполняет `delivered_at` только при `IS NULL`).
5. Если отправка `delivered` не удалась (сокет умер), id остаются в памяти до следующего успешного апгрейда и уходят вместе с `delivered` после догона.

### 7.5 Догон после разрыва

Последовательность строго такая:

```text
1. WS upgrade (cookie) → 101
2. → hello {last_seen_id: <max id в кэше> | null}
3. ← hello (подтверждение коннекта)
4. для каждого диалога из conversations_list:
     GET /api/v1/conversations/{id}/messages?after=<last_seen_id>&limit=100
     пока has_more = true → следующий запрос с after = <max id из ответа>
     upsert в кэш по id, эмиссия message.new в UI
5. → delivered {ids: [...все id собеседника из шага 4]}
6. state = online, эмиссия stream:synced
```

- `after` и `before` взаимоисключающи: одновременная передача → 400 `invalid_cursor`; клиент собирает курсор в одном месте (`Cursor`), чтобы это было невозможно.
- Сервер не хранит очередь событий ([[CONTRACT|Контракт]], §7) — без шага 4 пропущенное не восстановится.
- Если `hello` вернул `last_seen_id: null` (новый чат без истории), догон начнёт с самого начала и завершится по `has_more = false`.
- Пока идёт догон, состояние — `connecting`; отправка сообщений уже разрешена и идёт в `outbox`.

### 7.6 Эмиссия в UI

```rust
app.emit("stream:event", &ev)?;      // как есть, без переименования полей
store::apply_event(&mut conn, &ev)?; // запись в кэш
```

`apply_event` обрабатывает `message.new` (upsert), `message.delivered`/`message.read` (монотонно по времени), `message.failed` (проставляет `failed_at` и `fail_reason`, статус становится `failed`, ретрая нет). Неизвестный `t` игнорируется без закрытия соединения.

`stream_start` идемпотентна: повторный вызов при живом сокете ничего не делает. `stream_stop` закрывает сокет, отменяет пинг, переводит состояние в `disconnected` без переподключения.

## 8. Машина состояний соединения

```text
            старт: токен в keyring есть
  disconnected ────────────────► connecting
       ▲                              │ 101 → hello → догон → delivered
       │                              ▼
       │                          online ──────┐
       │                              ▲        │ разрыв / 60 с тишины
       │                              │        ▼
       │                        догон ok   reconnecting
       │                              ▲        │ попытка N
       │                              └────────┤
       │  logout / unauthenticated             │ попытка провалена
       └──────────────────────────────┐        ▼
                                      └──── offline
                                        (ждём смены сети или «Повторить»)
```

| Состояние | Что делает Rust | Что видит пользователь |
|---|---|---|
| `disconnected` | сокет закрыт, пинг остановлен | экран Login, либо чат с баннером «Нет соединения» |
| `connecting` | рукопожатие, `hello`, догон `after`, отправка `delivered`; таймаут рукопожатия 10 с | серая точка, «Синхронизация…», отправка разрешена |
| `online` | сокет жив, пинг идёт | зелёная точка, тосты, статусы обновляются |
| `reconnecting` | backoff по §7.3, затем полный цикл §7.5 | жёлтая точка, «Переподключение…», счётчик не растёт |
| `offline` | попытки остановлены до события сети или кнопки «Повторить» | полоса «Нет соединения», история из кэша, отправка в outbox |

Обязательные к тестированию переходы: `online → reconnecting → online` (обрыв), `online → reconnecting ×N → offline` (сервер лежит), `любое → disconnected` (logout), `* → disconnected` на `unauthenticated`/`account_disabled`/`account_deleted`.

Одна точка правды: `ConnectionState` живёт в `stream.rs`; UI получает его только через `stream:state` и не выводит состояние из побочных признаков.

## 9. Статусы сообщения и outbox

### 9.1 Пять состояний

| `status` | Кто ставит | Иконка | Подпись (`title` / `aria-label`) | Цвет |
|---|---|---|---|---|
| `sending` | клиент | часы | «Отправляется» | `--muted` |
| `sent` | сервер (`sent_at`) | `✓` | «Отправлено» | `--muted` |
| `delivered` | устройство получателя (`delivered_at`) | `✓✓` | «Доставлено» | `--muted` |
| `read` | получатель (`read_at`) | `✓✓` | «Прочитано» | `--accent` |
| `failed` | сервер (`failed_at`, `fail_reason`) | `!` | «Не доставлено» | `--danger` |

Правила:

- Источник истины — поле `message.status` из ответа или кадра; клиент его не вычисляет, кроме `sending` для локальной записи в outbox до ответа сервера ([[CONTRACT|Контракт]], §10).
- `sending` в API не приходит и после успешной отправки заменяется серверным объектом.
- `failed` не ретраится и не удаляет сообщение из истории. Причина показывается в `title`: `recipient_deleted` → «Получатель удалён», `recipient_disabled` → «Получатель отключён».
- `failed` приходит кадром `message.failed`; `store.rs` обновляет запись и эмитит событие, UI красит строку без перезагрузки списка.
- Иконка помечена `aria-hidden="true"`, подпись — в `title` и `aria-label`; текст подписи совпадает с таблицей дословно.
- Если у сообщения нет ни одного времени доставки, но `failed_at` пуст, оно остаётся `sent`: отсутствие `delivered_at` само по себе не делает сообщение недоставленным.

### 9.2 Очередь исходящих

Очередь переживает перезапуск: таблица `outbox` в `cache.db` ([[SPEC-DATA|Данные]], §5).

| Шаг | Поведение |
|---|---|
| Отправка при `online` | `POST /conversations/{id}/messages`; при 201/200 строка удаляется из `outbox`, сообщение пишется в кэш со `status` из ответа |
| Отправка при `connecting`/`reconnecting`/`offline` | только запись в `outbox` + `outbox:changed{status:"sending"}`; в UI — часы |
| `client_id` | ULID, генерируется один раз при постановке и не меняется при повторах — основа идемпотентности ([[CONTRACT|Контракт]], §10) |
| Восстановление | при переходе в `online` очередь вычитывается по `created_at`, по одному сообщению на диалог |
| Повтор | 200 вместо 201 = дубль уже сохранён сервером: строка удаляется, ответ используется как обычное сообщение |
| Ретраи | пауза `min(30, 2^attempts)` секунд с jitter; `attempts` инкрементируется на каждый провал ([[SPEC-DATA|Данные]], §5) |
| Без автоповтора | 400 `validation_failed`, 400 `invalid_cursor`, 403 `forbidden`, 404 `not_found`, 413 `payload_too_large` → `status='failed'`, подпись и причина в UI, нужен человек |
| 401 | вся очередь на паузу до входа; после `login` — продолжение с того же `client_id` |
| 429 | пауза ровно по `Retry-After`, затем повтор |

Клиентская ошибка отправки (сеть, 413) живёт только в outbox и показывает «Не отправлено · Повторить»; это не серверный `failed` и не путается с ним: серверный — «Не доставлено», без кнопки повтора.

Пузырь с `sending` остаётся на месте, порядок — по `created_at`; после успеха место переходит к `sent_at` без скачка вёрстки.

## 10. Обработка ошибок

Коды — [[CONTRACT|Контракт]], §11. Тексты ниже — единственные допустимые в UI.

| HTTP | `code` | Текст в UI | Действие |
|---|---|---|---|
| 400 | `validation_failed` | «Проверьте введённые данные» | подсветить поле, форма не отправляется |
| 400 | `invalid_invite` | «Инвайт недействителен или уже использован» | фокус в поле инвайта |
| 400 | `invalid_cursor` | «Ошибка запроса» | в лог; UI не должен так делать (§4, п. 2) |
| 400 | `limit_out_of_range` | «Ошибка запроса» | в лог |
| 400 | `invalid_password` | «Неверный текущий пароль» | под полем текущего пароля, форма сохраняет введённое |
| 401 | `invalid_credentials` | «Неверный email или пароль» | остаться на Login, очистить пароль |
| 401 | `unauthenticated` | «Сессия истекла. Войдите снова» | удалить токен, `session:expired`, Login |
| 403 | `account_disabled` | «Аккаунт отключён администратором» | удалить токен, Login |
| 403 | `account_deleted` | «Аккаунт удалён» | удалить токен, Login |
| 403 | `registration_closed` | «Регистрация закрыта» | плашка вместо формы; то же состояние заранее приходит в `auth_config.registration = "closed"` |
| 403 | `invalid_signup_code` | «Неверный код» | поле кода уже раскрыто (если было скрыто — раскрыть), фокус в него, повторная отправка с кодом |
| 403 | `forbidden` | «Нет доступа» | без ретрая |
| 413 | `payload_too_large` | «Сообщение слишком большое» | не повторять, в лог |
| 404 | `not_found` | «Не найдено» | вернуться в список чатов |
| 409 | `email_taken` | «Этот email уже зарегистрирован» | фокус в поле email |
| 429 | `too_many_attempts` | «Слишком много попыток» | блокировка формы ровно по `Retry-After` |
| 429 | `rate_limited` | «Слишком часто» | пауза ровно по `Retry-After`, затем повтор действия |
| 500 | `internal` | «Ошибка сервера» | кнопка «Повторить» |
| — | `local.network` | «Нет соединения» | сообщение → outbox, список — из кэша |

`confirm_required` (403) и `invalid_token` (400) относятся к админке и CLI: клиент не вызывает ни мутирующих админ-эндпоинтов, ни `POST /auth/reset-password`, поэтому этих кодов в клиентском словаре нет.

Правила:

- 401 `unauthenticated` на любом вызове, кроме `login`, = разлогин: удалить токен, `stream_stop`, навигация на Login, черновик композера сохраняется в стор.
- `Retry-After` обязателен на 429 ([[CONTRACT|Контракт]], §9). UI **обязан** его уважать: таймер берётся из заголовка (секунды или HTTP-дата), кнопка disabled до истечения. Собственных оценок окна («подождите 15 минут») нет; если заголовок отсутствует или нечитаем — ошибка считается `internal` и показывается «Ошибка сервера», а не выдуманный таймер.
- Ошибка с `request_id` пишется в лог клиента; пользователю не показывается (в dev-сборке копируется по клику).

## 11. Окно, навигация и системная интеграция

| Функция | Реализация |
|---|---|
| Окно | `1100×720` при первом запуске, изменяемого размера, минимум `720×480` ([[CONTRACT|Контракт]], §12) |
| Геометрия окна | размер и позиция пишутся в `settings.json` (`window: {w,h,x,y}`) при изменении размера/перемещении с debounce 500 мс и при закрытии; при старте применяются до показа окна (без «прыжка») |
| Позиция вне экрана | если сохранённые координаты вне рабочего стола или монитора больше нет — окно центрируется на основном мониторе с сохранённым размером, но не меньше `720×480` |
| Трей | иконка 32×32, тултип «Mane Messenger», меню: «Открыть», «Выйти»; левый клик открывает окно |
| Закрытие окна | `CloseRequested` → `prevent_close()` + `hide()`; процесс и WS живут |
| Выход | только пункт «Выйти»: `app.exit(0)`; сессия на сервере остаётся |
| Второй экземпляр | плагин single-instance: второй запуск поднимает окно первого (`show` + `set_focus`), процесс завершается |
| Автозапуск | плагин autostart, включён по умолчанию; переключатель в «Настройках» и в меню трея, состояние в `settings.json` |
| Обновления | плагин updater: проверка `latest.json` из GitHub Releases, подпись обязательна; скачивание с прогрессом, установка и перезапуск через плагин process |
| Тосты | плагин notification, когда окно скрыто или не в фокусе либо открыта другая беседа, и включены `notifications`; заголовок — `display_name`, тело — первые 120 символов, клик поднимает окно и открывает диалог |
| Звук | короткий тон WebAudio (60 мс, без файлов) при новом сообщении, если включены `sound` и `notifications` |
| Фокус | при получении фокуса открытый диалог отмечается прочитанным через `conversation_read` |
| Иконка трея | непрочитанные только в тултипе; цвет и мигание не используются |

Правила:

- При скрытом окне стор обновляется из событий; полного рефетча при открытии нет.
- Один тост на сообщение, дедуп по `message.id`.
- Настройки хранятся в `%APPDATA%\ManeMessenger\settings.json` и не являются частью `cache.db`: адрес сервера, тема (`system`/`dark`/`light`), автозапуск, уведомления, звук, геометрия окна, папки и архив диалогов.

### 11.1 Маршруты и вкладки

| Маршрут | Вкладка | Что занимает экран |
|---|---|---|
| `/chats` | «Чаты» | список диалогов + полотно переписки |
| `/settings` | «Настройки» | область списка и полотна целиком |
| `/profile` | «Профиль» | область списка и полотна целиком |

- Рейка `64px` видна на всех трёх маршрутах и не сворачивается.
- Активная вкладка — ровно одна, выводится из маршрута: `layout.svelte.ts` хранит `tab`, компонент `RailNav` подсвечивает её.
- При старте приложения всегда открывается `/chats`; вкладка между запусками не запоминается (предсказуемый вход в переписку) и в `settings.json` не пишется.
- Переключение вкладки не перезапускает WS, не сбрасывает черновик композера и не меняет открытый диалог: `/chats` возвращается туда, где остановились.
- Выход из аккаунта на любом маршруте → `stream_stop`, токен удаляется, маршрут `/login`.

### 11.2 Поведение при сужении окна

| Ширина | Что происходит |
|---|---|
| `>= 1000px` | рейка 64 + список 280 + полотно |
| `900–999px` | рейка 64 + список 240 + полотно |
| `< 900px` | список скрыт, открытый диалог занимает полотно; в шапке кнопка «назад» `32×32`, возвращающая к списку; рейка 64 остаётся |

- Определяется по ширине клиентской области окна, а не экрана монитора; пересчёт на `resize` без debounce (только классы).
- Если диалог не выбран, при `<900px` показывается список: прятать пустоту нельзя.
- Кнопка «назад» — единственный элемент шапки, который появляется только в узком режиме.

### 11.3 «Настройки»

Только реальные функции; ни одного декоративного переключателя.

| Строка | Данные | Действие |
|---|---|---|
| Внешний вид → «Тема» | `theme` в `localStorage` (M1; в M2 — `settings.json`) | `data-theme` на `<html>` меняется сразу, без перезапуска |
| Запускать при входе в Windows | локальный флаг UI (M1) | в M2 — `settings_set {autostart}` и плагин autostart |
| Показывать уведомления | `mm.notifications` в `localStorage` (M1; в M2 — `settings.json`) | выключено по умолчанию; при включении запрашивает разрешение (плагин notification в Tauri, Web Notifications в браузере) |
| Звук уведомлений | `mm.notifications` в `localStorage` (M1; в M2 — `settings.json`) | контрол неактивен при выключенных уведомлениях |
| Аккаунт | `auth.user.display_name`, `auth.user.email` | «Выйти из аккаунта» → `auth_logout`, экран входа |
| Обновления | `mm.updates` в `localStorage` (M1): `autoCheck`, `lastCheck` | «Проверить обновления» → `@tauri-apps/plugin-updater`; «Обновить» → `downloadAndInstall` с прогрессом; «Перезапустить» → `@tauri-apps/plugin-process`; в браузере — строка «Обновления доступны в приложении» |
| О приложении | версия, сборка, статус соединения | только чтение |

Адреса сервера в «Настройках» нет — он доступен только в dev-меню (11.3.1). Ошибка сохранения адреса — `local.storage`, 13/400 `--danger`.

Разрешение на уведомления запрашивается только при включении тумблера, не на старте. Если система или браузер ответили `denied`, под тумблером показывается «Разрешите уведомления в настройках системы или браузера». Под тумблером всегда стоит подпись «Уведомления приходят, пока приложение запущено или вкладка открыта»: при закрытом процессе тостов нет, push-сервера у клиента нет.

«Обновления» есть только в настольном приложении: веб всегда получает свежий бандл с сервера. Версия сравнивается по semver; при доступном обновлении показываются заметки к релизу. Тумблер автопроверки хранится в `mm.updates` и по умолчанию выключен; тихая проверка выполняется при старте после входа и не чаще раза в 24 часа, её ошибки в UI не попадают. Скачивание показывает процент, после установки кнопка «Перезапустить» перезапускает приложение. В браузере вместо тумблера и кнопок — строка «Обновления доступны в приложении».

### 11.3.1 Dev-меню

Скрытое меню для разработки; в обычном UI нет ни пункта, ни подсказки.

- Открытие: пять кликов по строке «Версия» в «О приложении» в течение 2 секунд **или** `Ctrl+Shift+D` в любом месте приложения. Оба жеста работают и в релизной сборке — это единственный способ увидеть меню.
- Панель `460px`: бейдж «Только для разработки», заголовок «Mane Messenger · dev», поле адреса сервера (моноширинно), состояние соединения, размер кэша (мок).
- Адрес и статус при открытии — из `settings_get` (`{server_url, connected}`); `connected` — короткий `health` с таймаутом 2 с.
- «Применить» → `settings_set_server_url {url}`: проверка `http/https`, запись в `%APPDATA%\ManeMessenger\settings.json`, пересоздание HTTP-клиента. Если адрес изменился — токен и keyring очищаются, UI возвращается на вход. Ошибка — строкой под кнопками.
- Кнопки: «Копировать адрес» (clipboard, без сети), «Сбросить кэш» (мок, меняет размер на `0 Б`), «Выход из аккаунта» → реальный `auth_logout` (§5).
- Закрытие: кнопка `32×32` или `Escape`; клик по подложке меню не закрывает.

### 11.4 «Профиль»

В M1 профиль показывает реального пользователя из `auth.user` (`me`/`auth_restore`). Список сессий пока мок-данные; `sessions_list` и `password_change` подключаются в M2. Повторное открытие вкладки не делает сетевых запросов.

| Блок | Содержимое | Источник |
|---|---|---|
| Шапка профиля | инициалы из `display_name` в круге 64px, `display_name`, `@ник` (если задан), `email`, `role` | `auth.user` |
| Публичный ник | поле с префиксом `@`, подсказка, «Сохранить» (disabled, пока не изменилось) | `me_update` → `PATCH /me` |
| Данные | дата регистрации (`created_at`), последний вход (`last_seen`) | `auth.user` |
| Сменить пароль | кнопка `32px` (форма — M2) | `password_change` (M2) |
| Выйти | кнопка `32px` `--danger`: `auth_logout`, экран входа | `auth_logout` |
| Активные сессии | UA, IP, создана, истекает; бейдж «Это устройство»; «Отозвать» (мок M1) | `sessions_list` (M2) |
| Выйти везде | кнопка `--danger`, отзывает все сессии, кроме текущей (мок M1) | `sessions_list` + `session_revoke` (M2) |

**Смена пароля.**

1. Все три поля `type="password"`, `autocomplete="current-password"` / `"new-password"`.
2. Кнопка «Сохранить» disabled, пока: текущее пустое, новый короче 10 или длиннее 128 ([[CONTRACT|Контракт]], §14), либо новый и повтор не совпадают. Под полем повтора при несовпадении — 13/400 `--muted` «Пароли не совпадают» (это не ошибка сервера).
3. Отправка → `password_change` → `POST /api/v1/auth/password {current_password,new_password}`. Перед отправкой кнопка блокируется, чтобы не было двойного запроса.
4. `400 invalid_password` → 13/400 `--danger` под полем текущего пароля «Неверный текущий пароль». Форма не сбрасывается, введённые значения остаются.
5. `200/204` → форма сворачивается, поля очищаются, тост «Пароль изменён»; список сессий перезапрашивается: сервер отзывает остальные сессии, у них пропадает доступ, текущая остаётся.
6. `validation_failed` → ошибка под соответствующим полем; сеть/timeout → «Не удалось изменить пароль. Повторить», введённое сохраняется.

**Публичный ник.**

1. Блок в карточке профиля: поле с префиксом `@` и подсказкой «3–24 символа, латиница, цифры, подчёркивание». Начальное значение — `auth.user.username` или пусто.
2. Кнопка «Сохранить» disabled, пока нормализованное значение (trim, без `@`, нижний регистр) совпадает с текущим ником или идёт запрос.
3. Отправка → `me_update` → `PATCH /api/v1/me {username}`. Успех → тост «Ник сохранён», `auth.user` заменяется ответом сервера, `@ник` сразу появляется рядом с именем.
4. `409 username_taken` → 13/400 `--danger` под полем «Этот ник уже занят»; `400 validation_failed` → под полем «3–24 символа: латиница, цифры, подчёркивание». Введённое значение не сбрасывается.
5. При регистрации ник не спрашивается: он задаётся только здесь, после входа ([[CONTRACT|Контракт]], §3).

**Список сессий.**

- Сортировка: текущая первой, остальные по `created_at` убыванию.
- Строка: UA 14/400 (ellipsis), под ним 12/400 `--muted` «IP · создана DD.MM.YYYY · истекает DD.MM.YYYY»; если до `expires_at` меньше 7 суток — дата истечения `--warning`.
- У текущей сессии — бейдж «Это устройство» (12/500, `--surface-2`, граница `1px --border`, радиус `10px`), кнопка «Отозвать» disabled.
- «Отозвать» → `session_revoke` → `DELETE /api/v1/auth/sessions/{id}` → 204, строка исчезает, тост «Сессия завершена».
- `404 not_found` (сессия уже мертва) → строка исчезает, тост «Сессия уже завершена», без ошибки.
- `401 unauthenticated` в момент отзыва → разлогин по §10.

**Выйти везде.**

1. Взять `sessions_list`, отфильтровать `current == false`.
2. Отозвать последовательно (`DELETE /auth/sessions/{id}`); ошибка `not_found` пропускается, остальные ошибки показываются строкой над списком и прерывают цикл.
3. Повторно `GET /api/v1/me`: 200 — текущая сессия жива, показывается тост «Остальные сеансы завершены», список перезапрашивается; 401 — разлогин.
4. Если других сессий нет — кнопка disabled с подсказкой «Других сессий нет».

### 11.5 Удалённый собеседник

`user.deleted_at != null` приходит во всех ответах с `user` ([[CONTRACT|Контракт]], §6).

- Строка списка: имя + пометка «Удалён» (13/400 `--muted`) вместо времени последнего сообщения; `unread` не растёт. Сами поля `disabled`/`deleted_at` в интерфейсе не выводятся — пометка выводится из `deleted_at != null` ([[CONTRACT|Контракт]], §3, §6).
- Шапка диалога: имя + «Удалён», точка presence скрыта, статус «печатает…» не показывается.
- Композер: disabled, плейсхолдер «Пользователь удалён»; попытка отправить программно → локальная ошибка «Пользователь удалён», в `outbox` ничего не попадает.
- История остаётся доступной; отправка запрещена. Уже сохранённые сообщения, отправленные после удаления получателя, получают `failed` кадром `message.failed` и показывают «Не доставлено» с причиной «Получатель удалён».

### 11.6 Папки, архив и удаление

- «Все» и «Архив» — системные, их нельзя переименовать или удалить. Остальные папки создаёт пользователь: «+» в конце полосы → инлайн-поле 1–24 символа → Enter создаёт, Esc отменяет.
- На пользовательской папке — «…» и правый клик: «Переименовать» (инлайн, Enter сохраняет, Esc отменяет) и «Удалить папку» (без подтверждения). Чаты удалённой папки получают `folderId = null` и возвращаются в «Все».
- Принадлежность диалога (`folderId`) и флаг `archived` — клиентские поля; в M0 живут в мок-данных и сохраняются в `localStorage`, в релизе пишутся в `settings.json` (ADR-033) и не меняют данные сервера.
- «Все» — все неархивированные; пользовательская папка — неархивированные с её `folderId`; «Архив» — только архивированные. Счётчик у «Все» — сумма непрочитанных неархивированных.
- Меню строки: «В архив» / «Вернуть из архива», «Удалить». Архивация мгновенная и локальная. Удаление — с модальным подтверждением «Удалить переписку?»: клиент вызывает `DELETE /api/v1/conversations/{id}`, сервер скрывает беседу у пользователя на всех устройствах, сообщения у собеседника и в админке остаются. Имя в заголовке берётся из выбранного диалога, не из папки и не из типа чата.
- Удалённый диалог исчезает из всех папок и на всех устройствах пользователя; если он был открыт, выбирается следующий диалог текущей папки или пустое состояние. Если сервер вернул ошибку, беседа остаётся в списке, а в диалоге показывается сообщение об ошибке. Архивный диалог не показывается в «Все» и пользовательских папках.
- Пустая папка: «В этой папке нет чатов». Активная папка не запоминается между запусками: старт всегда с «Все».

### 11.7 Темы и время

- Режимы темы: «Системная» (по умолчанию), «Тёмная», «Светлая». Режим хранится в `settings.json`/`localStorage` и переживает перезапуск; «Системная» слушает `prefers-color-scheme` и меняется без перезапуска.
- Тема применяется только атрибутом `data-theme="dark|light"` на `<html>`; все цвета — CSS-переменные контракта §12. Инлайновых цветов и второй палитры в компонентах нет.
- Время сообщений и строк списка — `toLocaleTimeString('ru-RU', {hour:'2-digit', minute:'2-digit'})`; разделители — «Сегодня», «Вчера», иначе `toLocaleDateString('ru-RU', {day:'numeric', month:'long'})`. Время всегда локальное для машины пользователя.
- В мок-данных и кэше время — unix ms (UTC-эпоха), не строки; форматирование выполняется только на отображении.

### 11.8 Профиль собеседника

- Открывается кликом по имени или аватарке в шапке чата; клик по строке списка открывает диалог и профиль не трогает.
- Панель `320px` выезжает справа поверх полотна, закрывается по `Escape`, клику вне панели и кнопке-крестику `32×32`.
- Содержимое: аватар `96px` (инициалы), имя, `@ник` (если задан), статус «в сети» / «был(а) недавно», «В Mane Messenger с <месяц год>», число общих чатов. Email собеседника не показывается — это чужие данные.
- Кнопки `32px`: «Написать» (закрывает панель и ставит фокус в композер), «В архив» / «Вернуть из архива», «Удалить переписку» (то же подтверждение, что в 11.6).
- `Avatar.svelte` поддерживает `src` (картинка вместо инициалов), но в M0 изображения не подключены; фото профиля — M2.

### 11.9 Вход, регистрация и автовход

`auth.svelte.ts` хранит `state: checking | guest | authenticated`, `user`, `config`, `error`, `view: login | register | reset`, `notice`, `prefillEmail`. При старте `App.svelte` вызывает `auth_restore()` и показывает полноэкранный скелетон, пока идёт проверка keyring/`me`.

**Вход (`Login.svelte`).** Email, пароль, кнопка «Войти», ссылки «Забыли пароль?» и «Создать аккаунт». Пока запрос идёт — кнопка disabled и спиннер. Ошибки: `invalid_credentials` → «Неверные данные» под паролем; `account_disabled` → «Аккаунт отключён»; `account_deleted` → «Аккаунт удалён»; остальные — общей строкой. Если после восстановления пароля экран открыт заново, над полями стоит «Пароль изменён», а email подставлен из `prefillEmail`. Успех → `authenticated`, текущий интерфейс.

**Регистрация (`Register.svelte`).** Поля email, имя, пароль, повтор пароля; код — если `auth_config.signup_code_required || bootstrap_required || registration === "invite"` (в режиме invite сервер требует инвайт). `auth_config` запрашивается при каждом открытии экрана; до ответа — skeleton, при `registration = "closed"` — плашка «Регистрация закрыта» вместо формы. Локально проверяются email, имя 1–64, пароль 10–128 и совпадение паролей (без запроса). Серверные ошибки: `email_taken` — под email; `invalid_signup_code`/`invalid_invite` — под кодом; `validation_failed` — общей строкой; `registration_closed` — плашкой. Успех → `authenticated` (ядро уже вошло и сохранило токен).

**Восстановление пароля (`ResetPassword.svelte`).** Открывается ссылкой «Забыли пароль?» на форме входа; поля email, код из админки, новый пароль, повтор. Подсказка под кодом: «Код выдаёт администратор, он действует 15 минут и используется один раз». До отправки проверяются email, непустой код, пароль 10–128 и совпадение повтора. `auth_reset_password` → `POST /auth/reset-password` без сессии. Ошибки: `invalid_token` → «Код неверный или истёк, попросите новый» под кодом; `validation_failed` → под полем пароля; остальные — общей строкой. Успех → возврат на вход с подставленным email и сообщением «Пароль изменён»; кнопка «Назад ко входу» доступна всегда.

**Автовход.** `auth_restore` читает токен из keyring и вызывает `me`; `null` — токена нет или 401, тогда экран входа. Ошибка сети оставляет токен в keyring, UI показывает вход с ошибкой соединения. Выход из «Настроек», «Профиля» и dev-меню вызывает `auth_logout`, чистит keyring и возвращает `guest`.

Чаты и сообщения после входа пока мок-данные — реальные `conversations_list`/`messages_page` в M2.

## 12. Адрес сервера

| Источник | Приоритет |
|---|---|
| Переопределение в настройках (`settings.json`, ключ `server_url`) | выше |
| `MM_SERVER_URL`, вшитый при сборке ([[CONTRACT|Контракт]], §13) | ниже, если переопределения нет |

Применение без пересборки:

1. Dev-меню → поле адреса → `settings_set_server_url {url}`.
2. Rust проверяет схему (`http`/`https`), убирает хвостовой `/`, сохраняет в `settings.json`.
3. Если адрес изменился — токен и keyring очищаются, HTTP-клиент пересоздаётся, UI уходит на Login: токен одного сервера другому не подходит. Кэш появится в M2 и будет сбрасываться здесь же.
4. Перезапуск приложения не требуется; пересборка — тоже.

`settings_get.server_url` возвращает действующий адрес, `connected` — результат короткого `health` (2 с).

## 13. Сборка и упаковка

```powershell
cd client
npm ci
npm run build
npx tauri build
```

| Параметр | Значение |
|---|---|
| Артефакт | `client/src-tauri/target/release/bundle/msi/*.msi` |
| Архитектура | x86_64-pc-windows-msvc |
| WebView2 | Evergreen Runtime, в `.msi` не входит; на Windows 11 158 уже установлен |
| Иконки | `32x32.png`, `128x128.png`, `128x128@2x.png`, `icon.ico` (16–256) |
| `productName` | `Mane Messenger` |
| `width/height` | `1100` / `720` по умолчанию |
| `minWidth/minHeight` | `720` / `480` ([[CONTRACT|Контракт]], §12) |
| `resizable` | `true` |
| Адрес сервера | `MM_SERVER_URL` при сборке, переопределяется в настройках (§12) |
| Обновление | только вручную: закрыть клиент, установить новый `.msi` поверх; автообновления в MVP нет |
| Подпись кода | нет: `.msi` не подписан, SmartScreen предупреждает при установке ([[DECISIONS|ADR-026]]) |
| Ожидаемый размер `.msi` | ≤ 15 МБ, фактический замер — в M4 |

Правила:

- Релизная сборка не содержит devtools, `console.log` и маршрута `/admin`.
- CSP из §1.1 включён в релизной конфигурации; сборка без него не выпускается.
- `.msi` собирается на CI ([[TESTING|Тестирование]], §6).
- После установки — ручной чеклист [[TESTING|Тестирование]], §5.

## 14. Открытые вопросы

Открытых вопросов нет.

Закрыто: свои сессии и смена пароля реализуются через `GET /auth/sessions`, `DELETE /auth/sessions/{id}` и `POST /auth/password` ([[CONTRACT|Контракт]], §5), `session.current` помечает текущую, неверный текущий пароль — `400 invalid_password`; подпись `.msi` не делается ([[DECISIONS|ADR-026]]); автозапуск включён по умолчанию; кэш не чистится автоматически и пересоздаётся только при смене адреса сервера; вкладка при старте всегда «Чаты» и не запоминается.
