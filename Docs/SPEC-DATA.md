---
title: Данные
type: spec
status: draft
tags: [data, sqlite, schema, cache]
created: 2026-12-02
updated: 2026-12-02
---

# Данные

Соответствует контракту v3.

Схема серверной БД, миграции, клиентский кэш, бэкап. Значения — из [[CONTRACT|Контракт]] (§8 данные, §14 лимиты). Транспорт и статусы — [[SPEC-PROTOCOL|Протокол API]], сессии и инвайты — [[SPEC-AUTH|Аутентификация]].

## 1. Принципы

| Принцип | Следствие |
|---|---|
| ULID текстом | `id TEXT`, `PRIMARY KEY`; сортировка строки = сортировка по времени вставки |
| Время unix millis | `INTEGER`, UTC; никаких `TEXT`-дат |
| SQLite WAL | `journal_mode=WAL`, `synchronous=NORMAL`, `busy_timeout=5000`, `foreign_keys=ON` |
| Только локальный диск | SMB/NFS и облачные синхронизаторы не дают корректных `fcntl`/`mmap` для `-wal`/`-shm` → повреждение БД |
| Без ORM | явный SQL в `sqlx::query!`/`query_as!`, схема — SQL-файлы миграций |
| Один писатель | короткие транзакции `BEGIN IMMEDIATE`, ограниченный пул соединений |
| FK на каждом соединении | `PRAGMA foreign_keys = ON` в `after_connect` пула: по умолчанию в SQLite выключено |
| Нет физического удаления | удаление пользователя — `deleted_at`; удаление беседы/сессии — каскад по FK |

`PRAGMA foreign_keys` — свойство соединения, `journal_mode` — файла (ставится один раз при инициализации, вне транзакции миграции).

## 2. DDL: `migrations/0001_init.sql`

Колонки, типы, `NOT NULL`, дефолты и `REFERENCES` совпадают с §8 контракта; `CHECK`-ограничения добавлены и не сужают контракт.

