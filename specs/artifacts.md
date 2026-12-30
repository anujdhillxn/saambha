# Artifacts

Persistent, interactive component boards and documents stored in SQLite and shown in their own left-rail
section (CHAT-10).

- **ART-1** Artifacts are stored in Saambha's SQLite database (HIST-1, `specs/saambha.sql`), in the
  `artifacts` and `artifact_versions` tables. Each artifact is identified by a slug matching
  `^[a-z0-9][a-z0-9_-]{0,63}$`, with a non-empty `title`, optional `subtitle` (default empty), and `body`
  holding a valid reply component (validated against the component rules and registered actions, with `ref`
  components disallowed), and optional `data` (ART-7, default empty). Every write creates a new monotonic positive integer `version` (`1, 2, 3, ...`)
  recorded in `artifact_versions` and prunes older revisions of that artifact so at most
  `SAAMBHA_ARTIFACT_MAX_VERSIONS` (default `50`, minimum `1`) most-recent revisions remain. All artifacts
  and retained revisions persist across restarts.
- **ART-2** Artifacts are managed over the localhost HTTPS API (`specs/api.yaml`, under API-1 and API-2)
  and the `saambha artifacts` CLI:
  - `GET /artifacts` returns all artifacts ordered alphabetically by `title` (case-insensitive, tie-broken by
    `slug`), each with `slug`, `title`, `subtitle`, `version`, and `updated_at`.
  - `GET /artifacts/{slug}` returns the latest revision (`slug`, `title`, `subtitle`, `body`, `data`, `version`,
    `updated_at`, and `versions` listing retained version numbers newest-first), or `404` if unknown.
  - `GET /artifacts/{slug}/versions/{version}` returns that specific retained revision (`slug`, `title`,
    `subtitle`, `body`, `data`, `version`, `created_at`), or `404` if the artifact or revision does not exist.
  - `PUT /artifacts/{slug}` validates the slug, non-empty `title`, and `body` component (returning `422` on
    invalid input, disallowed `ref`, or unregistered action), stores the new revision, prunes beyond the cap,
    and returns `200` with the saved artifact (`slug`, `title`, `subtitle`, `body`, `data`, `version`, `updated_at`,
    `versions`).
  - `DELETE /artifacts/{slug}` removes the artifact and all its revisions (`200 {"ok": true}`, or `404` if
    unknown). With optional `?version=<n>`, returns `409` without deleting if the latest version differs
    from `<n>` (API-14).
  - `POST /artifacts/{slug}/refresh` reruns the artifact's sources if it is open (ART-8) and returns
    `200 {"ok": true}`, or `404` if unknown.
  - `POST /artifacts/{slug}/versions/{version}/restore` restores that retained revision as a new latest
    version and returns the updated artifact (`404` if unknown, API-14).
  - `GET /artifacts/{slug}/chats`, `POST /artifacts/{slug}/chats`, and `PUT /artifacts/{slug}/chats/selected`
    manage the artifact's side conversations (API-14).
  - The CLI provides `saambha artifacts set <slug> --title <title> [--subtitle <subtitle>] [--data <file>] [<file>]`
    (reading `body` JSON from `<file>` or stdin, and `data` JSON from `--data`'s file),
    `saambha artifacts refresh <slug>`, `saambha artifacts list`, `saambha artifacts get <slug> [--version <n>]`,
    `saambha artifacts delete <slug> [--version <n>]`, `saambha artifacts restore <slug> <version>`, and
    `saambha artifacts chats <slug> [new | select <id> | attach <id>]`.
- **ART-3** The sidebar's *Artifacts* section (CHAT-10) lists all saved artifacts alphabetically by `title`
  (case-insensitive, tie-broken by `slug`), each row showing its single-line title with right-edge fade
  (CHAT-20) and optional subtitle. With no artifacts, it reads *No artifacts*. Creating, updating, or
  deleting an artifact via the API or CLI updates the list immediately. Hovering a row, focusing it by
  keyboard, or opening its menu shows a three-dot menu button (matching CHAT-8) offering *Delete*; picking
  *Delete* removes the artifact from the list immediately, clears the artifact view if it was open, and
  shows a toast (`Deleted <title>`, CHAT-7) with an *Undo* button that restores the artifact and its retained
  revisions if clicked before the toast dismisses (otherwise permanently deleting it from SQLite on dismiss
  or exit).
- **ART-4** Clicking an artifact in the *Artifacts* sidebar opens it in the main pane (replacing the
  conversation view), showing its `title` only in the chat's top header bar (CHAT-6) and its optional
  `subtitle` and scrollable `json-blocks` `body` in the artifact pane. All interactive component features work inside an artifact's latest revision: `$id` / `${id}` live
  state bindings (COMP-8), `input`, `button`, `check`, `card` with `check`, `choices`, and registered
  `<skill>.<action>` triggers (COMP-9, SKILL-5). When an artifact has more than one retained revision, the
  top header bar shows a version selector (`v<n>`) listing retained revisions newest-first; selecting an
  older revision renders that revision read-only alongside a *Restore* button in the top header bar that
  saves that revision's title, subtitle, body, and data as a new latest version (subject to the normal
  version cap).
