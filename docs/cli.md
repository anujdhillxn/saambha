# CLI & Headless Server

The `saambha` binary runs the desktop app, runs the headless server without a display, or drives a running instance over the [local HTTPS API](api.md).

## Running Saambha

```bash
# Desktop app (floating dot, chat panel, and local HTTPS API)
saambha [--<setting> <value> ...] [--open-conversation <id>] [--prompt <text>]

# Headless server (local HTTPS API and background services, no display or GTK UI)
saambha server [--<setting> <value> ...] [--open-conversation <id>] [--prompt <text>]
```

- Setting overrides (`--<setting> <value>` or `--<setting>=<value>`, e.g. `--port 9000`, `--harness agy`) apply for that run only and override `SAAMBHA_<SETTING>` environment variables and `preferences.json`.
- For `server`, `settings`, and `listen`, setting flags (plus `--open-conversation` and `--prompt` for `server`) are accepted both before and after the subcommand.
- `saambha server` skips first-run setup and exits `0` on `SIGTERM` or `SIGINT`. Restarting a headless server (`saambha restart` / `POST /restart`) keeps it headless.

### Building without desktop UI libraries

The desktop UI is gated behind the default `ui` Cargo feature. On a headless machine without GTK 4 installed:

```bash
scripts/gen_certs.sh src/desktop
cd src/desktop && cargo build --release --no-default-features
```

A `--no-default-features` binary links no GTK, GLib, or X11 libraries. Both `saambha` and `saambha server` run headless, and every CLI subcommand below works as usual.

## Subcommands

All API subcommands talk to `https://127.0.0.1:<port>` (default `8765`, overridable via `--port` before the subcommand or `SAAMBHA_PORT`) using the local CA certificate (`ca.pem`).

### `saambha command`

Run, inspect, or cancel commands:

```bash
saambha command run [flags] [--] <text>
saambha command get <id>
saambha command delete <id>
```

`command run` defaults to `typed=true` and `speak=none`. Flags map 1-to-1 to [`POST /command`](api.md#post-command):

| Flag | Description |
|---|---|
| `--agent <name>` | Run as a named repo agent (`saambha agents`) in its own worktree |
| `--conversation <id>` | Continue an existing conversation (regular, agent, or subtask) |
| `--parent <id>` | Run as a subtask under `<id>` and report back when done (requires `--async`) |
| `--task <name>` | Run as a scheduled task (combinable with `--agent`) |
| `--async [true\|false]` | Run in the background; prints run ID (and conversation ID) immediately |
| `--raw [true\|false]` | Skip desktop system prompt, skills, and JSON reply validation |
| `--history <true\|false>` | Persist conversation history/session (default `true`; `false` runs ephemerally) |
| `--ui <true\|false>` | Update the desktop dot and chat panel (default `true`) |
| `--speak <desktop\|none>` | Speak the reply on desktop or suppress speech (CLI default `none`) |
| `--interrupt-speech <true\|false>` | Stop ongoing desktop speech before running (default `true`) |
| `--typed <true\|false>` | Answer as typed text rather than spoken (CLI default `true`) |
| `--harness <name>` | Per-run harness override (`builtin`, `agy`, `claude`, `codex`) |
| `--model <name>` | Per-run model override |
| `--effort <level>` | Per-run effort override (`off`, `low`, `medium`, `high`, `xhigh`) |
| `--system-prompt <text>` | Replace the system prompt for this run |
| `--max-turns <n>` | Cap agent turns (`>= 1`) |
| `--tools <csv>` | Comma-separated built-in tool allow-list (`""` disables all built-in tools) |
| `--mcp-servers <json\|@file>` | Attach per-run MCP servers from inline JSON or `@path/to/file.json` |
| `--json` | Print the raw JSON response instead of formatted text |

Use `--` to stop flag parsing if `<text>` starts with `--`.

### `saambha status` / `stop` / `reset` / `restart`

```bash
saambha status                          # GET /status
saambha stop [--id <run-id>]            # POST /stop (desktop runs + speech, or one run by ID)
saambha reset                           # POST /reset (next command starts a new conversation)
saambha restart [--<setting> <val> ...] # POST /restart (restarts once idle; supports --open-conversation, --prompt)
```

### `saambha watch`

Run a shell command in the background and wake a conversation with its exit status and output when it finishes:

```bash
saambha watch [--conversation <id>] [--cwd <dir>] <command>
```

Defaults `--conversation` to `$SAAMBHA_CONVERSATION` and `--cwd` to the caller's working directory.

### `saambha agents`

List configured named agents (`GET /agents`):

```bash
saambha agents
```

### `saambha artifacts`

Manage persistent component boards and documents (`GET`/`PUT`/`POST`/`DELETE /artifacts*`):

```bash
saambha artifacts list
saambha artifacts get <slug> [--version <n>]
saambha artifacts set <slug> --title <title> [--subtitle <subtitle>] [--data <file>] [<body-file>]
saambha artifacts refresh <slug>
saambha artifacts delete <slug>
```

When `<body-file>` is omitted, `set` reads the body JSON from stdin.

### `saambha listen` & `saambha settings`

```bash
saambha listen     # Toggle voice recording (starts recording, or stops and sends to POST /voice)
saambha settings   # Print resolved settings as shell variables
```
