-- 0009_push_subscriptions.sql
-- M7: Web Push подписки браузеров и PWA.
--
-- endpoint — Push API endpoint, уникален глобально: повторная подписка
-- переносит владельца. p256dh и auth — base64url-ключи из PushSubscription.

CREATE TABLE push_subscriptions (
    id             TEXT    PRIMARY KEY NOT NULL,
    user_id        TEXT    NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    endpoint       TEXT    NOT NULL UNIQUE,
    p256dh         TEXT    NOT NULL,
    auth           TEXT    NOT NULL,
    ua             TEXT,
    created_at     INTEGER NOT NULL,
    last_success_at INTEGER,
    fail_count     INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX idx_push_subscriptions_user ON push_subscriptions(user_id);
