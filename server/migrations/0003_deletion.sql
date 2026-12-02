-- 0003_deletion.sql
-- M2: удаление сообщений «у себя» и «у всех».
-- Только аддитивные изменения: текст сообщения в БД не стирается никогда,
-- «удаление для всех» — это отметка deleted_at/deleted_by.

ALTER TABLE messages ADD COLUMN deleted_at INTEGER;
ALTER TABLE messages ADD COLUMN deleted_by TEXT;

CREATE TABLE message_hidden (
    message_id TEXT    NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    user_id    TEXT    NOT NULL REFERENCES users(id),
    hidden_at  INTEGER NOT NULL,
    PRIMARY KEY (message_id, user_id)
);

CREATE INDEX idx_message_hidden_user ON message_hidden(user_id);