```sql
-- 0001_init.sql
-- journal_mode/synchronous/busy_timeout/foreign_keys выставляются кодом на соединении:
-- sqlx выполняет миграцию в транзакции, журнал внутри неё не переключается.

CREATE TABLE users (
    id           TEXT    PRIMARY KEY NOT NULL,
    email        TEXT    NOT NULL UNIQUE,
    pass_hash    TEXT    NOT NULL,
    display_name TEXT    NOT NULL,
    role         TEXT    NOT NULL DEFAULT 'user',
    disabled     INTEGER NOT NULL DEFAULT 0,
    deleted_at   INTEGER,
    reset_token_hash TEXT,
    reset_expires_at INTEGER,
    created_at   INTEGER NOT NULL,
    last_seen    INTEGER,
    CHECK (role IN ('admin', 'user')),
    CHECK (disabled IN (0, 1)),
    CHECK (length(id) = 26),
    CHECK (length(email) BETWEEN 3 AND 254),
    CHECK (length(display_name) BETWEEN 1 AND 64),
    CHECK (deleted_at IS NULL OR deleted_at >= created_at),
    CHECK ((reset_token_hash IS NULL) = (reset_expires_at IS NULL))
);

CREATE TABLE sessions (
    id         TEXT    PRIMARY KEY NOT NULL,
    token_hash BLOB    NOT NULL UNIQUE,
    user_id    TEXT    NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    ua         TEXT,
    ip         TEXT,
    CHECK (length(id) = 26),
    CHECK (length(token_hash) = 32),
    CHECK (expires_at > created_at)
);

CREATE TABLE conversations (
    id         TEXT    PRIMARY KEY NOT NULL,
    kind       TEXT    NOT NULL DEFAULT 'direct',
    direct_key TEXT    UNIQUE,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    CHECK (kind IN ('direct', 'group')),
    CHECK (length(id) = 26),
    CHECK (updated_at >= created_at),
    CHECK ((kind = 'direct' AND direct_key IS NOT NULL AND length(direct_key) = 53)
        OR (kind = 'group'  AND direct_key IS NULL))
);

CREATE TABLE conversation_members (
    conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
    user_id         TEXT NOT NULL REFERENCES users(id),
    last_read_id    TEXT,
    PRIMARY KEY (conversation_id, user_id),
    CHECK (last_read_id IS NULL OR length(last_read_id) = 26)
);

CREATE TABLE messages (
    id              TEXT    PRIMARY KEY NOT NULL,
    conversation_id TEXT    NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
    sender_id       TEXT    NOT NULL REFERENCES users(id),
    kind            TEXT    NOT NULL,
    body            BLOB    NOT NULL,
    client_id       TEXT    NOT NULL UNIQUE,
    sent_at         INTEGER NOT NULL,
    delivered_at    INTEGER,
    read_at         INTEGER,
    failed_at       INTEGER,
    fail_reason     TEXT,
    CHECK (length(id) = 26),
    CHECK (length(client_id) = 26),
    CHECK (length(kind) BETWEEN 1 AND 16),
    CHECK (kind <> 'text' OR length(body) <= 4096),
    CHECK (delivered_at IS NULL OR delivered_at >= sent_at),
    CHECK (read_at      IS NULL OR read_at      >= sent_at),
    CHECK (fail_reason IS NULL OR fail_reason IN ('recipient_deleted', 'recipient_disabled')),
    CHECK ((failed_at IS NULL) = (fail_reason IS NULL))
);

CREATE TABLE invites (
    code       TEXT    PRIMARY KEY NOT NULL,
    created_by TEXT    REFERENCES users(id),
    created_at INTEGER NOT NULL,
    expires_at INTEGER,
    used_by    TEXT    REFERENCES users(id),
    used_at    INTEGER,
    CHECK (length(code) = 12),
    CHECK (expires_at IS NULL OR expires_at > created_at),
    CHECK ((used_by IS NULL AND used_at IS NULL) OR (used_by IS NOT NULL AND used_at IS NOT NULL))
);

CREATE TABLE audit_log (
    id       INTEGER PRIMARY KEY AUTOINCREMENT,
    actor_id TEXT,
    action   TEXT    NOT NULL,
    result   TEXT    NOT NULL DEFAULT 'ok',
    target   TEXT,
    ip       TEXT,
    at       INTEGER NOT NULL,
    CHECK (result IN ('ok', 'denied', 'failed')),
    CHECK (length(action) BETWEEN 3 AND 64)
);

-- обязательные индексы контракта §8 (создаются в той же миграции)
CREATE INDEX idx_messages_conv   ON messages(conversation_id, id DESC);
CREATE INDEX idx_messages_sender ON messages(sender_id);
CREATE INDEX idx_sessions_user   ON sessions(user_id);
CREATE INDEX idx_members_user    ON conversation_members(user_id);
CREATE INDEX idx_audit_at        ON audit_log(at DESC);
```

Замечания:

- `messages.body BLOB NOT NULL`: для `kind = "text"` — байты UTF-8, для остальных `kind` — декодированный base64. `CHECK (kind <> 'text' OR length(body) <= 4096)` реализует лимит 4096 байт §14 контракта и не ограничивает прочие `kind` (их размер ограничен телом запроса 64 КиБ).
- `messages.failed_at`/`fail_reason` — серверная отметка недоставки, ставится один раз при отправке удалённому или отключённому получателю; пара заполняется и очищается только вместе. Поля `status` в схеме нет: он вычисляется при сериализации по приоритету `failed → read → delivered → sent`.
- `messages.sender_id` и `conversation_members.user_id` — FK без `ON DELETE`: физическое удаление пользователя с сообщениями невозможно, что защищает историю при появлении `deleted_at`.
- `audit_log.actor_id` без FK: запись аудита переживает любые операции с пользователем и не блокирует их.
- `users.email` нормализуется в приложении (Unicode lowercase); `CHECK (email = lower(email))` не ставится — `lower()` в SQLite ASCII-only и отверг бы IDN-домены.
- `conversation_members.last_read_id` без FK на `messages(id)`: FK создал бы цикл «сообщение → беседа → участник → сообщение» и усложнил вставку.
- `users.pass_hash TEXT` — PHC-строка Argon2id, `sessions.token_hash BLOB` — 32 байта SHA-256 от значения cookie.
- `sessions.token_hash UNIQUE` уже создаёт индекс; отдельный `CREATE INDEX` по этой колонке не нужен.
- `session.current` в схеме не хранится: вычисляется сравнением `token_hash` строки с SHA-256 от cookie запроса. `sessions.id` достаточно для адресации отзыва (`DELETE /auth/sessions/{id}`, `/admin/sessions/{id}`); дополнительных колонок или индексов не требуется.
- `users.reset_token_hash` — SHA-256 (64 hex-символа) от токена сброса, `reset_expires_at` — unix ms. Оба `NULL` в покое; заполняются вместе и очищаются при применении токена. Открытый токен в БД не хранится.
- `conversations.direct_key` — `min(user_id):max(user_id)`, два ULID в лексикографическом порядке через `:` (53 символа); `NULL` для `kind = 'group'`. `UNIQUE` даёт один диалог на пару и защищает от гонки `POST /conversations`; отдельный `CREATE INDEX` не нужен.

## 3. Индексы

Обязательные индексы контракта §8 — все входят в `0001_init.sql` (кроме `sessions.token_hash`, обеспеченного `UNIQUE`):

| Индекс | SQL | Закрывает запрос |
|---|---|---|
| `messages(conversation_id, id DESC)` | `CREATE INDEX idx_messages_conv ON messages(conversation_id, id DESC);` | история беседы: `WHERE conversation_id=? AND id<? ORDER BY id DESC LIMIT ?` и зеркальный `id >`; `last_message`; `has_more` |
| `messages(sender_id)` | `CREATE INDEX idx_messages_sender ON messages(sender_id);` | `messages_count` в `GET /admin/users`: `SELECT count(*) FROM messages WHERE sender_id=?` |
| `sessions(token_hash)` | обеспечен `UNIQUE` на колонке | поиск сессии по SHA-256 cookie при каждом запросе |
| `sessions(user_id)` | `CREATE INDEX idx_sessions_user ON sessions(user_id);` | отзыв всех сессий при `disable`/`delete`/смене пароля; список админа по пользователю |
| `conversation_members(user_id)` | `CREATE INDEX idx_members_user ON conversation_members(user_id);` | список бесед пользователя в `GET /conversations`; проверка членства |
| `audit_log(at DESC)` | `CREATE INDEX idx_audit_at ON audit_log(at DESC);` | лента аудита и выборки по времени |

Дополнительно:

- `UNIQUE client_id` — идемпотентность отправки: `SELECT … WHERE client_id=?` и перехват гонки.
- `UNIQUE email` — проверка занятости при регистрации без отдельного `SELECT`.
- `UNIQUE direct_key` — один `direct`-диалог на пару участников; закрывает гонку двух `POST /conversations`.

Чего нет: индекса по `sent_at` (порядок `id` совпадает с временем), по `delivered_at`/`read_at` (таких выборок в API нет), полнотекстового поиска (вне MVP).

## 4. Миграции

| Правило | Деталь |
|---|---|
| Инструмент | `sqlx::migrate!("./migrations")` при старте, до открытия порта |
| Имена | `0001_init.sql`, `0002_<имя>.sql`; нумерация возрастающая, без пропусков |
| Учёт | таблица `_sqlx_migrations` (version, description, checksum, applied_at) |
| Аддитивность | новые таблицы, nullable/дефолтные колонки, индексы; `DROP`/`RENAME`/сужающий `CHECK` — только через новую таблицу и копирование |
| Запрет правки применённой миграции | checksum в `_sqlx_migrations`: изменённый файл → `checksum mismatch`, сервер не стартует |
| Откат | обратной миграции нет: откат — новая миграция. Полный сброс — только dev: остановить сервер, удалить `mm.db`, `mm.db-wal`, `mm.db-shm` |
| Гонка старта | `_sqlx_migrations` блокируется эксклюзивно, повторный запуск миграции не выполняет |

