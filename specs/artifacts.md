# Artifacts

Persistent, interactive component boards and documents stored in SQLite and shown in their own left-rail
section (CHAT-10).

- **ART-1** Artifacts are stored in Saambha's SQLite database (HIST-1, `specs/saambha.sql`), in the
  `artifacts` and `artifact_versions` tables. Each artifact is identified by a slug matching
  `^[a-z0-9][a-z0-9_-]{0,63}$`, with a non-empty `title`, optional `subtitle` (default empty), and `body`
  holding a valid reply component (validated against the component rules and registered actions, with `ref`
  components disallowed). Every write creates a new monotonic positive integer `version` (`1, 2, 3, ...`)
  recorded in `artifact_versions` and prunes older revisions of that artifact so at most
  `SAAMBHA_ARTIFACT_MAX_VERSIONS` (default `50`, minimum `1`) most-recent revisions remain. All artifacts
  and retained revisions persist across restarts.
- **ART-2** Artifacts are managed over the localhost HTTPS API (`specs/api.yaml`, under API-1 and API-2)
  and the `saambha artifact` CLI:
  - `GET /artifacts` returns all artifacts ordered alphabetically by `title` (case-insensitive, tie-broken by
    `slug`), each with `slug`, `title`, `subtitle`, `version`, and `updated_at`.
  - `GET /artifacts/{slug}` returns the latest revision (`slug`, `title`, `subtitle`, `body`, `version`,
    `updated_at`, and `versions` listing retained version numbers newest-first), or `404` if unknown.
  - `GET /artifacts/{slug}/versions/{version}` returns that specific retained revision (`slug`, `title`,
    `subtitle`, `body`, `version`, `created_at`), or `404` if the artifact or revision does not exist.
  - `PUT /artifacts/{slug}` validates the slug, non-empty `title`, and `body` component (returning `422` on
    invalid input, disallowed `ref`, or unregistered action), stores the new revision, prunes beyond the cap,
    and returns `200` with the saved artifact (`slug`, `title`, `subtitle`, `body`, `version`, `updated_at`,
    `versions`).
  - `DELETE /artifacts/{slug}` removes the artifact and all its revisions (`200 {"ok": true}`, or `404` if
    unknown).
  - The CLI provides `saambha artifact set <slug> --title <title> [--subtitle <subtitle>] [<file>]` (reading
    `body` JSON from `<file>` or stdin), `saambha artifact list`, `saambha artifact get <slug> [--version <n>]`,
    and `saambha artifact delete <slug>`.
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
  conversation view), showing its `title`, optional `subtitle`, and scrollable `json-blocks` `body`. All
  interactive component features work inside an artifact's latest revision: `$id` / `${id}` live state
  bindings (COMP-8), `input`, `button`, `check`, `card` with `check`, `choices`, and registered
  `<skill>.<action>` triggers (COMP-9, SKILL-5). When an artifact has more than one retained revision, its header
  shows a version selector (`v<n>`) listing retained revisions newest-first; selecting an older revision
  renders that revision read-only alongside a *Restore* button that saves that revision's title, subtitle,
  and body as a new latest version (subject to the normal version cap).
- **ART-5** When `PUT /artifacts/{slug}` updates the currently open artifact while the user is viewing its
  latest revision, the header and rendered body update immediately in place, preserving scroll position and
  focus on unchanged interactive controls (as in COMP-6). If the user is
  viewing an older revision, the view stays on that revision (while updating the available version list)
  until the user switches back to latest or clicks *Restore*. Closing the sidebar via the header toggle
  keeps the open artifact visible at full width; switching to *Conversations*, *Tasks*, or *Settings* (or
  opening a conversation or task) returns to that view. If the currently open artifact is deleted via the
  API or CLI, the main pane returns to the conversation view cleanly.
- **ART-6** Using an artifact never changes what is stored: only a `PUT` (or `saambha artifact set`) and
  *Restore* write to it. Ticking or unticking a check, or a card's, shows at once and runs its action, if it
  has one; submitting `choices` sends the answer to the open conversation, with the artifact left on screen.
  Neither changes the artifact's `body`, `version`, or `updated_at`, and reopening the artifact shows its
  stored `body`. A `PUT` to the open artifact shows each check as the new `body`'s `done` says.
