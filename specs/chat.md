# The chat

- **CHAT-1** A message typed in the chat goes to the conversation the chat shows, however long it has gone
  unused, and its reply shows there; a chat showing *New conversation* starts a new one. A spoken command
  goes to the conversation last used, unless it has gone unused for an hour (`SAAMBHA_CONVERSATION_TTL`
  seconds): then it starts a new conversation, and the chat shows that one. A conversation is used when a
  command runs in it and when it's opened (picked in the chat, or opened by `saambha`).
- **CHAT-2** The chat keeps showing its conversation, however long it goes unused and however often the
  chat is hidden and shown again, until another is picked, *New conversation* is clicked, or a spoken
  command starts one.
- **CHAT-3** Once a conversation has run in any harness (`claude`, `agy`, `codex`, or `builtin`), the chat shows its
  context bar with the tokens the conversation's last model request used out of the model's context window,
  kept across restarts. For `agy`, Gemini models use a 1M token window and other models use 200K (1M once
  usage exceeds 200K). For `codex`, the bar uses the latest request's input and effective window,
  including after tool calls. If Codex gives no request size for the current turn, the bar shows that
  turn's combined input tokens, even if they exceed the window. If the effective window is unavailable,
  the bar uses the model's advertised window (272K if unknown). For `builtin`, every model uses the context
  length Ollama reports for it at `SAAMBHA_OLLAMA_URL` (`num_ctx` in `POST /api/show`'s `parameters` if set,
  else `details.context_length` in `GET /api/tags` or `<family>.context_length` in `POST /api/show`'s
  `model_info`, falling back to 4096 if unavailable), for both the context bar and auto-compaction (CHAT-4).
  Usage totals include all calls.
- **CHAT-4** Clicking the context bar compacts the current conversation. At or above the saved threshold
  (CHAT-15), compaction runs before the next message. In `agy` this sends `/compact` to its session.
  In `codex` it compacts the same thread through Codex's native compaction (CHAT-18), preserving the
  visible history and adding no chat exchange. The bar reflects the compacted size across restarts.
  During compaction the chat shows Compacting (CHAT-5). Automatic compaction waits for completion
  before sending the message once. A failed or timed-out compaction leaves the session and last known
  context intact and lets the pending message proceed.
- **CHAT-5** While a command runs in the shown conversation, the chat shows live activity below the messages:
  each tool step taken (checked once done, with a three-dot working indicator—dots appearing one after
  another—while running), and when no tool step is running and no live reply draft (CHAT-33) is showing
  (before the first tool call, during compaction, or after every step finishes), an active row with that
  three-dot working indicator labelled with the current task (such as `Thinking` or `Compacting`, or
  `Thinking` once prior steps have finished). While a live reply draft is showing and no tool step is
  running, that idle activity row is hidden (and if there are no tool steps or intermediate notes, the
  activity area takes no vertical space). The live activity clears once the reply arrives or the run stops,
  and only appears in the conversation that is running. When switching conversations, live activity and
  watched-command rows switch together with the conversation's messages and never appear under the previous
  conversation's messages before its messages are replaced.
  Live activity follows CHAT-44. Incoming updates preserve selections in text that remains present.
- **CHAT-44** Live activity (including notes and paths) and the expanded steps of completed turns
  have selectable, copyable text. Long lines do not wrap or widen the panel. Hovering a command
  description shows the command without a click. Overflowing lines, including in the hover view,
  fade smoothly into the background at the right edge like conversation titles, before any Copy
  button, without ellipses, wrapping or horizontal scrolling. The command stays visible while
  moving onto it and while selecting or copying it.
  Hovering a row shows a keyboard-accessible *Copy* button fixed at its right edge without shifting
  the layout. It stays reachable while moving to the button or the command view. One click copies
  the complete command when available, otherwise the complete row text, including offscreen text
  and original line breaks. Copying a selection with Ctrl+C copies just that selection.
  Completed steps retain available commands across conversation switches and restarts (HIST-1).
  Steps saved with only a description show and copy that text without inventing a command.
