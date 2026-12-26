# Command options, sync/async runs, and MCP

`POST /command` runs a text command, either as a desktop assistant turn or as a headless, isolated run with per-run overrides and custom MCP servers.

- **CMD-1** `POST /command` accepts optional boolean flags controlling its side effects:
  - `interrupt_speech` (default `true`): stops desktop TTS before running when `true`; leaves speech playing when `false`.
  - `ui` (default `true`): updates the desktop dot and chat panel when `true`; leaves them untouched when `false`.
  - `history` (default `true`): runs in the active conversation (persisting history and resuming its session) when `true`; runs ephemerally without reading or writing history or persisting a session when `false`. Multiple `history: false` runs may execute concurrently.
  - `raw` (default `false`): omits Saambha's desktop system prompt, skills, and JSON-component reply validation when `true`, returning the plain text reply as `{"input": "<trimmed text>", "text": "<reply>"}` without `details`, `ui`, or `next`.
- **CMD-2** `POST /command` accepts optional overrides scoped to that run only, without modifying `preferences.json`:
  - `system_prompt` (string): replaces the system prompt for this run.
  - `harness`, `model`, `effort` (strings): override picks for this run. When `harness` is given without `model`, the model defaults to that harness's default model. Unknown or invalid values return `400`.
  - `max_turns` (integer >= 1): caps the number of agent turns (`0` returns `400`).
  - `tools` (array of strings): explicit allow-list of built-in tools; `[]` disables all built-in tools (no shell, no files).
  - `mcp_servers` (object mapping server name to `{"url": "<http(s) url>", "headers"?: { ... }}` or `{"command": "<exe>", "args"?: [...], "env"?: { ... }}`): attaches those MCP servers for this run only and allows their tools without prompting. Invalid server specs return `400`.
- **CMD-3** `POST /command` accepts `async` (boolean, default `false`):
  - When `async` is `false` (sync), the request waits for the run to finish and returns `200` with the reply, or `500` with `{"detail": "<reason>"}` if the harness fails (non-zero exit, timeout, or unreachable model/MCP server). If the client closes the connection before the run finishes, Saambha cancels the run immediately.
  - When `async` is `true`, `POST /command` starts the run in the background and returns `202` immediately with `{"id": "<run_id>"}`.
  - `GET /command/{id}` returns `200` with `{"id": "<run_id>", "status": "running" | "done" | "failed" | "cancelled"}`, including `result` (the same object a sync `200` returns) when `status` is `"done"`, or `error` (string) when `status` is `"failed"` (including harness failures). Unknown IDs return `404`.
  - `DELETE /command/{id}` cancels a running async command immediately and returns `200` with `{"ok": true}` (idempotent if already finished or cancelled; `404` for unknown IDs).
- **CMD-4** `POST /stop` without a body (or without `id`) cancels active desktop (`ui: true`) commands (setting any async `ui: true` run's status to `"cancelled"`) and stops desktop speech, leaving scheduled task runs (`task`) and `ui: false` runs running. With `{"id": "<run_id>"}`, `POST /stop` cancels only that run (`status: "cancelled"`) and returns `404` for an unknown ID.
- **CMD-5** Combining `task` with `history: false`, `raw: true`, `async: true`, or any per-run override returns `400`. If the chosen harness does not support a requested option (such as `mcp_servers`, `max_turns`, or `tools`), `POST /command` returns `400` naming the unsupported option.
- **CMD-6** `claude_code`, `agy`, and `builtin` support every option in CMD-1 through CMD-3 (`interrupt_speech`, `ui`, `history`, `raw`, `system_prompt`, `harness`, `model`, `effort`, `max_turns`, `tools`, and `mcp_servers`). For `builtin`, `mcp_servers` attaches HTTP(S) and stdio MCP servers for the run, exposes their tools to the model alongside any allowed built-in tools, and forwards image content returned by MCP tools to the model.
- **CMD-7** `saambha --open-conversation <id> --prompt <text>` opens that conversation and runs the prompt in it
  once, at start; either may be given alone. They are given only on the command line: `SAAMBHA_OPEN_CONVERSATION`
  and `SAAMBHA_PROMPT` in the environment do nothing (what Saambha runs may inherit them), and Saambha sets neither
  for what it runs, such as an agent and its commands. Its other settings are read from the command line or `SAAMBHA_<NAME>`, and passed on.
