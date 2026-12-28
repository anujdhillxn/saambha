-- What schema version 4 adds: where each answer ended in its harness's session. The table is made anew, as in specs/saambha.sql.
DROP INDEX exchanges_page;
ALTER TABLE exchanges RENAME TO exchanges_before;

CREATE TABLE exchanges (
    id              INTEGER PRIMARY KEY,
    conversation_id INTEGER NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
    asked_at        REAL NOT NULL,
    automatic       INTEGER NOT NULL DEFAULT 0 CHECK (automatic IN (0, 1)),
    said            TEXT NOT NULL DEFAULT '',
    reply           TEXT NOT NULL DEFAULT '',
    details         TEXT NOT NULL DEFAULT '',
    next_command    TEXT NOT NULL DEFAULT '',
    steps_json      TEXT NOT NULL DEFAULT '[]',
    usage_json      TEXT,
    origin          TEXT NOT NULL DEFAULT '',
    session_point   TEXT NOT NULL DEFAULT ''
) STRICT;

INSERT INTO exchanges(id, conversation_id, asked_at, automatic, said, reply, details, next_command, steps_json, usage_json, origin)
SELECT id, conversation_id, asked_at, automatic, said, reply, details, next_command, steps_json, usage_json, origin FROM exchanges_before;
DROP TABLE exchanges_before;
CREATE INDEX exchanges_page ON exchanges(conversation_id, id DESC);
