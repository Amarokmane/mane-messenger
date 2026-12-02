---
title: Протокол API
type: spec
status: draft
tags: [protocol, api, websocket, transport]
created: 2026-12-02
updated: 2026-12-02
---

# Протокол API

Соответствует контракту v3.

Числовые и именованные значения — только из [[CONTRACT|Контракт]] (§5 эндпоинты, §6 форматы, §7 WebSocket, §11 ошибки). Хранение — [[SPEC-DATA|Данные]], пароли/сессии/инвайты — [[SPEC-AUTH|Аутентификация]]. При расхождении верен контракт.

## 1. Назначение и границы

Покрывает: HTTP-эндпоинты `/healthz`, `/readyz` и `/api/v1`, формат тел и ошибок, пагинацию, статусы сообщений, каталог кадров WebSocket, правила совместимости версий.

Не покрывает: схему БД и миграции ([[SPEC-DATA|Данные]]), алгоритмы входа и жизненный цикл сессий ([[SPEC-AUTH|Аутентификация]]), дизайн-токены (§12 контракта), деплой и TLS.

## 2. Общие правила

| Правило | Значение |
|---|---|
| Кодировка | UTF-8, без BOM |
| `Content-Type` запроса с телом | `application/json` |
| `Content-Type` ответа с телом | `application/json; charset=utf-8` |
| Префикс | `/api/v1`; `/healthz` и `/readyz` вне него |
| Обязательный заголовок мутаций | `X-Requested-With: mm` на всех `POST` и `DELETE` |
| Обязательный заголовок админ-мутаций | `X-Confirm-Password: <пароль админа>` на всех `POST`/`DELETE` под `/api/v1/admin/` |
| Тело HTTP-запроса | не более 64 КиБ; больше → `413 payload_too_large` |
| Время в JSON | unix milliseconds, `INTEGER` |
| Идентификаторы | ULID, 26 символов Crockford base32, строкой |
| Тело `204` | отсутствует, `Content-Length: 0` |
| Неизвестные поля в запросе | игнорируются |
| Неизвестные поля в ответе | клиент обязан игнорировать |
| CORS | не включается нигде: заголовков `Access-Control-*` сервер не отдаёт |

`GET /healthz` — liveness, БД не трогает: `200 {"ok":true}`. `GET /readyz` — проверка БД: `200 {"ok":true}` или `503 {"ok":false}`. Ни один из них не требует сессии и не версионируется.

`X-Confirm-Password` — отдельный от CSRF механизм: пароль администратора проверяется на каждом разрушающем запросе, окна доверия нет. Неверный или отсутствующий заголовок → `403 confirm_required`; заголовок не заменяет `X-Requested-With`, нужны оба.

## 3. Аутентификация запросов

Сессия передаётся только cookie `mm_session` (значение — base64url без padding, 43 символа). Заголовка `Authorization` нет. Tauri-клиент выставляет `Cookie` вручную из Rust-ядра.

| Состояние | Ответ |
|---|---|
| Cookie отсутствует | `401 unauthenticated` |
| Cookie есть, `token_hash` не найден | `401 unauthenticated` |
| `sessions.expires_at <= now` | `401 unauthenticated`, строка сессии удаляется |
| Сессия валидна, `users.disabled = 1` | `403 account_disabled`, все сессии пользователя удаляются |
| Сессия валидна, `users.deleted_at` заполнен | `403 account_deleted`, все сессии пользователя удаляются |
| Не админ, не участник беседы, нет `X-Requested-With`, чужой `Origin` | `403 forbidden` |
| Нет или неверен `X-Confirm-Password` | `403 confirm_required` |
| Объект не существует или не принадлежит пользователю | `404 not_found` |
| Неверная пара email/пароль при входе | `401 invalid_credentials` |

`invalid_credentials` относится **только** к `POST /auth/login`. Любая проблема с cookie — `unauthenticated`.

Различие 401 и 403: **401** — «кто ты, неизвестно»; **403** — «кто ты, известно, но действие запрещено» (отключён, удалён, не админ, не подтвердил пароль, чужой Origin). Клиент на 401 очищает сохранённую cookie и показывает экран входа; на 403 показывает причину и не ретраит; на 429 ждёт `Retry-After`.

## 4. Таблица эндпоинтов

