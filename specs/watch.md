# Background watches

One-shot shell commands started in the background from a conversation (`saambha watches start <command>`),
reporting back to that conversation when they finish.

- **WATCH-1** `saambha watches start [--conversation <id>] [--cwd <dir>] <command>` starts `<command>` in the
  background (defaulting conversation to `SAAMBHA_CONVERSATION` and working directory to the caller's
  current directory) and returns immediately. Without a conversation (neither `--conversation` nor
  `SAAMBHA_CONVERSATION`) it fails without starting anything. `saambha watches list` lists active watches
  (`GET /watches`), and `saambha watches delete <id>` stops a watch (`DELETE /watches/{id}`).
- **WATCH-2** While a watched command runs, the conversation it was started from stays usable for new
  messages, shows a row for each running watch with a three-dot working indicator and the command, and the
  dot and window header show Saambha at work with the running count including it.
- **WATCH-3** When a watched command finishes, its exit status and combined output (trimmed to the tail
  if large) are delivered to the conversation that started it, waking Saambha to reply there.
- **WATCH-4** The chat's main Stop button and `POST /stop` leave watched commands running. Hovering over a
  watch's working indicator turns it into a Stop button; clicking it (or calling `DELETE /watches/{id}`)
  kills that watched command and its child processes without waking Saambha.
- **WATCH-5** `/watches` (`GET`, `POST`) and `DELETE /watches/{id}` are accepted only from this machine
  (403 otherwise). `POST /watches` refuses an empty command or missing conversation (400/422), and
  `DELETE /watches/{id}` returns 404 for an unknown watch ID.
- **WATCH-6** While a watched command runs, the conversation it was started from shows the running
  three-dot working indicator on its entry in the sidebar (in the conversations list, and in the Tasks list
  for a task's conversation), as a conversation with a run going on does. While the conversation has no run
  going on, that indicator stays a working indicator under the pointer and clicking it does nothing: watches
  are stopped from their own rows (WATCH-4).
