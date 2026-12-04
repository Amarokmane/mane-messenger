-- 0012_groups.sql
-- M10: групповые чаты.
--
-- title — название группы (у direct NULL); avatar_updated_at задел под
-- групповые аватары (в MVP не используется); role — роль участника в
-- группе: owner/admin/member. У direct роль всегда member.

ALTER TABLE conversations ADD COLUMN title TEXT;
ALTER TABLE conversations ADD COLUMN avatar_updated_at INTEGER;
ALTER TABLE conversation_members ADD COLUMN role TEXT NOT NULL DEFAULT 'member'
    CHECK (role IN ('owner', 'admin', 'member'));

-- Выборка «все беседы пользователя» и подсчёт участников идут по user_id.
CREATE INDEX idx_conversation_members_user
    ON conversation_members (user_id, conversation_id);
