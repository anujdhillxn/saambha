# Subtasks

Background child conversations started from a conversation (`saambha subtask ...`), run either by Saambha
itself or by a named agent, reporting their replies back to the parent conversation.

- **SUBTASK-1** `saambha subtask [--agent <name>] [--harness <h>] [--model <m>] [--effort <e>] <task>` (run
  from a conversation) starts a background subtask in its own fresh child conversation and returns
  immediately with that conversation's ID. Outside a conversation (when `SAAMBHA_CONVERSATION` is unset) it
  fails without starting anything. When the subtask finishes, its reply is delivered back to the parent
  conversation, waking it.
- **SUBTASK-2** Without `--agent`, a subtask runs as main Saambha (with its normal prompt, tools, skills, and
  desktop access, without an agent sandbox or repo worktree). Its harness, model, and effort default to the
  parent conversation's picks (falling back to the defaults in `preferences.json` and settings), and any
  `--harness`, `--model`, or `--effort` flag overrides that pick for the subtask's conversation. When
  `--harness` is given without `--model`, the model defaults to that harness's default model rather than a
  model from another harness. The subtask's picks are saved to its own entry in `preferences.json` and do not
  affect the parent conversation's or the chat's active picks.
- **SUBTASK-3** With `--agent <name>`, a subtask delegates to that named agent (as listed by `saambha agents`),
  running in its own worktree with its `AGENT.md` settings and the sandbox mode chosen for that agent
  (AGENT-11 through AGENT-14). Both modes provide live tool steps (AGENT-1), a task inbox
  (AGENT-10), and branch hand-back (AGENT-2, AGENT-3). Combining `--agent` with `--harness`, `--model`, or
  `--effort` is rejected (400 / non-zero exit).
- **SUBTASK-4** `saambha continue <conversation> <text>` sends a follow-up message to any subtask conversation
  (plain or agent) in the background, and delivers its reply back to the parent conversation when it finishes.
- **SUBTASK-5** A subtask conversation is titled from its task (CHAT-12), shows live tool steps while running
  and keeps them with its reply (CHAT-5, AGENT-1), and counts toward Saambha's running status. When a plain
  subtask conversation is open in the chat, the footer shows its harness, model, and effort with the regular
  switcher (CHAT-11), and the user can send follow-up messages directly in it. When an agent subtask
  conversation is open in the chat, the footer shows the agent's harness and model with no switcher (AGENT-8).
- **SUBTASK-6** `POST /subtasks` and `POST /subtasks/continue` are accepted only from this machine (403 for a
  paired remote device; unpaired remote devices get 401 as on any authenticated route). `POST /subtasks`
  requires non-empty `text` and `parent` (400/422 otherwise), accepts optional `agent`, `harness`, `model`,
  and `effort`, rejects combining `agent` with `harness`, `model`, or `effort` (400), rejects an unknown
  `agent` or invalid `harness`, `model`, or `effort` (400), and returns `{"conversation": "<id>"}`.
  `POST /subtasks/continue` requires a known subtask `conversation` and non-empty `text` (400/422 otherwise).