- **CHAT-6** The chat's header bar (sidebar toggle, conversation title, host switcher, status indicator, pop-out and close
  buttons) spans the full width of the card and window above both the sidebar and the conversation, at
  a compact window title-bar height (36 pixels). Its sidebar toggle button aligns horizontally with the
  rail's icon buttons below it so all seven icons share one vertical centre line. The sidebar sits below the
  header bar on the left, separated from the header by a hairline border and from the conversation by a
  vertical hairline border.
- **CHAT-7** The chat has a generic floating toast overlay at the bottom of the conversation pane (above
  the command bar), available to any chat feature in both the card and the popped-out window. A toast shows
  a message, an optional action button (such as *Undo*), and a close button, and dismisses itself after
  `SAAMBHA_TOAST_SECONDS` seconds (5 by default). Showing a new toast replaces any visible toast after running the replaced toast's
  dismiss callback.
- **CHAT-8** Hovering a top-level conversation's row in the sidebar's *Conversations* list shows a menu
  button, drawn as three vertical dots, on the row's second line at its right end, directly right of the
  subtask toggle (CHAT-19) where the row has one and with the same height as that toggle. It is also shown
  while its menu is open, and while focus is in the row after moving there by keyboard (not after a click),
  and hidden otherwise: once its menu closes, it hides as soon as the pointer is off the row. A row's height is the same
  whether or not its menu button and subtask toggle show. The button has a
  tooltip and accessible name (*Conversation menu*) and supports keyboard activation. Clicking it opens a
  menu offering *Pin* (or *Unpin* when pinned), *Branch* (which opens a copy of that conversation, with its
  history, title and picks, and shows it, sending nothing), *Open in artifact* (when at least one artifact
  exists, ART-17), and *Delete*; picking *Pin*, *Branch*, or *Delete* acts on that row's conversation
  without opening it. Right-clicking a row opens no menu. Pinned
  conversations sit at the top of the *Conversations* list under a *Pinned* heading, newest first, with a
  pin icon; when any conversation is pinned, unpinned conversations follow under *Recent*. Pins persist
  across restarts.
- **CHAT-9** Picking *Delete* from a row's menu (CHAT-8) removes the
  conversation from the list immediately, stops any active run in it, switches the chat to
  *New conversation* if it was open, and shows a toast (`Deleted <title>`) with an *Undo* button. Clicking
  *Undo* before the toast dismisses restores the conversation, its history, and its pinned state. Once the
  toast dismisses (timeout, close button, replaced by another toast, or Saambha exiting), the conversation
  is permanently erased from Saambha's history without touching the underlying harness session.
  Scheduled-task conversations have no row menu and cannot be deleted this way.
- **CHAT-10** The left rail stays visible in both the card and the pop-out window, even with the
  sidebar closed. *Conversations*, *Tasks* and *Artifacts* sit at the top, with 9 pixels between buttons
  and the same gap from the header toggle to *Conversations*. A gear button labelled *Settings* sits
  at the bottom of the rail, with a *Logs* button directly above it; each has a tooltip and accessible
  name. All five buttons support keyboard activation. Clicking *Logs* opens the detailed logs window
  (*Saambha logs*), or brings it to the front if open, and changes neither the sidebar nor its section. The sidebar shows one section at a time. *Conversations* shows the conversation list
  and *New conversation*, *Tasks* shows scheduled tasks, *Artifacts* lists saved artifacts (ART-3) and
  *Settings* lists the settings pages (CHAT-21). Switching sections keeps the current chat and draft.
  The active section's button is highlighted while the sidebar is open. Clicking a button
  opens the sidebar on its section, and clicking the active one leaves it open; only the header's
  sidebar toggle closes it, and opens it again on the section last shown. The *Tasks* button carries a dot while a
  task has something unread. The chat opens on *Conversations*.
