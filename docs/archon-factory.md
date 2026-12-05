# Running the wp-rust factory on Archon + Grok

Archon's bundled `sdlc` pack turns GitHub issues into merged pull requests: intake triages an
issue, the build queue plans, implements and reviews it into a pull request, and the merge
queue merges it when CI (`ci`) is green and the review is Ready. You answer only what it asks.

## Where Grok comes in

Archon has no Grok Build provider. It runs agents through **Pi**, and Pi can log in with your
**Grok subscription** (`pi /login` → "xAI (Grok/X subscription)"; the same xAI account login
Grok Build uses, scope `grok-cli:access`). `.archon/config.yaml` points every tier at
`xai/grok-4.7` through Pi. No API key, no per-token bill.

- If an `XAI_API_KEY` is set anywhere Archon reads (shell, `~/.archon/.env`), Archon uses it
  instead of the login and you pay per token. Keep it unset.
- Subscription rate limits apply. Archon pauses a run that hits a usage limit and resumes
  when it resets (`workflows.autoResumeOnQuotaReset`), so keep concurrency low.
- If `xai/grok-4.7` is not in Pi's catalog: `pi update --models`, then check the model
  list Pi shows for xAI in `/model` and change the three tiers.

## One-time setup (macOS)

1. **Tools**: Archon, `gh` (`gh auth login`, then `gh auth refresh -s workflow`), rustup,
   Pi CLI (`npm install -g @earendil-works/pi-coding-agent`), Docker/OrbStack (fixtures issue).
2. **Grok login for Pi**: run `pi`, type `/login`, choose xAI, finish the device-code login
   in the browser. Check: `~/.pi/agent/auth.json` has an `xai` entry.
3. **Push the starter** so the factory reads its config from `origin/main`:
   ```bash
   mkdir -p .github/workflows && mv scripts/archon/ci.yml .github/workflows/ci.yml
   git add -A && git commit -m "Starter: Rust workspace, spec, Archon factory config"
   git push -u origin main
   ```
4. **Run the setup script** from the repo root: `scripts/archon/setup-factory.sh`. It switches
   `origin` to HTTPS (Archon cannot answer SSH passphrase prompts), checks the maintainer
   list, adds the Pi provider, runs `archon doctor` / `validate workflows` / `forge check`,
   registers the project and writes the binding files to `~/.archon/bindings/vas-jaremchuk/wp-rust`.
   It starts nothing.
5. **Concurrency**, in `~/.archon/config.yaml`:
   ```yaml
   concurrency:
     providers:
       pi: 2
     resources:
       "sdlc:github.com/vas-jaremchuk/wp-rust:build": 1
       "sdlc:github.com/vas-jaremchuk/wp-rust:intake": 1
   ```
6. **Bindings** (let it run on its own). `archon pack bindings` printed how to register each
   file. In short: run-ended and answer bindings with `archon trigger add <file>`; schedule
   bindings (`build-pick`, `merge-pick`) with `archon trigger fire --config <file>` once, then
   `archon trigger schedule install --config <file>`; and the wake timer once per machine:
   `archon workflow wake schedule install`. Without a webhook, `merge-after-checks` needs
   `archon workflow wake --watch` or an observing source (Archon docs, "Without a webhook").
   Check: `archon trigger check`.

## Issues

`scripts/archon/issues.json` holds milestone 1 (11 issues, in dependency order), each written
as Archon's contract: problem, why, why now, desired outcome, invariants, acceptance.

```bash
python3 scripts/archon/issues.py create    # opens them, labelled wp:queued; starts nothing
python3 scripts/archon/issues.py release   # releases the next one (adds archon-triage)
python3 scripts/archon/issues.py loop      # releases the next whenever none is in progress
python3 scripts/archon/issues.py status
```

Without a label-event binding, start intake for a released issue by hand:
`archon workflow run archon-intake --input number=<n> --detach`.

The first issue (golden fixtures) changes `fixtures/**`, a protected path, so the merge queue
asks you before merging it: read the recorded data, then answer `merge`.

## Day to day

```bash
archon workflow attention                       # what waits for you
archon workflow answer --ref ask:<id> --choose <option> --text "why"
archon workflow status --all
archon state get work/<issue>
```

## Stop

Remove schedules (`archon trigger schedule remove --config <file>`), then cancel runs in
flight (`archon workflow status --all`, `archon workflow cancel <run-id>`). Stop the release
loop with Ctrl-C.
