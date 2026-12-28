# Reply components

How the chat draws the components of a reply (see the `ui-components` built-in skill, plus `text` and `choices` in the system prompt).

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
  cells) until their fill streams in and replaces them. Both `"reply"` forms produce equivalent validation,
  rendered output, and saved history, and are accepted across all harnesses.
- **COMP-6** A `ref` component (`{"type": "ref", "path": "<file>"}`) accepts an optional boolean `"live"`
  (`false` by default). When `"live"` is omitted or `false`, `ref` resolves once on arrival and saves that
  snapshot in history so later edits to the file do not alter the saved message. When `"live"` is `true`,
  the path must point to a valid component JSON file inside an allowed `ref` directory (`~/.local/share/saambha/out/`
  or a skills folder, with no nested `ref` inside the file) on arrival, and the message stores both the file
  path and its latest valid snapshot in history. While the message is shown in the chat, Saambha watches that
  file for changes (including atomic write-and-rename updates): whenever the file is rewritten with valid
  component JSON (without nested `ref`s), the rendered component updates in place in the chat and refreshes
  its saved snapshot in history. Updating a live `ref` preserves the chat's scroll position and keeps focus
  on unchanged interactive controls inside it. If the file is deleted, unreadable, or contains invalid JSON,
  the widget keeps showing its last valid snapshot without breaking the message. Live `ref`s work in both
  nested `"reply": {...}` and flat `"reply": [...]` replies.
- **COMP-7** An `input` component (`{"type": "input", "id": "<optional>", "value": "<optional>", "placeholder": "<optional>", "action": "<optional>", "inputs": ["<id>", ...]}`)
  renders a single-line text entry initialized to `value` (empty when omitted) with optional `placeholder`
  text; pressing Enter invokes its `action` when set. A `button` component (`{"type": "button", "label": "<non-empty>", "action": "<registered action>", "inputs": ["<id>", ...], "tone": "<optional: neutral|good|warn|bad>"}`)
  renders a clickable button with `label`; an empty `label` or empty `action` is rejected as an invalid
  reply. Both `input` and `button` are valid at top level and nested inside `stack`, `grid`, `card`, and
  `list`, in both nested and flat `"reply"` forms, and appear in live drafts (CHAT-33) once `input` is
  present or `button` has its `label`.
