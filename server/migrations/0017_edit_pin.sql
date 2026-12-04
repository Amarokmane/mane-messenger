-- 0017_edit_pin.sql
-- M20: редактирование сообщений и закрепление в беседе.

ALTER TABLE messages ADD COLUMN edited_at INTEGER;

-- Закреплённое сообщение беседы; NULL — ничего не закреплено.
ALTER TABLE conversations ADD COLUMN pinned_message_id TEXT;
