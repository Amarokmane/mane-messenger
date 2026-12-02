---
title: Аутентификация
type: spec
status: draft
tags: [auth, security, sessions, invites]
created: 2026-12-02
updated: 2026-12-02
---

# Аутентификация

Соответствует контракту v3.

Аккаунты, инвайты, вход, сессии, CSRF, лимиты. Параметры — из [[CONTRACT|Контракт]] (§3 роли, §4 транспорт, §9 аутентификация, §14 лимиты). Схема — [[SPEC-DATA|Данные]], коды ответов — [[SPEC-PROTOCOL|Протокол API]].

## 1. Модель аккаунта

| Поле | Тип | Правило |
|---|---|---|
| `id` | TEXT ULID | генерирует сервер при регистрации |
| `email` | TEXT | trim + нижний регистр; UNIQUE; ≤ 254 символов; содержит `@`; при удалении сохраняется |
| `pass_hash` | TEXT | PHC-строка Argon2id; открытый пароль не хранится и не логируется |
| `display_name` | TEXT | 1–64 символа после trim; при удалении сохраняется |
| `role` | TEXT | `admin` \| `user`; первый зарегистрированный — `admin` |
| `disabled` | INTEGER | 0 \| 1, по умолчанию 0 |
| `deleted_at` | INTEGER NULL | заполняется при удалении; аккаунт необратимо закрыт |
| `created_at` | INTEGER | unix ms |
| `last_seen` | INTEGER NULL | обновляется при обращении и WS-присутствии |

Нормализация email выполняется один раз, при регистрации и входе, до любых `SELECT`/`INSERT`: `"  Bob@Example.COM "` → `"bob@example.com"`. Второй аккаунт на тот же email после смены регистра невозможен — `UNIQUE` по нормализованному значению.

Что видит другой пользователь: объект `user` — `id`, `email`, `display_name`, `role`, `disabled`, `deleted_at`, `created_at`, `last_seen`. Email собеседника виден (по нему создаётся беседа). В клиентском списке собеседников `disabled` и `deleted_at` не отображаются; `deleted_at` используется для отметки «аккаунт удалён» вместо имени в истории.

Пароль: 10–128 символов UTF-8, без требований к составу, пробелы по краям не обрезаются.

Регистрация самостоятельная, ограничение задаётся режимом `MM_REGISTRATION` (§2). Восстановление доступа — только вручную: админ выдаёт reset-токен в панели или CLI (§8); отправки писем нет.

## 2. Регистрация

Режим задаёт `MM_REGISTRATION` (контракт §13), код доступа — необязательное поле `code`:

| `MM_REGISTRATION` | `MM_SIGNUP_CODE` | Что требуется | Отказ |
|---|---|---|---|
| `open` (по умолчанию) | не задан | ничего; `code` игнорируется | — |
| `open` | задан | `code` = `MM_SIGNUP_CODE` | `403 invalid_signup_code` |
| `invite` | не важен | `code` = одноразовый инвайт из `invites` | `400 invalid_invite` |
| `closed` | не важен | регистрация запрещена | `403 registration_closed` |

Таблица режимов действует только после появления первого пользователя. Пока `users` пуста, действует bootstrap: `code` обязан совпасть с `MM_INVITE`, а `MM_REGISTRATION=open|invite` и `MM_SIGNUP_CODE` не применяются — проверяется только `closed`.

Порядок проверок:

1. `MM_REGISTRATION=closed` → `403 registration_closed`; дальше ничего не выполняется, включая bootstrap.
2. В `users` нет строк → bootstrap: `code` обязан совпадать с `MM_INVITE` (12 символов, без учёта регистра), иначе `400 invalid_invite`. Режим `open`/`invite` и `MM_SIGNUP_CODE` на этом шаге не применяются: иначе роль `admin` досталась бы первому постороннему, нашедшему адрес сервера.
3. Пользователи есть: если задан `MM_SIGNUP_CODE` — `code` сверяется с ним, иначе `403 invalid_signup_code`; в режиме `invite` — `code` проверяется как одноразовый инвайт, иначе `400 invalid_invite`; в режиме `open` без `MM_SIGNUP_CODE` проверки кода нет.
4. `UNIQUE(email)` → `409 email_taken`.
5. Создание пользователя; счётчик `users` = 0 → `role = 'admin'`, иначе `'user'`.

