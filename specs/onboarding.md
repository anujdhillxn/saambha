# First launch and installation without administrator access

Draft for the downloadable Linux release. A user with an ordinary desktop account can go from
one download to a typed reply without opening a terminal. Only one working AI connection is required.

## Distribution

- **DIST-1** Each release lists its supported architectures, Linux versions, desktop sessions and
  required runtime libraries alongside the download and checksum. On a clean supported desktop the
  user can open the prebuilt app from their file manager after granting execute permission if needed.
  Setup and everyday use require no checkout, compiler, package manager, global npm install, system
  service changes, administrator prompt or writes to system directories. This includes installers
  launched by the wizard. Voice is the one exception (SETUP-6). Installed from the .deb, Saambha
  appears in the desktop's app list with its icon, and the launcher matches the running window.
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

- **SETUP-1** A fresh install opens a regular window with the tabs *Choose AI*, *Voice*, *Desktop* and
  *Skills*, and ends on *Review*, which isn't a tab. The tabs show the current step; clicking one goes to
  that step without losing completed work. Each screen is usable by keyboard. Closing stops outstanding
  setup work. Reopening resumes at the first unfinished step. Until the user finishes setup, automatic
  startup and remote commands stay disabled.
- **SETUP-2** *Choose AI* shows four independent checkboxes on one screen, labelled *Codex CLI*,
  *Claude Code*, *Antigravity CLI* and *Local model (Ollama)*. Users can select any combination, including
  Local alone or alongside hosted harnesses. Each option shows its installation and connection
  status, what runs locally, what leaves the machine and any account requirements or usage charges.
  Detection honours configured executables and finds user installations outside a shell. Only
  selected harnesses may start installation or sign-in. Selecting or clearing one leaves the other
  selections and their progress intact.
- **SETUP-3** Before a download, show its source, size and required free space, flagging unknown
  estimates. Ask before downloading. Show progress and *Cancel*. On insufficient space, network
  failure or failed integrity verification, identify the affected item and offer *Retry* or a way
  back. Never execute or activate incomplete or unverified downloads. Reuse verified assets on retry.
- **SETUP-4** For a hosted harness, offer *Install* if missing (as in HARN-1) and *Sign in* if needed. A
  missing harness can still be selected. Its *Install* works as in HARN-1, with the same command shown,
  *Run* and *Cancel*, and the same install settings. Once installed, the harness is checked again in
  place, with no restart. Guide the
  provider's own login flow, detect its completion and offer *Check again* after cancellation or
  expiry. Saambha never asks users to paste credentials into chat or includes secrets in diagnostics.
- **SETUP-5** Each selected harness has its own model, supported effort (AGENT-4) and *Test connection*
  action. Show the sample prompt before sending it to that harness alone with desktop tools disabled.
  Send no conversation history or user files. Show the reply or an actionable error beside that
  harness. A successful reply marks the tested settings *Ready*. Changing them requires a new test.
- **SETUP-11** On *Choose AI*, the user picks one ready harness as the default for new conversations.
  If only one is ready, it is the default. Adding another never changes that choice automatically.
  *Continue* requires a ready default. For each unfinished harness, offer *Retry* or *Set up later*
  so one failed login or download need not block the others.

### Choose AI

- **AISET-1** *Codex CLI* (`codex`) reuses an existing Codex login or guides the user through
  `codex login`. The test and chat share the login while keeping Saambha's instructions, skills
  and sessions separate. Personal Codex profiles, settings and MCP servers are neither imported nor
  overwritten. A clean machine needs no preinstalled Node.js or npm.
- **AISET-2** *Claude Code* (`claude`) recognises an existing login or guides the user through
  Claude's sign-in flow. A signed-in user can test immediately.
- **AISET-3** *Antigravity CLI* (`agy`) recognises an existing login or guides sign-in and offers
  models available to that account. If listing models fails, offer to retry or change harness.
- **AISET-4** *Local model (Ollama)* (`builtin`) offers a compatible running local Ollama instance or a
  private runtime for this account. Show installed models first and offer compatible open-weight
  models with download size, estimated memory needs and licence links. Prepare the selected model
  with Saambha's context size without changing the user's original. The private runtime accepts only
  local connections and is available again on relaunch. Prompts stay local, even on failure. No hosted account is required.

## Optional screens and completion

