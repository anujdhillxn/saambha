-- Schema version 5: the scheduled tasks and the links to their runs' conversations (specs/saambha.sql).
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

CREATE INDEX task_runs_order ON task_runs(task_name, created_at ASC, id ASC);
