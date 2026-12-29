# Subtasks

Background child conversations started from a parent conversation via `POST /command` with `async: true` and
`parent` (CLI: `saambha command run --async --parent <id> ...`), run either by Saambha itself or by a named
agent, reporting their replies back to the parent conversation.

- **SUBTASK-1** Sending `POST /command` with `async: true` and non-empty `parent` (CLI: `saambha command run
  --async --parent "$SAAMBHA_CONVERSATION" [--agent <name>] [--harness <h>] [--model <m>] [--effort <e>]
  <task>`) starts a background subtask in a fresh child conversation and returns `202` immediately with
  `{"id": "<run_id>", "conversation": "<conv_id>"}`. When the subtask finishes, its reply (and for a named
  agent, its hand-back branch and files) is delivered back to the parent conversation, waking it.
- **SUBTASK-2** Without `agent` (and without `conversation`), a subtask runs as main Saambha (with its normal
  prompt, tools, skills, and desktop access, without an agent sandbox or repo worktree). Its harness, model,
  and effort default to the parent conversation's picks (falling back to the defaults in `preferences.json`
  and settings), and any `harness`, `model`, or `effort` option overrides that pick for the subtask's
  conversation. When `harness` is given without `model`, the model defaults to that harness's default model
  rather than a model from another harness. The subtask's picks are saved to its own entry in
  `preferences.json` and do not affect the parent conversation's or the chat's active picks.
- **SUBTASK-3** With `agent` (`--agent <name>`), a subtask delegates to that named agent (as listed by
  `saambha agents`), running in its own worktree with its `AGENT.md` settings and the sandbox mode chosen
  for that agent (AGENT-11 through AGENT-14). Both modes provide live tool steps (AGENT-1), a task inbox
  (AGENT-10), and branch hand-back (AGENT-2, AGENT-3). Combining `agent` with `harness`, `model`, `effort`,
  `system_prompt`, `max_turns`, `tools`, `mcp_servers`, or `raw: true` is rejected (`400` / non-zero exit).
- **SUBTASK-4** Carrying on an existing subtask sends `POST /command` with `async: true`, `parent: "<parent>"`,
  `conversation: "<subtask>"`, and `text` (CLI: `saambha command run --async --parent "$SAAMBHA_CONVERSATION"
  --conversation <subtask> <text>`). It runs in the background in that subtask conversation (plain or agent),
  returns `202` with `{"id": "<run_id>", "conversation": "<subtask>"}`, and delivers its reply back to
  `parent` when it finishes.
- **SUBTASK-5** A subtask conversation is titled from its task (CHAT-12), shows live tool steps while running
  and keeps them with its reply (CHAT-5, AGENT-1), counts toward Saambha's running status, and is tracked by
  `GET /command/{id}` and cancellable by `DELETE /command/{id}` (CMD-3) while left running by desktop
  `POST /stop` without `id` (CMD-4). When a plain subtask conversation is open in the chat, the footer shows
  its harness, model, and effort with the regular switcher (CHAT-11), and the user can send follow-up messages
  directly in it. When an agent subtask conversation is open in the chat, the footer shows the agent's harness
  and model with no switcher (AGENT-8), and typing a follow-up runs that agent in its worktree without waking
  its parent (AGENT-15).
- **SUBTASK-6** `POST /command` with `parent` requires `async: true` and non-empty `text` and `parent`
  (`400`/`422` otherwise), rejects `history: false`, `raw: true`, or `task` (`400`), rejects an unknown
  `agent` or invalid `harness`, `model`, or `effort` (`400`), rejects combining `agent` with `conversation`
  or per-run overrides (`400`), and when `conversation` is given requires it to be an existing subtask of
  `parent` (`400` otherwise).
