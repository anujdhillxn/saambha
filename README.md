# Saambha

Because having bloated software is no longer an excuse in the era of AI.

Saambha is an AI agent that runs your Linux desktop. Tell it what you want done, by voice, by typing, or from your phone or watch, and it does it on your computer: opens apps, plays music, changes settings, sets reminders, answers questions. It learns new skills as you go, and turns your phone and watch into a touchpad for the desktop.

## Install a Linux release

Download a package and `SHA256SUMS` from [GitHub Releases](https://github.com/anujdhillxn/saambha/releases).
See the [changelog](CHANGELOG.md) for release notes. From the download directory, run
`sha256sum --check --ignore-missing SHA256SUMS` and check that the file you downloaded says OK.

**Ubuntu 24.04 / Pop!_OS 24.04 (amd64):** run `sudo apt install ./saambha_0.1_amd64.deb` to install
the app and its dependencies, then launch Saambha from the applications menu or run `saambha`.
The package includes a systemd user service for starting at login.

**Tarball (x86-64):** on a compatible Linux desktop with glibc 2.39+, GTK 4.14+, SQLite 3.37+,
OpenSSL, curl, jq, flock, Git and bubblewrap, run:

```bash
tar -xzf saambha-0.1-linux-x86_64.tar.gz
export PATH="$PWD/saambha-0.1/usr/bin:$PATH"
saambha
```

Keep the extracted directory together and add its `usr/bin` to your PATH permanently for later use.
The tarball does not install a login service. Both formats create local certificates and an agent
workspace in `~/.local/share/saambha/desktop/` on first use. Install an AI provider separately.
Voice requires SoX, ALSA utilities and the speech tools and models from `scripts/speech.sh`.

## Build and run from source

```bash
./dev-setup.sh
```

This installs whatever is missing and starts Saambha. It keeps running in the background and starts again when you log in. Run `./dev-setup.sh` again after changing your settings.

## First launch

On a fresh account without an explicitly configured harness, Saambha opens setup before accepting remote commands. Choose one or more installed harnesses, test a connection and choose the default for new conversations. A hosted test sends a short sample prompt to the provider and may count toward usage. You can defer other connections, try the installed voice tools and choose whether to start at login.

After first launch, open the gear at the bottom left. Settings replaces the chat until you close the sidebar or choose another section. Changes apply as you make them.

- **Harnesses** sets the harness, model and effort for new conversations. Harnesses that aren't installed or signed in are dimmed; pick one to see why, with **Install** (shows the provider’s installer command, then runs it for your account only) or **Sign in**.
- **Voice** controls desktop recording and playback. Pick system devices or select a microphone and speaker for Saambha. Speaking voices come from the configured Piper model’s folder.
- **Desktop** controls login startup and the voice shortcut.
- **Advanced** sets the skills directories (colon-separated), agent timeout, Ollama context size and Claude and Codex model lists. Press Enter or leave a field to save. Restart Saambha to apply changes.
- **About** shows the running version and lets you copy it.

## Using it

- **The dot** floats above your windows; drag it anywhere. Click it to open the chat: type a command, pick up an earlier conversation from the list, or start a new one with **+**. **Pop out** (beside the close button) moves the chat into a window of its own, resizable and in Alt+Tab, with the dot put away until you close it or go **Back to the card**; F11 makes it fullscreen.
- **Hotkey:** Super+C by default (set in *Settings → Desktop*, which binds it for you): press it, speak, press it again.
- **Preferences** live in `~/.local/share/saambha/preferences.json`. Use Settings for everyday choices. For other overrides, close Saambha, edit the `advanced` object, then start it again. For example, `"advanced": {"agent_timeout": 300, "skills_dir": "~/projects/my-skills"}`. Omitted keys use the defaults in `src/desktop/src/settings.rs`. Command-line flags take precedence over environment variables such as `SAAMBHA_AGENT_TIMEOUT`, which take precedence over advanced preferences.
- **Credentials** belong to each skill. Keep secrets out of preferences. On upgrade, setup imports legacy settings without replacing your saved choices and archives `src/desktop/.env` as `.env.pre-preferences` with owner-only access. Move any remaining secrets into their skills before deleting the archive.
- **Chat history** is kept in `~/.local/share/saambha/history.sqlite3` (`SAAMBHA_HISTORY_DATABASE` to move it). It needs SQLite 3.37 or later, which setup checks.

## Choosing the AI

Switch the harness, its model and the effort from the chat (under the model's name): a switch applies from the next command, and a conversation switched to another harness carries on there, given its chat so far. Set defaults for new conversations under **Settings → Harnesses**. Changing the picker in chat affects only that conversation. Both are kept in `preferences.json`.

- `builtin`: Saambha's own agent, built into the app, with a local model through Ollama. `dev-setup.sh` sets it up; switch models from the chat.
- `claude` (the default): [Claude Code](https://claude.com/claude-code). Log in once: run `claude`, then `/login`.
- `agy`: the [Antigravity CLI](https://antigravity.google/docs/cli), with `SAAMBHA_AGY_MODEL` (one of `agy models`, without its effort). Sign in once: run `agy`.
- `codex`: the [Codex CLI](https://developers.openai.com/codex/cli), with `SAAMBHA_CODEX_MODEL` (one of `SAAMBHA_CODEX_MODELS`). Log in once: run `codex login`; Saambha runs it in a home of its own (`SAAMBHA_CODEX_HOME`), sharing only that login.

### How they compare

Saambha with its own agent, next to Claude Code as you'd run it yourself, measured the same way. The replies are timed against a stand-in model that answers at once, so only each app's own time shows.

| | Saambha (builtin) | Claude Code |
|---|---|---|
| Install | 8 MB | 250 MB |
| Launch to first reply | 0.07 s | 0.26 s |
| Each reply after that | 2 ms | 19 ms |
| Memory, idle | 37 MB | 174 MB |
| CPU, idle | 0% | 1% of a core |

## Phone and watch apps

Build them (needs JDK 17 and the Android SDK):

```bash
cd src/android && ./gradlew assembleDebug
```

Install over wireless debugging (Developer options → Wireless debugging → Pair new device):

```bash
adb pair <ip>:<pairing-port>
adb connect <ip>:<port>
adb install -r src/android/mobile/build/outputs/apk/debug/mobile-debug.apk   # or wear/.../wear-debug.apk
```

Open the app on the same Wi-Fi and click **Allow** on the desktop the first time (to unpair a device, remove it from `src/desktop/devices.json`). **Mouse** turns the screen into a touchpad: slide to move, tap to click, hold to right-click, two fingers (or the watch's crown) to scroll.

## Skills

Teach Saambha new tricks with skills: a folder per skill with a `SKILL.md` saying when to use it and how. Keep them in their own git repo, choose it in **Settings → Advanced → Skills directory**, and run `./dev-setup.sh` again. Several folders, separated by colons (or a list in `advanced.skills_dir`), are read in order after Saambha's own skills in `agent/skills/`: a skill in a later folder overrides one of the same name. You can also just ask Saambha to learn something; it writes the skill itself. Rules for every request go in `agent/system-prompt.md`.
