-- 0004_files.sql
-- M5: файлы и медиа. Адресация по содержимому: блоб один на sha256,
-- вложение — логическая привязка к сообщению (message_id появляется позже).

CREATE TABLE blobs (
    sha256         TEXT    PRIMARY KEY NOT NULL,
    size           INTEGER NOT NULL,
    mime           TEXT    NOT NULL,
    created_at     INTEGER NOT NULL,
    last_access_at INTEGER NOT NULL,
    CHECK (length(sha256) = 64),
    CHECK (size >= 0),
    CHECK (last_access_at >= created_at)
);

CREATE TABLE thumbs (
    sha256     TEXT    PRIMARY KEY NOT NULL REFERENCES blobs(sha256) ON DELETE CASCADE,
    size       INTEGER NOT NULL,
    width      INTEGER NOT NULL,
    height     INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    CHECK (size > 0),
    CHECK (width > 0 AND height > 0)
);

CREATE TABLE attachments (
    id          TEXT    PRIMARY KEY NOT NULL,
    message_id  TEXT    REFERENCES messages(id) ON DELETE CASCADE,
    owner_id    TEXT    NOT NULL REFERENCES users(id),
    blob_sha    TEXT    NOT NULL REFERENCES blobs(sha256),
    name        TEXT    NOT NULL,
    mime        TEXT    NOT NULL,
    size        INTEGER NOT NULL,
    kind        TEXT    NOT NULL,
    width       INTEGER,
    height      INTEGER,
    duration_ms INTEGER,
    created_at  INTEGER NOT NULL,
    CHECK (length(id) = 26),
    CHECK (kind IN ('image', 'video', 'file')),
    CHECK (size >= 0),
    CHECK (width IS NULL OR width > 0),
    CHECK (height IS NULL OR height > 0),
    CHECK (duration_ms IS NULL OR duration_ms >= 0)
);

CREATE TABLE uploads (
    id         TEXT    PRIMARY KEY NOT NULL,
    user_id    TEXT    NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    size       INTEGER NOT NULL,
    mime       TEXT    NOT NULL,
    name       TEXT    NOT NULL,
    received   INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    CHECK (length(id) = 26),
    CHECK (size > 0),
    CHECK (received >= 0)
);

CREATE INDEX idx_attachments_message ON attachments(message_id);
CREATE INDEX idx_attachments_blob ON attachments(blob_sha);
CREATE INDEX idx_blobs_last_access ON blobs(last_access_at);
CREATE INDEX idx_uploads_created ON uploads(created_at);
