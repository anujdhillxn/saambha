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
  harness's default when it names no model), the network and path permissions it requests, its CPU,
  memory and time limits, tools and credentials. The section reads these settings from `AGENT.md` each
  time it opens and shows them read-only. When the sandbox is off, the entry marks the network and path
  restrictions as unenforced.
- **AGENT-8** When the chat shows an agent's task conversation, the footer's harness and model label shows
  that agent's own harness and model from its `AGENT.md` (using the harness's default when it names no
  model, as in AGENT-7), with a tooltip naming them, and offers no switcher: the dropdown arrow is hidden,
  the button is insensitive, and main Saambha's harness, model, and effort picker does not open. If the
  agent's `AGENT.md` is missing, the label shows the agent's name instead and offers no switcher. When the
  chat shows a regular conversation or *New conversation*, main Saambha's picker is offered as usual.
- **AGENT-9** An agent's `AGENT.md` can set `harness: codex` and `credentials: codex`. In either sandbox mode,
  the agent uses its own `CODEX_HOME` holding its prompt (leaving the repo's working tree untouched) and
  its `codex` login when granted, using the agent's model (or `SAAMBHA_CODEX_MODEL` if omitted), streaming
  live steps (AGENT-1) and handing back its changes on `agents/<name>/<task>` (AGENT-2, AGENT-3).
- **AGENT-10** Each agent task has its own inbox directory at `<agent_state>/inbox/<conversation>` (under the
  agent's state folder), created before the agent runs and named in the agent's system prompt. Two tasks of
  the same agent have separate inbox directories.

## Per-agent sandboxing

- **AGENT-11** Each named agent has a *Sandbox* switch in *Agents*. It defaults to on for new and
  existing agents. The user's choice persists across restarts for that agent in that repository only.
  Neither a repository's `AGENT.md` nor a task request can turn the sandbox off.
- **AGENT-12** With the sandbox on, Saambha enforces the agent's configured read, write and network
  restrictions across its tools and commands. If the sandbox cannot start, no agent command runs.
  The error names the agent, explains the failure and points to its switch. Retrying keeps the same
  protection unless the user changes it.
- **AGENT-13** Turning the switch off requires explicit confirmation naming the agent and repository.
  The warning explains that the agent can run commands with the user's permissions, access private
  files and credentials outside its worktree, and use the network. For Codex, it also explains that
  Codex's own sandbox and approval prompts are bypassed. *Cancel* keeps protection on. *Disable sandbox*
  saves the choice without starting or retrying a task. Re-enabling needs no confirmation.
- **AGENT-14** Each new task or follow-up uses the setting in effect when that run starts. Changing
  the switch leaves a running task's permissions unchanged. The task conversation shows the mode used
  for each run. Both modes keep separate worktrees, task histories, inboxes and branch hand-back.
