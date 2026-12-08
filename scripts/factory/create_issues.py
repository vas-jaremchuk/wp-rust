#!/usr/bin/env python3
"""Create GitHub issues from a JSON file (same format as scripts/archon/issues.json).

  python3 scripts/factory/create_issues.py scripts/factory/issues-m2.json --label wp:milestone-2
Idempotent: an issue whose key marker already exists is skipped. Needs `gh` logged in.
"""
import argparse, json, subprocess

MARK = "<!-- wp-rust-key: "


def gh(*a):
    return subprocess.run(["gh", *a], check=True, text=True, capture_output=True).stdout


def body(i):
    parts = [f"## Problem\n{i['problem']}", f"## Why it is worth solving\n{i['why']}",
             f"## Why now\n{i['why_now']}", f"## Desired outcome\n{i['outcome']}",
             "## Invariants\n" + "\n".join(f"- {x}" for x in i["invariants"]),
             "## Acceptance\n" + "\n".join(f"- [ ] {x}" for x in i["acceptance"]),
             "Scope and rules: `reference/spec/README.md`, `AGENTS.md`.",
             f"{MARK}{i['key']} -->"]
    return "\n\n".join(parts)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("file")
    ap.add_argument("--label", required=True)
    a = ap.parse_args()
    subprocess.run(["gh", "label", "create", a.label, "--color", "1d76db"], capture_output=True)
    existing = json.loads(gh("issue", "list", "--state", "all", "--limit", "500",
                             "--json", "body"))
    keys = {b["body"].split(MARK, 1)[1].split(" -->", 1)[0]
            for b in existing if MARK in (b["body"] or "")}
    for i in json.load(open(a.file)):
        if i["key"] in keys:
            print("exists:", i["title"]); continue
        print("created:", gh("issue", "create", "--title", i["title"], "--body", body(i),
                             "--label", a.label).strip())


if __name__ == "__main__":
    main()
