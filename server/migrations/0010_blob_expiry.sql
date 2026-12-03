-- 0010_blob_expiry.sql
-- GIF живут сутки: expires_at задаётся при сохранении, очистка удаляет блоб.
-- Остальные файлы по-прежнему живы 7 дней от последнего обращения.

ALTER TABLE blobs ADD COLUMN expires_at INTEGER;

UPDATE blobs
SET expires_at = created_at + 86400000
WHERE sha256 IN (SELECT blob_sha FROM attachments WHERE mime = 'image/gif');