- **CHAT-11** The chat offers the same harness segments, model list and effort slider as *Harnesses & models* (AGENT-4),
  showing every installed or configured harness regardless of which harnesses were selected during setup.
  Models whose *Show in chat picker* switch is off (MODEL-4) are omitted from the chat's model list unless
  the model is the shown conversation's current model. Switching the harness, model, or effort in the chat
  applies only to the shown conversation and does not change any default or model property. Switching to a
  model in the chat applies that `(harness, model)` pair's saved *Default effort* (MODEL-2) when set. When
  an existing conversation is shown, the switch is saved to that conversation's entry in `preferences.json`
  immediately, so sending a message, switching to another conversation and back, or restarting keeps the new
  pick. When *New conversation* is shown, the switch applies to the conversation started by the next message;
  clicking *New conversation* starts from the `(harness, model)` pair marked *Default for new chats* (MODEL-1)
  and its *Default effort* (MODEL-2), falling back to settings when unset.
- **CHAT-12** When the first message of a conversation is sent, Saambha asks the `(harness, model)` pair
  marked *Writes chat titles* (MODEL-1)—or the `builtin` harness's default model when none is marked—alongside
  the reply and whichever harness gives it, for a title of at most six words summing up the request. The
  reply never waits on it, and the request for it is a standalone no-history request that is not part of the
  conversation or its context. Until the title comes, or if the model fails, the conversation is titled with
  its first message (whitespace collapsed). Once it comes, the sidebar and the header bar show it, and it is
  kept across restarts. A subtask or standalone named agent conversation is titled the
  same way from the task or prompt it is given. A branched conversation keeps the title of the conversation it is
  branched from, and asks for none of its own. A task's conversation is titled with the task's name as words:
  its dashes as spaces, its first letter capitalised (`job-search` is *Job search*).
- **CHAT-13** The `builtin` harness's model is the OpenAI-compatible chat completions API at
  `SAAMBHA_OLLAMA_URL` (`POST /v1/chat/completions`), asked for the model `SAAMBHA_BUILTIN_MODEL`. When
  `builtin` writes titles (CHAT-12), it is asked there in a request of its own, whichever harness answers the
  conversation; the title is the text of the answer's first choice, trimmed. When another harness (`claude`,
  `agy`, or `codex`) writes titles, Saambha invokes that harness and model with a standalone raw no-history
  request with desktop tools disabled, and uses the trimmed response text as the title.
- **CHAT-14** A reply with a non-empty `branch` opens a copy of its conversation with its history and
  title, and sends `branch` there as the user's message. The original conversation stays intact. Where
  a Claude session or Codex thread exists, the copy continues an independent fork including everything
  run and read. If the fork fails, the chat reports the failure and the command is not sent.
- **CHAT-15** The context bar's auto-compact mark can be dragged horizontally along the bar to set the
  auto-compact threshold between 10% and 95% (clamped to that range). Dragging moves the mark and updates the
  bar's colour and tooltip live, without triggering compaction on release; a click without dragging compacts
  the conversation immediately (CHAT-4). When the shown conversation's `(harness, model)` pair has a per-model
  *Auto-compact threshold* override (MODEL-3), that override governs the mark and auto-compaction for that
  pair, and dragging the mark updates that pair's override. Otherwise, the global threshold applies across
  conversations (for `agy`, `codex`, and `builtin`), takes effect before the next command, and is saved in
  `preferences.json` (`auto_compact`, as a fraction from 0.10 to 0.95) so it persists across restarts,
  overriding the default (`SAAMBHA_AUTO_COMPACT`, 0.75).
- **CHAT-16** Every message that runs in a conversation runs with that conversation's own harness, model
  and effort (its entry in `preferences.json`, or the default picks if it has none), whichever conversation
  the chat shows: typed and spoken commands, a subtask's reply coming back to the conversation that started
  it, a watched command finishing (WATCH-3), and follow-up commands targeting that conversation (`conversation`). Running it never changes another
  conversation's picks, nor what the chat's pickers show for the shown conversation.
