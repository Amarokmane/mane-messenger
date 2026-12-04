-- 0019_events.sql
-- M27: участие в событиях и напоминания.
--
-- event_attendees — голос участия: 'going' | 'declined'. Строки нет — «none».
-- event_reminders — дедупликация push: (message_id, user_id, kind), где kind
-- 'soon' (за 15 минут) или 'start' (в момент начала). Повторов нет.

CREATE TABLE event_attendees (
    message_id TEXT    NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    user_id    TEXT    NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    status     TEXT    NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (message_id, user_id),
    CHECK (status IN ('going', 'declined'))
);

CREATE INDEX idx_event_attendees_message
    ON event_attendees (message_id, status);

CREATE INDEX idx_event_attendees_user
    ON event_attendees (user_id, message_id);

CREATE TABLE event_reminders (
    message_id TEXT    NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    user_id    TEXT    NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    kind       TEXT    NOT NULL,
    sent_at    INTEGER NOT NULL,
    PRIMARY KEY (message_id, user_id, kind),
    CHECK (kind IN ('soon', 'start'))
);

CREATE INDEX idx_event_reminders_user
    ON event_reminders (user_id, message_id);
