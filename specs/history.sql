-- The chat history's database (HIST-1): schema version 1 (PRAGMA user_version = 1), foreign_keys ON.
-- Times are Unix seconds. A conversation's session is its id; an exchange is one command and its answer,
-- in insertion order by id. automatic marks Saambha's own commands; details is the reply's component JSON;
-- origin is the conversation a branched exchange was copied from.
CREATE TABLE conversations (
    id             INTEGER PRIMARY KEY,
    session        TEXT NOT NULL UNIQUE,
    title          TEXT NOT NULL DEFAULT '',
    first_at       REAL NOT NULL,
    last_at        REAL NOT NULL,
    first_answered INTEGER NOT NULL DEFAULT 0 CHECK (first_answered IN (0, 1))
) STRICT;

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
    origin          TEXT NOT NULL DEFAULT ''
) STRICT;

-- Insertion order survives duplicate timestamps and clock adjustments.
CREATE INDEX exchanges_page ON exchanges(conversation_id, id DESC);
CREATE INDEX conversations_recent ON conversations(last_at DESC, id ASC);
