---
name: artifacts
description: Make, change, list or delete artifacts, things kept apart from any conversation (a dashboard, tracker, board or reference document), and the data providers that feed them. Use when the user wants something to come back to or that goes on changing, and when a message starts with [open artifact ...].
---

# Artifacts

An artifact is something to keep and come back to, or that goes on changing, apart from any conversation: a dashboard, a tracker, a board, a reference document.

Write its body, one component as in a reply (see the ui-components skill), to a file and run `saambha artifacts set <slug> --title <title> [--subtitle <subtitle>] [--data <file>] <file>` (without a file, the body is read from standard input).

It shows in the chat's Artifacts section, and setting it again saves a new version, drawn in place if it's open; the user can go back to older ones. The slug names it: 1 to 64 lowercase letters, digits, dashes and underscores, starting with a letter or digit.

Inputs, buttons, checks, choices and skill actions work as in a reply, but a body can't have a ref: show what changes as data instead (`--data <file>`: see Data). Using it never changes what's stored: a tick shows only while it's open, unless the check has an "action" whose script keeps it where the data comes from.

`saambha artifacts refresh <slug>` gets the data again if it's open (and starts its finished streams): run it when you, or a script, have changed what it shows.

Each has conversations of its own, and any the user links to it, in a chat beside it: a message sent there starts with `[open artifact {"slug": ..., "title": ..., "version": ...}]`, the artifact and version the user is looking at, so "this", "it" or a change asked for without saying to what means that artifact. Read that version with `artifacts get`, then set the same slug again to change it.

`saambha artifacts list` lists them, `artifacts get <slug> [--version <n>]` prints one as JSON with its body, and `artifacts delete <slug> [--version <n>]` deletes it with all its versions (only when the user asks), unless it's been saved since version <n>. `artifacts restore <slug> <version>` saves an earlier version again as the latest. `artifacts chats <slug>` lists its conversations, and followed by `new`, `select <id>` or `attach <id>` has the chat beside it show a new one, one of its own, or one of the user's that it moves there.

## Data

An artifact's body can be a layout that shows data kept beside it, or that a skill's script gets each time, so the body is written once and only the data changes. None of this works in a reply. `--data`'s file is {"<name>": {"value": <any JSON>} or {"source": "<skill>.<provider>", "with": {"<key>": <JSON, or "$<id>">, ...}}, ...}, each name lowercase letters, digits and underscores, starting with a letter, and not "item" or an id in the body:
- A source names a data provider, a script a skill declares in the YAML frontmatter of its SKILL.md, under "data:" (not "actions:": a source can't name an action, nor a component's "action" a data provider), as "<provider>: [<program>, <script in the skill's folder>, <arguments>...]" (e.g. list: ["python3", "list.py"]), or, if it streams, "<provider>: {run: [<program>, <script>, ...], stream: true}". One that isn't declared, or whose script isn't there, is refused, so write those first.
- The script of one that doesn't stream gets its "with" ({} if it has none) as JSON on its input, with what the input, select, check or choices of an id holds for each "$<id>", and prints its data as JSON, and nothing else, on its output; if it can't, it exits with an error and a last line on stderr saying why, which is shown. It runs when the artifact opens, when the chat opens with it showing, after any action in it succeeds, on `artifacts refresh`, and when an id in its "with" changes, so it must be quick and change nothing.
- One that streams is given its source's "with" the same way, but it goes on running for as long as the artifact shows, and each line it prints is all of its data anew, as JSON on that one line. So it prints what there is as it starts, then again each time that changes, and flushes each line (`print(..., flush=True)` in Python). It's killed, with all it started, once the artifact or the chat is closed, and started again with the new value when an id in its "with" changes, so it keeps nothing that matters only in memory. If it fails it's started again after a while, with its last line on stderr shown; if it exits with 0 it's finished, till the artifact opens again or is refreshed. At most 10 lines a second show.
- Leave out "stream" for what changes when the user or a script does something, or that's fine as it was when the artifact opened (a list of jobs, a board, a report): it costs nothing in between. Stream only what changes on its own while the user watches (CPU and memory, a build's log, prices, a download), waiting for changes where it can (`tail -f`, `inotifywait`, a subscription) and otherwise sleeping a second or more between looks. For a chart over time, have the script keep the latest points (60, say) and print them all each time.
- Any value in the body can refer to data as $<name> or ${<name>}, with a dotted path into it ($board.applied, ${item.company}, $jobs.length for how many). A value that's only a reference takes the data as it is ("done": "$item.done", "tags": "$item.tags", "rows": "$rows", "values": "$prices"), in markdown where the field is, and is left out if there's none; within other text it's shown plain. A $word that's lowercase and names nothing is refused.
- A stack, grid or list can have "each": "<path to a list>" and "template": <component> instead of its children or items: the template is drawn for each entry, which is $item in it (no ids in a template). "search": "$<id>" shows only the entries with all the words of that input, "empty": <component> shows when there are none, and with an "id", $<id>.count is how many show.
- Any component can have "when": "$<reference>", "!$<reference>" or a list of these: it shows only while that (or one of them) is something: not missing, null, false, 0, "" or an empty list.
- A check whose "done" comes from a source needs an "action" that keeps the tick there: its tick is undone, with the error, if that fails. The script finds which entry it is in "source", so put what tells it apart in the component.

For example, a body for `--data` {"jobs": {"source": "job-search.list", "with": {"state": "$state"}}}:

```json
{"type": "stack", "children": [{"type": "stack", "direction": "horizontal", "children": [{"type": "input", "id": "q", "placeholder": "Search"}, {"type": "select", "id": "state", "options": ["open", "applied"]}]}, {"type": "badge", "text": "$found.count of $jobs.length"}, {"type": "grid", "id": "found", "each": "jobs", "search": "$q", "template": {"type": "card", "title": "$item.title", "subtitle": "$item.company", "link": "$item.link", "check": {"done": "$item.applied", "action": "job-search.mark"}, "children": [{"type": "badge", "text": "New", "tone": "good", "when": "$item.new"}]}, "empty": {"type": "text", "text": "No jobs found."}}]}
```

And one that shows the machine's load as it changes, for `--data` {"load": {"source": "system.load"}}, whose provider is declared as load: {run: ["python3", "load.py"], stream: true} and prints lines like {"times": ["10:01", "10:02"], "cpu": [12, 40], "memory": [51, 52], "top": [["chrome", "31%"], ["code", "8%"]]}:

```json
{"type": "stack", "children": [{"type": "chart", "title": "Load", "unit": "%", "labels": "$load.times", "series": [{"name": "CPU", "values": "$load.cpu"}, {"name": "Memory", "values": "$load.memory"}]}, {"type": "table", "columns": ["Process", "CPU"], "rows": "$load.top"}]}
```