## 5. Клиентский кэш: `%LOCALAPPDATA%\ManeMessenger\cache.db`

Назначение: мгновенный старт UI, работа без сети, `outbox` для отправки.

```sql
PRAGMA journal_mode = WAL;
PRAGMA foreign_keys = ON;

CREATE TABLE conversations (
    id         TEXT PRIMARY KEY NOT NULL,
    kind       TEXT NOT NULL,
    peer_id    TEXT,
    peer_email TEXT,
    peer_name  TEXT,
    updated_at INTEGER NOT NULL,
    unread     INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE messages (
    id              TEXT PRIMARY KEY NOT NULL,
    conversation_id TEXT NOT NULL,
    sender_id       TEXT NOT NULL,
    kind            TEXT NOT NULL,
    body            TEXT NOT NULL,                 -- text: строка; иначе base64
    client_id       TEXT UNIQUE,
    sent_at         INTEGER NOT NULL,
    delivered_at    INTEGER,
    read_at         INTEGER,
    failed_at       INTEGER,
    fail_reason     TEXT,
    state           TEXT NOT NULL DEFAULT 'synced'  -- synced | sending | failed
);

CREATE TABLE outbox (
    client_id       TEXT PRIMARY KEY NOT NULL,
    conversation_id TEXT NOT NULL,
    body            TEXT NOT NULL,
    created_at      INTEGER NOT NULL,
    attempts        INTEGER NOT NULL DEFAULT 0,
    last_error      TEXT
);

CREATE TABLE meta (
    key   TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
);
```

Сверка с сервером:

1. Старт: `meta.user_id`, `meta.server_url`; другой сервер или пользователь → кэш перезаписывается целиком.
2. `GET /api/v1/conversations` → upsert `conversations` по `id`, удалить локальные записи, которых нет в ответе.
3. Для каждой беседы `GET …/messages?limit=100` до `has_more = false` (курсор `before`), upsert `messages` по `id`. Строки, чьи `client_id` отсутствуют в `outbox`, но есть на сервере, помечаются `synced`.
4. Догон после разрыва: `GET …/messages?after=<последний id>&limit=100` до `has_more = false`, затем кадр `delivered` с полученными `ids`. Сообщения с `failed_at` в `delivered` не включаются.
5. Кадр `message.failed` обновляет строку по `id`: `failed_at = now`, `fail_reason = reason`; `status` пересчитывается локально по приоритету `failed → read → delivered → sent`.
6. `outbox` разгружается FIFO по `created_at`: `POST …/messages` с `client_id`. 201 или 200 → удалить строку и upsert сообщения. 400/403/404 → `last_error = code`, `state = 'failed'`, автоповтора нет. Сеть/5xx → `attempts++`, пауза `min(30, 2^attempts)` с jitter. 401 → очередь на паузу до входа.
7. `meta.last_sync_at = now` после успешного цикла.

Кэш не хранит `pass_hash`, `token_hash` и значение cookie: токен сессии живёт в Credential Manager, его держит Rust-ядро.

## 6. Ретеншн и оценка роста

Политика: **автоудаления нет**. Сообщения хранятся, пока существует беседа; `audit_log` не чистится никогда. Удаление пользователя — пометка `deleted_at`, данные и переписка остаются.

Размер строки `messages` по границам §14 (оценка сверху, без замеров):

