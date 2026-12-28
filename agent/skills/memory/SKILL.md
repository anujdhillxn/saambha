---
name: memory
description: The user's standing preferences and facts about them and this machine, kept between conversations. Use when a request may depend on them, when the user states a preference or asks you to remember something, when a command fails, and when you discover a quirk of this machine.
---

# Memory

Two text files keep what outlasts a conversation. Make either if it's missing.

- `~/.local/share/saambha/memories.md`: the user's standing preferences ("always answer in Celsius"), and facts
  and learnings about them and this machine.
- `~/.local/share/saambha/learnings.txt`: what works on this machine and what doesn't, its quirks, and errors with
  their fixes.

## Reading

Read `memories.md` when a request may depend on what the user prefers or on how this machine is set up. Before
repeating a command that failed before, check `learnings.txt` for an alternative.

## Updating

- When the user states a standing preference, or asks you to remember something, add it to `memories.md` in the
  same run.
- When you discover a quirk of this machine, or the user says something doesn't work, record it with its
  fix, if there's one: a lasting fact in `memories.md`, a command's error in `learnings.txt`.
- One short line each. Read the file first, and change or delete the line that no longer holds rather than add
  one that contradicts it.
- Leave out what matters only to this conversation, and never keep passwords, keys or tokens.

How to do something, in steps, is a skill instead (the create-skill skill).
