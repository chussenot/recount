# Friction

`recount friction` asks how efficiently a fleet executed, where `at` and
`explain` ask who did something and why. It looks for:

- agents that waited
- coordination that cost more than it carried
- tool calls that failed and were retried
- work that was done twice
- reading that was repeated after context was lost

Every finding carries the ledger lines, message lines or transcript lines it was
read from, and a confidence. There is no productivity score.

```bash
recount friction --repo .                      # the fleet report
recount friction --repo . --agent impl         # one agent's findings and row
recount friction --repo . --category waiting   # one category; repeatable
recount friction --repo . --timeline           # plus each run's chronology
recount friction --repo . --json               # every finding, every evidence line
```

[cli.md](cli.md#recount-friction) is the flag and JSON contract. This page is
how the analysis reasons, what it found on real fleets, and what it cannot see.

## What it reads, and what each absence costs

| Input | Gives | When it is absent |
|---|---|---|
| `.pact/events.jsonl` | runs, lease holds and waits, refusals, expiries, steals | no fleet section: runs, waits and messages cannot be analysed; transcript findings still are |
| `.pact/messages.jsonl` | mail, watch notices, who was written to after they stopped | no message findings, and `sources` says the store was not there |
| `.pact/read/<agent>.json` | when a message was read, or that it was not | every read status is **unknown**, never "unread" |
| transcripts under the repo's session directories | tool calls with call and result times, errors, compactions, permission decisions | the agent's tool time and unattributed time are `null`, not zero |

pact keeps `.pact/read/` local by default, so most repositories have no
receipts. A recipient with no receipt file is unknown. Counting a missing file
as a missing read would be exactly the confident wrong answer recount exists to
prevent.

Transcripts are attributed the way [`sessions`](cli.md#recount-sessions)
attributes them:

- **`keyed`** where the ledger names the transcript
- **`inferred <score>`** where the topological join guessed it
- **`unattributed`** otherwise; the agent is then the transcript's file name

Every transcript finding says which of the three it rests on.

## The evidence inventory

Before any of this was built, the question was what the records could support.
The inventory below was taken on 2026-12-09 over the eight pact ledgers
available: recount's and pact's own, and the six field-run repositories
pact's [field-runs study](https://github.com/chussenot/pact/blob/main/docs/studies/field-runs.md)
and recount's [session-learnings](session-learnings.md) draw on. Each count is
`recount friction`'s own output.

| Ledger | Rows | Runs | Messages | Receipts | Largest run: wall / agent-time / agents / peak | Most frequent findings (occurrences) |
|---|---:|---:|---:|---|---|---|
| recount | 312 | 5 | 25 | yes | 2h48m / 6h15m / 27 / 6 | mail-after-exit 13, slow-read 1, lease-wait 1, unread-mail 1 |
| pact | 971 | 27 | 44 | no | 3h05m / 4h10m / 17 / 6 | retry-storm 42, abandoned-wait 27, expired-hold 26, displaced-hold 9 |
| millrace | 890 | 5 | 369 | no | 1h07m / 7h23m / 13 / 11 | notice-after-exit 267, displaced-hold 20, lease-wait 13, expired-hold 7 |
| quern | 654 | 2 | 244 | no | 2h32m / 7h45m / 37 / 13 | notice-after-exit 133, mail-after-exit 77, expired-hold 3, lease-wait 2 |
| crucible | 352 | 2 | — | no | 1h15m / 6h23m / 16 / 9 | retry-storm 101, abandoned-wait 18, lease-wait 13, expired-hold 9 |
| grimcast | 263 | 1 | — | no | 3h38m / 5h13m / 23 / 5 | none |
| arkanoid | 279 | 6 | 3 | no | 2h48m / 4h40m / 22 / 4 | expired-hold 1, mail-after-exit 1, abandoned-wait 1 |
| megablast | 108 | 4 | — | no | 1h03m / 1h36m / 20 / 4 | none |

"Largest run" is the run with the most agents. "Peak" is the most agents active
at one moment.

None of these fleets' transcripts were on the machine the inventory was taken
on: transcripts live on the machine that ran the fleet, and none of these did.
The transcript detectors are therefore exercised by `tests/fixtures3/` and by a
real Claude Code transcript of recount's own development, not by these runs.

**Which fields carry time.**

| Source | Field | Precision | What it stamps |
|---|---|---|---|
| ledger | `at` | nanoseconds | every row |
| ledger | `ttl_secs` | seconds | on an acquire or renew, the lease's lifetime |
| messages | `at` | nanoseconds | the send |
| receipts | `read[<id>]` | nanoseconds | the read |
| transcripts | `timestamp` | milliseconds | every `assistant`, `user` and `system` line |

**What can be correlated.**

| Pair | Joined by | Measures |
|---|---|---|
| a refusal and the acquisition that ended it | waiter, path, time | a lease wait |
| a message and its receipt | message id | how long the read took |
| a message and the recipient's ledger | recipient name | whether it arrived after the recipient's last activity |
| a tool call and its result | `tool_use_id` | the tool's wall time |
| a ledger row and a transcript | `harness_subagent` / `harness_session` | which agent the transcript is |

**What can be measured today.** Lease waits, hold time, retry storms, expired and
displaced holds, deliveries after a recipient's last activity, read latency
(with receipts), tool failures, retries, build loops, permission denials,
compactions, and re-reads.

**What would need instrumentation.** See [What pact would need to
record](#what-pact-would-need-to-record).

**What cannot be known from these records:**

- model reasoning time
- idle time
- task dependencies that never touched a lease
- whether a retried command failed for a transient reason
- what an agent did while a lease was refused to it

Every report ends with this list, so a reader does not assume otherwise.

The figures pact quotes about its own history came from fleets whose message
store predates `.pact/messages.jsonl`. Those figures are:

- 85 messages, 41 of them status pings
- a `BLOCKER` unread for 38 minutes
- 51 of 59 messages never read

Messages were beads then (pact's `docs/studies/dogfooding.md`), so the
underlying records are not in any ledger above and could not be re-measured.
millrace and quern show the same pattern at larger scale. In millrace, 270 of
369 deliveries (267 watch notices and 3 mail) reached recipients after their last
recorded activity. In quern it was 210 of 244.

## Time: measured, estimated, unknown

Three kinds of duration, never mixed:

- **Measured**: both ends were recorded.
  - A refusal and the acquisition that ended it.
  - A tool call and its result (`tool_use` and `tool_result`, matched by
    `tool_use_id`).
  - A send and its read receipt.
- **Estimated**: one end is an inference, and the finding's summary says which.
  The one case today is an expired lease's dead time. It runs from the holder's
  last own ledger row, a lower bound on when it stopped, to the claim's real end:
  the last acquire or renew plus its `ttl_secs`. pact writes the `expired` row
  when someone sweeps it, which can be hours later, so the row's own time is
  used only when no TTL was recorded.
- **Unknown**: everything else, reported as `null` and counted in the summary's
  `duration_unknown`, never added as zero.

**A gap between transcript lines is not idle time and not work.** Between a tool
result and the next call the model was generating, the harness was working, a
human was typing, or nothing happened. No line distinguishes these. The
per-agent row therefore reports:

- `tool_secs`: the union of call→result intervals, measured.
- `waiting_tool_secs`: the part of that spent in a call whose job was to wait,
  such as `pact lease acquire --wait` or `sleep`.
- `unattributed_secs`: everything else inside the agent's active stretches.

Model reasoning duration is never reported, because nothing records it.

### Runs, agent-time and concurrency

A committed ledger accumulates months: arkanoid's spans 2,845 hours. The ledger
is split into **runs** at `--gap` (default 2 h) of silence, and every wall-clock
figure is per run.

Within a run, **observed agent-time** is the sum over agents of first→last ledger
row. It is the bounds of observed activity, not continuous work. It routinely
exceeds the wall-clock, because agents run concurrently: millrace's largest run
is 1h07m of wall-clock and 7h23m of agent-time, with up to 11 agents at
once. The two are reported side by side and never added. An `expired` row is
written by the sweeper on the holder's behalf, so it bounds the run but is not
the holder's activity.

Transcript time is split at the same gap. A session resumed after a week is two
active stretches, and the week is in neither.

### The critical path

The ledger records one kind of dependency, and only one: a lease wait, where
one agent could not proceed on a path another held.

The **critical path** starts from the last agent to finish a run and follows its
longest lease wait back to that wait's holder, then that holder's longest wait,
and so on. A chain of length two or more is reported as **estimated**. Otherwise
it is **unavailable**: the last finisher never waited on a lease, and no other
dependency is recorded.

It is never "measured", because bead dependencies, dispatch order and handoffs
that never touched a lease are invisible to it. On millrace two runs have an
estimated path; on recount's own ledger none does, because its orchestrator
finished last and never waited.

## Confidence and cause

| Confidence | Means |
|---|---|
| `CONFIRMED` | directly recorded: both ends of an interval, an error flag, a receipt, an expiry row |
| `STRONG INDICATION` | several signals agree, one step is inferred: a recipient with no activity after a message (that it "exited" is the inference), a failure repeated with nothing written in between |
| `POSSIBLE` | a pattern legitimate work also produces: a status-shaped subject, two agents reading one file, a file read three times |
| `UNKNOWN` | the records do not say: a tool call with no result |

**Cause** is set only where the record says so:

- `pact_mechanism`: a notice pact generated.
- `agent_behavior`: an agent's own address, retry or lapsed release.
- `runtime`: a compaction.
- `decomposition`: two agents needing one path at once.
- `environment`: a permission decision.
- `unattributed`: everything else.

## The detectors

| Kind | Category | Source | Confidence | Fires when | Is NOT flagged |
|---|---|---|---|---|---|
| `lease-wait` | waiting | ledger | CONFIRMED | a refusal is later followed by the same agent acquiring or stealing the path | — |
| `retry-storm` | coordination | ledger | CONFIRMED | three or more refusals in one wait (pact's `--check retry-storm` counts the same rows) | one or two refusals |
| `abandoned-wait` | waiting | ledger | POSSIBLE | refused, never acquired in the window | — |
| `expired-hold` | coordination | ledger | CONFIRMED (dead time estimated) | a lease expired instead of being released; one finding per departing holder | — |
| `displaced-hold` | coordination | ledger | CONFIRMED | a steal or a force-release | — |
| `slow-read` | waiting | messages + receipts | CONFIRMED | mail read ten minutes or more after it was sent | faster reads |
| `unread-mail` | coordination | messages + receipts | CONFIRMED, or POSSIBLE if the recipient later wrote to the sender | a receipt exists and does not list the message | a message answered by `in_reply_to` |
| `mail-after-exit` | coordination | messages + ledger | STRONG, CONFIRMED if the receipt lacks it | mail to a recipient after its last recorded activity | recipients with later activity |
| `notice-after-exit` | coordination | messages + ledger | as above | watch notices about one path to subscribers after their last activity | — |
| `status-ping` | coordination | messages | POSSIBLE | a subject opening like a progress report (`starting`, `done`, `status`, …) | mail to `human` that announces a change |
| `tool-failures` | tool | transcript | CONFIRMED | any `tool_result` with `is_error` | — |
| `blind-retry` | tool | transcript | STRONG | the same call failing twice or more with no file written in between | a retry after an edit |
| `repeated-build-failure` | rework | transcript | STRONG | a build or test failing with the same first error across edits | **a repeated build or test that passes** |
| `permission-denied` | tool | transcript | CONFIRMED | a `user` line's `permissionDecision.decision` other than `accept`, `allow` or `approve` | acceptances, which are every value observed so far |
| `waited-in-tool` | waiting | transcript | CONFIRMED | `--wait` or `sleep` blocking 30 s or more; folded into the matching `lease-wait` when they overlap, so one wait is counted once | shorter waits |
| `repeated-read` | context | transcript | POSSIBLE | a file read three or more times with no write to it in between | `AGENTS.md`, `CLAUDE.md`, `README.md` |
| `reread-after-compaction` | context | transcript | STRONG | files read before a `compact_boundary` read again after it, unchanged | re-reads before any compaction |
| `call-without-result` | tool | transcript | UNKNOWN | a `tool_use` whose result never appears | — |
| `concurrent-discovery` | rework | transcripts | POSSIBLE | two agents reading one unwritten file within 15 minutes | shared instruction files |
| `interleaved-edits` | rework | transcripts | POSSIBLE | edits by A, then B, then A again | sequential handoffs |

A wait and the lease that caused it can be the same delay seen from both ends.
When a lease wait's holder later let that claim expire unreleased, the two
findings name each other. The wait's summary then says how much of it was on a
claim its holder had stopped exercising, and its cause moves to the holder.

## What it found on real fleets

**millrace: notices to nobody.** The report, verbatim (2026-12-09):

```text
RECOMMENDATIONS FOR PACT AND THE FLEET
  - notice-after-exit (267 occurrence(s) in 6 finding(s); cause: pact mechanism): expire a subscriber's watches when it releases --all or goes SUSPECT, or let a watch name a lifetime; notices to a gone subscriber are pure write volume
  - displaced-hold (20 occurrence(s) in 20 finding(s); cause: agent behaviour): prefer `pact lease sweep --suspect`, which reclaims on pact's evidence that the holder is gone, over a steal
  - lease-wait (13 occurrence(s) in 13 finding(s); cause: task decomposition): two agents needed this path at once: sequence that work in different waves, or split the file; when a wait is unavoidable, `pact lease acquire --wait` blocks in one call instead of repeated refusals
```

240 of those 267 notices are about one path, `.pact/internal/merge-to-master`:
pact's own merge mutex, announced on every release to every agent that had ever
watched it, most of them long finished.

**crucible: contention.** Its main run is 1h15m of wall-clock and 6h23m of
agent-time, with 16 agents, up to 9 at once. 101 refusals came in retry storms.
The longest wait was measured from both ledger rows:

```text
  1. [CONFIRMED] waiting · lease-wait · measured 42m · 2026-08-11T08:56:01Z
     agent-03-r2 could not take src/ast.rs for 42m (refused 20×), then acquired it
       · ledger line 102: refused src/ast.rs
       · ledger line 103: refused src/ast.rs
       · ledger line 104: refused src/ast.rs
```

**recount: the read receipts.** recount commits `.pact/read/`, so its own
build, 27 agents in its largest run, can be measured for read latency:

```text
  1. [CONFIRMED] waiting · slow-read · measured 13m · 2026-08-19T07:26:14Z
     orchestrator read formatnotes's message "recount-hwk.25 landed: the spec's join key does not resolve for pact worktrees" 13m after it was sent
       · messages line 1: formatnotes → orchestrator: recount-hwk.25 landed: the spec's join key does not resolve for pact worktrees
       · receipts: orchestrator read it at 2026-08-19T07:40:05Z
```

That message was the finding that redesigned the join, and it sat unread for 13
minutes. Three other messages to the orchestrator are absent from its receipt
but were answered by `in_reply_to`, so they are not reported as unread. A reply
proves arrival, receipt or not. One message, `grepperf`'s report that
`tests/bench.rs` prose was stale, has no receipt and no reply.

## Recommendations for pact

Aggregated over the eight ledgers. Each recommendation follows from a finding
and says whose behaviour it is about. recount recommends; it changes nothing in
pact.

| Pattern | Evidence | Cause | Suggestion |
|---|---|---|---|
| watch notices to finished agents | millrace 267, quern 133; 240 of millrace's are about the merge mutex alone | pact mechanism | expire a subscriber's watches on `release --all` or when it goes SUSPECT, or give `watch add` a lifetime; at minimum, do not let agents watch `.pact/internal/` |
| mail addressed by name to finished agents | quern 77, recount 13 | agent behaviour | the protocol already says to address the file (`--to-owner-of`); pact could warn when `--to` names an agent with no live lease and no activity since |
| retry storms | crucible 101, pact 42 | agent behaviour | the refusal message should lead with the exact `pact lease acquire <path> --wait <dur>` for that path |
| expired holds | pact 26, crucible 9, millrace 7 | agent behaviour | `release --all` belongs in every agent's closing step; pact could shorten a SUSPECT holder's remaining TTL |
| displaced holds | millrace 20, pact 9 | agent behaviour | `lease sweep --suspect` over `--steal`, as recount's own annex already says |
| slow or missing reads | recount: 13 min on the message that redesigned the join; one report never read | unattributed | surface unread mail in the output of the recipient's next `lease acquire`, where agents already look |

## What pact would need to record

The smallest backward-compatible additions that would turn an inference into a
measurement. Each is an optional field or row, ignored by every reader that does
not know it.

1. **A read event in the ledger.** Read state lives in `.pact/read/`, local by
   default, so read latency is measurable on one repository in eight. An
   append-only `{"kind":"read","message_id":…}` row on `pact msg read` would
   make it measurable everywhere, and committed with the ledger.
2. **An explicit departure.** "After its last recorded activity" is the
   inference behind every `*-after-exit` finding. A `{"kind":"left"}` row written
   by `pact lease release --all` would make the exit recorded rather than
   inferred.
3. **The expiry instant on an `expired` row.** The row's `at` is when it was
   swept. An `expired_at` field (acquire or renew plus TTL) would make a dead
   claim's end measured instead of reconstructed from `ttl_secs`.
4. **The dependency a wait was for.** The critical path is built from lease waits
   alone. `bead` is already stamped; a `blocked_on` bead on a refusal, or a
   handoff row naming the bead it unblocks, would let the path follow task
   dependencies that never touched a lease.

`harness_subagent` needs no schema change, only adoption. It appears on none of
the 971 rows in pact's own ledger, the 242 written by 0.16 and 0.17 included, so
every transcript of that history falls back to the inferred join.

## Limitations

- **Transcript detectors read Claude Code only.** The generic connector has no
  notion of a tool call, so its transcripts contribute nothing here.
- **Repeated is not wasted.** The rules lean towards not flagging:
  - a repeated command that succeeds is verification, never a finding
  - a retry after a write is iteration, not a blind retry
  - a re-read of an instruction file is the protocol

  POSSIBLE findings are for a human to judge.
- **A denial has never been observed.** `permissionDecision` sits at the top
  level of `user` lines; on the one machine checked (2026-12-09) all 755 carry
  `"decision":"accept"`. `permission-denied` fires on any other value, so it is
  pinned by a fixture, not by a real denial, and it will stay silent if the
  harness records refusals somewhere else.
- **Attribution limits everything per agent.** An `inferred` transcript carries
  the topological join's uncertainty ([limitations.md](limitations.md)), and an
  `unattributed` one is named after its file.
- **pact's audit goes further on the ledger alone.** `retry-storm`,
  `stale-holds`, `silent-contention` and `commit-correlation` are pact's own
  checks. `friction` measures the same mechanics as durations and joins them to
  messages and transcripts; it does not replace them.

## See also

- [cli.md](cli.md#recount-friction): the flags and the JSON shape
- [limitations.md](limitations.md): where attribution, and so every per-agent figure, is weak
- [format-notes.md](format-notes.md): the transcript fields `friction` reads
- [performance.md](performance.md): the friction ceiling
