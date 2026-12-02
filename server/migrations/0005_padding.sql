-- 0005_padding.sql
-- M5.6: паддинг сообщений до кратных MM_PAD_BUCKET байт (по умолчанию 4096).
-- Случайные байты дополняют тело так, что len(body) + len(padding) кратно
-- бакету; NULL — паддинг выключен или строка создана до этой миграции.

ALTER TABLE messages ADD COLUMN padding BLOB;