| Часть | Байт |
|---|---|
| `id`, `conversation_id`, `sender_id`, `client_id` (4 × 26) | 104 |
| `kind` | ≈ 4–8 |
| `body` | до 4096 |
| `sent_at`, `delivered_at`, `read_at`, `failed_at` | до 32 |
| `fail_reason` | до 18 (`recipient_disabled`) |
| заголовок строки SQLite | ≈ 20–40 |
| запись в `idx_messages_conv` + `idx_messages_sender` | ≈ 120 |

Максимум ≈ **4.4 КиБ** на сообщение при тексте в 4096 байт; типичное короткое сообщение (20–60 байт) ≈ **300–370 байт**.

| Объём | Оценка сверху | Типично |
|---|---|---|
| 100 000 сообщений | ≈ 440 МиБ | ≈ 32 МиБ |
| 1 000 000 сообщений | ≈ 4.4 ГиБ | ≈ 330 МиБ |

При VPS с 25 ГБ SSD и ~1.2 ГБ свободно (контракт §2) до десятков тысяч сообщений запас есть. Контроль — `db_size_bytes` в `/admin/stats` (сумма `mm.db`, `-wal`, `-shm`). Действия при росте: бэкап и `VACUUM`; удаление истории в MVP не предусмотрено.

## 7. Бэкап и восстановление

```bash
sqlite3 /data/mm.db ".backup '/backup/mm-2026-12-02.db'"
```

Почему нельзя копировать файл при активном WAL:

1. Свежие закоммиченные страницы лежат в `mm.db-wal`; копия `mm.db` теряет последние транзакции.
2. Копирование трёх файлов не атомарно: писатель добавляет кадр между копиями, `-wal` перестаёт соответствовать `mm.db`.
3. `.backup` берёт согласованный снимок, включая WAL.

Проверка восстановления:

```bash
sqlite3 /backup/mm-2026-12-02.db "PRAGMA integrity_check;"    # ok
sqlite3 /backup/mm-2026-12-02.db "PRAGMA foreign_key_check;"  # пусто
sqlite3 /backup/mm-2026-12-02.db "SELECT count(*) FROM users; SELECT count(*) FROM messages;"
```

Восстановление: остановить сервер → заменить `mm.db` → удалить `mm.db-wal` и `mm.db-shm` от старого файла → старт → `GET /readyz` и проверка входа. Файлы `-wal`/`-shm` относятся к конкретному файлу БД и не переносятся.

## 8. Целостность

**Регистрация** — одна транзакция `BEGIN IMMEDIATE`:

```sql
BEGIN IMMEDIATE;
SELECT count(*) FROM users;                                    -- 0 → role = 'admin', bootstrap
INSERT INTO users (id, email, pass_hash, display_name, role, created_at)
VALUES (?1, ?2, ?3, ?4, ?5, ?6);

-- только при MM_REGISTRATION = 'invite' или успешном bootstrap (MM_INVITE):
UPDATE invites SET used_by = ?1, used_at = ?7
 WHERE code = ?8 AND used_by IS NULL AND (expires_at IS NULL OR expires_at > ?7);
-- rows_affected = 1 → COMMIT, иначе ROLLBACK
COMMIT;
```

Проверка режима и кодов выполняется до `INSERT` ([[SPEC-AUTH|Аутентификация]], §2); транзакция нужна, чтобы роль первого админа, вставка пользователя и погашение инвайта были атомарны. Гонка двух запросов с одним инвайтом: `UPDATE … WHERE used_by IS NULL` сериализуется блокировкой писателя; второй получает `rows_affected = 0` → `ROLLBACK` и `400 invalid_invite`. Частичной регистрации без погашенного инвайта быть не может.

**Удаление пользователя** — не `DELETE`, а `UPDATE users SET deleted_at = ?`:

```sql
BEGIN IMMEDIATE;
UPDATE users SET deleted_at = ?2, disabled = 1 WHERE id = ?1 AND deleted_at IS NULL;
DELETE FROM sessions WHERE user_id = ?1;
COMMIT;
```