| Метод | Путь | Тело запроса | Успех | Возможные ошибки |
|---|---|---|---|---|
| GET | `/healthz` | — | 200 `{"ok":true}` | — |
| GET | `/readyz` | — | 200 `{"ok":true}` | 503 `{"ok":false}` |
| GET | `/api/v1/auth/config` | — | 200 `{auth_config}` | — |
| POST | `/api/v1/auth/register` | `{email,password,display_name,code?}` | 201 `{user}` | 400 `validation_failed`, 400 `invalid_invite`, 403 `registration_closed`, 403 `invalid_signup_code`, 409 `email_taken`, 429 `rate_limited` |
| POST | `/api/v1/auth/login` | `{email,password}` | 200 `{user}` + `Set-Cookie` | 400 `validation_failed`, 401 `invalid_credentials`, 403 `account_disabled`/`account_deleted`, 429 `too_many_attempts` |
| POST | `/api/v1/auth/logout` | — | 204 | 401 `unauthenticated` |
| POST | `/api/v1/auth/reset-password` | `{email,token,new_password}` | 204 | 400 `validation_failed`, 400 `invalid_token` |
| GET | `/api/v1/me` | — | 200 `{user}` | 401 `unauthenticated`, 403 `account_disabled`/`account_deleted` |
| POST | `/api/v1/auth/password` | `{current_password,new_password}` | 204 | 400 `invalid_password`, 400 `validation_failed`, 401, 403 `account_disabled`/`account_deleted` |
| GET | `/api/v1/auth/sessions` | — | 200 `{items:[session]}` | 401, 403 |
| DELETE | `/api/v1/auth/sessions/{id}` | — | 204 | 401, 403, 404 `not_found` |
| GET | `/api/v1/conversations` | — | 200 `{items:[conversation]}` | 401, 403 |
| POST | `/api/v1/conversations` | `{peer_email}` | 201 `{conversation}` / 200 существующий | 400 `validation_failed`, 401, 403, 404 `not_found` |
| GET | `/api/v1/conversations/{id}/messages` | — (`?before=` \| `?after=`, `&limit=50`) | 200 `{items,has_more}` | 400 `invalid_cursor`, 400 `limit_out_of_range`, 401, 403, 404 |
| POST | `/api/v1/conversations/{id}/messages` | `{client_id,body,kind}` | 201 `{message}` / 200 повтор | 400 `validation_failed`, 401, 403, 404 |
| POST | `/api/v1/conversations/{id}/read` | `{up_to}` | 204 | 400 `validation_failed`, 401, 403, 404 |
| WS | `/api/v1/stream` | кадры (§9) | 101 | 401 `unauthenticated`, 403 `account_disabled`/`account_deleted`, 403 `forbidden` |
| GET | `/api/v1/admin/users` | — (`?q=&before=&limit=50`) | 200 `{items,total}` | 400 `invalid_cursor`, 400 `limit_out_of_range`, 401, 403 |
| POST | `/api/v1/admin/users/{id}/disable` | `{disabled:bool}` | 204 | 400 `validation_failed`, 401, 403 `forbidden`/`confirm_required`, 404 |
| POST | `/api/v1/admin/users/{id}/reset-password` | — | 200 `{token,expires_at}` | 401, 403 `forbidden`/`confirm_required`, 404 |
| DELETE | `/api/v1/admin/users/{id}` | `{confirm_email}` | 204 | 400 `validation_failed`, 401, 403 `forbidden`/`confirm_required`, 404 |
| GET | `/api/v1/admin/sessions` | — | 200 `{items:[session]}` | 401, 403 |
| DELETE | `/api/v1/admin/sessions/{id}` | — | 204 | 401, 403 `forbidden`/`confirm_required`, 404 |
| GET | `/api/v1/admin/invites` | — | 200 `{items:[invite]}` | 401, 403 |
| POST | `/api/v1/admin/invites` | — | 201 `{invite}` | 401, 403 `forbidden`/`confirm_required` |
| GET | `/api/v1/admin/stats` | — | 200 `{stats}` | 401, 403 |
| GET | `/api/v1/admin/audit` | — (`?before=&limit=50`) | 200 `{items,has_more}` | 400 `invalid_cursor`, 400 `limit_out_of_range`, 401, 403 |

Сессии не требуют `/healthz`, `/readyz`, `/auth/config`, `/auth/register`, `/auth/login`, `/auth/reset-password`. Все `/api/v1/admin/*` требуют `role = 'admin'`, админ-мутации — ещё и `X-Confirm-Password`. Общий лимит 300 запросов в минуту: ключ — `sessions.id`, для запросов без сессии — IP; превышение → `429 rate_limited` + `Retry-After`.

## 5. Детальный разбор

### 5.1 `GET /readyz`

```json
{"ok":true}
```

503 отдаётся, когда `SELECT 1` к SQLite не проходит. Тело — `{"ok":false}`, без `error`.

### 5.2 `GET /api/v1/auth/config`

Без авторизации, cookie не требуется. 200:

```json
{"registration":"open","signup_code_required":true,"bootstrap_required":false}
```

| Поле | Значение |
|---|---|
| `registration` | `MM_REGISTRATION`: `open` \| `invite` \| `closed` |
| `signup_code_required` | `true`, если задан `MM_SIGNUP_CODE` |
| `bootstrap_required` | `true`, пока в `users` нет ни одной строки: регистрация требует `MM_INVITE` в поле `code` |

Единственный способ клиента узнать, нужен ли код при регистрации: он запрашивает конфиг при открытии формы и рисует поле `code` по `signup_code_required`/`bootstrap_required`. Между запусками значение не кэшируется — оно меняется после регистрации первого пользователя или рестарта сервера. Эндпоинт входит в общий лимит 300/мин с ключом по IP.

### 5.3 `POST /api/v1/auth/register`

```json
{"email":"a@b.c","password":"0123456789","display_name":"A","code":"7K3M9QX2AB4C"}
```

201:

```json
{"user":{"id":"01J8Z0K7Y3Q9F2M4T6R8V0X2C4","email":"a@b.c","display_name":"A",
         "role":"admin","disabled":false,"deleted_at":null,
         "created_at":1735700000000,"last_seen":1735700000000}}
```

Режим задаёт `MM_REGISTRATION`:

| Режим | Поведение |
|---|---|
| `open` (по умолчанию) | регистрация свободная; `code` не нужен, если `MM_SIGNUP_CODE` не задан |
| `open` + `MM_SIGNUP_CODE` | `code` обязателен и должен совпасть с `MM_SIGNUP_CODE`, иначе `403 invalid_signup_code` |
| `invite` | `code` обязателен и является одноразовым инвайтом из `invites`; нет/просрочен/использован → `400 invalid_invite` |
| `closed` | регистрация выключена: `403 registration_closed`, остальные проверки не выполняются |

