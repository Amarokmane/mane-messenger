-- 0015_search.sql
-- M16: полнотекстовый поиск по сообщениям.
--
-- Индекс contentless: сам текст хранится только в messages.body, FTS5
-- держит лишь обратный индекс и rowid. В индекс попадает текст (body —
-- BLOB), поэтому везде явный CAST(... AS TEXT).
--
-- Не индексируются системные сообщения и объекты M9: их body — служебная
-- строка или JSON, а не пользовательский текст.

CREATE VIRTUAL TABLE messages_fts USING fts5(body, content='');

-- Бэкфилл существующей истории.
INSERT INTO messages_fts(rowid, body)
SELECT rowid, CAST(body AS TEXT)
FROM messages
WHERE kind NOT IN ('system', 'event', 'geo', 'poll', 'contact');

CREATE TRIGGER messages_fts_insert AFTER INSERT ON messages
WHEN new.kind NOT IN ('system', 'event', 'geo', 'poll', 'contact')
BEGIN
    INSERT INTO messages_fts(rowid, body)
    VALUES (new.rowid, CAST(new.body AS TEXT));
END;

CREATE TRIGGER messages_fts_delete AFTER DELETE ON messages
WHEN old.kind NOT IN ('system', 'event', 'geo', 'poll', 'contact')
BEGIN
    INSERT INTO messages_fts(messages_fts, rowid, body)
    VALUES ('delete', old.rowid, CAST(old.body AS TEXT));
END;

-- Редактирование сообщений появится в M20; триггер уже готов.
CREATE TRIGGER messages_fts_update AFTER UPDATE OF body ON messages
BEGIN
    INSERT INTO messages_fts(messages_fts, rowid, body)
    SELECT 'delete', old.rowid, CAST(old.body AS TEXT)
    WHERE old.kind NOT IN ('system', 'event', 'geo', 'poll', 'contact');
    INSERT INTO messages_fts(rowid, body)
    SELECT new.rowid, CAST(new.body AS TEXT)
    WHERE new.kind NOT IN ('system', 'event', 'geo', 'poll', 'contact');
END;
