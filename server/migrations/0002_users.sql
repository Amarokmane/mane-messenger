-- 0002_users.sql
-- M2: публичный ник, отметка аватара и коды приглашения.
-- Только аддитивные изменения: применяется поверх 0001 без переписывания данных.

-- SQLite не умеет ALTER TABLE ... ADD COLUMN UNIQUE, поэтому уникальность
-- ника обеспечивает отдельный уникальный индекс (NULL не конфликтует).
ALTER TABLE users ADD COLUMN username TEXT;
ALTER TABLE users ADD COLUMN avatar_updated_at INTEGER;

CREATE UNIQUE INDEX idx_users_username ON users(username);

CREATE TABLE contact_codes (
    code       TEXT    PRIMARY KEY NOT NULL,
    user_id    TEXT    NOT NULL REFERENCES users(id),
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    CHECK (length(code) = 6),
    CHECK (expires_at > created_at)
);

CREATE INDEX idx_contact_codes_user ON contact_codes(user_id);
