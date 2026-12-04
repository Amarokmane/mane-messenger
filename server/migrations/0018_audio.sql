-- 0018_audio.sql
-- M21: голосовые вложения.
--
-- `kind='audio'` определяется по MIME (`audio/*`); размер — как у файлов.
-- `waveform` — JSON-массив 0–100 (до 80 значений) для отрисовки дорожки.
-- `duration_ms` уже есть с 0004; CHECK на kind расширяется, поэтому таблица
-- пересобирается. Вложения ссылаются на messages, обратных FK нет.

CREATE TABLE attachments_new (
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
    waveform    TEXT,
    created_at  INTEGER NOT NULL,
    CHECK (length(id) = 26),
    CHECK (kind IN ('image', 'video', 'file', 'audio')),
    CHECK (size >= 0),
    CHECK (width IS NULL OR width > 0),
    CHECK (height IS NULL OR height > 0),
    CHECK (duration_ms IS NULL OR duration_ms >= 0)
);

INSERT INTO attachments_new
    (id, message_id, owner_id, blob_sha, name, mime, size, kind, width,
     height, duration_ms, created_at)
SELECT id, message_id, owner_id, blob_sha, name, mime, size, kind, width,
       height, duration_ms, created_at
FROM attachments;

DROP TABLE attachments;

ALTER TABLE attachments_new RENAME TO attachments;

CREATE INDEX idx_attachments_message ON attachments(message_id);
CREATE INDEX idx_attachments_blob ON attachments(blob_sha);
