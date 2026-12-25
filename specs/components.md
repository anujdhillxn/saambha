# Reply components

How the chat draws the components of a reply (see the system prompt's component list).

- **COMP-1** A table reads as a grid: it has an outline like a card's (same hairline border colour and
  corner radius), its header row has a background distinct from the body rows, and every row and column is
  separated from its neighbours by a hairline line, so a cell that wraps over several lines is plainly in
  its own row and column. Cells have padding inside their lines, and keep their text selectable and
  wrapping.
- **COMP-2** An `image` component (`{"type": "image", "src": "<path or URL>", "alt": "<optional>", "caption": "<optional>"}`,
  with only `src` required) is a valid reply component, both at top level and nested inside `stack`, `card`,
  `grid`, and `list`. An empty `src` is rejected as an invalid reply. `src` may be a local file path
  (including `~`-prefixed paths) or an `http://` / `https://` URL.
- **COMP-3** An `image` component displays the image scaled to fit its container width while preserving its
  aspect ratio, capped at a maximum height so tall images do not dominate the chat, with the same hairline
  border colour and corner radius as cards and tables. Local files load from disk; `http://` and `https://`
  URLs load asynchronously without blocking the rest of the reply. When `caption` is non-empty, it is shown
  below the image. When `alt` is non-empty, it is used as the image's accessible name and tooltip.
- **COMP-4** When an `image` fails to load (missing or unreadable file, unsupported format, or network/HTTP
  error), it shows `alt` (or an error note when `alt` is empty) in place of the image without breaking the
  rest of the reply. Clicking a loaded image opens its `src` in the system viewer (for local files) or
  browser (for `http://` / `https://` URLs).
- **COMP-5** A reply's `"reply"` field may be either a single component object or a non-empty flat array of
  node objects (`"reply": [...]`). In array form, index 0 is the root node (implicitly a vertical `stack`
  when `"type"` is omitted, or that component directly when `"type"` is given). Inside any node's
  `"children"` array, an entry may be a complete inline component (no `"id"` required) or a stub declaring
  `"id"` and `"type"` (plus any initial properties such as `"columns"` or `"title"`) to be filled by a later
  entry in the top-level `"reply"` array. Every entry at index 1 or later must carry an `"id"` declared in an
  earlier entry's `"children"`, and merges its fields (including any `"children"` of its own, which may
  declare deeper stubs) into that node. `"type"` is optional on a fill; if present, it must match the stub's
  `"type"`. An empty `"reply": []`, an unknown or undeclared `"id"` on a fill, a duplicate `"id"`
  declaration, a `"type"` change on a fill, a reference cycle, or an unfilled stub missing required fields
  when the reply completes is rejected as an invalid reply. During live streaming (CHAT-33), declared stubs
  whose fill has not yet arrived render as muted skeleton placeholders in their layout slots (such as grid
  cells) until their fill streams in and replaces them. Both `"reply"` forms compile into the same component
  tree for validation, rendering, and history, and are accepted across all harnesses.
- **COMP-6** A `ref` component (`{"type": "ref", "path": "<file>"}`) accepts an optional boolean `"live"`
  (`false` by default). When `"live"` is omitted or `false`, `ref` resolves once on arrival and saves that
  snapshot in history so later edits to the file do not alter the saved message. When `"live"` is `true`,
  the path must point to a valid component JSON file inside an allowed `ref` directory (`~/.local/share/saambha/out/`
  or a skills folder, with no nested `ref` inside the file) on arrival, and the message stores both the file
  path and its latest valid snapshot in history. While the message is shown in the chat, Saambha watches that
  file for changes (including atomic write-and-rename updates): whenever the file is rewritten with valid
  component JSON (without nested `ref`s), the rendered component updates in place in the chat and refreshes
  its saved snapshot in history. If the file is deleted, unreadable, or contains invalid JSON, the widget
  keeps showing its last valid snapshot without breaking the message. Live `ref`s work in both nested
  `"reply": {...}` and flat `"reply": [...]` replies.