- **CHAT-17** Text typed in the chat's input and not yet sent, and pictures attached and not yet sent,
  belong to the shown conversation. Switching to another conversation shows that one's unsent text and
  pictures (none if it has none), and switching back shows the first one's again, for as long as Saambha
  runs. *New conversation* has its own. Sending clears only the shown conversation's.
- **CHAT-18** `codex` is a harness alongside `builtin`, `agy`, and `claude`, always offered under
  *Harnesses & models* (dimmed while not ready, CHAT-22), and offered in the chat whenever
  `SAAMBHA_CODEX_BIN` (`codex`) is installed or configured as `SAAMBHA_HARNESS`, with models from Codex itself (CHAT-29), default
  model `SAAMBHA_CODEX_MODEL` (default `gpt-6-luna`), and efforts `low`, `medium`, `high`, and `xhigh`.
  Running a message in `codex` invokes `SAAMBHA_CODEX_BIN` with the conversation's picked model and effort
  in an isolated `CODEX_HOME` (`SAAMBHA_CODEX_HOME`, default `~/.local/share/saambha/codex`) carrying
  Saambha's prompt, skills, and login. Saambha's prompt replaces the built-in Codex instructions.
  Codex constrains each final chat answer to the reply format's JSON keys and component types.
  Follow-up messages continue the same session (falling back to a new session if resuming fails),
  command executions show as live tool steps (CHAT-5), and each turn updates
  token usage and the context bar (CHAT-3). Compaction uses the configured Codex program, the same
  isolated home and workspace, the current thread and its selected model. It adds no ordinary prompt
  or reply. The next message continues that thread. The context bar changes only after successful
  compaction and keeps its previous reading if Codex gives no fresh size. It shows the compacting
  turn's own positive input count or, if input is zero or absent, its positive per-turn total.
  Replayed readings from earlier turns and cumulative totals never replace the compacted size.
- **CHAT-19** Subtask conversations (plain or agent) started from a conversation in **Conversations** are
  grouped under their parent conversation in a collapsible accordion, collapsed by default (not shown as
  top-level items). A parent conversation with subtasks has a toggle button with the number of nested
  subtasks (and a running indicator while any nested subtask is running), shown while the row is hovered,
  while it is expanded, or while any nested subtask is running, and hidden otherwise. Clicking the conversation opens the
  parent; clicking the toggle expands or collapses its nested subtask conversations (indented, newest
  first, initially showing up to 10, each showing its title, its state, and—for an agent subtask—the agent's
  name). When more subtasks remain than are shown, a *Show more…* button (with accessible name and
  keyboard activation) sits below them; each click loads as many additional subtasks as are currently
  shown (doubling the shown count, capped at the total), and the button is hidden once all subtasks are
  shown. Clicking a nested subtask opens it. Nested subtask rows have no menu (CHAT-8). A subtask conversation
  whose parent is not listed stands on its own.
- **CHAT-20** In the sidebar's *Conversations*, *Tasks*, and *Artifacts* lists, conversation titles, nested subtask titles,
  task titles, and artifact titles stay on a single line without an ellipsis (`…`). When a title is wider than the available
  row width, its right edge clips and fades smoothly into the row's background (matching its normal, hovered,
  and selected states).

## Settings

- **CHAT-21** The *Settings* sidebar lists its pages as rows, like conversations, never as buttons:
  *Harnesses & models*, *Agents*, *Voice*, *Desktop*, *Advanced* and *About*. Picking one shows it in place
  of the conversation, highlighted in the list; Settings opens on the page last picked, *Harnesses & models*
  at first, and leaving Settings (another rail section, or closing the sidebar) brings the conversation back.
  *Harnesses & models* shows harness readiness (CHAT-22) and per-`(harness, model)` properties (AGENT-4,
  AGENT-5, MODEL-1 to MODEL-4).
  *Agents* lists named agents and their settings (AGENT-6, AGENT-7, AGENT-11).
  *About* shows the running Saambha version
  with a *Copy version* action, available offline. All pages remain reachable by scrolling in the
  compact card.