- **COMP-8** Any interactive component (`input`, `check`, `card` with `check`, `choices`) may carry an
  `"id"` (in flat `"reply": [...]` form, a node's existing `"id"` serves as its state ID). Its current value
  (string for `input`, boolean for `check`, selected string or list of strings for `choices`) is kept in
  that message's state while shown. Display text in the same message (`text` on `text`, `badge`, or `check`;
  `title`, `subtitle`, or `body` on `card`; `caption` on `image`) may reference a state ID as `$<id>` or
  `${<id>}` (where `<id>` matches an interactive component's `id` in that message). Whenever an interactive
  component's value changes, every display widget referencing its ID updates in place immediately.
  Unmatched `$<name>` tokens remain literal.
- **COMP-9** `button`, `input` (on Enter), and `check` accept `"action": "<name>"` and optional `"inputs":
  ["<id>", ...]` naming interactive component IDs in the same message. A card's check takes them inside its
  `"check"` (`{"type": "card", "title": "...", "check": {"done": false, "action": "<name>", "inputs":
  ["<id>", ...]}}`); a reply with either directly on a `card`, or with `"on_done"` on any check, is rejected
  as invalid, as is one referencing an unregistered `"action"` name. A check's action runs on each tick and
  untick. When triggered, the registered action receives a JSON object with `"action"` (the action name),
  `"inputs"` (an object mapping each requested `id` to its current value in that message's state, or all
  state values when `"inputs"` is omitted), and `"source"` (the triggering component's serialized
  JSON—optional empty fields on checks and cards may be omitted—with `"done"` reflecting the current checked
  state for checks and cards). For a card's check, `"source"` is the whole card. A saved message whose card
  holds `"action"` and `"inputs"` beside its `"check"` displays, and runs them as the check's.
- **COMP-10** In an artifact, any value in the `body` may refer to its `data` as `$<name>` or `${<name>}`, with a
  dotted path into it (`$board.applied`, `${item.company}`), alongside interactive components' IDs (COMP-8).
  A value that is exactly one reference takes what it refers to with its type (`"done": "$item.done"` is a
  boolean, `"tags": "$item.tags"` a list); within other text it shows as text. `$<name>.length` is the length
  of a list. A field that data doesn't have is left out when it is the whole value, and is empty within text.
  Data is shown as it is: a `$` in it refers to nothing.
- **COMP-11** In an artifact, a `stack`, `grid`, or `list` may have `"each": "<path to a list in data>"` and a
  `"template"` component in place of `children` or `items`: it shows the template once for each entry, in the
  list's order, with `$item` as the entry. Components in a template have no `id`. With `"search": "$<id>"`, it
  shows only entries in which every word of that value appears somewhere in the entry's text, in any order,
  field, and case; an empty value shows them all. `"empty"` is a component shown when no entry is. With an
  `id`, `$<id>.count` is how many entries it shows. An entry that doesn't make a valid component shows an
  error in its place.
- **COMP-12** In an artifact, any component may have `"when"`: `"$<reference>"`, `"!$<reference>"`, or a list of
  these. It shows only while the reference (or, in a list, at least one of them) holds: a missing value,
  `null`, `false`, `0`, `""`, and an empty list don't, and anything else does; `!` is the opposite. Entries
  whose template it hides aren't counted (COMP-11). Searching and `when` take effect as the user types or
  ticks, without running anything.
- **COMP-13** A `select` component (`{"type": "select", "id": "<optional>", "options": ["<option>", ...], "value": "<optional>"}`)
  shows its value and offers its options, one of which is always picked: `value`, or else the first. It is an
  interactive component (COMP-8), whose value is the picked option. In an artifact, `options` may come from
  data; if they change and the picked one is gone, the first is picked. A reply with empty `options`, or a
  `value` that isn't among them, is rejected as invalid.
- **COMP-14** `each`, `template`, `search`, `empty`, and `when` are rejected as invalid in a reply, where
  dotted references remain as COMP-8 has them.
- **COMP-15** When a shown `table` gets new `rows` (from an artifact's data, a new version of it, or a live
  `ref`), it changes in place: a row stands for the earlier row with the same first cell, wherever either is,
  and only the cells whose text differs are drawn again. Rows are added, removed and moved without drawing the
  others again, so text selected in a cell that stays the same stays selected. A table whose `columns` change
  is drawn again whole.
- **COMP-16** A `chart` component (`{"type": "chart", "kind": "<optional: line|bar>", "title": "<optional>", "unit": "<optional>", "labels": ["<text>", ...], "series": [{"name": "<non-empty>", "values": [<number or null>, ...]}, ...]}`)
  draws each series over the `labels`, along the horizontal axis, as a line (the default) or as bars side by
  side. It is valid at top level and nested wherever a `table` is, in replies, live `ref`s and artifacts, where
  any of its values may come from data (COMP-10). It is rejected as invalid with no `series`, another `kind`, or
  a series whose `values` aren't as many as the `labels`. A `null` value is a gap.
  Wherever a chart writes out a value, it is rounded to 6 significant digits, with no trailing zeros, though
  its whole part is always given in full (`199.785316` as `199.785`, `1234567.8` as `1234568`).
- **COMP-17** A chart is as wide as its container, at a fixed height, with the hairline border and corner radius
  of cards. It shows its `title` above it, a scale of round numbers with its `unit` at the side, and as many
  `labels` below as fit without overlapping, always with the first and last where there is room for both. Bars
  start from zero; a line chart's scale fits its values. With several series, each has its own colour, told
  apart in both light and dark, and a legend names them. Pointing at a chart shows the nearest label with each
  series' value there. A chart whose series have no values shows "No data".
- **COMP-18** A chart's accessible name is its `title`, or "Chart" without one, and its accessible description
  gives, for each series, `<name>: latest <value>, low <value>, high <value>`, joined by "; ", with the `unit`
  right after each value, with no space of its own, if there is one. Nulls are left out, and a series with no values reads `<name>: no data`.
  When its data changes, the chart and its description change in place.
- **COMP-19** A `table`'s column with a `format` (COMP-20) may have `"flash": true` (`false` by default;
  rejected as invalid without a `format`). When the table's rows then change in place (COMP-15), each cell of
  such a column whose value rises flashes green behind its text, and each whose value falls flashes red: the
  colour shows at once and fades away within a second, without moving anything or changing the text's colour. A
  cell whose value changes again while it flashes starts over, in the colour of the new change. Cells with no
  value, or another format, before or after don't flash, nor do those of rows just added, or of a table just
  drawn. With the desktop's animations turned off, the colour shows for as long, without fading.
- **COMP-20** Each of a `table`'s `columns` is its heading, or
  `{"name": "<heading>", "format": <optional format>, "flash": <optional>}`. Without a `format` (COMP-21) its
  cells are markdown. With one they are JSON numbers, which the format writes, or `null` for no value, shown as
  `–`, or `{"value": <number or null>, "format": <format>}`, whose options go before the column's of the same
  names; they and their heading are aligned to the right. A table is rejected as invalid with a cell that
  doesn't fit its column. In an artifact, `columns` and cells may come from data (COMP-10), and a number from
  data in a column without a `format` shows as text.
- **COMP-21** A format says how a number is written, by options that are each optional; `{}` writes `1234567.8`
  as `1,234,568`, and any other option is rejected as invalid:
  - `"decimals"`: exactly that many, from 0 to 10. Without it, a number is rounded as a chart's values are
    (COMP-16).
  - `"prefix"` and `"suffix"`: text right before and after the number, with no space of their own.
  - `"separator"`: text between thousands, `,` by default; `""` for none.
  - `"signed"`: with `true`, `+` before a number above 0.
  - `"compact"`: with `true`, thousands to trillions are written with `K`, `M`, `B` or `T` right after the
    number, before any suffix, to 3 significant digits unless there are `decimals`: `1234567` is `1.23M`.
  The sign goes before the prefix, and a number written as 0 has none: with `{"prefix": "$", "decimals": 2}`,
  `-1204.5` is `-$1,204.50` and `-0.001` is `$0.00`.
- **COMP-22** A markdown table in a `text` component or a card's `body`, outside any list or quote, is drawn
  as a grid as COMP-1 has it, in its place between the text before and after it. Its cells show inline markdown
  and what references hold (COMP-8), and each column is aligned as its delimiter row says (`:--` left, `:-:`
  centre, `--:` right), to the left by default. A row with fewer cells than the header ends in empty cells, and
  cells beyond the header's are left out. In a live draft (CHAT-33) its rows show as they arrive. Markdown
  anywhere else shows a table as a line of text for each row, its cells separated by `│`.