Порядок проверок на сервере:

1. `MM_REGISTRATION=closed` → `403 registration_closed`.
2. В `users` нет строк → bootstrap: `code` обязан совпасть с `MM_INVITE`, иначе `400 invalid_invite`. Режим и `MM_SIGNUP_CODE` на этом шаге не применяются — иначе роль `admin` досталась бы первому постороннему, нашедшему адрес сервера.
3. Пользователи есть: задан `MM_SIGNUP_CODE` → сверка `code`, иначе `403 invalid_signup_code`; режим `invite` → `code` гасится как инвайт, иначе `400 invalid_invite`; `open` без `MM_SIGNUP_CODE` → `code` не проверяется.
4. `UNIQUE(email)` → `409 email_taken`.
5. Создание пользователя; при `count(users) = 0` — `role = "admin"`, иначе `"user"`.

Лимит 5 попыток в час на IP проверяется до шагов 2–5. Нужен ли полю `code` ввод — клиент узнаёт из `GET /api/v1/auth/config` (§5.2) до отрисовки формы.

- `email` нормализуется (trim + нижний регистр) до проверки UNIQUE и до записи; лимит 254 символа.
- `password` — 10–128 символов, без требований к составу.
- `display_name` — 1–64 символа после trim.
- `code` — 12 символов Crockford base32; сравнивается без учёта регистра, `I`/`L` → `1`, `O` → `0`.
- Первый зарегистрированный получает `role = "admin"`, остальные — `"user"`.
- Cookie не выдаётся: после регистрации клиент вызывает `POST /auth/login`.
- В режиме `invite` инвайт погашается в одной транзакции с созданием пользователя ([[SPEC-AUTH|Аутентификация]], §2): ровно один из конкурентных запросов с одним кодом получает 201, остальные — `400 invalid_invite`.
- Отказ по коду (`invalid_signup_code`, `invalid_invite`) не создаёт пользователя и возвращает `403`/`400` с `request_id`.

Краевые случаи: email, занятый удалённым аккаунтом, тоже даёт `409 email_taken` — `email` при удалении сохраняется. Больше 5 попыток регистрации за час с одного IP → `429 rate_limited` с `Retry-After` (ключ — только IP, email не учитывается); проверка режима и лимита выполняется до создания аккаунта.

### 5.4 `POST /api/v1/auth/login`

```json
{"email":"a@b.c","password":"0123456789"}
```

200 + `Set-Cookie: mm_session=...; HttpOnly; SameSite=Lax; Path=/; Max-Age=2592000`:

```json
{"user":{"id":"01J...","email":"a@b.c","display_name":"A","role":"admin",
         "disabled":false,"deleted_at":null,
         "created_at":1735700000000,"last_seen":1735701730000}}
```

- «Нет такого email» и «неверный пароль» → одинаковый `401 invalid_credentials` с одинаковым временем ответа.
- `disabled = 1` → `403 account_disabled`; `deleted_at` заполнен → `403 account_deleted`. Cookie в обоих случаях не выдаётся, проверка пароля выполняется до проверки состояния.
- 6-я неудачная попытка за 15 мин на пару `IP+email` → `429 too_many_attempts` с `Retry-After`.

### 5.5 `POST /api/v1/auth/logout`

Тело пустое. Удаляет строку сессии по `token_hash` из cookie и отвечает `204` с `Set-Cookie: mm_session=; Max-Age=0; Path=/; HttpOnly; SameSite=Lax`. Повторный вызов с тем же cookie — `401 unauthenticated`.

### 5.6 `POST /api/v1/auth/reset-password`

```json
{"email":"a@b.c","token":"<токен из CLI>","new_password":"новый-пароль-1"}
```

204, тело пустое, cookie не выдаётся. `new_password` — 10–128 символов. Все сессии пользователя отзываются, вход выполняется заново. Неверный, просроченный (TTL 15 мин) или уже использованный токен → `400 invalid_token`, без уточнения причины; токен хранится в `users.reset_token_hash`/`reset_expires_at` и очищается при применении ([[SPEC-AUTH|Аутентификация]], §8).

### 5.7 `GET /api/v1/me`

200 `{user}`. Объект `user` включает `disabled` и `deleted_at`; клиент их не показывает в списке собеседников, но использует для собственного состояния. Обновляет `last_seen`.

### 5.8 `POST /api/v1/auth/password`

```json
{"current_password":"старый-пароль","new_password":"новый-пароль-1"}
```

204, тело пустое, cookie не меняется — текущая сессия остаётся рабочей.

- `current_password` проверяется Argon2id тем же кодом и с тем же семафором, что вход; неверен → `400 invalid_password`, `pass_hash` не меняется, аудит `user.password_reset` с `result = failed`.
- `new_password` — 10–128 символов, те же правила, что при регистрации; вне диапазона → `400 validation_failed`. Совпадение с текущим паролем не запрещено.
- После успешной смены удаляются все сессии пользователя, кроме текущей: `DELETE FROM sessions WHERE user_id = ? AND id <> ?`. Текущая определяется по `token_hash` из cookie запроса.
- Аудит: `user.password_reset`, `result = ok`. Эндпоинт не требует `X-Confirm-Password` — это не админ-операция.

