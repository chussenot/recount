#!/usr/bin/env bash
# Generate the pact 0.18.0 fixture in tests/fixtures4/pact-0.18/.
#
# Run ONCE. The committed output is the fixture and is authoritative: every
# run produces new timestamps, chain hashes and message ids, so a second run is
# never byte-identical and no test regenerates. truth.json is written by hand
# against the committed output, not against this script's next run.
#
#   PACT_BIN=/path/to/pact-0.18.0 tests/fixtures4/generate.sh <scratch-dir>
#
# Bead ids follow pact's pattern, `<prefix>-<three alphanumerics>`
# (beads::bead_id_in): anything else is not stamped as `bead` on a row.
#
# <scratch-dir> must not exist; the script creates it and leaves it behind for
# inspection. Requires git and pact 0.18.0 exactly.
set -euo pipefail

: "${PACT_BIN:?set PACT_BIN to a pact 0.18.0 binary}"
want="pact 0.18.0"
got=$("$PACT_BIN" --version | head -1)
[ "$got" = "$want" ] || { echo "need $want, got: $got" >&2; exit 1; }
scratch=${1:?usage: generate.sh <scratch-dir>}
[ ! -e "$scratch" ] || { echo "$scratch exists; give a fresh path" >&2; exit 1; }
out="$(cd "$(dirname "$0")" && pwd)/pact-0.18"

# Nothing about the machine that ran this may leak into the fixture: pact
# stamps harness and session ids from these.
unset CLAUDECODE CLAUDE_CODE_SESSION_ID PACT_HARNESS PACT_MODEL \
  PACT_HARNESS_SESSION PACT_HARNESS_SUBAGENT PACT_AGENT BEADS_ACTOR \
  OTEL_EXPORTER_OTLP_ENDPOINT
export GIT_AUTHOR_NAME=fixture GIT_AUTHOR_EMAIL=fixture@example.invalid
export GIT_COMMITTER_NAME=fixture GIT_COMMITTER_EMAIL=fixture@example.invalid

pact() { "$PACT_BIN" "$@"; }
as() { local who=$1; shift; PACT_AGENT=$who "$PACT_BIN" "$@"; }
step() { echo "== $*" >&2; }

mkdir -p "$scratch"
main="$scratch/repo"
git init -q -b main "$main"
cd "$main"
mkdir -p src docs
echo "# fixture" > README.md
echo "notes" > docs/notes.md
git add -A && git commit -q -m "chore: initial"
as orchestrator init >/dev/null

cat > manifest.jsonl <<'EOF'
{"id":"fx-alp","wave":1,"files":["src/alpha.rs"],"depends_on":[]}
{"id":"fx-bet","wave":1,"files":["src/beta.rs"],"depends_on":[]}
{"id":"fx-del","wave":1,"files":["src/delta.rs"],"depends_on":[]}
{"id":"fx-eps","wave":1,"files":["src/epsilon.rs"],"depends_on":[]}
{"id":"fx-gat","wave":2,"gate":true,"files":["docs/review.md"],"depends_on":["fx-alp","fx-bet"]}
{"id":"fx-gam","wave":2,"files":["src/gamma.rs"],"depends_on":["fx-alp"]}
EOF
step "plan lint"
as orchestrator plan lint manifest.jsonl >/dev/null
step "context"
as orchestrator context set commit-policy per-bead >/dev/null
as orchestrator context set fleet-state running >/dev/null

for b in fx-alp fx-bet fx-del fx-gam; do
  git worktree add -q "$scratch/wt-$b" -b "wt/$b"
done

work() { # agent worktree bead file
  local who=$1 wt=$2 bead=$3 file=$4
  (cd "$scratch/wt-$wt" && mkdir -p "$(dirname "$file")" && echo "// $bead" > "$file" && git add "$file" \
    && git commit -q -m "feat: $bead" --trailer "Pact-Agent=$who")
}

