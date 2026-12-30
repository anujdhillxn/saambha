-- Saambha's database (HIST-1, ART-1, TASK-7): schema version 5 (PRAGMA user_version = 5), foreign_keys ON.
-- Times are Unix seconds. A conversation's session is its id; an exchange is one command and its answer,
-- in insertion order by id. automatic marks Saambha's own commands; details is the reply's component JSON;
-- origin is the conversation a branched exchange was copied from; session_point is where the answer ended in
-- its harness's session, as JSON ({"harness": "claude", "at": "<the harness's own id>"}), or '' if unknown.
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
    origin          TEXT NOT NULL DEFAULT '',
    session_point   TEXT NOT NULL DEFAULT ''
) STRICT;

-- Each artifact has a unique slug and a monotonic latest_version;
-- artifact_versions holds up to SAAMBHA_ARTIFACT_MAX_VERSIONS most recent revisions per artifact.
CREATE TABLE artifacts (
    slug           TEXT PRIMARY KEY,
    latest_version INTEGER NOT NULL CHECK (latest_version >= 1),
    updated_at     REAL NOT NULL
) STRICT;

CREATE TABLE artifact_versions (
    slug       TEXT NOT NULL REFERENCES artifacts(slug) ON DELETE CASCADE,
    version    INTEGER NOT NULL CHECK (version >= 1),
    title      TEXT NOT NULL,
    subtitle   TEXT NOT NULL DEFAULT '',
    body_json  TEXT NOT NULL,
    data_json  TEXT NOT NULL DEFAULT '{}',
    created_at REAL NOT NULL,
    PRIMARY KEY (slug, version)
) STRICT;

-- Scheduled tasks (TASK-7) and their run conversation links (TASK-1, TASK-4).
-- Each scheduled task defines either a prompt (with optional named agent) or a shell exec command (with optional cwd).
CREATE TABLE tasks (
    name        TEXT PRIMARY KEY,
    description TEXT NOT NULL DEFAULT '',
    schedule    TEXT NOT NULL,
    prompt      TEXT,
    exec        TEXT,
    agent       TEXT,
    cwd         TEXT,
    enabled     INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    catch_up    INTEGER NOT NULL DEFAULT 1 CHECK (catch_up IN (0, 1)),
    next_run_at REAL,
    created_at  REAL NOT NULL,
    updated_at  REAL NOT NULL,
    CHECK ((prompt IS NOT NULL AND exec IS NULL) OR (prompt IS NULL AND exec IS NOT NULL))
) STRICT;

CREATE TABLE task_runs (
    id         INTEGER PRIMARY KEY,
    task_name  TEXT NOT NULL,
    session    TEXT NOT NULL,
    created_at REAL NOT NULL,
    UNIQUE (task_name, session)
) STRICT;

-- Insertion order survives duplicate timestamps and clock adjustments.
CREATE INDEX exchanges_page ON exchanges(conversation_id, id DESC);
CREATE INDEX conversations_recent ON conversations(last_at DESC, id ASC);
CREATE INDEX task_runs_order ON task_runs(task_name, created_at ASC, id ASC);
