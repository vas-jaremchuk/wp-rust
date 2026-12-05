#!/usr/bin/env bash
# Set up the Archon SDLC factory for wp-rust on this Mac. Idempotent: safe to run again.
# Run from the repository root after the starter is pushed to origin/main.
# Guide: docs/archon-factory.md
set -euo pipefail

REPO=github.com/vas-jaremchuk/wp-rust
OUT="$HOME/.archon/bindings/vas-jaremchuk/wp-rust"
BINDINGS=intake,build-queue,build-after-intake,build-after-answer,build-pick,build-pick-after-build,merge-queue,merge-after-build,merge-after-checks,merge-after-answer,build-after-merge-return,merge-pick

step() { printf '\n== %s\n' "$*"; }
need() { command -v "$1" >/dev/null || { echo "Missing: $1. $2" >&2; exit 1; }; }

need archon "Install Archon first (https://archon.diy/getting-started/installation/)."
need gh "brew install gh && gh auth login"
need pi "npm install -g @earendil-works/pi-coding-agent"
need cargo "Install rustup: https://rustup.rs"

[ "$(git remote get-url origin 2>/dev/null)" != "" ] || { echo "No origin remote." >&2; exit 1; }
git ls-remote --exit-code origin main >/dev/null 2>&1 || {
  echo "origin/main does not exist yet: commit and push the starter first." >&2; exit 1; }
# Archon runs git non-interactively: an SSH key with a passphrase makes every call hang.
if git remote get-url origin | grep -q '^git@'; then
  echo "origin uses SSH. Switching to HTTPS with gh credentials (Archon cannot answer prompts)."
  git remote set-url origin "https://$REPO.git"
  gh auth setup-git
fi

step "GitHub login the factory acts as"
LOGIN=$(gh api user --jq .login)
echo "$LOGIN"
grep -q "\"$LOGIN\"" .archon/sdlc/policy/maintainers.json || {
  echo "$LOGIN is not in .archon/sdlc/policy/maintainers.json" >&2; exit 1; }
gh auth status 2>&1 | grep -q workflow || echo "Note: run 'gh auth refresh -s workflow' if pushes touching .github fail."

step "Pi provider and Grok login"
if [ -z "${SKIP_PROVIDER_ADD:-}" ]; then
  # May ask questions: keep it interactive. Fails harmlessly when Pi is already added.
  archon provider add pi || echo "(provider add returned non-zero; fine if Pi is already added)"
fi
AUTH="${PI_CODING_AGENT_DIR:-$HOME/.pi/agent}/auth.json"
if ! grep -q '"xai"' "$AUTH" 2>/dev/null; then
  echo "No xAI login in $AUTH."
  echo "Run: pi   then type /login and choose 'xAI (Grok/X subscription)'. Re-run this script after."
  exit 1
fi
if [ -n "${XAI_API_KEY:-}" ] || grep -qs '^XAI_API_KEY=' "$HOME/.archon/.env"; then
  echo "Warning: XAI_API_KEY is set; Archon prefers it over the subscription login (pay-per-token)."
fi
pi update --models >/dev/null 2>&1 || true

step "Archon checks"
archon doctor || echo "(doctor reported problems above; fix any that are not about optional skills)"
archon validate workflows

step "Forge plugin and check"
archon plugin list | grep -q forge-github || archon plugin add coleam00/Archon/plugins/forge-github
archon forge check --json --data "{\"repo\":{\"host\":\"github.com\",\"path\":\"vas-jaremchuk/wp-rust\"},\"operations\":[\"pr.view\",\"pr.create\",\"pr.merge\"]}"

step "Register project"
archon project list 2>/dev/null | grep -q wp-rust || archon project add "$PWD"

step "Concurrency (one build at a time on a subscription)"
cat <<EOF
Add to ~/.archon/config.yaml if not present:

concurrency:
  providers:
    pi: 2
  resources:
    "sdlc:$REPO:build": 1
    "sdlc:$REPO:intake": 1
EOF

step "Binding files -> $OUT"
if [ -d "$OUT" ] && [ -n "$(ls -A "$OUT" 2>/dev/null)" ]; then
  echo "Already written (use --force by hand to regenerate)."
else
  # Older Archon needs --host and --run-as explicitly. Override with ARCHON_HOST / ARCHON_RUN_AS.
  HOST_ID="${ARCHON_HOST:-${ARCHON_TRIGGER_HOST:-$(hostname -s)}}"
  RUN_AS="${ARCHON_RUN_AS:-$(archon trigger whoami 2>/dev/null | sed -n 's/.*"runAsUserId": *"\([^"]*\)".*/\1/p')}"
  [ -n "$RUN_AS" ] || { echo "Could not read 'archon trigger whoami'; set ARCHON_RUN_AS and re-run." >&2; exit 1; }
  echo "host=$HOST_ID run-as=$RUN_AS"
  archon pack bindings sdlc --repo "$REPO" --host "$HOST_ID" --run-as "$RUN_AS" \
    --cwd "$PWD" --only "$BINDINGS" --out "$OUT"
fi

cat <<EOF

Setup done. Nothing is running yet. Next (each starts runs):
  1. Trial by hand:     archon workflow run archon-intake --input number=1 --detach
  2. Wake timer:        archon workflow wake schedule install
  3. Bindings:          register each file in $OUT the way 'archon pack bindings' printed above
                        (docs/archon-factory.md, step 6)
  4. Release issues:    python3 scripts/archon/issues.py release
EOF
