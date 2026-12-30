# Scheduled tasks

How scheduled tasks (`saambha commands run --task <name> [--agent <agent>] ...`) run and appear in the chat.

- **TASK-1** Every run of a scheduled task starts a new conversation with its own fresh session ID. Two runs
  of the same task never share a conversation.
- **TASK-2** A scheduled task run picks its harness, model, and effort from the `(harness, model)` pair
  marked *Default for scheduled tasks* (MODEL-1) and its *Default effort* (MODEL-2), falling back to the
  *Default for new chats* pair and its effort (or settings when unset). The model always belongs to the
  chosen harness. Running a task records the run conversation's picks in `preferences.json` and does not
  change the chat's active harness, model, or effort.
- **TASK-3** Opening a task from the sidebar's **Tasks** section shows the task's details card (description,
  schedule, command, and a *Run now* button) followed by the task's runs newest first, initially showing as
  many runs as fit in the visible view height (at least 1). When more runs remain than are shown, a
  *Show more…* button (with accessible name and keyboard activation) sits at the bottom of the runs list;
  each click loads as many additional runs as are currently shown (doubling the shown count, capped at the
  total), and the button is hidden once all runs are shown. Each run appears as a clickable link showing
  its timestamp, state (running or finished), and a short preview of its reply. Clicking a run opens that
  run's full conversation, where the user can read the full exchange and send follow-up messages.
- **TASK-4** Task run conversations and subtask conversations (plain or agent) started by a task run are kept
  out of the sidebar's main **Conversations** list and are reached through their task's view. A task's row in
  the **Tasks** section shows its name, state (running, paused, when its latest run finished, or *Not run yet*),
  an unread dot when a run has finished since the task was last opened, and its timer on/off switch. A
  task's running state includes any subtask conversation started by its runs. The **Tasks** sidebar list
  initially shows as many tasks as fit in the visible list height (at least 1). When more tasks remain than
  are shown, a *Show more…* button (with accessible name and keyboard activation) sits at the bottom of the
  scrollable list; each click loads as many additional tasks as are currently shown (doubling the shown
  count, capped at the total), and the button is hidden once all tasks are shown.
- **TASK-5** Subtask conversations (plain or agent) started by a scheduled task run appear nested (indented)
  under their parent run in the task's view inside a collapsible accordion, collapsed by default. Each run
  with subtasks shows a toggle button with the number of nested subtasks (and a running indicator while any
  nested subtask is running). Clicking the run opens the run's conversation; clicking the toggle expands or
  collapses its nested subtask entries newest first, initially showing up to 10. When more subtasks remain
  than are shown, a *Show more…* button (with accessible name and keyboard activation) sits below them; each
  click loads as many additional subtasks as are currently shown (doubling the shown count, capped at the
  total), and the button is hidden once all subtasks are shown. Each nested subtask entry is clickable and
  shows its title, its state (running or finished), and—for an agent subtask—its agent's name. Clicking it
  opens that subtask conversation with a back link to the task, keeps the task selected in the **Tasks**
  section.
- **TASK-6** A scheduled task run can specify `agent` (`POST /commands` with `task` and `agent`; CLI:
  `saambha commands run --task <name> --agent <agent> <command>`). Each run starts a fresh conversation for
  that named agent in its own repo worktree with its `AGENT.md` settings, sandbox mode (AGENT-11 through
  AGENT-14), task inbox (AGENT-10), live tool steps (AGENT-1), and branch hand-back (AGENT-2, AGENT-3),
  recorded as a run of that task (TASK-1, TASK-3, TASK-4) and returning the agent result shape (`input`,
  `text`, `conversation`, `branch`, `files`). Opening that run in the chat shows the agent's read-only
  footer (AGENT-8), and typing a follow-up runs that agent (AGENT-15).