- **SETUP-6** *Voice* offers *Skip voice*, which downloads nothing and leaves typed chat usable. When
  speech tools are missing, it says they are built from source and need a compiler, and shows the
  terminal command that installs them, selectable so it can be copied, with *Check again*. *Check again* looks for
  them again; once they are found, the tests are enabled without a restart. Settings → *Voice* shows the same command and
  *Check again* while speech is missing. *Test microphone* records only on request, shows when recording and displays the
  transcript without executing it. *Test speaker* plays a sample. A failed test offers retry or skip.
- **SETUP-7** *Desktop* shows *Start on login* (off by default for new users) and the *Voice
  shortcut*: a button showing the combination (Super+C on a fresh setup, else the one bound now) that
  records a new one when clicked (Escape keeps the old). Finishing binds it on GNOME and COSMIC
  itself, replacing any earlier Saambha binding, to run the installed app's `saambha listen` (press
  once to record, again to send). The user never runs or binds a script; only on a desktop Saambha
  can't bind does it show the command to add in that desktop's keyboard settings. If login startup
  cannot be enabled, explain why and allow manual launch.
- **SETUP-12** *Skills* shows the folder Saambha keeps its skills in (`~/saambha-skills` on a fresh
  setup) and *Choose folder*, which opens a folder picker to choose another. Finishing creates the folder
  if it's missing and saves the choice as `advanced.skills_dir` in `preferences.json`; a skill added to it is used by the next run,
  with no restart.
- **SETUP-8** *Review* lists each selected harness with its model, effort and status, marks the
  default and shows the voice, login and skills-folder choices. It has no *Edit* buttons; the tabs go
  back to a step. *Finish* saves the choices,
  applies login startup and opens a new chat using the default. All ready harnesses are available
  in the chat picker (CHAT-11). Deferred harnesses can resume setup later. A failed save keeps the
  choices available to retry. The next launch skips setup.
- **SETUP-9** Setup runs only on the first launch, and nothing reopens it. A launch is the first when
  there are no saved preferences and no conversation history yet, and `SAAMBHA_HARNESS` isn't set. Everything it sets can be
  changed afterwards in Settings (CHAT-21, CHAT-22). A missing harness or expired login in chat links to
  Settings → *Harnesses*. Changing settings leaves existing conversations' selections intact, and creates
  no duplicate launchers, services or downloads.
- **SETUP-10** Phone and watch pairing remains available after setup under PAIR-1 through PAIR-7.
  The app creates its HTTPS identity per installation without administrator access. Only enabling
  touchpad control checks for input access. If unavailable, explain the limitation and leave touchpad
  off. Pairing and other device commands continue to work without changing system permissions.

## Release acceptance scenarios

| Starting point | Check |
| --- | --- |
| Clean supported desktop, standard account, no developer tools | Repeat for each harness. Install, test, skip voice, finish, remove the download, launch from the menu and get a typed reply. |
| Codex and Local selected together | Test both on the same screen, choose Local as default and finish. Switch to Codex in chat. After relaunch, verify a new conversation starts with Local and both remain available. |
| Local ready and hosted login cancelled | Defer the hosted harness and finish with Local. Reopen setup and complete sign-in without losing the local selection or changing the default. |
| Existing Codex login and custom profile | Complete setup without another login. Verify personal configuration is unchanged and personal integrations are absent in chat. |
| Offline desktop with a compatible Ollama model | Reach a typed reply without network access, then relaunch and repeat. |
| Interrupted model download, bad checksum or full disk | Retry or change harness. No partial model is offered as ready. |
| Microphone denied, no virtual input access | Skip voice, pair a device and send a typed command. Touchpad explains its limitation. |
| Bubblewrap unavailable | Finish setup and chat. Verify a named task stops before running. Cancel the warning, then confirm for one agent only. Relaunch and verify only that agent can run. |
| Two agents with sandboxing available | Run one in each mode. Verify path and network restrictions for the sandboxed agent and separate worktrees and histories for both. Re-enable protection and verify it on follow-up. |
| Login startup enabled, then disabled | Log in after each change. See one running instance, then none until manual launch. |
| Card and pop-out window with the sidebar closed | Open the Settings gear by keyboard. Copy the running version offline. Change the default model and verify the open conversation and draft stay intact. Restart and verify the new default in a fresh chat. |
| Existing user with paired phone and saved chats | Upgrade, change a setting in Settings and verify the phone and previous conversations still work. |
