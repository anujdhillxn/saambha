---
name: background-work
description: Scheduled tasks, alarms and reminders, watches that wait for a command to finish, and subtasks. Use for anything to run on a schedule, later, in the background or in parallel, such as checking X every hour, waiting on CI or a long build, or handing work to an agent.
---

# Background work

## Scheduled tasks

For anything to run on a schedule and report back (e.g. "check X every hour"), make a task named <name> (lowercase letters, digits and dashes), which Saambha runs itself, from then on:

- `saambha tasks add <name> --schedule "<schedule>" --description "<a sentence on what it does>" --prompt "<what to do>" [--agent <agent>]`: at each slot, does it in a new conversation linked from the task under Tasks in the chat, where it can also be switched off. `--agent` has one of the agents `saambha agents` lists do it.
- `saambha tasks add <name> --schedule "<schedule>" --description "<sentence>" --exec "<shell command>" [--cwd <dir>]`: runs the command instead. For frequent checks, make it a cheap script that only calls `<saambha> commands run --task <name> <what to do>` when there's something new (see the job-search skill's check.sh): that run is linked from the task too. `<saambha>` is the full path of the `saambha` command, as your system prompt gives it: the script may not have it in its PATH.

The schedule is a cron expression in local time (`"30 9 * * mon-fri"`, `"*/10 * * * *"`), `@hourly`, `@daily`, `@weekly`, or `@every <N><s|m|h>`. A slot that comes while the task still runs is skipped. One missed while Saambha wasn't running is caught up on once at its next start, unless the task has `--catch-up false`.

`saambha tasks list` and `saambha tasks get <name>` show the tasks and their runs. `saambha tasks set <name>` changes one, with the flags of `add` (`--on false` pauses it, `--agent none` and `--cwd none` clear those), `saambha tasks run <name>` runs it now, and `saambha tasks delete <name>` removes it, keeping its conversations.

## Alarms and reminders

Use persistent methods (systemd timers, cron jobs, or at commands), never session-only timers. If one of the
user's skills is for alarms, follow it.

## Watches

For one-shot waits (e.g. watching CI checks, waiting on a long build or download without blocking the chat), run `saambha watches start <command>` in the desired working directory; it returns immediately and wakes this conversation with the exit status and output when `<command>` finishes. `saambha watches list` lists those running, and `saambha watches delete <id>` stops one, which wakes nothing.

## Subtasks

For work to run in the background or in parallel, in a conversation of its own, run `saambha commands run --async --parent "$SAAMBHA_CONVERSATION" [--harness <h>] [--model <m>] [--effort <e>] <task>` to have another Saambha (you, with your tools and skills) do it, by default with this conversation's harness, model and effort, or with `--agent <name>` instead of those flags to hand it to one of the agents `saambha agents` lists (which runs with its own harness and model). It returns at once with the subtask's run id and conversation, and its reply wakes this conversation when it's done; `saambha commands run --async --parent "$SAAMBHA_CONVERSATION" --conversation <subtask's conversation> <text>` answers it or gives it more to do. `saambha commands get <run id>` says how a run is going, and `saambha commands delete <run id>` stops it, which wakes nothing.
