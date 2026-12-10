# Phase 2 fixture

`pact-phase2/` is a ledger and message store written by pact built from the
Phase 2 branch (`feat/phase-2-coordination-instrumentation`, after `f6e0713`),
by `generate.sh`. It holds every row Phase 2 added: `id`, `run`, `attempt`,
`waited`, `read`, `left`, `holder_bead`, `expired_at`.

`truth.json` is written by hand from those two files. `tests/pact_phase2.rs`
compares `recount friction --json` and `recount explain --event-id` with it.
Do not regenerate: every run has new timestamps and ids.
