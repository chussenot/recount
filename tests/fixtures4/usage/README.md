# usage — hand-written, in the shape Claude Code writes

**Synthetic.** Every id, value and text here is invented; the shape follows
what `docs/format-notes.md` §12 measured on real transcripts. No reader in
recount consumes these files yet (Phase 0 writes no usage reader): they pin the
shape the Phase 1 reader must handle.

- `session.jsonl`: one model request (`msg_fixture_a`) split over three lines
  (thinking, text, tool use) that repeat the same `usage`; a request whose
  `usage` has no `iterations`; a `<synthetic>` rate-limit line with zero usage;
  a `turn_duration` line.
- `agent-afixture000000001.jsonl`: a subagent file. Its request id appears in
  no parent line, and the parent's usage does not include it.
