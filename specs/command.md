# Command options, sync/async runs, and MCP

`POST /command` runs a text command, either as a desktop assistant turn or as a headless, isolated run with per-run overrides and custom MCP servers.

- **CMD-1** `POST /command` accepts optional boolean flags controlling its side effects:
  - `interrupt_speech` (default `true`): stops desktop TTS before running when `true`; leaves speech playing when `false`.
  - `ui` (default `true`): updates the desktop dot and chat panel when `true`; leaves them untouched when `false`.
  - `history` (default `true`): when `true` and none of `conversation`, `agent`, `task`, or `parent` is given, runs in the active conversation (persisting history and resuming its session); when `false`, runs ephemerally without reading or writing history or persisting a session. Multiple `history: false` runs may execute concurrently.
  - `raw` (default `false`): omits Saambha's desktop system prompt, skills, and JSON-component reply validation when `true`, returning the plain text reply as `{"input": "<trimmed text>", "text": "<reply>"}` without `details`, `ui`, or `next`.
- **CMD-2** `POST /command` accepts optional overrides scoped to that run only, without modifying `preferences.json`:
  - `system_prompt` (string): replaces the system prompt for this run.
  - `harness`, `model`, `effort` (strings): override picks for this run. When `harness` is given without `model`, the model defaults to that harness's default model. Unknown or invalid values return `400`.
  - `max_turns` (integer >= 1): caps the number of agent turns (`0` returns `400`).
  - `tools` (array of strings): explicit allow-list of built-in tools; `[]` disables all built-in tools (no shell, no files).
  - `mcp_servers` (object mapping server name to `{"url": "<http(s) url>", "headers"?: { ... }}` or `{"command": "<exe>", "args"?: [...], "env"?: { ... }}`): attaches those MCP servers for this run only and allows their tools without prompting. Invalid server specs return `400`.
- **CMD-3** `POST /command` accepts `async` (boolean, default `false`):
  - When `async` is `false` (sync), the request waits for the run to finish and returns `200` with the reply, or `500` with `{"detail": "<reason>"}` if the harness fails (non-zero exit, timeout, or unreachable model/MCP server). If the client closes the connection before the run finishes, Saambha cancels the run immediately.
  - When `async` is `true`, `POST /command` starts the run in the background and returns `202` immediately with `{"id": "<run_id>"}`, plus `"conversation": "<conv_id>"` when the run uses a persisted, agent, or subtask conversation.
  - `GET /command/{id}` returns `200` with `{"id": "<run_id>", "status": "running" | "done" | "failed" | "cancelled"}`, including `result` (the same object a sync `200` returns) when `status` is `"done"`, or `error` (string) when `status` is `"failed"` (including harness failures). Unknown IDs return `404`.
  - `DELETE /command/{id}` cancels a running async command immediately and returns `200` with `{"ok": true}` (idempotent if already finished or cancelled; `404` for unknown IDs).
