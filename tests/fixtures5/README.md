# Phase 2 fixture

`pact-phase2/` is a ledger and message store written by pact built from the
Phase 2 branch (`feat/phase-2-coordination-instrumentation` at `3e019bd`), by
`generate.sh`. It holds every row and field Phase 2 added: `id`, `cause`,
`run`, `attempt`, `waited`, `read` (by message and by thread), `left`,
`holder_bead`, `expired_at` (on a sweep and on a takeover), and a handoff
with structured fields. The plan snapshot `generate.sh` writes so `pact
handoff` can find dependents is not part of the fixture.

`truth.json` is written by hand from those two files. `tests/pact_phase2.rs`
compares `recount friction --json` and `recount explain --event-id` with it.
Do not regenerate: every run has new timestamps and ids.
