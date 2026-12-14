# Agents' tasks

What the chat shows of the subtasks main Saambha hands to its agents (`saambha subtask --agent <name> <task>`),
and what comes back from them.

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

## The Agents section

What the sidebar's *Agents* section (CHAT-10) shows and lets the user change.

- **AGENT-4** The section starts with *Defaults for new conversations*: the harness, model and effort that
  *New conversation* starts from (CHAT-11), each as a picker offering the same choices as the chat's own
  harness, model and effort pickers for that harness. The model picker offers the models of the harness
  picked here, and the effort picker that harness's efforts.
- **AGENT-5** Picking a harness, model or effort under *Defaults for new conversations* saves it to the
  defaults in `preferences.json` at once, so it holds across restarts. Picking a harness shows the default
  model kept for that harness, and saves that harness's model under it. Conversations already started keep
  what they run with, and so does the conversation shown in the chat; the next *New conversation* starts
  from the new defaults. A pick made in the chat (CHAT-11) leaves these defaults as they are.
- **AGENT-6** Below the defaults, under *Agents*, the section lists every agent main Saambha can hand tasks
  to (as `saambha agents` lists them: those in Saambha's repo and in `agent_repos`), each as its own entry
  showing its name, its description, and the repo it belongs to. With no agents, it reads *No agents*.
- **AGENT-7** Each agent's entry shows the settings its `AGENT.md` gives it: its harness and model (the
  harness's default when it names no model), whether it has the network, the CPUs, memory and time it is
  limited to, its tools, the credentials it is given, and the paths it writes and reads. These are shown,
  not changed: an agent's settings change in its `AGENT.md`. The section shows them as they are each time
  it opens.
- **AGENT-8** When the chat shows an agent's task conversation, the footer's harness and model label shows
  that agent's own harness and model from its `AGENT.md` (using the harness's default when it names no
  model, as in AGENT-7), with a tooltip naming them, and offers no switcher: the dropdown arrow is hidden,
  the button is insensitive, and main Saambha's harness, model, and effort picker does not open. If the
  agent's `AGENT.md` is missing, the label shows the agent's name instead and offers no switcher. When the
  chat shows a regular conversation or *New conversation*, main Saambha's picker is offered as usual.
- **AGENT-9** An agent's `AGENT.md` can set `harness: codex` and `credentials: codex`. The agent runs inside
  its sandbox with its own `CODEX_HOME` holding its prompt (leaving the repo's working tree untouched) and
  its `codex` login when granted, using the agent's model (or `SAAMBHA_CODEX_MODEL` if omitted), streaming
  live steps (AGENT-1) and handing back its changes on `agents/<name>/<task>` (AGENT-2, AGENT-3).
- **AGENT-10** Each agent task has its own inbox directory at `<agent_state>/inbox/<conversation>` (under the
  agent's state folder), created before the agent runs and named in the agent's system prompt. Two tasks of
  the same agent have separate inbox directories.
