# Background watches

One-shot shell commands started in the background from a conversation (`saambha watch <command>`),
reporting back to that conversation when they finish.

- **WATCH-1** `saambha watch <command>` (run from a conversation) starts `<command>` in the background
  in the caller's working directory and returns immediately. Outside a conversation it fails without
  starting anything.
- **WATCH-2** While a watched command runs, the conversation it was started from stays usable for new
  messages, shows a row for each running watch with a spinner and the command, and the dot and window
  header show Saambha at work with the running count including it.
- **WATCH-3** When a watched command finishes, its exit status and combined output (trimmed to the tail
  if large) are delivered to the conversation that started it, waking Saambha to reply there.
- **WATCH-4** The chat's main Stop button and `/stop` leave watched commands running. Hovering over a
  watch's spinner turns it into a Stop button; clicking it kills that watched command and its child
  processes without waking Saambha.
- **WATCH-5** `POST /watch` is accepted only from this machine (403 otherwise) and refuses an empty
  command or missing conversation (400/422).
