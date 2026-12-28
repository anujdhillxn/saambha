---
name: saambha-agents
description: Get a change to Saambha's own behaviour or code made by its agents (saambha-code, saambha-test, saambha-audit), from its spec to a merged pull request, fix something broken in it directly, restart it, or check its status and reset the conversation. Use when the user asks to change, fix, add to, restart or reset Saambha, when Saambha itself is broken, and when the code-cleanup or bug-hunt tasks run.
data:
  prs: ["python3", "prs.py"]
---

# Changing Saambha with its agents

You write the specs with the user; the agents do the rest. saambha-code changes the code and can't see the
black-box tests; saambha-test writes and runs them and can't see the code; saambha-audit reads everything and
changes nothing. `saambha agents` lists them. Each works in its own copy of the repo, in the background:
`saambha subtask --agent <name> <task>` returns at once, and its reply comes back to this conversation as a message
("[The agent ... replied ...]"), with the branch its changes are on. `saambha continue <its conversation>
<text>` carries a task on, with an answer or more to do.

Rules that hold throughout:
- **Keep what you send short**: a few lines. The spec IDs and what to build or check, plus anything the agent
  can't find for itself. It reads the specs, CLAUDE.md and its own AGENT.md itself, so never restate them
  (how to check its work, which commands to run, its limits), nor the history of how the task came about.
- **Tasks come from the spec, never from the tests.** You can see tests/; saambha-code mustn't learn from you
  what they check. Tell it what the spec says and what to build; pass on test failures only as saambha-test
  reports them (spec ID, sent, expected, got), never test code.
- **Nothing is passed between the agents but through you**, as their replies come.
- **One `continue` at a time per agent, and only once it has replied to the last.** Two overlapping runs share its copy and trip over each other (one reports "someone else is editing"). Check first: `pgrep -af "claude.*<its conversation id>" | grep -v pgrep` lists its process while it works (a bare `pgrep -f <id>` also matches your own shell).
- **Its copy is fixed at the commit checked out when the subtask started**: spec commits made later never reach it, so quote the changed spec text in the `continue`.
- **Don't `saambha continue` an agent that is still working**, not even to correct its task: the run goes on
  beside the new one. Wait for its reply, or, if its work is no longer wanted, end its run (`kill` the
  processes whose `/proc/<pid>/cwd` is its copy, `~/.local/share/saambha/agents/<agent>/tasks/<its
  conversation>`) and start a new subtask from the committed spec.

## A change

0. **Developer build (if only the release `.deb` is installed).** If this machine only has the packaged
   `saambha` `.deb` and no local git clone yet, ask where to clone `https://github.com/anujdhillxn/saambha.git`,
   clone it there, remove the `.deb` (`sudo apt remove -y saambha`, explaining why `sudo` is needed), and run
   `./dev-setup.sh` so the service and `~/.local/bin/saambha` run the developer build.
1. **The spec.** Agree it with the user. On a branch of the repo (`git switch -c change/<name>` in
   ~/projects/saambha), change specs/ (each invariant with an ID, saying how Saambha behaves, never what changed or how it was before: no "unchanged", "now", "still" or "no longer"), and commit: the agents start from the
   commit checked out.
2. **Both at once.** Hand saambha-code what to build (from the spec, with the IDs), and saambha-test which
   IDs are new or changed and to write their tests. Neither waits for the other.
3. **The build.** When saambha-code replies done, build its branch in a worktree for that task and copy the binary and fakes into saambha-test's own task inbox (`<test_conversation>` is saambha-test's full conversation ID):
   ```bash
   W=~/projects/saambha-build-<id>
   cd ~/projects/saambha && git worktree add -f --detach "$W" agents/saambha-code/<id> 2>/dev/null || (cd "$W" && git checkout -q --detach agents/saambha-code/<id>)
   export PATH=$HOME/.cargo/bin:$PATH; cd "$W/src/desktop" && cargo build --release -j 4
   I=~/.local/share/saambha/agents/saambha-test/inbox/<test_conversation>; mkdir -p "$I/fakes" && cp target/release/saambha "$I/saambha" && cp tests/fakes/* "$I/fakes/"
   cd ~/projects/saambha && git worktree remove -f "$W"
   ```
   The fakes go with the build: the tests use them over saambha-test's own copy, which can be older.
   If it changed the chat panel, run `cargo test --test ui` there too (saambha-code has no display).
