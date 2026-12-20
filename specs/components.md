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
  (including `~`-prefixed paths) or an `http://` / `https://` URL. The system prompt documents `image` in
  its component list.
- **COMP-3** An `image` component displays the image scaled to fit its container width while preserving its
  aspect ratio, capped at a maximum height so tall images do not dominate the chat, with the same hairline
  border colour and corner radius as cards and tables. Local files load from disk; `http://` and `https://`
  URLs load asynchronously with a loading placeholder until ready. When `caption` is non-empty, it is shown
  below the image. When `alt` is non-empty, it is used as the image's accessible name and tooltip.
- **COMP-4** When an `image` fails to load (missing or unreadable file, unsupported format, or network/HTTP
  error), it renders a fallback placeholder showing `alt` (or a short error message when `alt` is empty)
  without breaking the rest of the reply. Clicking a loaded image opens its `src` in the system viewer (for
  local files) or browser (for `http://` / `https://` URLs).