Лимит 5 попыток в час на IP проверяется до шагов 2–5 и считается по всем исходам, кроме успешной регистрации (`429 rate_limited` + `Retry-After`).

Успешный bootstrap погашает строку `invites` с кодом `MM_INVITE` (`used_by` = новый админ), чтобы аудит `invite.used` соответствовал фактическому входу.

Клиент не угадывает состояние: `GET /api/v1/auth/config` отдаёт `registration`, `signup_code_required` и `bootstrap_required`; поле кода показывается, если `signup_code_required` или `bootstrap_required` истинны. Порядок серверных проверок от наличия эндпоинта не зависит — конфиг только для UI.

Транзакция `BEGIN IMMEDIATE`:

```sql
BEGIN IMMEDIATE;
SELECT count(*) FROM users;                       -- 0 → role = 'admin'
INSERT INTO users (id, email, pass_hash, display_name, role, created_at)
VALUES (?1, ?2, ?3, ?4, ?5, ?6);

-- только при MM_REGISTRATION = 'invite':
UPDATE invites SET used_by = ?1, used_at = ?7
 WHERE code = ?8 AND used_by IS NULL AND (expires_at IS NULL OR expires_at > ?7);
-- rows_affected = 1 → COMMIT; иначе ROLLBACK и 400 invalid_invite

COMMIT;
```

- Общий код (`MM_SIGNUP_CODE`) сверяется с полем `code` до вставки, без учёта регистра; он не одноразовый и в `invites` не хранится.
- В режиме `invite` гонка двух запросов с одним кодом разрешается `UPDATE … WHERE used_by IS NULL`: первый получает `rows_affected = 1`, второй — 0 → `ROLLBACK` и `400 invalid_invite`. Ровно один успех.
- В режимах `open` и `closed` таблица `invites` при регистрации не читается и не изменяется.

| Ситуация | Ответ |
|---|---|
| Успех | `201 {user}` |
| `MM_REGISTRATION=closed` | `403 registration_closed` |
| `MM_SIGNUP_CODE` задан, `code` отсутствует или не совпал | `403 invalid_signup_code` |
| Режим `invite`: кода нет, он просрочен или использован | `400 invalid_invite` |
| Email занят (`UNIQUE`, в том числе удалённым аккаунтом) | `409 email_taken` |
| Пароль вне 10–128, пустой `display_name`, email без `@` или длиннее 254 | `400 validation_failed` |
| Больше 5 попыток за час с одного IP | `429 rate_limited` |

Отдельный `SELECT` занятости email перед `INSERT` не делается: между ними окно гонки, источник правды — ошибка `UNIQUE`. Cookie регистрация не выдаёт, клиент входит через `POST /auth/login`. Первый зарегистрированный получает `role = 'admin'`; проверка `count(*)` идёт в той же транзакции `BEGIN IMMEDIATE`, поэтому двух первых админов быть не может.

В режиме `open` без `MM_SIGNUP_CODE` лимит 5/час на IP — единственная защита от массового создания аккаунтов; если сервер открыт наружу, `MM_SIGNUP_CODE` или `MM_REGISTRATION=invite` включаются намеренно.

## 3. Вход

Argon2id (контракт §9, менять только через `DECISIONS`):

| Параметр | Значение |
|---|---|
| Память `m` | 65536 КиБ (64 МиБ) |
| Итерации `t` | 3 |
| Параллелизм `p` | 1 |
| Соль | 16 байт CSPRNG |
| Хеш | 32 байта, `v=19`, формат PHC `$argon2id$v=19$m=65536,t=3,p=1$<salt>$<hash>` |
| Одновременных проверок | не более 2 (семафор) |

Семафор на 2 проверки: каждая занимает 64 МиБ, на VPS с 2 ГБ и `MemoryMax` третья параллельная проверка приводит к OOM. Запросы сверх двух ждут в очереди, а не отклоняются.

Выравнивание времени ответа:

1. Ровно один `verify` на запрос: по `pass_hash` найденного пользователя либо по dummy-строке, сгенерированной при старте с теми же параметрами.
2. «Нет такого email» и «неверный пароль» дают одинаковое время и одинаковый ответ.
3. Ранних выходов до `verify` нет: лимит проверяется одинаково для любого введённого email.

Ответ на неверные данные — всегда `401 invalid_credentials`, `message = "invalid email or password"`. Код `invalid_credentials` используется только здесь.

