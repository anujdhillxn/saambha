---
name: create-skill
description: Write or edit a skill. Use to learn a new capability, when the user asks to remember how to do something, or when a skill needs an action or data provider.
---

# Writing a skill

A skill is a folder in the user's skills folder (your system prompt gives its path) with a `SKILL.md`:

```markdown
---
name: notes
description: Keep the user's notes. Use when they ask to note something down or read their notes.
actions:
  add: ["python3", "add.py"]
data:
  list: ["python3", "list.py"]
  ticks: {run: ["python3", "ticks.py"], stream: true}
---

Instructions, written for you to follow.
```

- `name` is the folder's name: lowercase, with dashes. `description` says what it does and when to use it: it's
  all you see of a skill until you read it, so name the requests it's for.
- `actions`, if any, are the scripts that components trigger as `<skill>.<action>` (the ui-components skill says
  what they're given). `data`, if any, are those that give artifacts their data, as `<skill>.<provider>` (the
  artifacts skill says what they're given and print). Each is a program, a script in the skill's folder and
  its arguments; one whose script isn't there, or is outside the folder, is ignored.
- Put any helper scripts next to `SKILL.md`, and refer to them by that folder's path.
- Keep the instructions short: the commands that work, and what isn't obvious.
- A skill named as a built-in one replaces it.
- Edit an existing skill rather than add another for the same thing. Changes apply from your next run.
- The user's skills folder is a git repo: commit after adding or changing a skill.
- Never write to `~/.local/share/saambha/skills`: it holds the built-in skills, written afresh each time Saambha
  starts. If that's the skills folder you're given, the user has none of their own: have them choose one in
  Settings > Advanced first.

A preference or fact to remember, rather than a way to do something, goes in memory (the memory skill).
