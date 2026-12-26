-- What schema version 3 adds: the data an artifact's body shows. The table is made anew, as in specs/saambha.sql.
DROP INDEX artifact_versions_latest;
ALTER TABLE artifact_versions RENAME TO artifact_versions_before;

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

INSERT INTO artifact_versions(slug, version, title, subtitle, body_json, created_at)
SELECT slug, version, title, subtitle, body_json, created_at FROM artifact_versions_before;
DROP TABLE artifact_versions_before;