Порядок проверок: лимит → нормализация → поиск → `verify` (реальный или dummy) → `disabled` → `deleted_at`. `disabled = 1` → `403 account_disabled`, `deleted_at` заполнен → `403 account_deleted`; оба только после успешной проверки пароля, иначе состояние аккаунта раскрывалось бы без пароля. В обоих случаях cookie не выдаётся.

Успех: новая строка `sessions`, `Set-Cookie`, `last_seen = now`, аудит `auth.login_succeeded` с `result = ok`.

## 4. Сессии

### 4.1 Токен и запись

| Свойство | Значение |
|---|---|
| `sessions.id` | ULID, генерирует сервер; адресация в админке — по нему |
| Значение cookie | 32 случайных байта CSPRNG, base64url без padding → 43 символа |
| `sessions.token_hash` | `SHA-256` от значения токена, 32 байта, `UNIQUE` |
| Поиск при запросе | `SHA-256(cookie)` → `WHERE token_hash = ?` (по уникальному индексу) |
| `expires_at` | `created_at + 2592000000` (30 суток) |
| `ua`, `ip` | из `User-Agent` и адреса соединения (с учётом `MM_TRUST_PROXY`) |

Открытый токен на диск не попадает: в БД только хеш. Сравнение токенов в приложении отсутствует — валидность определяется наличием строки. `id` нужен только для админских операций и не является секретом.

### 4.2 Cookie

| Атрибут | Значение |
|---|---|
| `Name` | `mm_session` |
| `Value` | 43 символа base64url |
| `HttpOnly` | да |
| `SameSite` | `Lax` |
| `Path` | `/` |
| `Max-Age` | `2592000` |
| `Secure` | `MM_COOKIE_SECURE=true`; в dev `false` |
| `Domain` | не выставляется (host-only) |

Tauri: Rust-ядро принимает `Set-Cookie`, сохраняет значение в Credential Manager и отправляет заголовок `Cookie` вручную; UI в HTTP не ходит. CORS не включается.

### 4.3 Продление

- При валидном запросе, если `expires_at - now < 29 суток`, сервер ставит `expires_at = now + 30 суток` и повторяет `Set-Cookie` с `Max-Age=2592000`.
- Отдельного `renewed_at` нет: продление всегда ставит ровно 30 суток, поэтому условие `< 29 суток` эквивалентно «прошло больше 24 ч» — продление не чаще раза в 24 ч по построению.
- Просроченная сессия удаляется при обращении, ответ `401 unauthenticated`.

### 4.4 Отзыв

| Действие | SQL |
|---|---|
| `POST /auth/logout` | `DELETE FROM sessions WHERE token_hash = ?` + `Set-Cookie` с `Max-Age=0` |
| `DELETE /auth/sessions/{id}` | `DELETE FROM sessions WHERE id = ? AND user_id = ?`; `0` строк → `404 not_found` |
| `DELETE /admin/sessions/{id}` | `DELETE FROM sessions WHERE id = ?` |
| Смена своего пароля | `DELETE FROM sessions WHERE user_id = ? AND id <> ?` (текущая остаётся) |
| Отключение аккаунта | `DELETE FROM sessions WHERE user_id = ?` |
| Удаление аккаунта | `DELETE FROM sessions WHERE user_id = ?` |
| Смена пароля по токену | `DELETE FROM sessions WHERE user_id = ?` |

Просроченные строки удаляются лениво при обращении и пачкой при старте: `DELETE FROM sessions WHERE expires_at <= ?`.

### 4.5 Рестарт и число сессий

Сессии живут в `sessions`, рестарт сервера их не рвёт: секрета подписи нет, отзыв при старте не выполняется. Сервер не ограничивает число строк на пользователя; MVP-клиент держит одно устройство (контракт §3), а `GET /admin/sessions` показывает все действующие сессии для ручного отзыва.

## 5. CSRF

1. **`SameSite=Lax`** — браузер не прикладывает cookie к cross-site `POST`/`DELETE`; чужой сайт получает `401 unauthenticated`.
2. **`X-Requested-With: mm`** — кастомный заголовок нельзя выставить HTML-формой и нельзя отправить cross-origin без CORS-preflight, а CORS сервер не включает нигде.

Мутаций через `GET` нет, top-level навигация `Lax` пропускает только GET — этого достаточно для SPA на том же origin.