- **ART-5** When `PUT /artifacts/{slug}` updates the currently open artifact while the user is viewing its
  latest revision, the title bar, subtitle, and rendered body update immediately in place, preserving scroll
  position and focus on unchanged interactive controls (as in COMP-6). If the user is
  viewing an older revision, the view stays on that revision (while updating the available version list)
  until the user switches back to latest or clicks *Restore*. Closing the sidebar via the header toggle
  keeps the open artifact visible at full width; switching to *Conversations*, *Tasks*, or *Settings* (or
  opening a conversation or task) returns to that view. If the currently open artifact is deleted via the
  API or CLI, the main pane returns to the conversation view cleanly.
- **ART-6** Using an artifact never changes what is stored: only a `PUT` (or `saambha artifacts set`) and
  *Restore* write to it. Ticking or unticking a check, or a card's, shows at once and runs its action, if it
  has one; submitting `choices` sends the answer to that artifact's selected conversation (ART-14), with the artifact left on screen.
  Neither changes the artifact's `body`, `version`, or `updated_at`, and reopening the artifact shows its
  stored `body`. A `PUT` to the open artifact shows each check as the new `body`'s `done` says.
- **ART-7** An artifact's `data` maps names to what its `body` can show (COMP-10). Each name, matching
  `^[a-z][a-z0-9_]*$` and different from `item` and from every `id` in the body, holds either
  `{"value": <any JSON>}` or `{"source": "<skill>.<provider>", "with": {"<key>": <value>, ...}}`, whose optional
  `with` values are JSON, or `"$<id>"` for the current value of an interactive component. A write is refused
  with `422` when `data` has another form, a source isn't a registered data provider (SKILL-7), even if an
  action has its name, a `with` names an `id` the body doesn't have, the body refers to data that isn't there,
  or a source depends on itself through the options of a `select`. A source whose provider streams (SKILL-7) is
  a stream, which ART-11 to ART-13 are about; ART-8 and ART-9 are about the others.
- **ART-8** A source is run with its `with`, resolved, as a JSON object on stdin (`{}` without one), and what it
  prints on stdout, as JSON, is its data. An artifact's sources run when it opens, when the chat
  panel opens with it showing, after an action one of its
  components triggered succeeds, and on a refresh (ART-2). When the value of an interactive component changes,
  only the sources whose `with` names it rerun, for an `input` once it has gone 300 ms without a change.
  Only the result of a source's latest run shows, whatever order runs finish in. An older revision shows
  current data for its own sources.
- **ART-9** Until a source first gives its data, what uses it shows as loading. While it reruns, what it last
  gave stays, dimmed. If it fails, prints anything but JSON, or takes longer than an action may, what it last
  gave stays, with an error beside what uses it until a run succeeds; the rest of the artifact works as usual.
  New data shows in place, keeping scroll position, focus, and the values of interactive components.