- **AGENT-4** *Harnesses & models* shows a segmented harness control (with one active segment), a vertical
  list of all models reported by the selected harness (CHAT-29), and a properties panel below the list for
  the selected `(harness, model)` pair. Selecting a harness segment or model inspects that pair and displays
  its properties without changing any default or saved preference. Models that hold a role (MODEL-1) show
  role badges in the list (such as *Default*, *Titles*, or *Tasks*). Effort uses a labelled slider with one
  stop per supported effort. Changing the inspected harness updates the model list and the effort stops.
- **AGENT-5** Changing any property of the inspected `(harness, model)` pair on *Harnesses & models* saves
  it to `preferences.json` at once so it holds across restarts. Conversations already started keep what they
  run with, and so does the conversation shown in the chat; the next *New conversation* starts from the
  `(harness, model)` pair marked *Default for new chats* (MODEL-1) and its *Default effort* (MODEL-2). A pick
  made in the chat (CHAT-11) leaves all defaults and model properties intact.
- **MODEL-1** Each `(harness, model)` pair on *Harnesses & models* has three role switches:
  - *Default for new chats*: mutually exclusive across all `(harness, model)` pairs. Turning it on sets this
    pair as the default harness and model for new conversations and clears the previous default. While a pair
    is the active default, its switch is insensitive (one pair is always the default; turning the switch on
    for another pair moves it).
  - *Writes chat titles*: mutually exclusive across all `(harness, model)` pairs. Turning it on designates
    this pair to generate conversation titles (CHAT-12, CHAT-13) and clears any previous pair. Turning it off
    clears the designation so title generation falls back to `builtin`'s default model.
  - *Default for scheduled tasks*: mutually exclusive across all `(harness, model)` pairs. Turning it on
    designates this pair (with its *Default effort*, MODEL-2) to run scheduled tasks (TASK-2) and clears any
    previous pair. Turning it off clears the designation so scheduled tasks fall back to the default for new
    chats.
- **MODEL-2** Each `(harness, model)` pair on *Harnesses & models* has a *Default effort* slider with one
  stop per effort supported by its harness. Changing it saves that pair's default effort in
  `preferences.json`. New conversations, scheduled tasks using that pair, and switching to that model in the
  chat (CHAT-11) use that pair's saved default effort, falling back to the harness's default effort when unset.
- **MODEL-3** Each `(harness, model)` pair on *Harnesses & models* has an *Auto-compact threshold* numeric
  field (percentage from 10 to 95, optional; empty represents *Global default*). Pressing Enter or leaving
  the field with an integer from 10 to 95 saves it (as a fraction 0.10 to 0.95) for that pair; clearing the
  field removes the override so the global threshold applies (CHAT-15). Invalid input (non-numeric or outside
  10–95) shows an inline explanation and leaves the saved value intact. When set, conversations using that
  `(harness, model)` pair use this threshold for the context bar mark and auto-compaction.
- **MODEL-4** Each `(harness, model)` pair on *Harnesses & models* has a *Show in chat picker* switch, on
  by default. When off, that model is hidden from the chat's model list unless it is the shown conversation's
  current model (CHAT-11), while remaining listed and configurable on *Harnesses & models*.
- **CHAT-22** Settings pages show what is set and change it in place, each change saved as it's
  made: no steps, *Continue*, *Skip*, *Save* or tests, and nothing from setup (SETUP-1 to SETUP-8, SETUP-12)
  repeated. On *Harnesses & models*, the harness segments show which harnesses are ready (installed and signed
  in): ready ones in normal text, the others dimmed, all selectable. *Harnesses & models* has no per-harness
  rows, switches or other enabled indicators. When the selected harness isn't ready, a line under the
  segments says why (not installed, or not signed in) with *Install* or *Sign in*; when it becomes ready,
  its segment brightens and the line goes, without leaving the page (HARN-1).
  *Voice* has an on/off switch for voice, the
  microphone and speaker to use, and the speaking voice. *Desktop* has the *Start on login* switch and
  the *Voice shortcut* (SETUP-7's picker, bound as soon as it's picked). No page opens a window of its
  own. Per-agent sandbox switches live on the *Agents* page (AGENT-11).
