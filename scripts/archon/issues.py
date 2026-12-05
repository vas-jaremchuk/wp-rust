#!/usr/bin/env python3
"""Create the milestone-1 issues and release them to the Archon factory one at a time.

  python3 scripts/archon/issues.py create     # open all issues, labelled wp:queued (idempotent)
  python3 scripts/archon/issues.py release    # release the next queued issue if none is in progress
  python3 scripts/archon/issues.py loop       # release every 5 minutes; Ctrl-C to stop
  python3 scripts/archon/issues.py status

Releasing adds `archon-triage` (starts intake when the intake-labels binding or a trigger
watches labels; otherwise run intake by hand) and removes `wp:queued`. Issues build on each
other, so only one is in progress at a time. Needs `gh` logged in as a maintainer.
"""
import json, pathlib, subprocess, sys, time

REPO = "vas-jaremchuk/wp-rust"
HERE = pathlib.Path(__file__).parent
QUEUED, MILESTONE = "wp:queued", "wp:milestone-1"


def gh(*args, capture=True):
    return subprocess.run(["gh", *args], check=True, text=True,
                          capture_output=capture).stdout


def body(i):
    lines = [f"## Problem\n{i['problem']}", f"## Why it is worth solving\n{i['why']}",
             f"## Why now\n{i['why_now']}", f"## Desired outcome\n{i['outcome']}",
             "## Invariants"] + [f"- {x}" for x in i["invariants"]] + ["", "## Acceptance"]
    lines += [f"- [ ] {x}" for x in i["acceptance"]]
    lines += ["", "Scope and rules: `reference/spec/README.md`, `AGENTS.md`.",
              f"<!-- wp-rust-key: {i['key']} -->"]
    return "\n\n".join(lines[:5]) + "\n" + "\n".join(lines[5:])


def open_issues():
    out = gh("issue", "list", "-R", REPO, "--state", "all", "--limit", "200",
             "--label", MILESTONE, "--json", "number,title,state,labels,body")
    return json.loads(out)


def key_of(issue):
    marker = "<!-- wp-rust-key: "
    b = issue.get("body") or ""
    return b.split(marker, 1)[1].split(" -->", 1)[0] if marker in b else None


def create():
    for label, color in ((QUEUED, "cccccc"), (MILESTONE, "0e8a16")):
        subprocess.run(["gh", "label", "create", label, "-R", REPO, "--color", color],
                       capture_output=True)
    existing = {key_of(i) for i in open_issues()}
    for i in json.loads((HERE / "issues.json").read_text()):
        if i["key"] in existing:
            print("exists:", i["title"]); continue
        url = gh("issue", "create", "-R", REPO, "--title", i["title"], "--body", body(i),
                 "--label", QUEUED, "--label", MILESTONE).strip()
        print("created:", url)


def labels(issue):
    return {l["name"] for l in issue["labels"]}


def release():
    issues = sorted(open_issues(), key=lambda i: i["number"])
    active = [i for i in issues if i["state"] == "OPEN" and QUEUED not in labels(i)]
    if active:
        print("in progress:", ", ".join(f"#{i['number']}" for i in active)); return
    queued = [i for i in issues if i["state"] == "OPEN" and QUEUED in labels(i)]
    if not queued:
        print("nothing left to release"); return
    n = str(queued[0]["number"])
    # Add before remove: `gh issue edit` removes first and fails if a label is missing.
    subprocess.run(["gh", "label", "create", "archon-triage", "-R", REPO, "--color", "5319e7"],
                   capture_output=True)
    gh("issue", "edit", n, "-R", REPO, "--add-label", "archon-triage")
    gh("issue", "edit", n, "-R", REPO, "--remove-label", QUEUED)
    print(f"released #{n}: {queued[0]['title']}")
    print(f"  if no label binding runs: archon workflow run archon-intake --input number={n} --detach")


def status():
    for i in sorted(open_issues(), key=lambda i: i["number"]):
        tag = "queued" if QUEUED in labels(i) else ("done" if i["state"] == "CLOSED" else "ACTIVE")
        print(f"#{i['number']:<4} {tag:<7} {i['title']}")


if __name__ == "__main__":
    cmd = sys.argv[1] if len(sys.argv) > 1 else "status"
    if cmd == "loop":
        while True:
            release(); time.sleep(300)
    {"create": create, "release": release, "status": status}[cmd]()
