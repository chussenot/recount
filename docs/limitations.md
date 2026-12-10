# Limitations

Where recount is weak, why, and what you can do about it. Read this before you
trust a score — the README's argument for scoring with evidence only holds if
you know which evidence line means "do not trust this number".

None of this is a disclaimer. Each limit below follows from a design choice the
[README](../README.md) defends, and recount is built to *show* you when you have
hit one rather than to hide it.

## The join has a ceiling, and which ceiling depends on how your fleet runs

The topological key assumes an agent's session records the directory that agent
worked in. That holds when each agent is its own process started in its own
worktree. It does **not** hold when your agents are subagents of one session:
they all record the parent's working directory, so the chain filters the
candidates correctly and then cannot tell them apart.

recount detects this rather than papering over it. An answer the chain could
only filter is a **lead**: it is still scored, still printed with its evidence,
and never confident, whatever the number says. `at` and `explain` print
`LEAD — NOT CONFIDENT` beside the score and exit `1`; `testify` lists the
finding as untestified, "a LEAD, not an answer", and exits `1` too; every
`--json` answer carries `"lead": true`. With nothing
else speaking for it, such a match also scores below the confidence bar, so
there is no path from a degenerate key to a confident answer.
[join.md](join.md#the-two-fleet-topologies) describes the two topologies, and
[join.md](join.md#the-score-ladder) the rungs and the lead rule.

**What lifts the ceiling:** a ledger that names the transcript. pact stamps
`harness_session` (and `harness_subagent`, when a subagent wrote the event) on
the events it writes, and recount resolves those rows by identity — no score,
no tie to break. Rows written before pact did this, or by an agent that could
not resolve its own transcript id, still fall through to the topological tier
and its ceiling. See [join.md](join.md#two-tiers-and-only-the-lower-one-is-scored).

## A keyed answer is only as honest as the row that named it

A keyed answer has no score because it is not inferred: the ledger row named the
transcript. But a row that carries `harness_session` and no `harness_subagent`
cannot prove a top-level agent wrote it. A subagent inherits its parent's session
id, so one that skipped resolving its own transcript id writes a row shaped
exactly like the orchestrator's, naming the **parent's** transcript.

recount catches the visible half of this. When the ledger records more than one
agent writing session-only rows under the same session, a keyed answer for any
of them is a **lead**, not an identity: same file, `confident: false`, exit `1`,
and the evidence line names the agents. This repository's own ledger trips it —
35 `orchestrator` rows and one `precheck` row share a session — so all 36 now
answer as leads, even though the one extra name was most likely the orchestrator
acting under a second name. The row cannot say which, and an identity the ledger
contradicts is not one. [join.md](join.md#what-the-keyed-tier-does-not-fix) has
the detail.

pact's own ledger shows the case this exists for, and at a scale that leaves no
doubt about the cause. Measured 2026-12-09 on the 236 rows pact 0.16.0 and 0.17.0
wrote there: no row carries `harness_subagent`, and one Claude Code session holds
session-only rows from 14 different agents, the orchestrator and 13 subagents
that never declared their own transcript id. recount 0.2.0 answers every one of
those rows with the orchestrator's transcript as an identity, exit `0`, which is
wrong for 13 of the 14. From 0.3.0 each is a lead that names all 14 agents.

It cannot catch the other half: a subagent that skipped self-id in a session
whose parent never wrote a session-only row of its own. The ledger then names one
agent for the session — the subagent — and recount answers with the parent's
transcript as an identity, exit `0`, no warning.

**What to do about it:** make every subagent in your fleet resolve and export
its own transcript id before its first pact command, so its rows carry
`harness_subagent`. And give the orchestrator one name: a second `PACT_AGENT` for
the same session turns every one of its rows into a lead.

## recount is wrong on its own ledger, and its own output shows it

Run recount against the coordination log of its own construction. Measured on
2026-08-19, when that ledger held 177 events: 118 refused, 3 resolved correctly,
and **56 resolved to a match at 0.65 that named the wrong session**, all of them
above the confidence bar at the time — every one a subagent's transcript
standing in for the orchestrator event that was actually asked about.

Two separate things produce that. The topology filtered without discriminating,
which is the ceiling above. But among the candidates it could not tell apart,
the winner is decided by filesystem path order, and that ordering is
systematically biased against the session that was right — a defect (bead
`recount-gwx`, still open) rather than a limitation. The case is walked in
[join.md](join.md#recount-is-wrong-on-this-repositorys-own-ledger).

This is the arkanoid failure mode, reproduced by the tool built to prevent it.
It was caught because the machinery worked as designed: every one of those
matches carried an evidence line stating that the chain "filtered without
discriminating", precisely the sentence that tells a reader to treat it as a
lead. Since 2026-08-20 the tool draws that conclusion itself — the same 59
answers now print as leads and exit `1`. The wrong transcript is still the one
returned; the tool just no longer claims it is right.
[worked-example.md](worked-example.md) replays the case command by command, as
it ran before the lead rule.

**What to do about it:** read the verdict and the evidence line, not just the
score. A lead is somewhere to look in the transcript, never a verdict.

## Keep your agent worktrees until the audit is done

If your fleet deletes each agent's worktree when its work lands, the topological
chain has nothing left to resolve: the ledger names a path that no longer
exists. recount refuses correctly in that situation — the worktree is genuinely
gone — but the refusals are unrecoverable, and they are most of this
repository's own ledger for exactly that reason.

Audit first, tidy second. Or accept that only the mention signal survives, with
the ceiling that implies. `recount doctor` tells you up front how many of the
ledger's worktrees are still alive.

## Known and deliberate

- **The `~/.claude` format is reverse-engineered** from one machine and will
  drift. [format-notes.md](format-notes.md) says so in those words and carries
  its observation date.
- **`grep` parses each file once more than it needs to**, because removing that
  pass honestly requires a change to the connector interface that has not been
  justified yet. See
  [performance.md](performance.md#the-redundant-parse-in-grep-known-and-left-alone).
- **The fallback connector rarely sees a file.** `generic_jsonl` is reachable,
  but in practice it only receives what `claude_code` declines, because no
  command accepts a bare directory. See
  [connectors.md](connectors.md#is-generic_jsonl-reachable-through---repo).

- **`friction` is bounded by the same attribution.** Every per-agent
  transcript figure rests on the join above, and a finding says whether its
  transcript was keyed, inferred or unattributed. Its own limits, a denial
  never observed and transcript detectors that read Claude Code only, are in
  [friction.md](friction.md#limitations).
- **A close is observed only when bd recorded it.** bd writes
  `.beads/interactions.jsonl` only with its audit trail on
  (`BD_AUDIT_ENABLED=1` or `bd config set audit.enabled true`), and turning it
  on afterwards recovers nothing. Without it every close is a handoff or a last
  release, both estimates, and `friction`'s closure coverage says how many.
- **No ledger can prove its own history is whole.** pact trims past 5000 lines
  without a marker, so a versioned ledger is reported as `bounded-retention` and
  an unversioned one as `completeness-unknown`; a trim is never claimed.
- **Nothing records when an agent was dispatched.** pact has deferred its
  `dispatched` row, so `friction` names the interval from a bead being ready to
  its first row, `ready_to_first_observed_activity`, and never calls it a
  dispatch delay. When an agent left is recorded only where pact wrote a `left`
  row (its Phase 2 rows), and that says the agent declared itself done, not
  that its process exited; elsewhere the last ledger row bounds what was
  observed.
- **Git sees commits, not work.** Uncommitted work is invisible; an amend or
  rebase rewrites the hashes a ledger may have recorded, so commits are joined
  on trailer, bead id and time instead; a cherry-pick appears twice; a squash
  merge loses every per-agent trailer; a shallow clone or a pruned branch hides
  history, which `git.shallow` and the figures' limitations say. A commit
  without a trailer is unattributed, not guessed. Re-touches are candidates,
  never rework.
- **Tokens are what the transcript says.** One count per request id, subagents
  apart, and nothing for an agent whose transcript is not on this machine. No
  line carries a cost, and recount prices nothing. The one-count-per-id rule was
  checked on Claude Code 2.1.319 to 2.1.341 ([format-notes.md](format-notes.md)
  §12); other versions are read with it unchecked, and every token figure says
  so, as it says when lines without an id or ids in two transcripts were met.
- **`friction --compare` compares numbers, not tools.** Both exports carry
  schema 1 whichever recount wrote them, so a delta can come from a newer
  recount finding more (a new finding kind, a recorded wait replacing an
  inferred one) rather than from the run. It flags a row whose sides differ in
  kind or coverage, but it does not check that the two windows are alike: read
  `a_window` and `b_window`. A sum with any unknown row is unknown, never a
  partial total.
- **A handoff edge measures observed activity, not use.** "First active after
  the handoff" is the receiving bead's first ledger row, usually a lease: it
  says when the receiver was seen, not that it had read or used the handoff,
  and nothing records when it was spawned. A read is known only from a `read`
  row; reading through MCP or an inbox listing writes none. Whether a
  structured handoff caused anything is a question for a controlled
  comparison across runs, not for one report.
- **Per-bead outcomes are counts over inferences.** `plan.outcomes` counts
  beads by outcome, and an outcome is only as firm as its inputs: a
  `closed-unmerged` bead may be closed by its handoff (an estimate), and
  `abandoned` reads an expired hold as giving up. Each bead's `outcome_why`
  says which, and `plan.outcome_figures` states each count's kind and how many
  of its beads a recorded row decided. `closed-unmerged`, `abandoned` and
  `open` rest on a close not being recorded: without the tracker's export they
  are `estimated`, even at zero, and so they are when the export ends before
  some bead first became active. Freshness is judged from the export's own
  last row, and bd records closes there but not claims, so the rows cannot
  tell a stale copy from a live export whose latest close came before a bead
  began: both make that bead's outcome an estimate. The other way round is not
  caught: a bead that began before the export's last row and was closed in a
  different clone of the tracker, never exported, still counts as not closed.
- **A passing merge verification is only that.** A `verified` verdict says the
  command given to `pact merge --verify` passed on the merged result. It is not
  a statement about the work.

## See also

- [join.md](join.md) — the tiers, the ladder, the refusals, and the measurements
  behind every number on this page.
- [session-learnings.md](session-learnings.md) — what went wrong when recount
  was used on four other repositories' ledgers.