WebSocket: браузер не применяет SameSite к handshake, поэтому `Origin` проверяется отдельно — allowlist из `MM_PUBLIC_URL` и `http://localhost:8081`, отсутствие `Origin` допускается (нативные клиенты). Чужой `Origin` → `403 forbidden` до апгрейда.

`X-Confirm-Password` — не CSRF-механизм: это подтверждение личности администратора для разрушающих операций. Он не заменяет `X-Requested-With`, нужны оба заголовка.

CORS выключен полностью: заголовков `Access-Control-*` сервер не отдаёт, поэтому cross-origin запрос с `X-Requested-With` не проходит preflight и не доходит до сервера.

## 6. Лимиты

| Лимит | Значение | Ответ |
|---|---|---|
| Вход | 5 попыток / 15 мин на `IP+email` | `429 too_many_attempts` + `Retry-After` |
| Регистрация | 5 попыток / час на `IP` | `429 rate_limited` + `Retry-After` |
| Общий | 300 запросов / мин на сессию | `429 rate_limited` + `Retry-After` |
| Argon2 | 2 одновременные проверки | ожидание в очереди |

Счётчики — в памяти процесса: `Mutex<HashMap<Key, Counter>>`, окно фиксированное (900000 мс для входа, 3600000 мс для регистрации, 60000 мс для общего лимита), `Retry-After` = секунды до конца окна.

Ключ входа — `IP + "\|" + normalized_email`. Без email один атакующий блокировал бы вход владельцу, зная только IP; пара ограничивает перебор конкретной учётки. Успешный вход удаляет ключ.

Ключ регистрации — `IP` без email: иначе подбор кода доступа шёл бы с новым ключом на каждый введённый адрес. Учитываются все попытки, включая неудачные (неверный код, занятый email), но не успешная регистрация. В режиме `open` без `MM_SIGNUP_CODE` этот лимит — единственная защита от массового создания аккаунтов.

Ключ общего лимита — `sessions.id`; для запросов без сессии (`/auth/config`, `/auth/register`, `/auth/login`, `/auth/reset-password`) — IP. Лимит покрывает все `/api/v1`; `/healthz` и `/readyz` вне него, WS-кадры не считаются.

Рестарт: счётчики теряются, лимит обнуляется. Приемлемо — основной барьер это стоимость Argon2id и семафор на 2 проверки, а не счётчик.

Distributed-обход: N адресов дают 5N попыток входа. Ограничение — один инстанс, общего хранилища счётчиков нет; семафор Argon2 не даёт выесть память параллельными проверками.

IP берётся из `ConnectInfo`. При `MM_TRUST_PROXY=true` используется первый адрес `X-Forwarded-For`; при `false` заголовок игнорируется. Включать только когда сервер стоит за прокси, иначе лимит обходится подделкой заголовка.

## 7. Инвайты

Инвайты применяются в двух случаях: bootstrap (пока `users` пуста, `code` обязан совпасть с `MM_INVITE`) и режим `MM_REGISTRATION=invite` (поле `code` — одноразовый код из `invites`). В режимах `open` и `closed` после появления первого пользователя таблица при регистрации не читается; созданные инвайты остаются неиспользованными до переключения режима.

| Свойство | Значение |
|---|---|
| Алфавит | Crockford base32 `0123456789ABCDEFGHJKMNPQRSTVWXYZ` (нет `I`, `L`, `O`, `U`) |
| Длина | 12 символов = 60 бит энтропии |
| Генерация | 8 байт CSPRNG → 60 бит → base32 |
| Срок | `expires_at = created_at + 604800000` (7 суток) |
| Одноразовость | `UPDATE … WHERE used_by IS NULL AND (expires_at IS NULL OR expires_at > now)`; `rows_affected = 0` → `400 invalid_invite` |
| Кто создаёт | только `admin`, `POST /admin/invites`, с `X-Confirm-Password` |
| Ввод | trim, верхний регистр; `I`,`L` → `1`, `O` → `0` |

Стартовый `MM_INVITE`:

- Обязателен (контракт §13): отсутствует или не 12 символов после нормализации → сервер не стартует.
- При старте, если кода нет в `invites`: `INSERT INTO invites (code, created_by, created_at, expires_at) VALUES (?, NULL, now, NULL)` — бессрочный инвайт без автора.
- Действует, пока не использован, в том числе после рестарта: повторная вставка не выполняется, использованный код (`used_by NOT NULL`) не перевыпускается, сервер пишет `warn`.
- После регистрации первого пользователя строка остаётся с `used_by` = первый админ.