- **ART-10** A tick in an artifact whose action fails is undone, with an error beside the check. One whose
  action succeeds stays until the data it comes from has reloaded.
- **ART-11** A stream's provider runs for as long as its artifact is showing, with no time limit. It is given its
  `with` as a source is (ART-8), and each line it prints on stdout, as JSON, replaces its data; empty lines are
  skipped. It starts when the artifact opens, or when the chat panel opens with it showing. It is stopped, with
  every process it started, when another artifact or a conversation is shown in its place, the artifact is
  deleted, the chat panel closes, or Saambha stops. When the value of an interactive component its `with`
  names changes, it is stopped and started with the new value, for an `input` once it has gone 300 ms without
  a change, and nothing the stopped run printed shows after that. Actions that succeed and refreshes (ART-2)
  leave a running stream running.
- **ART-12** Until a stream first gives data, what uses it shows as loading. New data shows in place as a
  source's does (ART-9), at most 10 times a second: of lines that come faster, the newest shows, and the last
  line printed always comes to show. What a stream last gave is dimmed only from its restart with a new value
  until its next data.
- **ART-13** A stream that exits with status 0 is finished: what it last gave stays, with no error, until the
  artifact opens again or is refreshed, which starts it again. One that fails keeps what it last gave, with the
  last line of its stderr as an error beside what uses it, and is started again after 1 second, then after
  twice as long each time it fails without giving data, up to 30 seconds. A line that isn't JSON shows an error
  the same way, and the stream runs on. An error goes when the stream next gives data.
- **ART-14** Each artifact has its own persistent conversations, kept across restarts and excluded from
  the default *Conversations* list (along with any subtasks started from them). An artifact starts with one
  conversation, can create additional conversations from its side chat (ART-15) or receive conversations
  moved from *Conversations* (ART-17), and remembers which conversation was last selected across artifact
  switches and restarts. Permanently deleting an artifact (via `DELETE /artifacts/{slug}`,
  `saambha artifacts delete`, or when the *Delete* toast dismisses or Saambha exits, ART-3) removes its
  conversations too; clicking *Undo* before dismissal restores both the artifact and its conversations.
- **ART-15** While an artifact is open, the chat's top header bar (CHAT-6) has a *Chat* toggle button
  (with tooltip and accessible name) that shows or hides a side chat pane beside the artifact, separated by
  a vertical hairline border. Whether the side chat pane is open is remembered across artifacts and
  restarts, starting open by default. At the top of the side chat pane sits a compact header bar with a
  chat switcher listing the artifact's conversations (each by title) and a *New chat* button that starts a
  fresh conversation for that artifact and selects it (staying on the current conversation if it is already
  empty). Below that bar, the side chat pane shows the selected conversation with its message history, live
  activity (CHAT-5), streaming and component replies, per-conversation unsent drafts and attachments
  (CHAT-17), context bar and compaction (CHAT-3, CHAT-4), and harness, model, and effort pickers
  (CHAT-11, CHAT-16). Switching to another artifact switches the side chat to that artifact's last selected
  conversation; leaving the artifact view keeps any running command in the artifact's conversations running
  in the background.
- **ART-16** Every message sent in an artifact's conversation passes the open artifact's context (`slug`,
  `title`, and viewed `version`) to the agent so requests target that artifact without naming it. Updating
  the artifact (`PUT /artifacts/{slug}` or `saambha artifacts set`) updates the artifact beside the chat in
  place (ART-5).
- **ART-17** When at least one artifact exists, a top-level conversation's row menu in *Conversations*
  (CHAT-8) offers *Open in artifact*, which opens a submenu beside the menu on hover (and on click or
  keyboard activation) listing saved artifacts alphabetically by title; moving the pointer to another item
  closes the submenu. Picking an artifact moves that conversation into that artifact's conversations
  (unpinning it if pinned, removing it from the default *Conversations* list, and selecting it in that
  artifact's chat switcher) and opens that artifact with the side chat visible on that conversation. The move
  persists across restarts.
