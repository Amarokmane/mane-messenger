-- 0014_group_invites.sql
-- M15: групповые приглашения по ссылке.
--
-- conversation_id NULL — одноразовый direct-код (M8). Не NULL — многоразовая
-- ссылка в группу; used_by/used_at для неё не заполняются.

ALTER TABLE invites ADD COLUMN conversation_id TEXT REFERENCES conversations(id);

-- Активные ссылки группы: выборка по conversation_id и сроку жизни.
CREATE INDEX idx_invites_conversation
    ON invites (conversation_id, expires_at);