## 8. Сброс пароля

Выдача токена — CLI на сервере, применение — HTTP.

```text
mm-server reset-password <email>
```

CLI генерирует 32 байта CSPRNG, кладёт `SHA-256` токена в `users.reset_token_hash`, `reset_expires_at = now + 900000` и печатает в stdout одну строку без баннера — значение токена (43 символа base64url); секрет не пишется в лог и не хранится в БД открытым.

Применение:

```http
POST /api/v1/auth/reset-password
Content-Type: application/json

{"email":"a@b.c","token":"<токен>","new_password":"новый-пароль-1"}
```

204, cookie не выдаётся. Условия:

| Свойство | Значение |
|---|---|
| Хранение | `users.reset_token_hash` (SHA-256, hex), `users.reset_expires_at`; отдельной таблицы нет |
| TTL | 15 мин от выдачи |
| Одноразовость | при успехе оба поля очищаются (`NULL`) в той же транзакции |
| Сверка | `email` + SHA-256 присланного токена с `reset_token_hash`, затем проверка `reset_expires_at > now` |
| Пароль | 10–128 символов, перезаписывает `pass_hash` |
| Сессии | все отзываются: `DELETE FROM sessions WHERE user_id = ?` |
| Аудит | `auth.reset_requested` (выдача), `auth.reset_completed` и `user.password_reset` (применение) |

Неверный, просроченный, использованный токен или неизвестный email → `400 invalid_token`, без уточнения причины. Токен не действует на другой email. Новая выдача перезаписывает прежнюю пару полей — действующим остаётся только последний токен. Токен выдаётся и через админку: `POST /admin/users/{id}/reset-password` → `{token,expires_at}`, с `X-Confirm-Password`.

## 9. Смена своего пароля и свои сессии

### 9.1 `POST /api/v1/auth/password`

```json
{"current_password":"старый-пароль","new_password":"новый-пароль-1"}
```

Порядок проверок:

1. Сессия валидна (иначе `401 unauthenticated`); `disabled = 1` → `403 account_disabled`, `deleted_at` → `403 account_deleted`.
2. `new_password` — 10–128 символов, иначе `400 validation_failed`; `current_password` непустой, иначе тот же код.
3. `current_password` проверяется Argon2id через тот же семафор на 2 проверки, что и вход. Неверен → `400 invalid_password`; `pass_hash` не меняется; аудит `user.password_reset`, `result = failed`.
4. `UPDATE users SET pass_hash = ? WHERE id = ?`.
5. `DELETE FROM sessions WHERE user_id = ? AND id <> ?` — текущая сессия (её `id` найден по `token_hash` из cookie запроса) остаётся, остальные отзываются.
6. Аудит `user.password_reset`, `result = ok`.

Cookie не перевыпускается: текущая сессия продолжает работать с прежним токеном. `X-Confirm-Password` не нужен — операция над собой, не админская. Совпадение нового пароля с текущим не проверяется.

### 9.2 `GET /api/v1/auth/sessions`

`{items:[session]}`, только свои действующие сессии (`user_id` текущего пользователя, `expires_at > now`), `created_at` по убыванию. `current = true` вычисляется на запросе: сравнивается `token_hash` строки с SHA-256 от значения cookie; в админском списке поле всегда `false`. Схема не меняется — `sessions.id` адресует отзыв, `token_hash` определяет текущую.

### 9.3 `DELETE /api/v1/auth/sessions/{id}`

`DELETE FROM sessions WHERE id = ? AND user_id = ?`; `rows_affected = 0` → `404 not_found`, в том числе для чужой сессии — ответ не раскрывает её существование. Отзыв текущей разрешён: `204`, клиент очищает сохранённый токен и считает себя разлогиненным. Требует `X-Requested-With: mm`.

### 9.4 Отличие от сброса по токену

| | Смена своего пароля | Сброс по токену |
|---|---|---|
| Эндпоинт | `POST /auth/password` | `POST /auth/reset-password` |
| Что нужно | действующая сессия + текущий пароль | `email`, токен, новый пароль |
| Когда доступно | пользователь помнит пароль | пароль забыт, вход невозможен |
| Кто выдаёт токен | — | админ в панели или `mm-server reset-password` |
| Сессии после | все, кроме текущей | все, включая текущую |
| Ошибка проверки | `400 invalid_password` | `400 invalid_token` |

