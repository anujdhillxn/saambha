-- What schema version 2 adds: the artifacts (specs/artifacts.md), each with its latest revisions.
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
    created_at REAL NOT NULL,
    PRIMARY KEY (slug, version)
) STRICT;

CREATE INDEX artifact_versions_latest ON artifact_versions(slug, version DESC);
