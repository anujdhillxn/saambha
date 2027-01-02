# Saambha

Because having bloated software is no longer an excuse in the era of AI.

Saambha is a native Rust AI assistant and agent harness for Linux: rich interactive chat, live dashboards, scheduled tasks, background agents, and local voice in a single process idling at 21 MB of memory and 0% CPU. Talk to it, type to it, or switch to a Saambha running on another machine over SSH.

![Saambha chat with live tool steps, charts, cards, and interactive choices](docs/images/chat.png)

## What it does

- **Always a click or key away.** A small dot floats above your windows—click it for chat, pop it out into a window (`F11` for fullscreen), or press `Super+C` to speak (local `whisper.cpp` and `piper` run only while you use them).
- **Bring any AI, on any machine.** Use local models via Ollama or plug in [Claude Code](https://claude.com/claude-code), [Antigravity CLI](https://antigravity.google/docs/cli), or [Codex CLI](https://developers.openai.com/codex/cli). Switch harnesses, models, or effort mid-conversation, branch or steer runs in flight, and switch between local and remote machines over SSH from the header.
- **Rich UI & live artifacts.** Replies stream live with charts, tables, cards, checklists, forms, and clickable choices—and you can keep live, versioned dashboards and documents in the sidebar with dedicated side chats right beside them.
- **Autonomous background work.** Run scheduled tasks on a timer, watch long-running commands until they finish, or hand work to background subtasks and sandboxed repo agents.
- **Learns new skills.** Add skills as plain folders in your own git repo—with interactive actions and live data—or ask Saambha to learn something and it writes the skill itself.

### Live artifacts & side chats

![Versioned Homelab Monitor artifact with KPI cards, bar chart, formatted table, and dedicated side chat](docs/images/artifact.png)

### Scheduled tasks & autonomous runs

![Scheduled tasks view showing daily bug-hunt schedule, Run now control, and run history](docs/images/tasks.png)

## Optimized end to end

Saambha runs all day, so launch time, memory, idle CPU, and wakeups are kept to a minimum. Measured on the same Linux machine after settling for 10 seconds idle:

| | Saambha (builtin) | Claude Code | Codex CLI | Antigravity CLI | pi |
|---|---|---|---|---|---|
| Install | 12 MB | 306 MB | 300 MB | 353 MB | 166 MB (+ Node) |
| Time to ready | 0.07 s | 0.15 s | 1.7 s | 3.2 s | 0.36 s |
| Memory, idle (PSS) | 21 MB | 126 MB | 240 MB | 222 MB | 107 MB |
| CPU, idle | 0.0% | 0.4% | 0.8% | 0.2% | 0.0% |
| Wakeups / s, idle | 0.2 | 11 | 9 | 39 | 0.2 |
| Threads, idle | 8 | 12 | 64 | 23 | 11 |
| Open files, idle | 24 | 17 | 65 | 39 | 26 |

Against a stand-in model that answers immediately, Saambha's built-in agent goes from launch to first reply in **0.07 s** and **2 ms** per reply after that (vs. **0.26 s** and **19 ms** for Claude Code), and stays under **60 MB** PSS even with the chat open and 5 conversations running at once.

## Install

Download the `.deb` (Ubuntu / Pop!_OS 24.04, amd64) or `.tar.gz` (x86-64) from [GitHub Releases](https://github.com/anujdhillxn/saambha/releases) ([changelog](CHANGELOG.md)):

```bash
sudo apt install ./saambha_0.1_amd64.deb
```

Launch Saambha from your applications menu or run `saambha`. First launch walks you through picking an AI harness, voice devices, and login startup.

### Remote machines

Switch between machines from the host button in the header bar (**+ Add host**)—Saambha starts the remote server over SSH if needed and reconnects automatically—or launch straight into one:

```bash
saambha --ssh <[user@]host>
```

See [CLI & headless server](docs/cli.md) for headless servers, custom SSH flags, and direct `--connect` setups.

### Build from source

```bash
./dev-setup.sh
```

## Docs

- [CLI & headless server](docs/cli.md) — `saambha server`, headless builds, remote options, and all CLI subcommands.
- [Local HTTPS API](docs/api.md) — endpoints, loopback TLS auth, and OpenAPI schema.
