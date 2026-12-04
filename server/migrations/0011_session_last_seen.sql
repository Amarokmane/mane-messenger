-- Пометка последнего обновления last_seen для троттлинга записи.
ALTER TABLE sessions ADD COLUMN last_seen_at INTEGER NOT NULL DEFAULT 0;