### 5.9 `GET /api/v1/auth/sessions`

Только свои сессии, без параметров и пагинации:

```json
{"items":[{"id":"01J8Z0K7Y3Q9F2M4T6R8V0X2A0","user_id":"01J...","ua":"Tauri/2",
           "ip":"203.0.113.5","created_at":1735700000000,"expires_at":1738292000000,
           "current":true}]}
```

- Выборка: `WHERE user_id = ? AND expires_at > now`, порядок `created_at` по убыванию.
- `current = true` ровно у одной строки — той, чей `token_hash` совпал с хешем cookie текущего запроса; остальные `false`.
- Чужие сессии в ответ не попадают; в админском `GET /admin/sessions` `current` всегда `false` (см. §5.21).

### 5.10 `DELETE /api/v1/auth/sessions/{id}`

204, тело пустое. Удаление ограничено владельцем: `DELETE FROM sessions WHERE id = ? AND user_id = ?`.

- Сессии нет, она чужая или уже истекла → `404 not_found` (не `403`: ответ не раскрывает существование чужой сессии).
- Отзыв текущей сессии разрешён: ответ тот же `204`, клиент после него считает себя разлогиненным и очищает сохранённый токен.
- Требует `X-Requested-With: mm`.

### 5.11 `GET /api/v1/conversations`

```json
{"items":[
  {"id":"01J...","kind":"direct",
   "peer":{"id":"01J...","email":"b@c.d","display_name":"B","role":"user",
           "disabled":false,"deleted_at":null,
           "created_at":1735700000000,"last_seen":1735701740000},
   "last_message":{"id":"01J...","conversation_id":"01J...","sender_id":"01J...",
                   "kind":"text","body":"hi","client_id":"01J...","status":"delivered",
                   "sent_at":1735701000000,"delivered_at":1735701001000,"read_at":null,
                   "failed_at":null,"fail_reason":null},
   "unread":2,"updated_at":1735701001000}
]}
```

- Только беседы, где текущий пользователь есть в `conversation_members`.
- Порядок: `updated_at` по убыванию.
- `last_message` — сообщение с максимальным `id` в беседе, `null` если сообщений нет.
- `unread` — число сообщений с `id > last_read_id` текущего пользователя и `sender_id <> текущего пользователя`.
- `peer` — второй участник `kind = "direct"`; для `kind = "group"` (вне MVP) форма не определена.

### 5.12 `POST /api/v1/conversations`

```json
{"peer_email":"b@c.d"}
```

201 `{conversation}` — новый диалог; 200 `{conversation}` — диалог с этим собеседником уже существует (тело в обоих случаях одинаковое, `last_message = null`, `unread = 0`).

- `peer_email` нормализуется как при регистрации; лимит 254 символа.
- Пользователя нет → `404 not_found`.
- `peer_email` равен email текущего пользователя → `400 validation_failed`.
- Ключ пары: `direct_key = min(id_a, id_b) + ":" + max(id_a, id_b)`, оба ULID в лексикографическом порядке, 53 символа (`UNIQUE` в `conversations`). Один и тот же ключ получается независимо от того, кто создаёт диалог.
- Гонка: два одновременных запроса от обоих участников проходят предварительный `SELECT`, затем один `INSERT` побеждает, второй падает на `UNIQUE direct_key`. Сервер перехватывает нарушение, выбирает существующую беседу и отвечает `200` с ней — клиент не видит ошибки и не создаёт дубль.
- `kind = "group"` ключа не имеет (`NULL`) и через этот эндпоинт не создаётся.

### 5.13 `GET /api/v1/conversations/{id}/messages`

Query: `before` (ULID) **или** `after` (ULID), не оба; `limit` — по умолчанию 50, максимум 100.

```json
{"items":[
  {"id":"01J8Z0K7Y3Q9F2M4T6R8V0X2C4","conversation_id":"01J...","sender_id":"01J...",
   "kind":"text","body":"hello","client_id":"01J...","status":"sent",
   "sent_at":1735700000000,"delivered_at":null,"read_at":null,
   "failed_at":null,"fail_reason":null}
],"has_more":true}
```

- Без курсора — последние `limit` сообщений беседы.
- `before` — строго старше указанного `id` (листание в прошлое), `after` — строго новее (догон после разрыва).
- `items` всегда по `id` возрастанию; `has_more` — есть ли ещё сообщения в направлении курсора (для `before` — `id < min(items.id)`, для `after` — `id > max(items.id)`, без курсора — старше `min(items.id)`).
- Оба курсора сразу, не-ULID, пустая строка → `400 invalid_cursor`.
- `limit < 1` или `> 100` → `400 limit_out_of_range`.
- Не участник → `403 forbidden`; беседы нет → `404 not_found`.

### 5.14 `POST /api/v1/conversations/{id}/messages`

```json
{"client_id":"01J8Z0K7Y3Q9F2M4T6R8V0X2C4","body":"hello","kind":"text"}
```

201 (новое) или 200 (повтор с тем же `client_id`) — тело одинаковое:

```json
{"message":{"id":"01J...","conversation_id":"01J...","sender_id":"01J...",
            "kind":"text","body":"hello","client_id":"01J8Z0K7Y3Q9F2M4T6R8V0X2C4",
            "status":"sent","sent_at":1735701000000,"delivered_at":null,"read_at":null,
            "failed_at":null,"fail_reason":null}}
```

