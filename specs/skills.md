# Skills directories

Saambha loads skills from its own built-in skills directory alongside any user-configured skill directories.

- **SKILL-1** Saambha loads skills from its built-in skills directory (`agent/skills/`) followed by every directory configured in `advanced.skills_dir`. In `preferences.json`, `advanced.skills_dir` accepts either a single path string or an array of path strings; in Settings -> Advanced, multiple paths are colon-separated (`:`), and each path must start with `/` or `~/`. Missing directories are ignored without error.
- **SKILL-2** Directories are merged in order: built-in first, then each configured directory from left to right. When two directories contain a skill with the same folder name, the later directory wins, so user skills override built-in skills of the same name.
- **SKILL-3** Every harness (`claude`, `agy`, `codex`, `builtin`) receives the merged set of skills on each run (reflecting added, updated, or removed skills on the next run). `ref` files are accepted from any active skills directory.
- **SKILL-4** Saambha ships six built-in skills in its built-in skills directory (`agent/skills/`): `saambha-agents`, `ui-components`, `artifacts`, `background-work`, `create-skill`, and `memory`, so they are available without user configuration.
- **SKILL-5** A skill's `SKILL.md` YAML frontmatter may declare an `actions:` mapping of `<action_name>: [<program>, <script>, ...]` (for example `mark: ["python3", "mark.py"]`). Saambha registers each declared action under the name `<skill_name>.<action_name>`, following the merged skill precedence of SKILL-2 (a later directory overrides an earlier skill of the same name). Relative script paths resolve inside that skill's directory, and any action whose script path escapes that directory or does not exist is not registered. Registered skill actions reflect the active skills directories (SKILL-3) and receive the COMP-9 action payload as JSON on stdin.
- **SKILL-6** The `saambha-agents` skill declares the data provider `prs` (SKILL-7), which prints the pull requests of
  `anujdhillxn/saambha` labelled `bug` or `cleanup` as a JSON list, the most recently updated first. Given
  `{"state": "open"}`, `"merged"`, or `"closed"` on stdin, it prints up to 50 in that state per label, each once, with `number`, `title`,
  `link`, `kind` (`Bug hunt` or `Code cleanup`), `opened` (a date), `changes` (`+<added> −<removed>`), and
  `checks` (`passed`, `failed`, `running`, or `none`). If GitHub can't be reached, it fails.
- **SKILL-7** A skill's `SKILL.md` YAML frontmatter may declare a `data:` mapping of its data providers, each
  `<name>: [<program>, <script>, ...]` or `<name>: {run: [<program>, <script>, ...], stream: <true|false>}`
  (for example `ticks: {run: ["python3", "ticks.py"], stream: true}`). One streams only with `stream: true`.
  Saambha registers each as `<skill_name>.<name>`, with the precedence, script paths and updates of SKILL-5, for
  artifacts' sources (ART-7) to name. Actions and data providers are apart: a component can't trigger a data
  provider, a source can't name an action, and one of each may have the same name.
- **SKILL-8** The system prompt (`agent/system-prompt.md`) is concise — at most 4,096 bytes after path variable substitution (`$workspace`, `$skills_dir`, `$app`, `$repo`) — so harness rule files such as `agy`'s `AGENTS.md` are never truncated. It covers Saambha's identity, bash-first desktop control, speech recognition mishearings, the 15-second delayed shutdown/stop rule, the reply JSON envelope (`say`, `reply`, `next`, `branch`) with `text` and `choices` components, and brief pointers to the built-in skills. Detailed UI components (`ui-components`), artifacts and data providers (`artifacts`), scheduled tasks/watches/subtasks (`background-work`), skill authoring (`create-skill`), Saambha code/restart workflow (`saambha-agents`), and user/machine preferences and learnings (`memory`) live in their respective built-in skills.
- **SKILL-9** The built-in `memory` skill (`agent/skills/memory/SKILL.md`) documents storing user preferences and machine-specific facts or learnings in `~/.local/share/saambha/memories.md` (alongside `~/.local/share/saambha/learnings.txt`), reading it when relevant, and updating it when the user states a standing preference or a machine quirk is discovered.
