"""Prints the pull requests its agents opened on their own, in the state asked for on its input."""

import json
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor

REPO = "anujdhillxn/saambha"
KINDS = {"bug": "Bug hunt", "cleanup": "Code cleanup"}  # by label
STATES = {"open": "", "merged": "", "closed": "is:unmerged "}  # to gh, the merged are closed too
MOST = 50  # of each label
FIELDS = "number,title,url,createdAt,updatedAt,additions,deletions,statusCheckRollup"
FAILED = {"FAILURE", "ERROR", "CANCELLED", "TIMED_OUT", "ACTION_REQUIRED", "STARTUP_FAILURE"}
RUNNING = {"PENDING", "EXPECTED"}


def listed(label, state):
    command = ["gh", "pr", "list", "--repo", REPO, "--label", label, "--state", state, "--limit", str(MOST),
               "--search", f"{STATES[state]}sort:updated-desc", "--json", FIELDS]
    listing = subprocess.run(command, stdout=subprocess.PIPE, check=False)
    if listing.returncode:
        sys.exit(f"gh couldn't list the pull requests labelled {label}")
    return json.loads(listing.stdout)


def checks(rollup):
    # A check run has a conclusion once it's completed; a commit status has only a state.
    results = {check.get("conclusion") or check.get("state") or "PENDING" for check in rollup or []}
    if not results:
        return "none"
    if results & FAILED:
        return "failed"
    return "running" if results & RUNNING else "passed"


def main():
    state = json.load(sys.stdin).get("state")
    if state not in STATES:
        sys.exit(f"The state {state!r} isn't one of {', '.join(STATES)}")
    with ThreadPoolExecutor() as pool:
        by_label = list(pool.map(lambda label: listed(label, state), KINDS))
    found = {}
    for kind, prs in zip(KINDS.values(), by_label):
        for pr in prs:
            found.setdefault(pr["number"], (pr, kind))
    latest = sorted(found.values(), key=lambda pr: pr[0]["updatedAt"], reverse=True)
    print(json.dumps([{
        "number": pr["number"], "title": pr["title"], "link": pr["url"], "kind": kind, "opened": pr["createdAt"][:10],
        "changes": f"+{pr['additions']} −{pr['deletions']}", "checks": checks(pr["statusCheckRollup"]),
    } for pr, kind in latest]))


main()
