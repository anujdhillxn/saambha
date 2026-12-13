# Scheduled tasks

How scheduled tasks (`saambha task <name> ...`) run.

- **TASK-1** A scheduled task picks its harness, model, and effort the same way any other conversation does:
  from its own conversation's saved picks in `preferences.json` when it has them, or otherwise from the
  currently selected harness, that harness's model, and the current effort (falling back to settings when
  unset). The model always belongs to the chosen harness. Running a task records its conversation's picks in
  `preferences.json`, hands off the chat history if the chosen harness does not have a session for that
  conversation yet, and does not change the chat's active harness, model, or effort.
