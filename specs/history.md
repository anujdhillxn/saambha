# Desktop history

- **HIST-1** On first start with a legacy history, Saambha imports every exchange from
  `SAAMBHA_HISTORY_FILE` (default `~/.local/share/saambha/history.jsonl`) in file order. Its private
  database is `history.sqlite3` beside the default file, or the custom path with `.sqlite3` appended.
  The original is archived byte for byte at the input path with `.pre-sqlite` appended after verification.
  A fresh profile needs no input file. Restarts retain subsequent changes and never duplicate history.
- **HIST-2** If import cannot preserve every exchange, startup reports the problem, identifying a bad
  line by number without exposing its contents. The original remains intact and a corrected import
  can be retried. Missing databases with an archive, conflicting histories and unsupported database
  versions give an explicit error instead of silently replacing or combining data.
- **HIST-3** `saambha history-export` writes the current history as legacy JSON lines to stdout,
  in insertion order, without starting the desktop or modifying history. It preserves session IDs,
  timestamps, automatic prompts, spoken and displayed answers, next commands, steps, usage, titles
  and per-exchange origins. Empty optional fields may be omitted. With no database the command fails
  with an explanatory error. Exported history can seed a fresh profile.
- **HIST-4** A conversation opens at its latest messages. Scrolling up reveals the complete history
  in insertion order without gaps or duplicates, including equal timestamps. New replies and
  interactive edits affect only the intended exchange. A branch keeps an independent copy even if
  its source is deleted. Tasks, subtasks, pins, titles, undo and harness handoff follow their chat
  and task contracts across restarts.
- **HIST-5** With a short chat open, large prompts and replies in unrelated conversations do not
  need to fit in memory. A quiet open chat with 30 exchanges and 200 other titled conversations
  containing 32 MiB of unrelated chat content fits the COST-2 memory budget.
