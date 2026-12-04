-- 0021_stickers.sql
-- M24: стикеры — личные наборы пользователя на сервере.
--
-- sticker_packs принадлежат одному пользователю (user_id), стикеры — набору.
-- hidden скрывает набор в пикере, не удаляя его. Блобы стикеров адресуются
-- содержимым (blobs.sha256) и живут, пока на них ссылается хотя бы один
-- стикер: очистка блобов их не трогает.

CREATE TABLE sticker_packs (
    id         TEXT    PRIMARY KEY,
    user_id    TEXT    NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    title      TEXT    NOT NULL,
    hidden     INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE INDEX idx_sticker_packs_user ON sticker_packs (user_id);

CREATE TABLE stickers (
    id         TEXT    PRIMARY KEY,
    pack_id    TEXT    NOT NULL REFERENCES sticker_packs(id) ON DELETE CASCADE,
    blob_sha   TEXT    NOT NULL,
    created_at INTEGER NOT NULL,
    sort_order INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX idx_stickers_pack ON stickers (pack_id);
