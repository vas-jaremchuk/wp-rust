#!/usr/bin/env python3
"""wp-rust factory loop: GitHub issues -> Cursor Agent CLI -> checked, merged pull requests.

For each open `wp:milestone-1` issue, lowest number first:
  1. branch `factory/issue-<n>` from origin/main
  2. Cursor agent implements the issue (non-interactive, --force)
  3. cargo fmt / clippy / test locally; failures go back to the agent (MAX_FIX rounds)
  4. optional review pass by the agent against the issue's acceptance list
  5. commit, push, open a PR ("Closes #n")
  6. wait for GitHub CI; failures go back to the agent (MAX_CI rounds)
  7. merge (squash). PRs touching protected paths wait for your y/N.
Stops at the first issue it cannot finish and leaves the branch for you.

Usage (from the repo root; settings from .env and the environment):
  python3 scripts/factory/run.py              # work through the queue
  python3 scripts/factory/run.py --issue 1    # one issue only
  python3 scripts/factory/run.py --dry-run    # show the queue, change nothing
  python3 scripts/factory/run.py --no-review --no-merge

Settings (.env or environment):
  CURSOR_API_KEY       required by the Cursor CLI
  CURSOR_MODEL         model for the agent, as `cursor-agent models` lists it (default: CLI default)
  CURSOR_REVIEW_MODEL  model for the review pass (default: CURSOR_MODEL)
  CURSOR_AGENT_BIN     CLI binary (default: cursor-agent, else agent)
  CURSOR_AGENT_FLAGS   extra flags (default: "--force")
  AGENT_TIMEOUT_MIN    per agent call (default 45)
  MAX_FIX, MAX_CI      repair rounds for local checks / CI (default 3 / 2)
  WP_TEST_DATABASE_URL passed to cargo test when set
"""
import argparse, json, os, re, shlex, shutil, subprocess, sys, time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
LOGS = ROOT / ".factory" / "logs"
LABEL = "wp:milestone-1"
PROTECTED = (".github/", ".archon/", "rust-toolchain.toml", "fixtures/")
CHECKS = [
    ["cargo", "fmt", "--all", "--check"],
    ["cargo", "clippy", "--workspace", "--all-targets", "--locked", "--", "-D", "warnings"],
    ["cargo", "test", "--workspace", "--locked"],
]


def load_env():
    env_file = ROOT / ".env"
    if env_file.exists():
        for line in env_file.read_text().splitlines():
            line = line.strip()
            if line and not line.startswith("#") and "=" in line:
                k, v = line.split("=", 1)
                os.environ.setdefault(k.strip(), v.strip().strip('"').strip("'"))


def log(msg):
    print(f"[{time.strftime('%H:%M:%S')}] {msg}", flush=True)


def run(cmd, check=True, capture=True, timeout=None, env=None):
    r = subprocess.run(cmd, cwd=ROOT, text=True, capture_output=capture, timeout=timeout,
                       env=env)
    if check and r.returncode != 0:
        raise SystemExit(f"command failed: {' '.join(cmd)}\n{(r.stderr or '')[-2000:]}")
    return r


def gh_json(*args):
    return json.loads(run(["gh", *args]).stdout or "null")


# ---------- agent ----------

def agent_bin():
    b = os.environ.get("CURSOR_AGENT_BIN")
    if b:
        return b
    for cand in ("cursor-agent", "agent"):
        if shutil.which(cand):
            return cand
    raise SystemExit("Cursor Agent CLI not found (cursor-agent / agent). Set CURSOR_AGENT_BIN.")


def call_agent(prompt, tag, model=None):
    LOGS.mkdir(parents=True, exist_ok=True)
    cmd = [agent_bin(), "-p", *shlex.split(os.environ.get("CURSOR_AGENT_FLAGS", "--force")),
           "--output-format", "text"]
    model = model or os.environ.get("CURSOR_MODEL")
    if model:
        cmd += ["--model", model]
    cmd.append(prompt)
    logfile = LOGS / f"{tag}.log"
    timeout = int(os.environ.get("AGENT_TIMEOUT_MIN", "45")) * 60
    log(f"agent: {tag} (log {logfile.relative_to(ROOT)})")
    with open(logfile, "w") as out:
        try:
            r = subprocess.run(cmd, cwd=ROOT, text=True, stdout=out, stderr=subprocess.STDOUT,
                               timeout=timeout)
        except subprocess.TimeoutExpired:
            log(f"agent timed out after {timeout // 60} min")
            return False
    if r.returncode != 0:
        tail = logfile.read_text()[-1500:]
        log(f"agent exited {r.returncode}:\n{tail}")
        return False
    return True


BASE_RULES = """You are working in the wp-rust repository (WordPress rewritten in Rust).
Before changing code, read AGENTS.md and reference/spec/README.md and follow them.
Rules for this session:
- Work only on the task below. Do not start other issues.
- Do NOT run git commit, git push, git checkout or create branches; the factory does that.
- Do not edit .github/, .archon/, scripts/factory/, rust-toolchain.toml, or .env.
- Run `cargo fmt --all`, `cargo clippy --workspace --all-targets --locked -- -D warnings` and
  `cargo test --workspace --locked` before you finish, and fix what fails.
- If Cargo.lock must change, change it only through cargo commands.
- If the spec is unclear, make the smallest reasonable choice and record the question in
  reference/spec/QUESTIONS.md with the issue number.
- Finish by writing a short summary of what you changed and anything left open to
  .factory/summary.md (overwrite it)."""