- **CMD-4** `POST /stop` without a body (or without `id`) cancels active desktop (`ui: true`) commands (setting any async `ui: true` run's status to `"cancelled"`) and stops desktop speech, leaving scheduled task runs (`task`), subtask runs (`parent`), and `ui: false` runs running. With `{"id": "<run_id>"}`, `POST /stop` cancels only that run (`status: "cancelled"`) and returns `404` for an unknown ID.
- **CMD-5** Invalid combinations and unsupported options return `400`:
  - Combining `task` with `history: false`, `raw: true`, `async: true`, `parent`, `conversation`, or any per-run override (`harness`, `model`, `effort`, `system_prompt`, `max_turns`, `tools`, `mcp_servers`). Combining `task` with `agent` is allowed (TASK-6).
  - Unknown `agent`, or combining `agent` with `conversation`, `raw: true`, or any per-run override (`harness`, `model`, `effort`, `system_prompt`, `max_turns`, `tools`, `mcp_servers`).
  - Empty `parent`, `parent` without `async: true`, or combining `parent` with `history: false`, `raw: true`, or `task`.
  - Unknown `conversation` (neither in history nor an agent task), combining `conversation` with `history: false`, combining a named agent's `conversation` with `raw: true` or any per-run override, or combining `conversation` with `parent` when that conversation is not a subtask of `parent`.
  - If the chosen harness does not support a requested option (such as `mcp_servers`, `max_turns`, or `tools`), `POST /command` returns `400` naming the unsupported option.
- **CMD-6** `claude_code`, `agy`, and `builtin` support every option in CMD-1 through CMD-3 (`interrupt_speech`, `ui`, `history`, `raw`, `system_prompt`, `harness`, `model`, `effort`, `max_turns`, `tools`, and `mcp_servers`). For `builtin`, `mcp_servers` attaches HTTP(S) and stdio MCP servers for the run, exposes their tools to the model alongside any allowed built-in tools, and forwards image content returned by MCP tools to the model.
- **CMD-7** `saambha --open-conversation <id> --prompt <text>` opens that conversation and runs the prompt in it
  once, at start; either may be given alone. They are given only on the command line: `SAAMBHA_OPEN_CONVERSATION`
  and `SAAMBHA_PROMPT` in the environment do nothing (what Saambha runs may inherit them), and Saambha sets neither
  for what it runs, such as an agent and its commands. Its other settings are read from the command line or `SAAMBHA_<NAME>`, and passed on.
- **CMD-8** `POST /command` accepts optional `agent` (a named agent listed by `GET /agents`) and `conversation` (an existing conversation ID):
  - With `agent`, Saambha starts a fresh conversation for that named agent (standalone with no parent unless `parent` is also set), runs the prompt in its own repo worktree with its `AGENT.md` settings, sandbox mode (AGENT-11 through AGENT-14), task inbox (AGENT-10), live tool steps (AGENT-1), and branch hand-back (AGENT-2, AGENT-3). Sync `200` (and `GET /command/{id}`'s `result` when `status` is `"done"`) returns `{"input": "<trimmed text>", "text": "<reply>", "conversation": "<id>", "branch": "<branch>" | null, "files": [<changed files>]}`, with `branch: null` and `files: []` when nothing changed. With `history: true` (default), the conversation is titled from its prompt (CHAT-12), persisted in history, and shown top-level in **Conversations** with its agent badge (unless nested under `parent` or `task`). With `history: false`, it skips history and sidebar persistence while keeping worktree execution and branch hand-back. With `ui: false`, it leaves the dot and chat panel untouched.
  - With `conversation`, Saambha continues that existing conversation without changing the chat's active open conversation or picks. When `conversation` belongs to a named agent, it runs that agent in its existing worktree, hands back its changes on its branch, and returns the agent result shape (`input`, `text`, `conversation`, `branch`, `files`). Otherwise it continues as main Saambha using that conversation's picks (plus any per-run overrides) and returns the regular or raw result shape.
- **CMD-9** Every HTTP API endpoint has a 1-to-1 CLI subcommand with matching names talking to the running local HTTPS server (`https://127.0.0.1:<port>`):
  - `saambha command run [flags] [--] <text>` sends `POST /command` (CLI defaults `typed: true`, `speak: "none"`). Every `POST /command` JSON field maps 1-to-1 to a `--kebab-case` flag before `<text>` (`--flag value` or `--flag=value`): `--agent`, `--conversation`, `--parent`, `--task`, `--async [true|false]`, `--raw [true|false]`, `--history <true|false>`, `--ui <true|false>`, `--speak <desktop|none>`, `--interrupt-speech <true|false>`, `--typed <true|false>`, `--harness`, `--model`, `--effort`, `--system-prompt`, `--max-turns`, `--tools <csv>` (empty string `""` for `[]`), and `--mcp-servers <json|@file>`. Bare boolean flags set `true`; `--` ends flag parsing. Optional `--json` prints the raw JSON response; otherwise sync runs print the reply (plus conversation ID and hand-back branch/files for agent runs), and `--async` runs print the run ID and conversation ID.
  - `saambha command get <id>` sends `GET /command/{id}` and prints the JSON response.
  - `saambha command delete <id>` sends `DELETE /command/{id}` and prints the JSON response.
  - `saambha status` sends `GET /status` and prints the JSON response.
  - `saambha stop [--id <id>]` sends `POST /stop` (with `{"id": "<id>"}` when `--id` is given) and prints the JSON response.
  - `saambha reset` sends `POST /reset` and prints the JSON response.
  - `saambha restart [flags...]` sends `POST /restart`.
  - `saambha watch [--conversation <id>] [--cwd <dir>] <command>` sends `POST /watch` (WATCH-1).
  - `saambha agents` sends `GET /agents`.
  - `saambha artifacts <list|get|set|refresh|delete> ...` manages `/artifacts/*` (ART-2).
  - `saambha listen` drives `/listen` and `/voice` (API-6).
  - Unknown flags, missing required arguments, or server error responses print the reason to stderr and exit non-zero.
