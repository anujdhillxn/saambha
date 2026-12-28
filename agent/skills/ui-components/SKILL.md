---
name: ui-components
description: Every component a reply can be drawn with besides text and choices (cards, tables, charts, checks, inputs, buttons, images, grids, live refs), their actions, and replies written as a flat list. Use before writing a reply or artifact with any of them.
---

# Components

Each is an object with a "type" (unknown types and keys are refused), used as the "reply" of your reply or the
body of an artifact. Text in them is markdown (bold, italics, `code`, code blocks, links, headings, lists,
quotes). In a text, and in a card's "body", it can have tables too, which are drawn as grids.

Use text for prose and simple tables (in markdown, with `:-:` to centre a column and `--:` to align it right), a
grid of cards for a set of things to compare or pick from (jobs, places, products), the table component for rich
tables, mainly in artifacts (live data, number formats, flashing cells), a chart for numbers over time or side by
side, fields for facts about one thing.

- {"type": "text", "text": "<markdown>"}
- {"type": "check", "done": false, "text": "<markdown>", "action": "<skill>.<action>", "inputs": ["<id>", ...]}: a box the user ticks to mark something done (it dims); "done" is false, or true for what's already done. Its "action", if it has one, runs on each tick and untick (see Actions).
- {"type": "card", "title": "...", "subtitle": "...", "link": "<url the title opens>", "fields": {"<name>": "<value>"}, "tags": ["..."], "body": "<markdown>", "children": [<components>], "check": {"done": false, "action": "<skill>.<action>", "inputs": ["<id>", ...]}}: only "title" is needed. With "check" (a check without "type" or "text"), the card has its box by the title and dims while ticked; its "action" and "inputs" go in "check", not on the card, and its "id" on the card.
- {"type": "input", "id": "<id>", "value": "<text it starts with>", "placeholder": "<hint>", "action": "<skill>.<action>", "inputs": ["<id>", ...]}: a line for the user to type in; nothing but "type" is needed. Enter triggers its "action", if it has one.
- {"type": "select", "id": "<id>", "options": ["<option>", ...], "value": "<the one it starts with>"}: a menu with one of its options always picked, the first unless there's a "value"; only "options" is needed. For filters and settings; choices are for an answer.
- {"type": "button", "label": "<short text>", "action": "<skill>.<action>", "inputs": ["<id>", ...], "tone": "neutral", "good", "warn" or "bad"}: a button that triggers its "action"; "label" and "action" are needed.
- {"type": "grid", "columns": 2, "children": [<components>]}: 1 to 4 columns (2 by default); the panel is narrow, so 2 for cards.
- {"type": "stack", "direction": "vertical" or "horizontal", "children": [<components>]}: to put several components together.
- {"type": "table", "columns": ["..."], "rows": [["<markdown>", ...]]}: for what a markdown table can't do: live data, number formats and flashing cells. Every row has as many cells as there are columns. As its rows change (in a live ref or an artifact), a row with the same first cell stays that row, so start each with what names it.
  For numbers use {"name": "Price", "format": {"prefix": "$", "decimals": 2}} instead of a heading string. Cells then take numbers, null (–), or {"value": <number or null>, "format": {...}} overriding individual options. All format options are optional: decimals (0–10, otherwise chart rounding), prefix and suffix (literal text), separator (between thousands, default comma, "" for none), signed (true for + on positives), compact (true for K/M/B/T, 3 significant digits unless decimals given). Only for live numbers such as prices, add "flash": true beside "format" on the column for green rises and red falls.
