#!/usr/bin/env bash
# Generate the pact Phase 2 fixture in tests/fixtures5/pact-phase2/.
#
# Run ONCE, with a pact built from the Phase 2 branch (rows carry `id`). The
# committed output is the fixture; truth.json is written by hand against it.
#
#   PACT_BIN=/path/to/pact tests/fixtures5/generate.sh <scratch-dir>
#
# Takes about 40 seconds: two leases are left to expire (2s ttl + 30s grace);
# one is swept, the other taken over.
set -euo pipefail

: "${PACT_BIN:?set PACT_BIN to a pact built with the Phase 2 rows}"
scratch=${1:?usage: generate.sh <scratch-dir>}
[ ! -e "$scratch" ] || { echo "$scratch exists; give a fresh path" >&2; exit 1; }
out="$(cd "$(dirname "$0")" && pwd)/pact-phase2"

unset CLAUDECODE CLAUDE_CODE_SESSION_ID PACT_HARNESS PACT_MODEL \
  PACT_HARNESS_SESSION PACT_HARNESS_SUBAGENT PACT_AGENT BEADS_ACTOR \
  PACT_RUN PACT_ATTEMPT OTEL_EXPORTER_OTLP_ENDPOINT
export GIT_AUTHOR_NAME=fixture GIT_AUTHOR_EMAIL=fixture@example.invalid
export GIT_COMMITTER_NAME=fixture GIT_COMMITTER_EMAIL=fixture@example.invalid
export PACT_RUN=fx-run-1

as() { local who=$1 n=$2; shift 2; PACT_AGENT=$who PACT_ATTEMPT=$n "$PACT_BIN" "$@"; }
step() { echo "== $*" >&2; }

mkdir -p "$scratch"
git init -q -b main "$scratch/repo"
cd "$scratch/repo"
mkdir -p src
echo a > src/a.rs; echo x > src/x.rs; echo y > src/y.rs
git add -A && git commit -q -m "chore: initial"
as orchestrator 1 init >/dev/null
# A plan, so `pact handoff` knows fx-bbb depends on fx-aaa. Its snapshot is not
# copied into the fixture: the ledger and the messages are the fixture.
printf '%s\n' \
  '{"id":"fx-aaa","wave":0,"files":["src/a.rs"],"depends_on":[]}' \
  '{"id":"fx-bbb","wave":1,"files":["src/a.rs"],"depends_on":["fx-aaa"]}' \
  > plan.jsonl
as orchestrator 1 plan lint plan.jsonl >/dev/null

step "h1 holds a.rs; w1 waits for it inside one --wait"
as h1 1 lease acquire src/a.rs --note "fx-aaa: hold a" >/dev/null
as w1 1 lease acquire src/a.rs --wait 60s --note "fx-bbb: needs a" >/dev/null 2>&1 &
waiter=$!
sleep 6
as h1 1 lease release src/a.rs >/dev/null
wait "$waiter"

step "h1 hands fx-aaa on with structured fields; w1 reads the bead's thread"
as h1 1 handoff fx-aaa --confidence high --findings "a.rs changed shape" \
  --state "a.rs reshaped, committed" --evidence "cargo test: 12 passed" \
  --accept "cargo test a_shape" >/dev/null
as w1 1 msg thread bead:fx-bbb >/dev/null

step "o1 mails w1; w1 reads it twice (one read row)"
as o1 1 msg send --to w1 --subject "heads up" "a.rs changed shape" >/dev/null
id=$(as o1 1 msg sent --json | sed -n 's/.*"id": *"\([^"]*\)".*/\1/p' | head -1)
as w1 1 msg read "$id" >/dev/null
as w1 1 msg read "$id" >/dev/null

step "w1 leaves; o1 mails it afterwards"
as w1 1 lease release --all >/dev/null
sleep 1
as o1 1 msg send --to w1 --subject "one more thing" "too late" >/dev/null

step "x1 (attempt 2) lets x.rs expire; a sweep collects it. y1 lets y.rs expire; y2 takes it over"
as x1 2 lease acquire src/x.rs --ttl 2s --note "fx-ccc: second try" >/dev/null 2>&1
as y1 1 lease acquire src/y.rs --ttl 2s --note "fx-ddd: gone quiet" >/dev/null 2>&1
sleep 34
as y2 1 lease acquire src/y.rs --note "fx-ddd: picking it up" >/dev/null 2>&1
as orchestrator 1 lease ls >/dev/null

mkdir -p "$out"
cp -f .pact/events.jsonl .pact/messages.jsonl "$out/"
echo "fixture written to $out" >&2
