# Skills directories

Saambha loads skills from its own built-in skills directory alongside any user-configured skill directories.

- **SKILL-1** Saambha loads skills from its built-in skills directory (`agent/skills/`) followed by every directory configured in `advanced.skills_dir`. In `preferences.json`, `advanced.skills_dir` accepts either a single path string or an array of path strings; in Settings -> Advanced, multiple paths are colon-separated (`:`), and each path must start with `/` or `~/`. Missing directories are ignored without error.
- **SKILL-2** Directories are merged in order: built-in first, then each configured directory from left to right. When two directories contain a skill with the same folder name, the later directory wins, so user skills override built-in skills of the same name.
- **SKILL-3** Every harness (`claude`, `agy`, `codex`, `builtin`) receives the merged set of skills on each run (reflecting added, updated, or removed skills on the next run). `on_done` hook scripts and `ref` files are accepted from any active skills directory.
- **SKILL-4** Saambha ships the `saambha-agents` skill in its built-in skills directory (`agent/skills/saambha-agents/SKILL.md`), so it is available without user configuration.