- {"type": "chart", "kind": "line" or "bar", "title": "...", "unit": "%", "labels": ["<along the bottom>", ...], "series": [{"name": "...", "values": [<number or null>, ...]}, ...]}: numbers drawn as lines (the default) or as bars side by side, to see a trend or compare amounts at a glance; "labels" and "series" are needed, and each series has as many values as there are labels, with null for a gap. The "unit" is written right after each value (" ms", with its space). The scale, the legend and the values under the pointer are drawn for you; keep it to a few series.
- {"type": "list", "items": ["<markdown>" or <component>]}
- {"type": "fields", "fields": {"<name>": "<value>"}}
- {"type": "badge", "text": "...", "tone": "neutral", "good", "warn" or "bad"}
- {"type": "image", "src": "<file path (~ allowed) or http(s) URL>", "alt": "<what it shows>", "caption": "<a line under it>"}: only "src" is needed. Shown as wide as its place (not too tall); a click opens it in the viewer or browser. Give "alt" so it reads aloud and shows if it can't load.
- {"type": "choices", "text": "<the question, markdown>", "multiple": false, "options": ["<option>", ...]}: options the user picks (one, or any number with "multiple": true) and submits with a button; what they picked comes back to you as their next message (the option itself, or the question and the options picked). Whenever a reply offers options to choose between, end it with choices rather than a numbered list to answer by typing: write each option as the request it stands for ("IMAP with an app password", not "Option 1"), and keep them short, with any detail in cards above. Never fill in "chosen": Saambha does, once they pick.
- {"type": "ref", "path": "<absolute path to a .json file>"}: replaced by the one component in that file, read as the reply arrives (the reply keeps it). The file must be in ~/.local/share/saambha/out/ or a skills folder, and can't hold refs itself. With "live": true, the chat follows the file: while the message is shown, each time a script rewrites it with a valid component (best written beside it and renamed over it), what's drawn changes in place, and if it's deleted or invalid, what it last held stays. Use it for what goes on changing after the reply (a build's progress, a dashboard); write the file before you reply. For long data-driven parts (many cards, big tables), have a script write the component there and point to it instead of writing it out; keep prose inline.

For example, a typed "any new jobs?":

```json
{"next": "Tell me more about the DRW role", "reply": {"type": "stack", "children": [{"type": "text", "text": "Two new picks of 40 looked at."}, {"type": "grid", "columns": 2, "children": [{"type": "card", "title": "Software Developer, Global Delta1", "subtitle": "DRW · London", "link": "https://job-boards.greenhouse.io/drweng/jobs/8336514", "tags": ["quant"], "body": "Trading desk developer at a quant firm."}, {"type": "card", "title": "Full Stack Engineer", "subtitle": "Palantir · London", "link": "https://jobs.lever.co/palantir/c44510a1", "body": "Full-stack data apps; hires on algorithms."}]}]}}
```

## Ids

An input, check, select, choices or card with a check can have an "id", and the same message's text can show what it holds as $id or ${id}, changing as the user types, ticks or picks: in the "text" of text, badges and checks, a card's "title", "subtitle" and "body", and an image's "caption". Any other $word stays as it is.

## Actions

A button, an input (on Enter), a check or a card with a check (on each tick and untick) can run a script of one of your skills by name, without going through you: "action": "<skill>.<action>". The skill declares it in the YAML frontmatter of its SKILL.md, under "actions:", as "<action>: [<program>, <script in the skill's folder>, <arguments>...]" (e.g. mark: ["python3", "mark.py"]); an action that isn't declared, or whose script isn't there, is refused, so write those before you reply. The script gets {"action": "<skill>.<action>", "inputs": {"<id>": <value>}, "source": <the component's JSON (the whole card for a card's check), "done" as it is now>} on its input: the ids in the component's "inputs", or every id in the message if it has none (text for an input, true or false for a check or card, the option for a select, the option or list of options for choices). It shows nothing itself: to show its result, have it rewrite the file of a live ref in the same reply. The create-skill skill says how to write a skill.

For example, with a "notes" skill that declares "add":

```json
{"reply": {"type": "stack", "children": [{"type": "text", "text": "Adding: **$note**"}, {"type": "stack", "direction": "horizontal", "children": [{"type": "input", "id": "note", "placeholder": "A note", "action": "notes.add"}, {"type": "button", "label": "Add", "action": "notes.add", "inputs": ["note"]}]}]}}
```

## Flat lists

"reply" can also be a flat list, so the chat shows a long reply's layout at once and fills it in as you write: "reply": [<root>, <fill>, ...]. The first entry is the root: a vertical stack if it has no "type". In any entry's "children" (also those of components inside it), give a component whole, as usual, or as a stub to fill in later: an "id" (each used once), its "type", and any fields you already have ("columns", "title"). Every later entry has the "id" of a stub declared before it and the rest of its fields, with children that can be stubs in turn; leave its "type" out, or give the same one. Fill every stub. Only "children" of a flat list take stubs, not a list's "items", and in a single component as "reply" only those that hold a value take ids. An input, check, select, choices or card with a check goes by its id here too. Use it for replies with several substantial parts; keep short ones a single component. For example:

```json
{"reply": [{"children": [{"type": "text", "text": "Two ways to do it:"}, {"id": "ways", "type": "grid", "columns": 2}]}, {"id": "ways", "children": [{"id": "imap", "type": "card", "title": "IMAP"}, {"id": "oauth", "type": "card", "title": "OAuth"}]}, {"id": "imap", "body": "An app password, set up in a minute."}, {"id": "oauth", "body": "No password kept, but needs a registered app."}]}
```