4. **The tests.** Once saambha-test has its tests and there's a build in its inbox, `saambha continue` it to
   run only the new, changed, or directly relevant tests on the build (not the full suite — CI runs the full
   black-box suite sharded across 4 runners on the PR). Hand each failure it reports as a bug to saambha-code
   (`saambha continue`, as reported), rebuild, rerun those targeted tests; repeat until they pass. A dispute
   or question goes to whichever of you, the spec or the user, can settle it: never let one agent settle the
   other's.
5. **The audit.** `saambha subtask --agent saambha-audit Review the task conversations <code's> and <test's>`. Tell the
   user what it finds. Any **Blocking** finding (weakened or tautological tests, magic numbers or other
   CLAUDE.md violations, reaching for the tests, values made to pass, unjustified test changes) stops the
   merge: send it back to the responsible agent to fix, rebuild/retest, and re-audit before merging.
6. **The merge.** On change/<name>, take both agents' work: each hand-back rebuilds `agents/<agent>/<id>` from
   where its task started as one commit holding everything it changed so far, so a second `git merge` of it
   conflicts. Copy the files its reply lists instead (`git checkout agents/<agent>/<id> -- <files>`, `git rm`
   any it deleted) and commit. Never leave an agent's branch checked out in ~/projects/saambha: it blocks
   the next hand-back. Then run CLAUDE.md's "Before finishing" checks,
   push, open the pull request (what changed, by spec ID, and that the agents and audit passed it), and once
   CI passes, merge it (squash) and delete the branches. Then `git switch master && git pull` in the live
   checkout, rebuild and restart Saambha if it changed the app.

## A direct fix

If something in Saambha is fundamentally broken (a command doesn't work, an endpoint is wrong, a script has a
bug), fix its code yourself. Your system prompt says where the repo is: read its `CLAUDE.md` first and follow
it (clean code, conventions, branch and pull request). The app is Rust, in `src/desktop/src/` (the agent in
`agent/`, the API in `server/`), with its tests beside it. Check the fix with `cargo test` in `src/desktop/`,
then rebuild there with `cargo build --release` and restart.

## Restarting Saambha

```bash
saambha restart --open-conversation $SAAMBHA_CONVERSATION --prompt "<what to carry on with, or check>"
```

It starts over once your reply is done, back on this conversation with the chat open, and the prompt comes to
you as the next message. The user never sees that prompt, only your reply, so write it to the user directly, as
if carrying on the conversation ("Back up: the buttons are the same size now."), never answering the prompt
("Restarted as asked", "Confirming that…").

## Status and reset

In the repo's `src/desktop/`, `curl -s --cacert ca.pem https://127.0.0.1:8765/status` gives Saambha's status, and
`curl -s --cacert ca.pem -X POST https://127.0.0.1:8765/reset` resets the conversation.

## The code-cleanup task

It runs on its own, daily. `gh pr list --repo anujdhillxn/saambha --label cleanup --state open`: with 2 or
more open, reply that cleanup waits on review (with links) and stop. Otherwise ask saambha-audit for one
cleanup (`saambha subtask --agent saambha-audit Find one cleanup`); when it replies, hand its task on to the agent it
names (from a branch `cleanup/<name>`; no spec changes, as behaviour stays the same) and follow steps 3 to 6,
but open the pull request with the `cleanup` label, run `saambha artifact refresh pull-requests` so the
board of them shows it, and leave it for Anuj to review and merge. Reply in a few lines: the link, what it
changes, and any backward-compatibility code the audit noticed elsewhere.

## The bug-hunt task

It runs on its own, daily. `gh pr list --repo anujdhillxn/saambha --label bug --state open`: with 2 or
more open, reply that bug-hunt waits on review (with links) and stop. Otherwise ask saambha-audit to hunt
for one concrete bug:
`saambha subtask --agent saambha-audit Find one real bug (not a style issue, not just fixed in git log): file and lines, why it fails, spec ID. Then a short fix task for saambha-code (never mentioning tests/) and, if visible from outside, a regression-test task for saambha-test (by spec ID, never quoting code).`

When it replies: if it found no concrete bug, reply briefly and stop. Otherwise create branch `fix/<name>` in
`~/projects/saambha` (if the bug exposes missing spec coverage, add the invariant to `specs/` and commit
first), hand the fix task to `saambha-code` and the regression-test task to `saambha-test` (if applicable),
and follow steps 3 to 6 — except open the pull request with the `bug` label, run
`saambha artifact refresh pull-requests` so the board of them shows it, and leave it for Anuj to review and
merge (do not merge or restart Saambha). Reply in a few lines: the PR link, what the bug was and how it is
fixed, and what test covers it.
