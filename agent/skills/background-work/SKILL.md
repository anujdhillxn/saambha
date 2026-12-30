---
name: background-work
description: Scheduled tasks, alarms and reminders, watches that wait for a command to finish, and subtasks. Use for anything to run on a schedule, later, in the background or in parallel, such as checking X every hour, waiting on CI or a long build, or handing work to an agent.
---

# Background work

## Scheduled tasks

For anything to run on a schedule and report back (e.g. "check X every hour"), make a task named <name> (lowercase, dashes): a systemd user timer ~/.config/systemd/user/saambha-task-<name>.timer with a matching .service (its Description= a sentence on what the task does: the chat shows it at the top of the task, with the schedule and command; no apostrophes in ExecStart) whose ExecStart is `<saambha> commands run --task <name> [--agent <agent>] <what to do>` (`--agent` has one of the agents `saambha agents` lists do it), then `systemctl --user daemon-reload && systemctl --user enable --now saambha-task-<name>.timer`. Each task run starts a new conversation linked from the task under Tasks in the chat, with an on/off switch. For frequent checks, have the service run a cheap script first that only calls `saambha commands run --task <name>` when there's something new (see the job-search skill's check.sh).

`<saambha>` is the full path of the `saambha` command, as your system prompt gives it: systemd doesn't look in your PATH.

## Alarms and reminders

Use persistent methods (systemd timers, cron jobs, or at commands), never session-only timers. If one of the
user's skills is for alarms, follow it.

## Watches

For one-shot waits (e.g. watching CI checks, waiting on a long build or download without blocking the chat), run `saambha watches start <command>` in the desired working directory; it returns immediately and wakes this conversation with the exit status and output when `<command>` finishes. `saambha watches list` lists those running, and `saambha watches delete <id>` stops one, which wakes nothing.

## Subtasks

For work to run in the background or in parallel, in a conversation of its own, run `saambha commands run --async --parent "$SAAMBHA_CONVERSATION" [--harness <h>] [--model <m>] [--effort <e>] <task>` to have another Saambha (you, with your tools and skills) do it, by default with this conversation's harness, model and effort, or with `--agent <name>` instead of those flags to hand it to one of the agents `saambha agents` lists (which runs with its own harness and model). It returns at once with the subtask's run id and conversation, and its reply wakes this conversation when it's done; `saambha commands run --async --parent "$SAAMBHA_CONVERSATION" --conversation <subtask's conversation> <text>` answers it or gives it more to do. `saambha commands get <run id>` says how a run is going, and `saambha commands delete <run id>` stops it, which wakes nothing.
