# Saambha

Voice-controlled Linux desktop assistant. Speak a command, an AI agent executes it.

```
desktop/   the app (Rust): the server the apps and hotkey talk to, and the dot and chat panel (GTK 4)
agent/     the agent's workspace: its prompt (system-prompt.md) and guards
android/   the phone and watch apps (Kotlin): core, mobile, wear
scripts/   setup (start.sh runs it), the HTTPS certificates, and the hotkey
```

## Setup

```bash
./start.sh   # sets up whatever is missing (system packages, .env, certificates, mouse access, the app, speech, what the harness needs), then starts Saambha
```

Saambha then runs in the background (the `saambha` systemd user service) and starts when you log in. A small dot floats above your windows (drag it anywhere), the mascot in it posed as what Saambha is doing, grey while the local model is cold; clicking it opens the chat, with the detailed logs a button away.

Put secrets and your settings in `desktop/.env` (see `desktop/.env.sample`). Any setting in `desktop/src/server/settings.rs` can be overridden there as `SAAMBHA_<NAME>`. After changing them, run `./start.sh` again. To run it in a terminal instead: `systemctl --user stop saambha`, then `desktop/target/release/saambha`.

## Harness

Commands run through an agent harness, `SAAMBHA_HARNESS`:

- `claude` (default): [Claude Code](https://claude.com/claude-code). Log in once: run `claude`, then `/login`.
- `pi`: [pi](https://pi.dev), with `SAAMBHA_PI_MODEL`. For a hosted model, log in once: run `pi`, then `/login`. For a local one, use `ollama/saambha-<model>` (e.g. `ollama/saambha-gemma4:e4b`): `start.sh` sets it up in Ollama, and Saambha unloads it while something heavy (a game, a render) runs.

## Hotkey

Bind `scripts/saambha-trigger.sh` to a keyboard shortcut (e.g. `Super+C`).

## Phone and watch apps

Build (needs JDK 17 + Android SDK, and `desktop/ca.pem` from `start.sh`):

```bash
cd android && ./gradlew assembleDebug
```

Install over wireless debugging (Developer options → Wireless debugging → Pair new device):

```bash
adb pair <ip>:<pairing-port>
adb connect <ip>:<port>
adb install -r android/mobile/build/outputs/apk/debug/mobile-debug.apk   # or wear/.../wear-debug.apk
```

The app finds the server on your Wi-Fi when it opens. The first time, click **Allow** in the popup that opens on the desktop. To unpair a device, remove it from `desktop/devices.json`.

On the watch, the Saambha tile and the **Ask Saambha** complication (long-press the watch face → Edit) open it straight into listening.

**Mouse** makes the phone or watch an air mouse for the desktop: point the phone, or the arm wearing the watch, to move the pointer. The screen has the left and right buttons (hold one to drag); the phone has a wheel between them, and the watch's crown scrolls. The watch expects to be worn on the right wrist with the crown towards the elbow.

## Skills

Skills live in their own git repo, not in this one: one folder per skill, each with a `SKILL.md` (frontmatter with `name` and `description`, then instructions) and any scripts it needs. To connect yours, clone it and point `SAAMBHA_SKILLS_DIR` in `desktop/.env` at it (default: `~/saambha-skills`), then run `./start.sh` again.

Rules that apply to every request go in `agent/system-prompt.md`.

## Tests

```bash
cd desktop && cargo test
cd android && ./gradlew :core:testDebugUnitTest
```