- `client_id` — ULID от клиента, ключ идемпотентности (`UNIQUE`); `id` — ULID от сервера, он же курсор пагинации.
- `kind = "text"`: `body` — строка UTF-8, не более 4096 байт; больше → `400 validation_failed`.
- `kind != "text"`: `body` — base64-строка, сервер хранит декодированные байты в `messages.body BLOB`.
- Повтор с тем же `client_id` возвращает существующее сообщение с кодом 200, дубль не создаётся; гонка двух ретраев разрешается нарушением `UNIQUE` и повторным `SELECT` → 200.
- Обновляет `conversations.updated_at = sent_at` в той же транзакции.
- Получатель удалён (`deleted_at`) или отключён (`disabled = 1`) на момент отправки: сообщение всё равно принимается с `201`, получает `status = "failed"`, `failed_at = now`, `fail_reason = "recipient_deleted"` или `"recipient_disabled"`, и отправителю уходит кадр `message.failed`. Отказ в отправке (`4xx`) в этом случае не возвращается.
- После фиксации рассылает `message.new` участникам, кроме отправителя.

### 5.15 `POST /api/v1/conversations/{id}/read`

```json
{"up_to":"01J8Z0K7Y3Q9F2M4T6R8V0X2C4"}
```

204 без тела.

- Заполняет `read_at = now` у всех сообщений **собеседника** с `id <= up_to`, у которых `read_at IS NULL`; своё сообщение не трогает.
- `conversation_members.last_read_id = up_to`, если `up_to` больше текущего значения; меньшее значение игнорируется.
- Отправляет собеседнику `{"t":"message.read","conversation_id":"01J...","up_to":"01J..."}`.
- `up_to` не ULID или сообщения с таким `id` нет в этой беседе → `400 validation_failed`.
- Повторный вызов с тем же `up_to` — 204 без изменений и без нового события.

### 5.16 WS `/api/v1/stream`

```text
GET /api/v1/stream HTTP/1.1
Upgrade: websocket
Connection: Upgrade
Cookie: mm_session=<43 символа>
Sec-WebSocket-Version: 13
Origin: http://localhost:8081
```

- Cookie валидируется до апгрейда: нет/истекла/отозвана → `401 unauthenticated`, апгрейд не выполняется.
- `disabled = 1` → `403 account_disabled`; `deleted_at` заполнен → `403 account_deleted`.
- `Origin` проверяется по allowlist: origin из `MM_PUBLIC_URL` и `http://localhost:8081`. Отсутствие `Origin` допускается (нативные клиенты). Чужой `Origin` → `403 forbidden` до апгрейда.
- Успех → `101`. Повторный коннект с той же cookie вытесняет предыдущее соединение (оно закрывается с кодом 1000).

### 5.17 `GET /api/v1/admin/users`

Query: `q` (подстрока в `email` или `display_name`, без учёта регистра), `before` (ULID), `limit` (50, максимум 100).

```json
{"items":[{"id":"01J...","email":"a@b.c","display_name":"A","role":"admin",
           "disabled":false,"deleted_at":null,
           "created_at":1735700000000,"last_seen":1735701730000,
           "messages_count":128}],
 "total":2}
```

- `total` — число пользователей, удовлетворяющих `q`, без учёта `limit`/`before`.
- `messages_count` — количество сообщений с `sender_id = users.id`; присутствует только в этом эндпоинте, в объект `user` не входит.
- Порядок: `id` по убыванию; `before` — строго меньше указанного `id`.
- Оба курсора (`before` и мусор) → `400 invalid_cursor`.

### 5.18 `POST /api/v1/admin/users/{id}/disable`

```json
{"disabled":true}
```

204. `true` — `users.disabled = 1` и удаление всех сессий пользователя; `false` — `disabled = 0` (сессии не восстанавливаются). Отключение самого себя → `400 validation_failed`. Нет пользователя → `404 not_found`. Требует `X-Confirm-Password`.

### 5.19 `POST /api/v1/admin/users/{id}/reset-password`

Тело пустое, 200:

```json
{"token":"5f0c1d2e3a4b...","expires_at":1735701900000}
```

Одноразовый токен, TTL 15 мин. Применяется `POST /api/v1/auth/reset-password`. Требует `X-Confirm-Password`; сессии не отзываются до применения токена.

### 5.20 `DELETE /api/v1/admin/users/{id}`

Тело: `{"confirm_email":"a@b.c"}`. 204.

- Пометка удаления: `deleted_at = now`, все сессии удаляются, `email` и `display_name` сохраняются, сообщения остаются у собеседника.
- `confirm_email` не совпадает с email пользователя (после нормализации) → `400 validation_failed`.
- Удаление самого себя → `400 validation_failed`.
- Повторное удаление уже удалённого → `404 not_found`.
- Требует `X-Confirm-Password`.

### 5.21 `GET /api/v1/admin/sessions`

```json
{"items":[{"id":"01J...","user_id":"01J...","ua":"Tauri/2","ip":"203.0.113.5",
           "created_at":1735700000000,"expires_at":1738292000000,"current":false}]}
```

Только действующие сессии (`expires_at > now`), порядок `created_at` по убыванию. Без пагинации — параметров контракт не задаёт. `current` здесь всегда `false`: в админском списке нет «текущей» сессии, признак имеет смысл только в `GET /auth/sessions` (§5.9).

### 5.22 `DELETE /api/v1/admin/sessions/{id}`

