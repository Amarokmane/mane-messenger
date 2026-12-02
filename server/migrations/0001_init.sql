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
