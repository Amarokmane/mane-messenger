-- 0022_privacy.sql
-- M28: правила конфиденциальности и персональные исключения.
--
-- user_privacy хранит JSON с правилами пользователя; отсутствие строки
-- равнозначно значениям по умолчанию (`all` — всё разрешено).
-- privacy_exceptions перекрывает правило для конкретной пары
-- (владелец, субъект) и правила: effect='deny' запрещает, 'allow' разрешает.

CREATE TABLE user_privacy (
    user_id    TEXT    PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    rules      TEXT    NOT NULL DEFAULT '{}',
    updated_at INTEGER NOT NULL
);

CREATE TABLE privacy_exceptions (
    user_id    TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    subject_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    rule       TEXT NOT NULL,
    effect     TEXT NOT NULL CHECK (effect IN ('allow', 'deny')),
    PRIMARY KEY (user_id, subject_id, rule)
);

CREATE INDEX idx_privacy_exceptions_subject ON privacy_exceptions (subject_id);