def implement_prompt(issue):
    return f"""{BASE_RULES}

TASK: GitHub issue #{issue['number']}: {issue['title']}

{issue['body']}
"""


def fix_prompt(issue, what, output):
    return f"""{BASE_RULES}

You are continuing issue #{issue['number']}: {issue['title']}.
The {what} failed. Fix the cause (not the test or the check). Output, last part:

```
{output[-6000:]}
```

Issue text for reference:
{issue['body']}
"""


def review_prompt(issue, diff):
    return f"""{BASE_RULES}

Review the current changes for issue #{issue['number']}: {issue['title']} as a strict reviewer.
Check every item of the issue's Acceptance list and Invariants, AGENTS.md rules, missing
tests, and anything that does not match WordPress behaviour. Fix the problems you find
directly in the code. Do not add features beyond the issue. If everything is fine, change
nothing. Append a "Review" section to .factory/summary.md listing what you checked and fixed.

Issue text:
{issue['body']}

Diff against main (may be truncated):
```diff
{diff[:40000]}
```
"""


# ---------- checks / git ----------

def local_checks():
    env = dict(os.environ)
    for cmd in CHECKS:
        r = run(cmd, check=False, env=env, timeout=3600)
        if r.returncode != 0:
            return False, f"$ {' '.join(cmd)}\n{r.stdout}\n{r.stderr}"
    return True, ""


def changed_files():
    out = run(["git", "status", "--porcelain"]).stdout
    return [l[3:] for l in out.splitlines() if l.strip()]


def ensure_clean_main():
    if any(not f.startswith(".factory/") for f in changed_files()):
        raise SystemExit("Working tree has uncommitted changes. Commit or stash them first.")
    run(["git", "fetch", "origin", "--prune"])


def start_branch(n):
    branch = f"factory/issue-{n}"
    remote = run(["git", "ls-remote", "--heads", "origin", branch]).stdout.strip()
    if remote:
        log(f"resuming existing branch {branch}")
        run(["git", "checkout", "-B", branch, f"origin/{branch}"])
    else:
        run(["git", "checkout", "-B", branch, "origin/main"])
    return branch


def commit_push(branch, message):
    run(["git", "add", "-A"])
    if not run(["git", "diff", "--cached", "--name-only"]).stdout.strip():
        return False
    run(["git", "commit", "-m", message])
    run(["git", "push", "-u", "origin", branch])
    return True


def diff_vs_main():
    run(["git", "add", "-A", "-N"], check=False)
    return run(["git", "diff", "origin/main", "--", ".", ":!.factory"]).stdout


def summary_text():
    p = ROOT / ".factory" / "summary.md"
    return p.read_text().strip() if p.exists() else "(no summary written by the agent)"


# ---------- PR / CI ----------

def find_pr(branch):
    prs = gh_json("pr", "list", "--head", branch, "--state", "open", "--json", "number,url")
    return prs[0] if prs else None


def open_pr(issue, branch):
    pr = find_pr(branch)
    if pr:
        return pr
    body = f"Closes #{issue['number']}\n\n{summary_text()}\n\n_Built by scripts/factory/run.py (Cursor Agent CLI)._"
    run(["gh", "pr", "create", "--base", "main", "--head", branch,
         "--title", f"#{issue['number']}: {issue['title']}", "--body", body])
    return find_pr(branch)


def wait_ci(pr_number):
    """Return (passed, failure_log)."""
    time.sleep(20)  # let GitHub register the run
    for _ in range(180):  # up to ~90 min
        rollup = (gh_json("pr", "view", str(pr_number), "--json", "statusCheckRollup")
                  or {}).get("statusCheckRollup") or []
        checks = rollup
        states = set()
        for c in rollup:
            if c.get("__typename") == "StatusContext" or "state" in c and "status" not in c:
                states.add(c.get("state") or "PENDING")
            elif (c.get("status") or "").upper() != "COMPLETED":
                states.add("PENDING")
            else:
                states.add((c.get("conclusion") or "PENDING").upper())
        if checks and not states & {"PENDING", "QUEUED", "IN_PROGRESS", "WAITING", "REQUESTED"}:
            if states <= {"SUCCESS", "SKIPPED", "NEUTRAL"}:
                return True, ""
            break
        time.sleep(30)
    else:
        return False, "CI did not finish within 90 minutes"
    head = run(["git", "rev-parse", "HEAD"]).stdout.strip()
    runs = gh_json("run", "list", "--commit", head, "--json", "databaseId,conclusion") or []
    failed = [r for r in runs if r.get("conclusion") == "failure"]
    if not failed:
        return False, "CI failed (no failed run log found)"
    logtxt = run(["gh", "run", "view", str(failed[0]["databaseId"]), "--log-failed"],
                 check=False).stdout
    return False, logtxt[-8000:]