## 10. Отключение и удаление

**Отключение** (`POST /admin/users/{id}/disable`, `{"disabled":true}`, `X-Confirm-Password`):

1. `UPDATE users SET disabled = 1 WHERE id = ?`;
2. `DELETE FROM sessions WHERE user_id = ?`, открытые WS закрываются с кодом 1000;
3. все запросы и вход → `403 account_disabled`;
4. аудит `user.disabled` (`result = ok`); `disabled = 0` возвращает доступ, сессии не восстанавливаются.

**Удаление** (`DELETE /admin/users/{id}`, тело `{"confirm_email":"a@b.c"}`, `X-Confirm-Password`):

1. `confirm_email` после нормализации должен совпасть с `users.email`, иначе `400 validation_failed` — защита от удаления не того аккаунта;
2. `UPDATE users SET deleted_at = now, disabled = 1 WHERE id = ?`;
3. `DELETE FROM sessions WHERE user_id = ?`;
4. аудит `user.deleted`.

Почему не `DELETE FROM users`:

1. `messages.sender_id NOT NULL REFERENCES users(id)` и `conversation_members.user_id REFERENCES users(id)` без `ON DELETE`: физическое удаление при наличии переписки отклоняется FK, а с каскадом уничтожило бы историю второго участника.
2. `invites.created_by/used_by` и `audit_log` ссылаются на пользователя: удаление обнулило бы происхождение записей.
3. Необратимость: пометка `deleted_at` оставляет данные для разбора и бэкапа, а `email` остаётся занятым.

Что видит собеседник: переписка сохраняется, у сообщений прежний `sender_id`, имя берётся из `display_name`, интерфейс помечает аккаунт как удалённый. Вход и API для удалённого — `403 account_deleted`.

## 11. Аудит

Таблица `audit_log`: `id`, `actor_id`, `action`, `result`, `target`, `ip`, `at`. Единственный список action-кодов и правила `result` — [[CONTRACT|Контракт]], §8; здесь он не дублируется и не переименовывается.

Пишутся и неуспешные попытки: отказ в правах — `result = denied`, неверные данные или несуществующий объект — `failed`. Пароли, токены сброса, cookie и `token_hash` в аудит не попадают. `ip` — тот же, что в лимитах (с учётом `MM_TRUST_PROXY`).

## 12. Угрозы и защита

| Угроза | Что закрывает |
|---|---|
| Credential stuffing | Argon2id 64 МиБ / t=3, лимит 5/15 мин на `IP+email`, аудит `auth.login_failed` |
| Перебор email | одинаковый `401 invalid_credentials`, dummy `verify`, равное время; `409 email_taken` при регистрации — неизбежный oracle, приемлем для двух пользователей |
| OOM от параллельных хешей | семафор на 2 проверки: не более 128 МиБ на Argon2 одновременно |
| Угон cookie | `HttpOnly`, `Secure` в проде, `SameSite=Lax`, отзыв всех сессий при смене пароля/disable/delete, список сессий в админке, хранение токена в Credential Manager на клиенте |
| Фиксация сессии | новый токен на каждый вход, валидность = строка в БД; logout удаляет строку; предустановленный токен не принимается |
| Тайминг-атака на сравнение | `argon2::verify_password` (константное время), поиск токена по уникальному индексу, dummy `verify` для несуществующего email |
| Офлайн-подбор при утечке БД | Argon2id с 64 МиБ и 3 итерациями, соль 16 байт, уникальная для пользователя |
| CSRF | `SameSite=Lax` + обязательный `X-Requested-With: mm`, отсутствие мутаций через GET, CORS выключен |
| CSRF через WebSocket | проверка `Origin` по allowlist до апгрейда |
| Подмена админа в разрушающих операциях | `X-Confirm-Password` проверяется на каждом запросе, окна доверия нет |
| Кража cookie через XSS | `HttpOnly`; текст сообщений рендерится как текст, не как HTML |
| Подделка `X-Forwarded-For` | используется только при `MM_TRUST_PROXY=true`, иначе берётся адрес соединения |
| DoS на вход | лимит отвечает `429` до хеширования, семафор ограничивает память |
