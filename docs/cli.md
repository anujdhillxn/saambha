# CLI & Headless Server

The `saambha` binary runs the desktop app, runs the headless server without a display, or drives a running instance over the [local HTTPS API](api.md).

## Running Saambha

```bash
# Desktop app (floating dot, chat panel, and local HTTPS API)
saambha [--<setting> <value> ...] [--open-conversation <id>] [--prompt <text>]

# Headless server (local HTTPS API and background services, no display or GTK UI)
saambha server [--<setting> <value> ...] [--open-conversation <id>] [--prompt <text>]

# Remote UI client (desktop dot and chat panel connected to a running Saambha server over HTTPS + SSE)
saambha --connect <https-url> [--ca <path>] [--open-conversation <id>] [--prompt <text>]

# Remote UI client over SSH (discovers remote port and ca.pem, starts remote server if needed, manages tunnel)
saambha --ssh <dest> [--remote-port <port>] [--remote-bin <path>] [--ssh-bin <path>] [--open-conversation <id>] [--prompt <text>]
```

- Setting overrides (`--<setting> <value>` or `--<setting>=<value>`, e.g. `--port 9000`, `--harness agy`) apply for that run only and override `SAAMBHA_<SETTING>` environment variables and `preferences.json`.
- For `server`, `settings`, and `listen`, setting flags (plus `--open-conversation` and `--prompt` for `server`) are accepted both before and after the subcommand.
- `saambha server` skips first-run setup and exits `0` on `SIGTERM` or `SIGINT`. Restarting a headless server (`saambha restart` / `POST /restart`) keeps it headless.
- `saambha --connect <https-url> [--ca <path>]` skips local server startup, local DB access, and first-run setup, running all UI features over the target server's HTTPS JSON + SSE APIs (`--ca` defaults to the configured `ca.pem`). If the server drops or restarts, the dot shows `Reconnecting…` and resyncs automatically once `/events` reconnects.
- `saambha --ssh <dest>` discovers the remote port (unless `--remote-port` is passed) and fetches `ca.pem` via `<remote-bin> settings` (`--remote-bin` defaults to `saambha`, `--ssh-bin` / `SAAMBHA_SSH_BIN` defaults to `ssh`), starts `<remote-bin> server` detached if nothing is listening, manages the local loopback port-forwarding tunnel (re-establishing it automatically if dropped), and terminates the tunnel process when the UI exits.
- In desktop UI mode (local, `--connect`, or `--ssh`), the chat header's **Host** switcher lists the local hostname or initial remote target and all saved SSH hosts. Choose **+ Add host** to open the SSH form. Hosts are saved locally in `$XDG_STATE_HOME/saambha/hosts.json` (`~/.local/state/saambha/hosts.json`). Selecting a host switches the entire UI and closes the previous SSH tunnel.

### Building without desktop UI libraries

The desktop UI is gated behind the default `ui` Cargo feature. On a headless machine without GTK 4 installed:

```bash
scripts/gen_certs.sh src/desktop
cd src/desktop && cargo build --release --no-default-features
```

A `--no-default-features` binary links no GTK, GLib, or X11 libraries. Both `saambha` and `saambha server` run headless, and every CLI subcommand below works as usual.

## Subcommands

All API subcommands talk to `https://127.0.0.1:<port>` (default `8765`, overridable via `--port` before the subcommand or `SAAMBHA_PORT`) using the local CA certificate (`ca.pem`). Every API subcommand accepts `--json` to print the raw JSON response.

### `saambha commands`

Run, inspect, or cancel commands (`/commands*`):

```bash
saambha commands run [flags] [--] <text>
saambha commands get <id>
saambha commands delete <id>
```

