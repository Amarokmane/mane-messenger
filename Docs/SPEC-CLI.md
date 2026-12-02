---
title: CLI
type: spec
status: draft
tags: [cli, api, testing]
created: 2026-12-02
updated: 2026-12-02
---

# CLI

Соответствует контракту v3.

Командная строка для тестов, автоматизации и работы без UI. Основной потребитель — человек в терминале и агент, которому нужно отправить сообщение или дёрнуть админку по просьбе владельца.

## 1. Назначение и границы

Покрывает: команды, флаги, формат вывода, коды выхода, хранение сессии.

Не покрывает: протокол HTTP ([[SPEC-PROTOCOL|Протокол API]]), серверную логику ([[SPEC-AUTH|Аутентификация]], [[SPEC-ADMIN|Админ-панель]]), локальный кэш (у CLI его нет).

CLI — не отдельная реализация протокола. Он собирается поверх крейта `mm-api`, который используют и Tauri-ядро, и интеграционные тесты. Расхождение поведения CLI и клиента — баг в `mm-api`, а не в CLI.

## 2. Установка

| Что | Где |
|---|---|
| Бинарь | `mm-cli.exe`, собирается из `crates/mm-cli` |
| Windows | `%LOCALAPPDATA%\Programs\ManeMessenger\mm-cli.exe`, каталог в `PATH` |
| Linux (VPS) | `/usr/local/bin/mm-cli` |
| Конфиг сессии | Windows: `%APPDATA%\ManeMessenger\cli-session.json`; Linux: `~/.config/mm-cli/session.json` |

CLI не требует Docker, Node и WebView2. Один файл, статическая линковка.

## 3. Аутентификация

Порядок поиска токена, первый найденный побеждает:

1. `--token <значение>`
2. переменная `MM_TOKEN`
3. файл сессии (`--token-file` или путь по умолчанию)

`login` и `register` сохраняют токен в файл сессии с правами только для владельца (Windows: снято наследование ACL, доступ у текущего пользователя; Linux: `0600`). Токен не печатается в stdout никогда; для отладки есть `--print-token`, который явно это делает.

Файл сессии:

```json
{ "server": "http://localhost:8081", "token": "<43 символа>", "email": "a@b.c", "saved_at": 1735700000000 }
```

`--server` переопределяет адрес из файла на один вызов; `login --server <url>` перезаписывает адрес в файле.

## 4. Глобальные флаги

| Флаг | Смысл |
|---|---|
| `--server <url>` | адрес сервера, по умолчанию из сессии или `MM_SERVER_URL` |
| `--token <t>` | токен на один вызов |
| `--token-file <path>` | альтернативный файл сессии |
| `--json` | машиночитаемый вывод |
| `--quiet` | только результат, без служебных строк |
| `--timeout <сек>` | таймаут запроса, по умолчанию 15 |
| `--confirm-password <pw>` | пароль для `X-Confirm-Password` |
| `--print-token` | разрешить печать токена в stdout |

## 5. Вывод и коды выхода

Человеческий вывод: таблица для списков, одна строка для одиночного объекта, ошибка — `ошибка: <message> (<code>)`.

`--json`:

```json
{"ok":true,"data":{"items":[…]}}
{"ok":true,"data":{…}}
{"ok":false,"error":{"code":"invalid_credentials","message":"…","request_id":"…"}}
```

`watch --json` — исключение: NDJSON, одна строка = один кадр сервера как есть, без обёртки.

| Код | Значение |
|---|---|
| 0 | успех |
| 1 | прочая ошибка |
| 2 | неверные аргументы |
| 3 | не аутентифицирован (`unauthenticated`, `invalid_credentials`) |
| 4 | нет прав (`forbidden`, `confirm_required`, `account_disabled`, `account_deleted`) |
| 5 | не найдено (`not_found`) |
| 6 | лимит (`rate_limited`, `too_many_attempts`) |
| 7 | сеть недоступна, таймаут |

Коды стабильны: на них можно писать скрипты. Новые значения добавляются только в конец.

## 6. Команды

### 6.1 Аккаунт

```
mm-cli config [--json]
mm-cli register --email <e> --password <p> --name <n> [--code <k>]
mm-cli login --email <e> --password <p> [--server <url>]
mm-cli logout
mm-cli me
```

`config` печатает состояние регистрации без авторизации: режим, нужен ли код, создан ли первый аккаунт. Агент использует её, чтобы понять, можно ли регистрироваться и что передавать в `--code`.