204. Отзывает сессию по `id` (ULID): `DELETE FROM sessions WHERE id = ?`. Неизвестный `id` → `404 not_found`. Требует `X-Confirm-Password`.

### 5.23 `GET /api/v1/admin/invites`

```json
{"items":[{"code":"7K3M9QX2AB4C","created_by":"01J...","created_at":1735700000000,
           "expires_at":1736304800000,"used_by":null,"used_at":null}]}
```

Порядок `created_at` по убыванию. Без пагинации.

### 5.24 `POST /api/v1/admin/invites`

201 `{invite}`:

```json
{"invite":{"code":"7K3M9QX2AB4C","created_by":"01J...","created_at":1735700000000,
           "expires_at":1736304800000,"used_by":null,"used_at":null}}
```

`expires_at = created_at + 604800000` (7 суток). Требует `X-Confirm-Password`.

### 5.25 `GET /api/v1/admin/stats`

```json
{"stats":{"uptime_sec":3600,"db_size_bytes":1258291,"ws_connections":2,
          "messages_total":42,"users_total":2,"rss_bytes":41943040}}
```

Ровно шесть полей. `db_size_bytes` — суммарный размер `mm.db`, `mm.db-wal`, `mm.db-shm` (иначе цифра не отражает занятое место при WAL). `ws_connections` — число открытых соединений `/api/v1/stream`. `rss_bytes` — резидентная память процесса.

### 5.26 `GET /api/v1/admin/audit`

Query: `before` (id записи, целое), `limit` (50, максимум 100).

```json
{"items":[{"id":812,"actor_id":"01J...","action":"user.disabled","result":"ok",
           "target":"01J...","ip":"203.0.113.7","at":1735701730000}],"has_more":true}
```

Порядок `id` по убыванию, `has_more` — есть ли записи с `id < min(items.id)`. `before` не целое число → `400 invalid_cursor`.

## 6. Пагинация

| Параметр | Тип | Дефолт | Границы | Нарушение |
|---|---|---|---|---|
| `before` | ULID (`admin/audit`: integer) | нет | валидный id | `400 invalid_cursor` |
| `after` | ULID | нет | валидный ULID | `400 invalid_cursor` |
| `limit` | int | 50 | 1…100 | `400 limit_out_of_range` |

`before` и `after` взаимоисключающи: оба сразу → `400 invalid_cursor`. `after` есть только у `GET /conversations/{id}/messages`; `admin/users` и `admin/audit` используют `before`.

Почему курсор по ULID, а не offset:

1. `WHERE conversation_id = ? AND id < ? ORDER BY id DESC LIMIT ?` — один проход по индексу `messages(conversation_id, id DESC)`, без сканирования.
2. Поток вставляет новые сообщения постоянно; `OFFSET` сдвигает страницы, клиент пропускает или дублирует строки. Курсор от позиции не зависит.
3. `has_more` — проверка `SELECT 1 … LIMIT 1`, без `COUNT(*)`.
4. ULID сортируется по времени вставки, поэтому `ORDER BY id` заменяет `ORDER BY sent_at` и отдельный индекс по времени.

## 7. Отправка сообщений — только POST

Сообщение попадает в историю исключительно через `POST /api/v1/conversations/{id}/messages`. WebSocket не принимает сообщений: кадры клиент→сервер — `hello`, `delivered`, `typing`, `ping`, `pong`.

Причины:

- **Ретраи.** У POST есть явный ответ (201/200) и ключ `client_id`; кадр WS в мёртвое соединение теряется без ошибки и подтверждения.
- **Один путь записи.** Валидация, лимиты, аудит и идемпотентность реализованы в одном месте.
- **Лёгкий сервер.** WS — односторонний канал событий, запись — HTTP-хендлер с транзакцией.
- **Диагностика.** Ответ попадает в лог с `request_id`.

Следствие: клиент держит `outbox` ([[SPEC-DATA|Данные]], §5) и шлёт очередь последовательно до 201/200.

## 8. Статусы сообщений

| Статус | Поле | Кто ставит | Когда | Что видит отправитель |
|---|---|---|---|---|
| `sending` | — (только клиент) | клиент | сообщение в `outbox`, в API не приходит | «отправляется», без галочек |
| `sent` | `sent_at` | сервер | `INSERT` при POST, `sent_at = now` | одна галочка после 201/200 |
| `delivered` | `delivered_at` | сервер по кадру клиента `delivered` | получатель прислал `{"t":"delivered","ids":[...]}` | вторая галочка, событие `message.delivered` |
| `read` | `read_at` | сервер по `POST /conversations/{id}/read` | получатель открыл беседу | «прочитано», событие `message.read` |
| `failed` | `failed_at`, `fail_reason` | сервер при отправке | получатель удалён (`recipient_deleted`) или отключён (`recipient_disabled`) на момент отправки | «не доставлено», событие `message.failed` |

`status` в объекте `message` — вычисляемое поле, в БД не хранится. Приоритет: `failed → read → delivered → sent`. `sending` существует только в outbox клиента и в API не встречается.

Правила:

