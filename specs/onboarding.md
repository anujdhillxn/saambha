# First launch and installation without administrator access

Draft for the downloadable Linux release. A user with an ordinary desktop account can go from
one download to a typed reply without opening a terminal. Only one working AI connection is required.

## Distribution

- **DIST-1** Each release lists its supported architectures, Linux versions, desktop sessions and
  required runtime libraries alongside the download and checksum. On a clean supported desktop the
  user can open the prebuilt app from their file manager after granting execute permission if needed.
  Setup and everyday use require no checkout, compiler, package manager, global npm install, system
  service changes, administrator prompt or writes to system directories. This includes installers
  launched by the wizard.
- **DIST-2** The first screen identifies the app, explains that it can run commands with the user's
  permissions and offers *Set up Saambha* and *Quit*. Continuing installs the app, icon and launcher
  for this account. After setup the launcher, login startup, shortcuts and scheduled tasks still work
  if the original download is deleted. Launching again brings the existing wizard or chat forward.
- **DIST-3** A release includes the default instructions and everything needed to start setup offline.
  With a working local model already present, the user can complete text setup and chat offline.
  Bubblewrap is optional. Its absence never blocks setup or ordinary chat. Named agents default to
  sandboxed and cannot run without isolation unless the user explicitly disables it for that agent
  in *Agents* (AGENT-11 through AGENT-14).
- **DIST-4** Reinstalling or upgrading preserves conversations, preferences, skills, sign-ins, voice
  assets, models, certificates and pairings. An interrupted upgrade leaves the previous app runnable.
  A working installation opens normally after an upgrade. If a source installation owns the launcher
  or login service, setup identifies it and asks before replacing it. Declining leaves it untouched.
- **DIST-5** Contributors run `./dev-setup.sh` from the repository root (the renamed `start.sh`).
  It still installs missing development and test dependencies, builds and restarts the app, explains
  privileged steps before requesting them and preserves existing settings and keys on repeat runs.
  The README separates download instructions from contributor setup. The release never runs this script.

## First launch

- **SETUP-1** A fresh install opens a regular window showing *Choose AI → Voice → Desktop → Review*.
  Each screen is usable by keyboard, shows the current step and lets the user go back without losing
  completed work. Closing stops outstanding setup work. Reopening resumes at the first unfinished
  step. Until the user finishes setup, automatic startup and remote commands stay disabled.
- **SETUP-2** *Choose AI* offers the four paths below. Each shows what runs locally, what leaves the
  machine, any account or usage charges that may apply, and whether the tool is installed and ready.
  Detection uses the configured executable when supplied and finds existing user installations even
  when launched outside a shell. Only the selected path may install software or initiate sign-in.
- **SETUP-3** Before a download, show its source, size and required free space, flagging unknown
  estimates. Ask before downloading. Show progress and *Cancel*. On insufficient space, network
  failure or failed integrity verification, identify the affected item and offer *Retry* or a way
  back. Never execute or activate incomplete or unverified downloads. Reuse verified assets on retry.
- **SETUP-4** For a hosted harness, offer *Install* if missing and *Sign in* if needed. Guide the
  provider's own login flow, detect its completion and offer *Check again* after cancellation or
  expiry. Saambha never asks users to paste credentials into chat or includes secrets in diagnostics.
- **SETUP-5** The user picks a model and supported effort using the same choices as *Defaults for new
  conversations* (AGENT-4). *Test connection* shows the short sample prompt before sending it through
  the selected harness with desktop tools disabled. It sends no conversation history or user files.
  Show the reply or an actionable error. A missing login, inaccessible model or exhausted quota lets
  the user retry or switch. Continue only after a successful reply for the current selection.

### Choose AI

- **AISET-1** *Codex CLI* (`codex`) reuses an existing Codex login or guides the user through
  `codex login`. The test and chat share the login while keeping Saambha's instructions, skills
  and sessions separate. Personal Codex profiles, settings and MCP servers are neither imported nor
  overwritten. A clean machine needs no preinstalled Node.js or npm.
- **AISET-2** *Claude Code* (`claude`) recognises an existing login or guides the user through
  Claude's sign-in flow. A signed-in user can test immediately.
- **AISET-3** *Antigravity CLI* (`agy`) recognises an existing login or guides sign-in and offers
  models available to that account. If listing models fails, offer to retry or change harness.
- **AISET-4** *Local model* (`builtin`) offers a compatible running local Ollama instance or a
  private runtime for this account. Show installed models first and offer compatible open-weight
  models with download size, estimated memory needs and licence links. Prepare the selected model
  with Saambha's context size without changing the user's original. The private runtime accepts only
  local connections and is available again on relaunch. Prompts stay local, even on failure. No hosted account is required.

## Optional screens and completion

- **SETUP-6** *Voice* offers *Set up voice* and *Skip*. Skipping downloads nothing and leaves typed
  chat usable. Enabling voice prepares local transcription and speech playback from prebuilt tools
  and models. *Test microphone* records only on request, shows when recording and displays the
  transcript without executing it. *Test speaker* plays a sample. A failed test offers retry or skip.
- **SETUP-7** *Desktop* shows *Start on login* (off by default for new users) and, when voice is
  enabled, instructions for binding the voice shortcut on this desktop. The shortcut uses the
  installed app. If login startup cannot be enabled, explain why and allow manual launch.
- **SETUP-8** *Review* shows the harness, model, effort, voice and login choices with an edit action
  for each section. *Finish* saves the defaults, applies login startup and opens the dot with a new
  chat ready to type. A failed save keeps the choices available to retry. The next launch skips setup.
- **SETUP-9** *Agents → Set up Saambha* reopens the wizard with current choices. A missing harness
  or expired login in chat links directly to the affected step. Cancelling preserves the last working
  settings. Changing defaults leaves existing conversations' selections intact. Repeating setup
  creates no duplicate launchers, services or downloads.
- **SETUP-10** Phone and watch pairing remains available after setup under PAIR-1 through PAIR-7.
  The app creates its HTTPS identity per installation without administrator access. Only enabling
  touchpad control checks for input access. If unavailable, explain the limitation and leave touchpad
  off. Pairing and other device commands continue to work without changing system permissions.

## Release acceptance scenarios

| Starting point | Check |
| --- | --- |
| Clean supported desktop, standard account, no developer tools | Repeat for each harness. Install, test, skip voice, finish, remove the download, launch from the menu and get a typed reply. |
| Existing Codex login and custom profile | Complete setup without another login. Verify personal configuration is unchanged and personal integrations are absent in chat. |
| Offline desktop with a compatible Ollama model | Reach a typed reply without network access, then relaunch and repeat. |
| Interrupted model download, bad checksum or full disk | Retry or change harness. No partial model is offered as ready. |
| Microphone denied, no virtual input access | Skip voice, pair a device and send a typed command. Touchpad explains its limitation. |
| Bubblewrap unavailable | Finish setup and chat. Verify a named task stops before running. Cancel the warning, then confirm for one agent only. Relaunch and verify only that agent can run. |
| Two agents with sandboxing available | Run one in each mode. Verify path and network restrictions for the sandboxed agent and separate worktrees and histories for both. Re-enable protection and verify it on follow-up. |
| Login startup enabled, then disabled | Log in after each change. See one running instance, then none until manual launch. |
| Existing user with paired phone and saved chats | Upgrade, reopen setup, cancel a change and verify the phone and previous conversations still work. |
