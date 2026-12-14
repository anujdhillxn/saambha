# Saambha

Voice assistant for the Linux desktop. The repo has three parts: `src/` is the code, with every test that needs to see it; `tests/` holds the end-to-end tests, which never see the code; `specs/` says what Saambha does, which the tests check. `src/desktop/` is the app, in Rust, one process: the agent harness that runs commands (`src/agent/`: its own, agy or Claude Code, and the local model, each optionally in a bubblewrap sandbox, `sandbox.rs`), the HTTPS API the phone, watch and hotkey use (`src/server/`), speech in and out (`src/voice_input/`, `src/voice_output/`), and the dot and chat panel on the desktop (`src/ui/`, GTK 4); what they share (settings, services, status, history, logs) sits in `src/`. `src/agents/` is for the agents main Saambha hands tasks to: each repo keeps its own in `.saambha/agents/<name>/AGENT.md` (Saambha's are in this repo: `saambha-code` changes the code and can't see `tests/`, `saambha-test` writes and runs the black-box tests and can't see the code, `saambha-audit` reads everything and changes nothing), saying which of the repo's paths it may change and read, and each works on its repo in a workspace for the task, a copy whose history holds only the paths it sees, in a sandbox (`src/agent/sandbox.rs`). `saambha agent <name> <task>` hands it a task from the conversation it's run in, `saambha continue <task's conversation> <text>` carries one on, and `saambha agents` lists them; an agent's reply, and the branch its changes are on (`agents/<name>/<task>`), come back to that conversation as a message. `src/android/` holds the phone and watch apps, and `agent/` is the agent's workspace (its prompt and guards).

## Keep the code clean

- Only necessary code. No dead code, no handling for situations that can't happen, no settings or options nobody asked for.
- When a change makes something obsolete (code, tests, settings, comments, docs), delete it in the same change. Clean up stale comments and dead code you come across as you go.
- Keep the folder structure clean too: each file in the folder its component and kind belong in, nothing stray at the root, no scratch files, one-off scripts or generated output left behind, and no folder kept once a change empties it or makes it obsolete. A file needed in two places is a symlink, not a copy (`AGENTS.md` links to this file).
- Comments only where the code can't speak for itself: say why, not what. No comments that restate the code or narrate history ("now", "used to", "new").

## Conventions

- Dependency injection: types get their collaborators (programs, paths, clocks, clients, stores) when they're made, behind traits where a test needs a fake. Only the composition roots wire real implementations: `src/desktop/src/compose.rs` (all but the UI), `src/desktop/src/main.rs` (the app) and, on Android, `Saambha.create(context)`. Tests use fakes, not monkeypatching.
- Settings: every tunable value lives in `src/desktop/src/settings.rs`; each can be overridden per user as `SAAMBHA_<NAME>` in `src/desktop/.env`, which also holds secrets. Android: the `Settings` data class in `core`.
- Logging: the `log` macros; only `main.rs` configures logging. No `println!` for logging.
- Specs: `specs/` holds the contracts and invariants, each in the form that suits it (the HTTP API in OpenAPI, the rest in markdown), every invariant with an ID (`PAIR-2`). They say only what can be seen from outside, never how the code does it. A change in behaviour changes its spec in the same pull request.
- Tests come with every change, ideally first. A test that needs the code is a white-box test in `src/`, beside its component; `tests/` holds only end-to-end tests that don't see the code. White-box: `src/desktop/src` (unit, `#[cfg(test)]`, with the fake CLIs in `src/desktop/tests/fakes`), `src/desktop/tests` (`ui.rs` lays out the real chat panel with the stylesheet and checks its geometry: nothing overlapping or poking out, headers on one centre line and evenly spaced by what they draw, content on the edge, the size its placement assumes; `models.rs` compares how well the real agent models do the job, on demand with `cargo test --test models -- --run`) and `src/android/core/src/test`. End-to-end, at the root: `tests/` is a crate of its own that doesn't depend on `saambha`, so it sees only what users and devices see. It runs the release build (or `SAAMBHA_BIN`) over HTTPS and answers it through the accessibility tree (`tests/support/desktop.py`) on isolated virtual Xvfb + AT-SPI displays (`tests/support/display.rs`), and each test names the spec IDs it checks: `e2e.rs` the API and pairing, `cost.rs` the app's cost left alone (on demand, as it takes a minute on a desktop session).
- Speech runs as programs, each only while it's needed: whisper.cpp for each recording, piper for each reply (`scripts/speech.sh` installs them). The UI calls the server's services directly, in the same process; the API's routes are for the phone, watch, hotkey and agent. The dot's windows float above the others: layer-shell surfaces on Wayland desktops that have one (COSMIC, KDE), X11 windows elsewhere (GNOME, through XWayland). The dot is its own small window, so its animations stay cheap; the full-screen stage below it shows the chat panel and takes clicks only while that's open. Left alone the app must cost next to nothing: the dot is told of changes instead of polling. Its look lives in `src/ui/theme.rs`: the colours, which draw the dot and reach the stylesheet (`src/ui/style.css`) as `@define-color`, and every length (spacing, insets, sizes, radii, type), which the widgets are laid out with and the stylesheet uses as `var(--name)`. No other numbers for these, in the stylesheet or the code.
- The user's skills live in their own repo (`SAAMBHA_SKILLS_DIR`), never in this one; tests use `src/desktop/tests/fixtures/skills`.
- `start.sh` runs `scripts/install.sh` every time, then (re)starts the service, so setup must stay idempotent and quick: each step checks before it acts, so it only installs what's missing, keeps what exists (`.env`, the CA, the speech tools) and applies changes. Before anything needs sudo, say why.
- The README covers setup and usage only.

## Workflow

- Each change on its own branch, merged into `master` by a pull request once CI (`.github/workflows/ci.yml`) passes; `master` is protected, and PRs are squash-merged, so the PR's title and description become the commit. Merged branches are deleted.
- `.githooks/pre-commit` runs the quick checks for what's staged (`start.sh` points git at it). CI runs the rest of "Before finishing" except the cost benchmark (`tests/cost.rs`), which needs this machine.

## Before finishing

```bash
cd src/desktop && cargo test && cargo clippy --all-targets && cargo build --release
cd tests && cargo clippy --all-targets && cargo test && cargo test --test cost -- --ignored
cd src/android && JAVA_HOME=~/.local/share/jdk17 ANDROID_HOME=~/Android/Sdk ./gradlew :core:testDebugUnitTest
```