- `failed` ставит сервер, только когда получатель уже удалён или отключён в момент `POST`; сообщение при этом принимается с `201`, а не отклоняется. `failed` не выводится из пустого `delivered_at` — иначе старое непрочитанное сообщение выглядело бы недоставленным.
- `failed_at` и `fail_reason` заполняются вместе и только один раз; повтор с тем же `client_id` возвращает сообщение с прежним `failed`.
- `delivered_at` ставится **только** кадром `delivered`. Серверное «записал кадр в сокет» статусом не является.
- Офлайн-получатель после догона истории (`?after=`) отправляет `delivered` со списком полученных `id` при следующем подключении.
- `delivered_at` и `read_at` заполняются только при `IS NULL`; повторные подтверждения не перезаписывают время.
- Порядок статусов при офлайне не гарантирован: `read_at` может быть заполнен раньше `delivered_at`, если клиент не прислал подтверждение. Отдельного восстановления `delivered_at` нет.
- Приоритет отображения важнее хронологии: сообщение с `failed_at` показывается как `failed`, даже если позже пришёл `read`.

## 9. WebSocket

### 9.1 Каталог кадров

| `t` | Направление | Поля | Смысл |
|---|---|---|---|
| `hello` | клиент → сервер | `last_seen_id` (ULID или `null`) | первый кадр; последний известный `id` сообщения |
| `delivered` | клиент → сервер | `ids[]` (ULID) | подтверждение получения устройством |
| `typing` | клиент → сервер | `conversation_id` | «печатает» |
| `ping` | оба | — | keepalive, каждые 25 с |
| `pong` | оба | — | ответ на `ping` |
| `hello` | сервер → клиент | `user_id`, `server_time` | подтверждение коннекта |
| `message.new` | сервер → клиент | `message` | новое сообщение в беседе |
| `message.delivered` | сервер → клиент | `conversation_id`, `ids[]` | собеседник подтвердил получение |
| `message.read` | сервер → клиент | `conversation_id`, `up_to` | собеседник прочитал до `up_to` |
| `message.failed` | сервер → клиент | `conversation_id`, `id`, `reason` | сообщение не доставлено: получатель удалён или отключён |
| `presence` | сервер → клиент | `user_id`, `online` | доступность собеседника |
| `typing` | сервер → клиент | `conversation_id`, `user_id` | собеседник печатает |

Примеры:

```json
{"t":"hello","last_seen_id":"01J8Z0K7Y3Q9F2M4T6R8V0X2C4"}
{"t":"delivered","ids":["01J8Z0K7Y3Q9F2M4T6R8V0X2C4","01J8Z0K7Y3Q9F2M4T6R8V0X2C5"]}
{"t":"typing","conversation_id":"01J..."}
{"t":"ping"}
{"t":"pong"}
{"t":"hello","user_id":"01J...","server_time":1735700000000}
{"t":"message.new","message":{"id":"01J...","conversation_id":"01J...","sender_id":"01J...","kind":"text","body":"hi","client_id":"01J...","status":"sent","sent_at":1735701000000,"delivered_at":null,"read_at":null,"failed_at":null,"fail_reason":null}}
{"t":"message.delivered","conversation_id":"01J...","ids":["01J..."]}
{"t":"message.read","conversation_id":"01J...","up_to":"01J..."}
{"t":"message.failed","conversation_id":"01J...","id":"01J...","reason":"recipient_deleted"}
{"t":"presence","user_id":"01J...","online":false}
{"t":"typing","conversation_id":"01J...","user_id":"01J..."}
```

Формат кадра — один JSON-объект с обязательным полем `t`. У `ping` и `pong` других полей нет; серверный `hello` несёт `user_id` и `server_time`, клиент обязан игнорировать неизвестные поля. Кадр больше 64 КиБ → сервер закрывает соединение с кодом `1009`; больше 20 кадров в секунду → `1008`. Оба случая — нарушение лимита, а не ошибка протокола: клиент переподключается по backoff.

### 9.2 Обработка `delivered`

- Сервер обновляет только сообщения, где `sender_id <> отправителя кадра`, пользователь состоит в беседе и `delivered_at IS NULL`.
- `ids`, которых нет или которые уже доставлены, игнорируются — кадр идемпотентен.
- Отправителям этих сообщений уходит `message.delivered` с теми же `ids`.

### 9.3 Порядок событий

- В пределах соединения сервер пишет кадры последовательно; `message.new` одной беседы — по возрастанию `id`.
- Между беседами порядок не гарантирован.
- `message.delivered`/`message.read` могут прийти раньше `message.new` при реконнекте; клиент применяет их как монотонные обновления.
- `presence` и `typing` — подсказки, восстанавливать по ним состояние нельзя.

### 9.4 Пинг и смерть соединения

- Обе стороны шлют `ping` каждые 25 с и отвечают `pong`.
- 60 с без единого кадра в любую сторону → соединение считается мёртвым и закрывается.
- Любой кадр (включая `pong`, `typing`) продлевает таймер.

### 9.5 Догон после разрыва

1. Клиент подключается, отправляет `hello` с `last_seen_id` (последний `id` в кэше).
2. Запрашивает пропущенное: `GET /api/v1/conversations/{id}/messages?after=<last_seen_id>&limit=100`, повторяя, пока `has_more`.
3. Применяет `messages`/`conversations` из REST, затем отправляет `delivered` с `ids` полученных сообщений.
4. Сервер очередь событий не хранит: всё, что не попало в соединение, восстанавливается только через REST.

### 9.6 Переподключение

```text
base = min(30, 2^n) секунд, n = 0,1,2,3,4,5 → 1,2,4,8,16,30
delay = base * (1 + U(-0.2, 0.2))   // jitter ±20%, равномерно
```

