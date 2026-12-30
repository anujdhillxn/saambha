# Saambha

Because having bloated software is no longer an excuse in the era of AI.

Saambha is a highly optimized agentic harness for the Linux desktop: a single native Rust process that drives agents, their tools and skills, background subtasks and voice, and idles at 21 MB of memory and 0% CPU. Talk to it or type to it—it opens apps, plays music, tweaks settings, sets reminders, answers questions, and learns new skills as you go.

## What it does

- **Always a click or key away.** A small dot floats above your windows. Click it for chat, pop it out into a window (`F11` for fullscreen), or press `Super+C` to speak.
- **Local voice, only when you use it.** Speech-to-text (`whisper.cpp`) and speech output (`piper`) start for each turn and exit when done—nothing sits around burning CPU.
- **Bring any AI.** Run Saambha's built-in agent with local models via Ollama, or plug in [Claude Code](https://claude.com/claude-code), [Antigravity CLI](https://antigravity.google/docs/cli), or [Codex CLI](https://developers.openai.com/codex/cli). Switch harnesses, models, or effort mid-conversation and carry your history across.
- **Hands work to other agents.** Subtasks run in the background in conversations of their own and report back when done. A repo can define its own agents, each limited to the paths it may read and change, working in a sandboxed copy.
- **Keeps what's worth keeping.** Artifacts are live boards and documents of their own, in the chat's sidebar: an agent or a script writes them with `saambha artifacts`, every version can be brought back, and each has chats of its own beside it to ask for changes in, or conversations you link to it.
- **Learns new skills.** Skills are plain folders with a `SKILL.md` in your own git repo—or just ask Saambha to learn something and it writes the skill itself.

## Optimized end to end

Saambha runs all day, so its launch time, memory, idle CPU and wakeups are all kept to a minimum. Measured on the same Linux machine (installed binary/package size, launch-to-ready time, and idle PSS memory, CPU, wakeups/s, threads, and open files after settling for 10 seconds—Saambha left alone on the desktop, each CLI sitting at its prompt without user MCP servers):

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

Launch Saambha from your applications menu (or run `saambha`). First launch walks you through picking an AI harness, voice devices, and login startup; everything else is in **Settings** (the gear icon).

### Use a Saambha running elsewhere

Switch between machines from the host button in the chat's header, which shows the active host (your computer’s hostname when local). Choose **+ Add host** and enter an SSH destination (`[user@]host`), with a name, port or program there if you like, then pick it. Everything shown is then that machine's, till you pick another; those you add are kept for next time. If one can't be reached, a message says why and the one shown stays.

It needs Saambha installed there and SSH access with a key, to a host `ssh` already knows (connect once in a terminal first). It starts the server there if it isn't running, which goes on when you switch away or quit, and reconnects by itself when the connection drops.

To show the Saambha on another machine from the start, and run nothing else on this one:

```bash
saambha --ssh <[user@]host>
```

Add `--remote-port <port>` or `--remote-bin <path>` if Saambha's port or program there isn't the usual one, and `--ssh-bin <path>` for an `ssh` of your own.

For a server you reach some other way, give its address and a copy of its `ca.pem`:

```bash
saambha --connect https://localhost:8766 --ca ca.pem
```

### Build from source

Contributors can install missing dependencies, build, and start the desktop app with:

```bash
./dev-setup.sh
```

## Docs

- [CLI & headless server](docs/cli.md) — running `saambha server`, building without GTK (`--no-default-features`), and all CLI subcommands.
- [Local HTTPS API](docs/api.md) — endpoints, loopback TLS auth, and OpenAPI schema reference.
