-- 0008_user_settings.sql
-- M7: внешний вид на пользователя.
--
-- appearance — валидированный JSON-объект из §5 контракта; хранится текстом,
-- чтобы сервер не навязывал клиенту конкретную схему помимо проверки.

CREATE TABLE user_settings (
    user_id    TEXT    PRIMARY KEY NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    appearance TEXT    NOT NULL,
    updated_at INTEGER NOT NULL
);
