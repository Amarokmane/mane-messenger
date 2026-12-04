-- 0020_devices.sql
-- M23: устройства и сессии, привязка push-подписок к сессии/устройству.
--
-- device_id генерирует клиент (UUID/строка до 64 символов), device_name —
-- человекочитаемая подпись («Windows · приложение», «Chrome · веб»).
-- Подписки, созданные до этой миграции, остаются без привязки и получают
-- уведомления о новых входах как раньше.

ALTER TABLE sessions ADD COLUMN device_id TEXT;
ALTER TABLE sessions ADD COLUMN device_name TEXT;

ALTER TABLE push_subscriptions ADD COLUMN session_id TEXT;
ALTER TABLE push_subscriptions ADD COLUMN device_id TEXT;
