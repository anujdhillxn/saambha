# Agents' tasks

What the chat shows of the tasks main Saambha hands to its agents (`saambha agent <name> <task>`), and
what comes back from them.

- **AGENT-1** While an agent works on a task, its task's conversation shows each step it takes (each tool it
  runs, as for a main conversation: what it runs, and whether it's done), and once it replies, the steps
  stay with its reply in the conversation, as they do with a main conversation's replies.
- **AGENT-2** What an agent hands back (the branch `agents/<name>/<task>`, and the files its reply names)
  holds only its changes to the repo's files: never what the repo's ignore rules leave out, like build
  output and caches, even when the agent can't see the files those rules are in.
- **AGENT-3** Every reply an agent gives hands back its task's changes so far, on its branch: even when
  another of the same agent's tasks replies at the same moment, when an earlier hand-back stopped partway
  and left files behind, and whatever the repo's commit hooks would run or fail on (its checks run when the
  change is merged, not on the agent's branch).