- `email`, `display_name`, `messages`, `conversation_members` сохраняются; собеседник видит прежнюю переписку.
- `email` остаётся занятым: повторная регистрация на него → `409 email_taken`.
- Физический `DELETE FROM users` при наличии сообщений отклонится FK (`messages.sender_id`, `conversation_members.user_id` без `ON DELETE`). Это защита, а не ошибка схемы.
- Идемпотентность: повторное удаление (`deleted_at IS NOT NULL`) → `404 not_found` на уровне API, в БД — 0 строк.

**Отсутствие «висячих» участников:**

- `conversation_members.conversation_id` — FK `ON DELETE CASCADE`: удаление беседы убирает участников.
- `messages.conversation_id` — FK `ON DELETE CASCADE`.
- `sessions.user_id` — FK `ON DELETE CASCADE` (не используется, пока пользователи не удаляются физически).
- Инвариант `direct` = ровно два участника обеспечивается кодом в одной транзакции (`INSERT conversations` + два `INSERT conversation_members`), а не ограничением SQL.
- Один диалог на пару гарантирует `UNIQUE direct_key`: ключ `min(user_id):max(user_id)` вычисляется до вставки. Два одновременных `POST /conversations` от разных участников дают один `INSERT`, второй падает на `UNIQUE`, сервер перехватывает конфликт, выбирает существующую беседу и отвечает `200` с ней. Дубля нет, ошибки клиенту нет.

**Аудит:** `audit_log` пишется в той же транзакции, что и действие; `result` = `ok`/`denied`/`failed`. Неудачные попытки (403, 401) фиксируются отдельной записью, не откатывая чужую транзакцию.

## 9. Тестовые данные

Пустая БД для тестов — временный файл, не `:memory:`: WAL и блокировки в памяти ведут себя иначе.

```rust
let dir = tempfile::tempdir()?;
let url = format!("sqlite://{}?mode=rwc", dir.path().join("test.db").display());
let pool = SqlitePoolOptions::new().max_connections(1).connect(&url).await?;
sqlx::migrate!("./migrations").run(&pool).await?;
```

`max_connections(1)` делает поведение детерминированным; тесты на конкурентность (регистрация, повтор `client_id`) поднимают пул на 2 соединения и проверяют ровно один успех.

Фикстуры `tests/fixtures.sql` — после миграций, одна транзакция:

```sql
INSERT INTO users (id, email, pass_hash, display_name, role, created_at, last_seen) VALUES
 ('01J8Z0K7Y3Q9F2M4T6R8V0X2C4','alice@test.local','$argon2id$...','Alice','admin',1735700000000,1735700000000),
 ('01J8Z0K7Y3Q9F2M4T6R8V0X2C5','bob@test.local',  '$argon2id$...','Bob',  'user', 1735700001000,1735700001000);

INSERT INTO conversations (id, kind, direct_key, created_at, updated_at) VALUES
 ('01J8Z0K7Y3Q9F2M4T6R8V0X2D0','direct',
  '01J8Z0K7Y3Q9F2M4T6R8V0X2C4:01J8Z0K7Y3Q9F2M4T6R8V0X2C5',
  1735700002000,1735700002000);

INSERT INTO conversation_members (conversation_id, user_id) VALUES
 ('01J8Z0K7Y3Q9F2M4T6R8V0X2D0','01J8Z0K7Y3Q9F2M4T6R8V0X2C4'),
 ('01J8Z0K7Y3Q9F2M4T6R8V0X2D0','01J8Z0K7Y3Q9F2M4T6R8V0X2C5');

INSERT INTO invites (code, created_at, expires_at) VALUES
 ('7K3M9QX2AB4C',1735700000000,1736304800000);
```

ULID в фикстурах монотонны, чтобы `ORDER BY id` совпадал с ожидаемым порядком. Хеши — реальные Argon2id-строки для известного тестового пароля (генерируются один раз), иначе тесты входа ничего не проверяют.