- **HARN-1** *Install* installs the selected harness from within Saambha, for this account only (no
  administrator prompt, npm or Node.js, nothing written outside the user's home). Clicking it first shows,
  under the line, the exact command it will run (the provider's own installer for *Claude Code* and
  *Antigravity CLI*; the standalone `codex` binary from OpenAI's releases into `~/.local/bin` for *Codex
  CLI*) with *Run* and *Cancel*. *Cancel* leaves everything as it was. *Run* runs that command and shows
  its latest output line while it runs. On success the harness is checked again in place: ready, or on to
  *Sign in*. On failure the line says it failed with the command's last error line, and *Install* is
  offered again. The setting `SAAMBHA_CLAUDE_INSTALL`, `SAAMBHA_AGY_INSTALL` or `SAAMBHA_CODEX_INSTALL`,
  when set, is the command shown and run in place of the built-in one. A harness installed outside
  Saambha is noticed when the Saambha window next gains focus.
- **CHAT-23** A Settings page lays out like the conversation it stands in for: its content keeps the
  conversation's readable width and inset from the edges, and its headings, labels, rows, switches,
  pickers and buttons all start on one left edge (a button or picker by its outline, drawn as a normal
  button, its text inside its own padding), with the theme's spacing between them and none touching
  the sidebar or the card's edge. Text comes in three sizes only: the page's one title, a field label
  per control (*Model*, *Effort*, a switch's name) smaller than the title, and secondary
  text (notes, statuses, slider marks) smaller and dimmer still. A page never shows its title twice or
  stacks two headings. On *Harnesses & models* the harness segments sit directly under the title. The Settings list's rows are inset and spaced like the conversation
  list's.
- **CHAT-24** Dropdown lists, harness segments and model lists in the chat and *Harnesses & models* highlight the
  selection in gray. Other options use the darker menu background, with a lighter shade on hover.
- **CHAT-25** If the agent's reply still fails validation after the allowed retries, Saambha shows a
  short error in chat. Only the error reaches history, speech and the command response. No part of
  the rejected reply supplies a suggested command or opens a branch.

- **CHAT-26** Desktop preferences share one `preferences.json`. The optional `advanced` object
  holds application overrides and survives changes to regular settings. *Advanced* lets users edit
  the skills directory and agent timeout in seconds.
  Enter or leaving a field stores a valid edit for the next start.
  Invalid edits show an explanation and leave the saved value intact. Flags override environment
  variables, which override advanced values. The app leaves credential management to each skill.
- **CHAT-27** The usage shown under each reply and saved in history covers that message alone in every
  harness. This includes cost, time, turns, input, output, cache reads and cache writes. For running
  totals (Claude session cost and Codex thread tokens), each reply accounts for the increase during
  that message. Codex cached input counts only as cache reads.
- **CHAT-28** The `builtin` harness's model list (in the chat, subject to MODEL-4, and under *Harnesses & models*) holds every model Ollama
  reports as installed (`GET /api/tags` at `SAAMBHA_OLLAMA_URL`), each by its name as Ollama reports it.
- **CHAT-29** Every harness lists the models that harness itself reports, with no static list,
  fallback list, or extra filtering in Saambha: `builtin` from Ollama (`GET /api/tags`, CHAT-28),
  `agy` from `SAAMBHA_AGY_BIN models`, `codex` from `SAAMBHA_CODEX_BIN app-server` (`model/list`
  RPC), and `claude` from `SAAMBHA_CLAUDE_BIN` (`initialize` control request in stream-json mode).
  If listing models fails, the list is empty and the error is reported.
- **CHAT-30** While the chat's input is empty it shows the command the shown conversation's last reply
  offered as its next, or *Type a command* if it offered none. Tab in the empty input fills it in, unsent;
  with text in it, or nothing offered, Tab moves on as usual.
- **CHAT-31** While a reply is spoken, *Pause* shows beside *Send* and *Stop*: clicked, the speech pauses
  and the button carries it on from there. It goes when the speech ends or is stopped.
- **CHAT-32** A picture pasted into the input shows above it, with a button to remove it. Sending, with or
  without text, gives the agent the pictures' files with the command, and clears them from the input.
- **CHAT-33** While a command runs in any harness (`agy`, `claude`, `codex`, or `builtin`), the chat streams
  a live draft of the reply as its text arrives, shown in the running conversation alongside its live
  activity (CHAT-5) and switching with the conversation. The draft renders the readable components parsed
  from the incomplete JSON reply—in either nested `"reply": {...}` or flat `"reply": [...]` form (COMP-5)—as
  they grow, never raw JSON syntax or markdown fences, updating text, stacks, grids, cards (once titled),
  lists, fields, badges (once labelled), checks (once labelled), tables (headers and rows as they arrive,
  with any incomplete trailing row padded to the column count), and muted skeleton placeholders for declared
  flat-list stubs awaiting their fill (COMP-5). Images, choices, and `ref` components appear only once
  complete. When `"say"` arrives before or without `"reply"`, the draft shows `"say"` until `"reply"`
  appears. Once the final reply passes validation, it replaces the draft; if the agent starts a tool call,
  if validation fails and Saambha asks the agent again, or if the run fails or stops (CHAT-5), or fails
  validation after retries (CHAT-25), the draft clears. History and speech use only the final validated
  reply.
- **CHAT-34** While a command runs in any harness (`agy`, `claude`, `codex`, or `builtin`), plain-text notes
  the agent emits before or between tool steps appear in the running conversation's live activity alongside
  the tool steps (CHAT-5), in the order they arrive, and switch with the conversation. A plain-text
  intermediate note streams live as its text arrives once its opening is plain prose rather than a JSON
  reply or markdown fence. JSON reply documents and fenced JSON blocks do not appear as intermediate notes
  (CHAT-33 handles live reply drafts). Intermediate notes clear when the reply arrives or the run stops,
  and are neither spoken nor saved as chat messages.
- **CHAT-35** The sidebar's *Conversations* header has *Search* and *Show* icon buttons beside *New
  conversation* (each with a tooltip and accessible name, supporting keyboard activation):
  - Clicking *Search* toggles a search input directly below the *Conversations* header and focuses it. Typing
    filters the shown conversations live by title (case-insensitive substring match; a parent matches if its
    title or any of its nested subtasks' titles matches). Pressing Escape in the search input or clicking
    *Search* again clears the query and hides the input.
  - Clicking *Show* opens a menu with three checkboxes: *Conversations* (checked by default: regular
    conversations), *Tasks* (scheduled task run conversations, TASK-4), and *Artifacts* (artifact
    conversations, ART-14). The list shows every conversation matching any checked category (combining with
    the search query when non-empty), keeping *Pinned* and *Recent* headings when pinned conversations are
    shown (CHAT-8). While the checked set differs from the default (only *Conversations* checked), the *Show*
    button is highlighted. Clicking any listed conversation opens it in the chat view; task run and artifact
    rows have no row menu (CHAT-8). In the *Conversations* list, task run rows show a *Tasks* icon (with
    accessible name *Task*) and artifact rows show an *Artifacts* icon (with accessible name *Artifact*) to
    the right of their timestamp, distinguishing them from regular conversations. When a search or the
    checked categories leave no conversations to show, the list reads *No matching conversations*.
- **CHAT-36** The sidebar's *Conversations* list initially shows as many top-level conversations as fit
  in the visible list height (at least 1), ordered newest first with pinned conversations first under
  *Pinned* and unpinned conversations following under *Recent* (CHAT-8). When more top-level conversations
  remain than are shown, a *Show more…* button (with accessible name and keyboard activation) sits at the
  bottom of the scrollable list; each click loads as many additional top-level conversations as are
  currently shown (doubling the shown count, capped at the total), and the button is hidden once all
  top-level conversations are shown. Resizing the window or changing the number of conversations keeps at
  least as many top-level conversations shown as fit in the visible list height (at least 1), preserves any
  extra already loaded, and clamps the shown count to the total.

## Buttons on messages

- **CHAT-37** While the pointer is over a message or its buttons, or keyboard focus is in either, a small
  bar of icon buttons shows for that message, and for no other. It's right below the message, in space the chat
  always keeps there: at the right end of the user's message, and the left end of a reply. It covers no message,
  and scrolls with its own, out of view too. The pointer can go from a message to its buttons without them going. Showing and hiding it moves nothing else.
  Each button has a tooltip and accessible name and works from the keyboard. Steps, times,
  live activity and a live draft have no message bar (see CHAT-44 for row copying). The chat beside an artifact (ART-15) has the same.
  - The user's message has *Copy*, *Use again*, which adds its text to the input, unsent, after any there, and
    *Branch from here* (CHAT-41).
  - A message that waits (CHAT-38) has *Steer*, *Edit*, *Copy* and *Remove*.
  - A reply has *Copy* and *Branch from here*.
- **CHAT-38** A message sent in a conversation where a run is going on waits, and runs when those sent before it
  are done. While it waits it's shown dimmed. *Edit* takes it out of the conversation and puts its text and
  pictures back in the input, before any there. *Remove* takes it out. A message taken out never runs, and isn't
  in the history. Once a message starts to run, or is given to a run (CHAT-39), it waits no longer.
- **CHAT-39** *Steer* gives a waiting message to the run going on in its conversation, without stopping it: the
  agent gets it after the tool calls it is making, before its next step, in the same session. One reply then
  answers both, and shows under the message given last, with the run's steps and usage; the messages before it
  in that run have no reply of their own. Other waiting messages go on waiting. If the run ends before it takes
  the message, the message runs next. It is never lost, and never run twice. `builtin`, `claude` and `codex`
  can be steered, as can a named agent's task on them. With `agy`, and while a conversation is being compacted,
  *Steer* is insensitive and its tooltip says why. Stopping a steered run stops it as any other.
- **CHAT-40** *Copy* puts a message on the clipboard, and its icon turns to a check for a moment. The user's
  message is copied as it was written, and a reply as markdown: its text as the agent wrote it, a `table` as a
  markdown table, and any other component as the text it shows, in reading order, never as JSON.
- **CHAT-41** *Branch from here* opens a new conversation that holds this one up to that message, and shows it,
  sending nothing. From a reply, it holds everything up to and including that reply, with an empty input. From
  the user's message, it holds everything before it, with the message's text and pictures in the input, unsent;
  from the first one, that is *New conversation* with them in the input. The new conversation has the title and
  the harness, model and effort of the one it's from, which stays as it was and carries on with any run going on
  in it. Only conversations that have *Branch* in their menu (CHAT-8) have the button.
- **CHAT-42** In a conversation branched from a message (CHAT-41), the agent knows all that was said, run and read
  up to there, and nothing after it, where its harness still has that point in its session: `builtin`, `claude`
  and `codex` do for replies they gave in the conversation's current harness. Otherwise (`agy`, a reply with
  no saved session point, a harness switched since, a point its harness has compacted away, or a session that
  can't be cut) the agent is handed the chat up to there with the next message, as when the harness
  is switched. Either way the branch opens, and can be branched again.

## Built-in harness

- **CHAT-43** The `builtin` harness's `read` tool reads both text files and image files (PNG, JPEG, GIF, and
  WebP, recognised by their file headers). When `read` reads an image file, it returns a short text note as
  the tool result (never raw binary bytes as text) and passes the image to the model as a base64 `image_url`
  data URI content part with the image's MIME type (`image/png`, `image/jpeg`, `image/gif`, or `image/webp`)
  so the model sees it. Its tool description states that it reads image files as well as text files, and
  sandbox read restrictions apply to image files as to any file.
