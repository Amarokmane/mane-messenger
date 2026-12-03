-- 0007_message_reply_forward.sql
-- M6: ответы и пересылка.
--
-- reply_to_id — сообщение той же беседы, на которое отвечают;
-- forwarded_from — первый автор пересланного сообщения (users.id);
-- forward_batch_id — общий ULID пачки групповой пересылки, у обычных NULL.
--
-- Пересборка messages нужна из-за старого CHECK (length(client_id) = 26):
-- копии пересылки хранят client_id вида `<client_id>#<index>`. Схема данных
-- (кроме этого CHECK) не меняется. Дочерние attachments и message_hidden
-- пересобираются вместе с messages, чтобы не потерять строки при DROP и
-- сохранить FK на новую таблицу.

CREATE TABLE messages_new (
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
    deleted_at      INTEGER,
    deleted_by      TEXT,
    reply_to_id     TEXT    REFERENCES messages_new(id),
    forwarded_from  TEXT    REFERENCES users(id),
    forward_batch_id TEXT,
    padding         BLOB,
    CHECK (length(id) = 26),
    CHECK (length(client_id) BETWEEN 26 AND 64),
    CHECK (length(kind) BETWEEN 1 AND 16),
    CHECK (kind <> 'text' OR length(body) <= 4096),
    CHECK (delivered_at IS NULL OR delivered_at >= sent_at),
    CHECK (read_at      IS NULL OR read_at      >= sent_at),
    CHECK (fail_reason IS NULL OR fail_reason IN ('recipient_deleted', 'recipient_disabled')),
    CHECK ((failed_at IS NULL) = (fail_reason IS NULL))
);

INSERT INTO messages_new (
    id, conversation_id, sender_id, kind, body, client_id, sent_at, delivered_at,
    read_at, failed_at, fail_reason, deleted_at, deleted_by, padding
)
SELECT
    id, conversation_id, sender_id, kind, body, client_id, sent_at, delivered_at,
    read_at, failed_at, fail_reason, deleted_at, deleted_by, padding
FROM messages;

CREATE TABLE attachments_new (
    id          TEXT    PRIMARY KEY NOT NULL,
    message_id  TEXT    REFERENCES messages_new(id) ON DELETE CASCADE,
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

INSERT INTO attachments_new SELECT * FROM attachments;

CREATE TABLE message_hidden_new (
    message_id TEXT    NOT NULL REFERENCES messages_new(id) ON DELETE CASCADE,
    user_id    TEXT    NOT NULL REFERENCES users(id),
    hidden_at  INTEGER NOT NULL,
    PRIMARY KEY (message_id, user_id)
);

INSERT INTO message_hidden_new SELECT * FROM message_hidden;

DROP TABLE attachments;
DROP TABLE message_hidden;
DROP TABLE messages;

ALTER TABLE messages_new RENAME TO messages;
ALTER TABLE attachments_new RENAME TO attachments;
ALTER TABLE message_hidden_new RENAME TO message_hidden;

CREATE INDEX idx_messages_conv ON messages(conversation_id, id DESC);
CREATE INDEX idx_messages_sender ON messages(sender_id);
CREATE INDEX idx_messages_reply_to ON messages(reply_to_id);
CREATE INDEX idx_messages_forward_batch ON messages(forward_batch_id);
CREATE INDEX idx_attachments_message ON attachments(message_id);
CREATE INDEX idx_attachments_blob ON attachments(blob_sha);
CREATE INDEX idx_message_hidden_user ON message_hidden(user_id);
