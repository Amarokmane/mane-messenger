-- 0006_conversation_hidden.sql
-- M2: удаление беседы «у себя». Строка скрывает беседу только у этого
-- пользователя: участники, сообщения и история не трогаются.

CREATE TABLE conversation_hidden (
    conversation_id TEXT    NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
    user_id         TEXT    NOT NULL REFERENCES users(id),
    hidden_at       INTEGER NOT NULL,
    PRIMARY KEY (conversation_id, user_id)
);

CREATE INDEX idx_conversation_hidden_user ON conversation_hidden(user_id);