step "alpha: acquire, renew, commit, release"
(cd "$scratch/wt-fx-alp" && as a1 lease acquire src/alpha.rs --note "fx-alp: implement alpha" >/dev/null)
(cd "$scratch/wt-fx-alp" && as a1 lease renew src/alpha.rs >/dev/null)
work a1 fx-alp fx-alp src/alpha.rs
(cd "$scratch/wt-fx-alp" && as a1 lease release src/alpha.rs >/dev/null)

step "beta: acquire; a peer is refused; commit, release"
(cd "$scratch/wt-fx-bet" && as b1 lease acquire src/beta.rs --note "fx-bet: implement beta" >/dev/null)
(cd "$scratch/wt-fx-gam" && as g1 lease acquire src/beta.rs --note "fx-gam: read beta first" >/dev/null 2>&1) \
  && { echo "expected a refusal" >&2; exit 1; } || true
work b1 fx-bet fx-bet src/beta.rs
(cd "$scratch/wt-fx-bet" && as b1 lease release src/beta.rs >/dev/null)

step "epsilon's work done from delta's worktree: the merged row and the note disagree"
(cd "$scratch/wt-fx-del" && as e1 lease acquire src/epsilon.rs --note "fx-eps: done from the delta worktree" >/dev/null)
work e1 fx-del fx-eps src/epsilon.rs
(cd "$scratch/wt-fx-del" && as e1 lease release src/epsilon.rs >/dev/null)

step "handoff and a read message"
(cd "$scratch/wt-fx-alp" && as a1 handoff fx-alp --confidence high --findings "alpha exports f(); gamma should call it" >/dev/null)
id=$(cd "$scratch/wt-fx-bet" && as b1 msg send --to a1 --json "beta renamed the shared header" | grep -o '"id": *"[^"]*"' | head -1 | sed 's/.*"\([^"]*\)"$/\1/')
[ -n "$id" ] || { echo "no message id" >&2; exit 1; }
(cd "$scratch/wt-fx-alp" && as a1 msg read "$id" >/dev/null)
(cd "$scratch/wt-fx-gam" && as g1 msg send --to b1 "unread on purpose: nobody reads this" >/dev/null)

step "merges: verified, verified with the disagreeing bead"
as merger merge wt/fx-alp --verify 'test -f src/alpha.rs' >/dev/null
as merger merge wt/fx-del --verify 'test -f src/epsilon.rs' >/dev/null

step "gamma after alpha merged; merged unverified"
(cd "$scratch/wt-fx-gam" && git merge -q main -m "merge main" && as g1 lease acquire src/gamma.rs --note "fx-gam: implement gamma" >/dev/null)
work g1 fx-gam fx-gam src/gamma.rs
(cd "$scratch/wt-fx-gam" && as g1 lease release src/gamma.rs >/dev/null)
as merger merge wt/fx-gam >/dev/null

step "plan add: the gate files a new bead"
as orchestrator plan add fx-add --from fx-gat --depends-on fx-gam >/dev/null

step "an expired lease, collected by a later lease ls"
as x1 lease acquire README.md --ttl 1s --note "fx-del: short hold" >/dev/null
# pact collects a lapsed lease only past ttl + GRACE_SECS (30 s, src/lease/types.rs).
sleep 33
as orchestrator lease ls >/dev/null

step "a reclaimed lease"
as s1 lease acquire docs/notes.md --note "fx-eps: stalled" >/dev/null
as orchestrator lease sweep --holder s1 --reason "stopped by the orchestrator" >/dev/null

step "pause and resume"
as orchestrator context set fleet-state paused >/dev/null
as orchestrator context set fleet-state running >/dev/null

step "beta merged last: verification fails and the merge is reverted"
as merger merge wt/fx-bet --verify '! test -f src/beta.rs' >/dev/null 2>&1 \
  && { echo "expected a reverted merge" >&2; exit 1; } || true

step "copy"
mkdir -p "$out/read"
cp .pact/events.jsonl .pact/messages.jsonl .pact/plan.json "$out/"
cp .pact/read/*.json "$out/read/" 2>/dev/null || true
cp manifest.jsonl "$out/"
echo "wrote $out" >&2