`n` сбрасывается после успешного `hello`. При `401` переподключение останавливается до нового входа. Попытки не прекращаются.

### 9.7 Дубли

| Кадр | Правило |
|---|---|
| `message.new` | upsert по `id`; `client_id UNIQUE` отсекает дубль собственного сообщения |
| `message.delivered` | объединение `ids`; `delivered_at` не перезаписывается |
| `message.read` | применить, только если `up_to` больше сохранённого |
| `presence`, `typing` | побеждает последнее значение |
| `hello` | повторный `hello` игнорируется |

## 10. Коды ошибок

Формат:

```json
{"error":{"code":"unauthenticated","message":"session expired","request_id":"01J..."}}
```

| Код | HTTP | Когда | Что делает клиент |
|---|---|---|---|
| `validation_failed` | 400 | поле отсутствует, пустое, вне лимитов или не совпадает (`confirm_email`) | показывает текст, не ретраит |
| `invalid_invite` | 400 | код неверный, просрочен, использован | просит другой код |
| `invalid_token` | 400 | токен сброса пароля неверен, просрочен или использован | просит новый токен у админа |
| `invalid_cursor` | 400 | `before` и `after` одновременно или мусор вместо ULID | сбрасывает курсор, повторяет без него |
| `limit_out_of_range` | 400 | `limit` вне 1–100 | повторяет с 50 |
| `payload_too_large` | 413 | тело запроса больше 64 КиБ | не ретраит, показывает «слишком большое сообщение» и предлагает сократить текст |
| `invalid_credentials` | 401 | только вход: нет такого email или неверный пароль | показывает «неверные данные», форму не блокирует |
| `invalid_password` | 400 | смена пароля: текущий пароль неверен | подсвечивает поле и просит повторить, сессии не трогает |
| `unauthenticated` | 401 | нет cookie, сессия истекла или отозвана | очищает cookie, экран входа; переподключение WS прекращает |
| `forbidden` | 403 | нет прав, нет `X-Requested-With`, чужой Origin | показывает ошибку, не ретраит |
| `confirm_required` | 403 | нет или неверен `X-Confirm-Password` | спрашивает пароль админа и повторяет запрос |
| `account_disabled` | 403 | `disabled = 1` | «аккаунт отключён», вход не предлагает |
| `account_deleted` | 403 | `deleted_at` заполнен | «аккаунт удалён», вход не предлагает |
| `registration_closed` | 403 | `MM_REGISTRATION=closed` | скрывает форму регистрации, показывает «регистрация закрыта» |
| `invalid_signup_code` | 403 | задан `MM_SIGNUP_CODE`, а `code` не совпал | просит код заново, поле не блокирует |
| `not_found` | 404 | объекта нет или он не принадлежит пользователю | убирает объект из UI |
| `email_taken` | 409 | регистрация на занятый email | предлагает войти |
| `too_many_attempts` | 429 | лимит входа 5/15 мин, с `Retry-After` | блокирует форму до истечения |
| `rate_limited` | 429 | общий лимит 300/мин на сессию и лимит регистрации 5/час на IP, с `Retry-After` | пауза, затем повтор |
| `internal` | 500 | непредвиденная ошибка, детали только в лог | ретрай с backoff, `request_id` в лог |

`request_id` — ULID, есть в каждом ответе с ошибкой и совпадает с полем лога `tracing`. `message` — английский, стабильный, без деталей реализации. Тело 429 всегда содержит `Retry-After` в секундах.

## 11. Лимиты

| Параметр | Значение |
|---|---|
| `email` | 254 символа |
| `display_name` | 1–64 символа |
| `password` | 10–128 символов |
| `text` сообщение | 4096 байт UTF-8 |
| HTTP-тело запроса | 64 КиБ → `413 payload_too_large` |
| WS-фрейм | 64 КиБ → закрытие `1009`; более 20 кадров/с → закрытие `1008` |
| Вход | 5 попыток / 15 мин на `IP+email` → `429 too_many_attempts` |
| Регистрация | 5 попыток / час на `IP` → `429 rate_limited` |
| Общий лимит | 300 запросов / мин на сессию → `429 rate_limited` |
| WS ping | 25 с |
| Смерть соединения | 60 с без кадров |
| Страница | 50, максимум 100 |
| SQLite `busy_timeout` | 5000 мс |

Общий лимит 300/мин покрывает все `/api/v1`, включая `/auth/config` и `/auth/register`; ключ — `sessions.id`, для запросов без сессии — IP. `/healthz` и `/readyz` вне лимита, WS-кадры не считаются. Лимит регистрации считается по IP без учёта email — иначе подбор кода шёл бы с нового ключа на каждый адрес; в режиме `open` без `MM_SIGNUP_CODE` это единственная защита от массового создания аккаунтов. Все ответы 429 содержат `Retry-After`.

## 12. Версионирование

- `/v1` — мажорная версия: пути, обязательные поля, семантика кодов. Внутри `/v1` не меняются.
- Без смены версии: новое необязательное поле в запросе, новое поле в ответе, новый кадр WS, новый эндпоинт, расширение диапазона `limit`.
- Требует `/v2`: удаление/переименование поля, смена типа, смена смысла кода, изменение идемпотентности, смена формата `id`.
- `/v2` живёт параллельно `/v1` на том же сервере и той же БД; различается только сериализация.
- Клиент обязан игнорировать неизвестные поля, кадры и коды ошибок.