def touches_protected(pr_number):
    files = run(["git", "diff", "--name-only", "origin/main...HEAD"]).stdout.split()
    return [f for f in files if f.startswith(PROTECTED) or f in PROTECTED]


# ---------- main loop ----------

def work_issue(issue, args):
    n = issue["number"]
    log(f"=== issue #{n}: {issue['title']}")
    branch = f"factory/issue-{n}" if args.resume else start_branch(n)
    (ROOT / ".factory").mkdir(exist_ok=True)
    if not args.resume:
        (ROOT / ".factory" / "summary.md").unlink(missing_ok=True)

    if args.resume and args.cont:
        log("--continue: agent finishes the work already in the tree")
        prompt = implement_prompt(issue) + """
NOTE: A previous session on this issue was stopped before it finished. Its changes are
already in the working tree (see `git status` and `git diff`). Do not start over: review
what is there, complete the remaining acceptance items, and make all checks pass."""
        if not call_agent(prompt, f"issue-{n}-continue"):
            return False
    elif args.resume:
        log("--resume: keeping the work in the tree, skipping implement")
    elif not call_agent(implement_prompt(issue), f"issue-{n}-implement"):
        return False
    max_fix = int(os.environ.get("MAX_FIX", "3"))
    for attempt in range(max_fix + 1):
        ok, out = local_checks()
        if ok:
            break
        if attempt == max_fix:
            log("local checks still failing; stopping")
            return False
        log(f"local checks failed, fix round {attempt + 1}")
        if not call_agent(fix_prompt(issue, "local check", out), f"issue-{n}-fix{attempt + 1}"):
            return False

    if not args.no_review:
        call_agent(review_prompt(issue, diff_vs_main()), f"issue-{n}-review",
                   model=os.environ.get("CURSOR_REVIEW_MODEL"))
        ok, out = local_checks()
        if not ok:
            if not call_agent(fix_prompt(issue, "local check after review", out),
                              f"issue-{n}-review-fix") or not local_checks()[0]:
                log("checks fail after review; stopping")
                return False

    if not commit_push(branch, f"#{n}: {issue['title']}") and not find_pr(branch):
        log("agent made no changes; stopping")
        return False
    pr = open_pr(issue, branch)
    log(f"PR {pr['url']}")

    for attempt in range(int(os.environ.get("MAX_CI", "2")) + 1):
        passed, failure = wait_ci(pr["number"])
        if passed:
            break
        if attempt == int(os.environ.get("MAX_CI", "2")):
            log("CI still failing; stopping")
            return False
        log(f"CI failed, repair round {attempt + 1}")
        if not call_agent(fix_prompt(issue, "GitHub CI", failure), f"issue-{n}-ci{attempt + 1}"):
            return False
        if not local_checks()[0]:
            log("local checks fail after CI repair; stopping")
            return False
        commit_push(branch, f"#{n}: fix CI")

    if args.no_merge:
        log("CI green; --no-merge given, leaving the PR open")
        return True
    protected = touches_protected(pr["number"])
    if protected:
        print(f"\nPR {pr['url']} changes protected paths:\n  " + "\n  ".join(protected))
        if input("Merge it? [y/N] ").strip().lower() != "y":
            log("not merged; stopping so you can review")
            return False
    run(["gh", "pr", "merge", str(pr["number"]), "--squash", "--delete-branch"])
    log(f"merged #{pr['number']}")
    run(["git", "checkout", "main"], check=False)
    run(["git", "pull", "--ff-only"], check=False)
    return True


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--issue", type=int)
    ap.add_argument("--dry-run", action="store_true")
    ap.add_argument("--no-review", action="store_true")
    ap.add_argument("--no-merge", action="store_true")
    ap.add_argument("--label", default=LABEL, help=f"issue label to work on (default {LABEL})")
    ap.add_argument("--resume", action="store_true",
                    help="continue on the current branch with the work already in the tree")
    ap.add_argument("--continue", dest="cont", action="store_true",
                    help="with --resume: run the agent again to finish the work in the tree")
    args = ap.parse_args()
    load_env()
    if not os.environ.get("CURSOR_API_KEY"):
        raise SystemExit("CURSOR_API_KEY is not set (.env or environment).")
    issues = gh_json("issue", "list", "--label", args.label, "--state", "open", "--limit", "100",
                     "--json", "number,title,body")
    issues.sort(key=lambda i: i["number"])
    if args.issue:
        issues = [i for i in issues if i["number"] == args.issue]
    if args.dry_run:
        print(f"agent: {agent_bin()}  model: {os.environ.get('CURSOR_MODEL') or '(CLI default)'}")
        for i in issues:
            print(f"#{i['number']}: {i['title']}")
        return
    if not args.resume:
        ensure_clean_main()
    for issue in issues:
        if not work_issue(issue, args):
            raise SystemExit(f"stopped at issue #{issue['number']}; branch factory/issue-{issue['number']} kept")
    log("queue empty")


if __name__ == "__main__":
    main()