`register` сразу сохраняет сессию — отдельный `login` не нужен. Пока в системе нет ни одного пользователя, сервер требует `MM_INVITE` в поле `--code`; после этого действует `MM_REGISTRATION`. Если сервер требует код, а `--code` не передан, CLI печатает подсказку и завершается с кодом 4. При `MM_REGISTRATION=closed` — то же, с текстом ошибки сервера.

### 6.2 Чаты

```
mm-cli conv ls [--limit <n>]
mm-cli conv open --peer <email>
mm-cli send --to <email> --text <текст> [--client-id <ulid>] [--wait delivered|read] [--timeout <с>]
mm-cli send --to <email> --stdin [--wait delivered|read]
mm-cli history --with <email> [--limit <n>] [--before <id>] [--after <id>]
mm-cli read --conv <id> --up-to <id>
mm-cli watch [--conv <id>] [--json]
```

- `conv open` создаёт диалог, если его нет (сервер отвечает 200 на существующий) и печатает `id`.
- `send` возвращает объект сообщения, включая `status`.
- `--client-id` нужен для повторной отправки того же сообщения без дубля; без флага CLI генерирует ULID сам.
- `--stdin` читает текст из потока — для длинных строк и пайпов.
- `--wait` опрашивает `history` не чаще раза в 300 мс до нужного статуса или таймаута; по таймауту — код 1 и текущий статус в выводе.
- `watch` держит WebSocket открытым до `Ctrl+C`; печатает события `message.new`, `message.delivered`, `message.read`, `message.failed`.

### 6.3 Администрирование

Требуют роль `admin`. Мутации требуют `--confirm-password` или `MM_CONFIRM_PASSWORD`.

```
mm-cli admin users [--q <текст>] [--before <id>] [--limit <n>]
mm-cli admin disable <id|email>
mm-cli admin enable <id|email>
mm-cli admin delete <id|email> --confirm-email <email>
mm-cli admin reset-password <id|email>
mm-cli admin sessions [--user <id|email>]
mm-cli admin revoke <session-id>
mm-cli admin invites [--create]
mm-cli admin stats
mm-cli admin audit [--limit <n>] [--before <id>]
```

`admin reset-password` печатает одноразовый токен — единственный случай, когда секрет выводится по замыслу. Дальше его передают человеку и применяют через `POST /auth/reset-password` (в CLI это отдельная команда без сессии, см. §6.4).

`admin invites --create` в режиме `open` возвращает ошибку с пояснением, что инвайты не используются.

### 6.4 Сброс пароля

```
mm-cli password reset --email <e> --token <t> --new-password <p>
```

Работает без сессии. Отзывает все сессии пользователя; текущая сессия CLI, если она была, становится недействительной.

## 7. Рецепты

Проверка, что сервер жив:

```bash
mm-cli --server http://localhost:8081 me
```

Два тестовых аккаунта и обмен:

```bash
mm-cli register --email a@local --password 'test-pass-a' --name A
mm-cli register --email b@local --password 'test-pass-b' --name B
mm-cli send --to b@local --text "ping" --wait delivered --json
```

Проверка доставки без UI (второй терминал):

```bash
mm-cli login --email b@local --password 'test-pass-b'
mm-cli watch --json
```

Админ по просьбе владельца:

```bash
mm-cli admin stats --json
mm-cli admin users --q a@ --json
```

PowerShell: те же команды, кавычки двойные, пайп работает. `mm-cli send --stdin` принимает `Get-Content file.txt | mm-cli send --to b@local --stdin`.

## 8. Ошибки и поведение

| Ситуация | Что делает CLI |
|---|---|
| 401 `unauthenticated` | сообщает «сессия истекла, войдите заново», код 3, файл сессии не удаляет |
| 403 `confirm_required` | «нужен --confirm-password», код 4 |
| 429 | печатает `Retry-After` в секундах, код 6 |
| сеть недоступна | одна строка с адресом, код 7, без ретраев |
| 5xx | печатает `request_id` для поиска в логах, код 1 |

CLI не ретраит автоматически ничего, кроме `--wait`: повтор — осознанное действие вызывающего, иначе скрипт незаметно создаёт дубли.

## 9. Ограничения

- Нет локальной истории: каждый `history` идёт на сервер.
- Нет вложений: только текст, до появления файлов.
- Нет интерактивного режима и TUI: одна команда — один вызов.
- Не хранит пароль: только токен. Пароль для админ-мутаций передаётся каждый раз.

## 10. Открытые вопросы

Нет.
