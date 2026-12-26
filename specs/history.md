# Desktop history

- **HIST-1** Saambha's database is an SQLite database (3.37 or later, `PRAGMA user_version = 3`,
  `foreign_keys = ON`) at `SAAMBHA_DATABASE` (falling back to `SAAMBHA_HISTORY_DATABASE` when unset,
  default `~/.local/share/saambha/saambha.sqlite3`), in the schema `specs/saambha.sql` gives. When the
  default path is used, `saambha.sqlite3` does not exist, and a legacy `history.sqlite3` exists in the same
  folder, Saambha moves `history.sqlite3` (and any `-wal`/`-shm` sidecars) to `saambha.sqlite3` on startup.
  A fresh profile starts with an empty database and creates it. Saambha shows whatever history a database
  in that schema holds, however it was written, and keeps every change across restarts.
  An exchange whose `steps_json` or `usage_json` Saambha can't read shows without its steps or usage;
  the rest of its conversation shows as usual.
- **HIST-2** A database of schema version 1 (without the artifact tables) or 2 (without `data_json`, and with
  an index `artifact_versions_latest`) is upgraded in place to version 3 atomically on startup, without losing
  any conversations, exchanges, or artifacts. A database Saambha can't use (not SQLite, or of any schema version other than 1 to 3) stops
  startup with an error naming the file, and is left as it was.
- **HIST-4** A conversation opens at its latest messages. Scrolling up reveals the complete history
  in insertion order without gaps or duplicates, including equal timestamps. New replies and
  interactive edits affect only the intended exchange. A branch keeps an independent copy even if
  its source is deleted. Tasks, subtasks, pins, titles, undo and harness handoff follow their chat
  and task contracts across restarts.
- **HIST-5** With a short chat open, large prompts and replies in unrelated conversations do not
  need to fit in memory. A quiet open chat with 30 exchanges and 200 other titled conversations
  containing 32 MiB of unrelated chat content fits the COST-2 memory budget.