`commands run` defaults to `typed=true` and `speak=none`. Flags map 1-to-1 to [`POST /commands`](api.md#post-commands):

| Flag | Description |
|---|---|
| `--agent <name>` | Run as a named repo agent (`saambha agents`) in its own worktree |
| `--conversation <id>` | Continue an existing conversation (regular, agent, subtask, or artifact chat) |
| `--parent <id>` | Run as a subtask under `<id>` and report back when done (requires `--async`) |
| `--task <name>` | Run as a scheduled task (combinable with `--agent`) |
| `--artifact <slug>[:<version>]` | Pass open-artifact context alongside the command |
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

### State, lifecycle, waiting queue & audio

```bash
saambha status                          # GET /status (live runtime snapshot)
saambha events                          # GET /events (SSE stream of status snapshots, one JSON line per event)
saambha open <id>                       # PUT /open (resume conversation)
saambha close                           # DELETE /open (next command starts a new conversation)
saambha stop                            # POST /stop (active desktop runs + speech)
saambha restart [--<setting> <val> ...] # POST /restart (restarts once idle; supports --open-conversation, --prompt)
saambha waiting steer <id>              # POST /waiting/{id}/steer
saambha waiting delete <id>             # DELETE /waiting/{id}
saambha listen                          # Toggle voice recording (/listen and /voice)
saambha speech pause|resume|stop        # PATCH /speech or DELETE /speech
```

### `saambha conversations` & `saambha picks`

```bash
saambha conversations list
saambha conversations get <id>
saambha conversations delete <id>
saambha conversations stop <id>
saambha conversations branch <id> [--before <exchange>]
saambha conversations compact <id>
saambha conversations picks <id> [--harness <h>] [--model <m>] [--effort <e>]
saambha conversations exchanges <id> [--before <n> | --after <n> | --from <n> [--to <n>]] [--limit <n>]
saambha conversations check <id> <exchange> --path <csv> --done <true|false>
saambha conversations choose <id> <exchange> --path <csv> <choice> ...
saambha conversations refill <id> <exchange> --path <csv> <json|@file>
saambha picks [--harness <h>] [--model <m>] [--effort <e>]
```

### `saambha watches` & `saambha tasks`

```bash
saambha watches list
saambha watches start [--conversation <id>] [--cwd <dir>] <command>
saambha watches delete <id>

saambha tasks list
saambha tasks get <name>
saambha tasks add <name> --schedule <expr> (--prompt <text> [--agent <agent>] | --exec <cmd> [--cwd <dir>]) [--description <text>] [--on <true|false>] [--catch-up <true|false>]
saambha tasks set <name> [--on <true|false>] [--schedule <expr>] [--description <text>] [--prompt <text>] [--exec <cmd>] [--agent <agent|none>] [--cwd <dir|none>] [--catch-up <true|false>]
saambha tasks delete <name>
saambha tasks run <name>
```

`watches start` defaults `--conversation` to `$SAAMBHA_CONVERSATION` and `--cwd` to the caller's working directory.

### `saambha artifacts`

```bash
saambha artifacts list
saambha artifacts get <slug> [--version <n>]
saambha artifacts set <slug> --title <title> [--subtitle <subtitle>] [--data <file>] [<body-file>]
saambha artifacts refresh <slug>
saambha artifacts delete <slug> [--version <n>]
saambha artifacts restore <slug> <version>
saambha artifacts chats <slug> [new | select <id> | attach <id>]
```

When `<body-file>` is omitted, `set` reads the body JSON from stdin.

### `saambha harnesses`, `agents`, `settings` & `preferences`

```bash
saambha harnesses list [--probe]
saambha harnesses models <name> [--all]
saambha harnesses set-model <name> <model> [--effort <e|none>] [--auto-compact <f|none>] [--hidden <true|false>]
saambha agents
saambha settings [--json]
saambha preferences get
saambha preferences set [--auto-compact <f>] [--role-new-chats <harness:model>] [--role-titles <harness:model|none>] [--role-tasks <harness:model|none>] [--voice-disabled <true|false>] [--microphone <name>] [--speaker <name>] [--voice-model <path|none>] [--skills-dir <colon-paths>] [--agent-timeout <secs>]
```

### `saambha actions`, `providers`, `refs` & `logs`

```bash
saambha actions run <name> [<json|@file>]
saambha providers list
saambha providers run <name> [<json|@file>]
saambha providers stream <name> [<json|@file>]
saambha refs get <path>
saambha refs stream <path>
saambha logs get [--offset <n>]
saambha logs stream [--offset <n>]
```

`events`, `providers stream`, and `refs stream` print each SSE event's JSON data payload on its own line (`--json` prints the same). `logs stream` prints raw log text chunks as they arrive by default, or each `log` event's JSON payload on its own line with `--json`. If a stream is cut off by the server, the CLI exits non-zero.
