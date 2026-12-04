-- 0013_objects.sql
-- M9: сообщения-объекты (событие, геоточка, опрос, контакт).
--
-- Объект хранится в messages.body как JSON, тип — в messages.kind. Голоса
-- опроса вынесены отдельно: пересылка копирует kind/body, но не голоса.
-- Повторный голос участника заменяет прежний набор индексов.

CREATE TABLE poll_votes (
    message_id   TEXT    NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    user_id      TEXT    NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    option_index INTEGER NOT NULL,
    created_at   INTEGER NOT NULL,
    PRIMARY KEY (message_id, user_id, option_index)
);

-- Подсчёт голосов по опросу и выборка «моих» голосов.
CREATE INDEX idx_poll_votes_message
    ON poll_votes (message_id, option_index);

-- Каскад при удалении пользователя (SQLite не создаёт индекс по FK сам).
CREATE INDEX idx_poll_votes_user
    ON poll_votes (user_id, message_id);
