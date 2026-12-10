# fixtures4 — a ledger written by pact 0.18.0

`pact-0.18/` was produced **once** by `generate.sh` driving a real
`pact 0.18.0` binary (built from pact's tag `0.18.0`) in a scratch repository
with four worktrees. The committed files are the fixture and are
authoritative. Regenerating is documented, never expected to be
byte-identical (timestamps, chain hashes, message ids change), and no test
regenerates.

```sh
PACT_BIN=/path/to/pact-0.18.0 tests/fixtures4/generate.sh <fresh-scratch-dir>
```

| File | From |
|---|---|
| `pact-0.18/events.jsonl`, `messages.jsonl`, `plan.json`, `read/a1.json` | Copied unedited from the scratch repo's `.pact/` |
| `pact-0.18/manifest.jsonl` | The plan the script linted |
| `pact-0.18/beads/interactions.jsonl` | **Hand-written**, in the shape bd writes with its audit trail on: two closes (`fx-alp` before its handoff, `fx-gam`), one non-close status change, one comment, one malformed line |
| `truth.json` | **Hand-written** from the script's steps and the raw rows, never from recount's output. `tests/pact_018.rs` asserts against it |
| `synthetic-0.10/events.jsonl` | **Synthetic**: three hand-written rows in the shape pact wrote before 0.11 — no `pact_version`, no `ttl_secs`, a refusal without `holder_remaining_secs`, an expiry with no TTL to end it |

What the run contains: a plan with a gate and a `plan add`; context rows
(`commit-policy`, and `fleet-state` running → paused → running); bead-noted
holds released normally; a refusal with the holder's remaining time; a lease
that expired (1 s TTL, noticed 32 s later by `lease ls`); one reclaimed by
`lease sweep --holder`; a handoff; one message read and one not; merges
verified, unverified and reverted; and one merge whose mutex note and
`merged` row name **different beads** (work for `fx-eps` done on branch
`wt/fx-del`).

Bead ids are `fx-` plus three characters because pact stamps `bead` only for
ids of the form `<prefix>-<three alphanumerics>` (`beads::bead_id_in`).

## No authentic 0.17 ledger

The spec allows an authentic 0.17.0 ledger here if its owner agrees that its
agent names and paths may be committed. The candidates on the development
machine carry real harness session ids and internal agent names, and that
agreement was not obtained, so none is committed. The older-ledger fallbacks
are exercised instead by `synthetic-0.10/` and by `tests/fixtures3/`, whose
merges are known only from merge-mutex notes.
