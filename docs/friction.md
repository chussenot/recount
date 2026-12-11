# Friction

`recount friction` asks how efficiently a fleet executed, where `at` and
`explain` ask who did something and why. It looks for:

- agents that waited
- coordination that cost more than it carried
- tool calls that failed and were retried
- work that was done twice
- reading that was repeated after context was lost
- beads first seen or merged long after they could have been, and work the
  plan never contained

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
| `.pact/events.jsonl` | runs, lease holds and waits, refusals, expiries, steals; from pact 0.12+, the bead and worktree each row was written for; from pact 0.18, `merged` rows (verdict, verify time, branches and beads), `reclaimed` rows, the holder's remaining time on a refusal, and `context` rows | no fleet section: runs, waits and messages cannot be analysed; transcript findings still are |
| `.pact/messages.jsonl` | mail, watch notices, who was written to after they stopped; handoffs, which name the bead they unblock and stand in for a close the tracker did not record | no message findings, and `sources` says the store was not there |
| `.pact/plan.json` | dependency edges, waves, gates, and beads added later with `pact plan add` (`additions`), and so which beads were unplanned | beads still come from the ledger and the handoff threads, without waves or unplanned work; `sources.plan` says `absent`, or `unreadable: <reason>` |
| `.beads/interactions.jsonl` | when bd closed each bead (`status → closed`, last one wins) | every close is an estimate (a handoff or the last release) or unknown; `closure.tracker` says `absent` and the report says how to turn bd's audit trail on |
| `.pact/read/<agent>.json` | when a message was read, or that it was not | every read status is **unknown**, never "unread" |
| transcripts under the repo's session directories: one per checkout git lists, plus one per checkout the fleet has since removed, found by the session id (`harness_session`) a ledger row names and kept when the transcript's `cwd` ends in the row's `worktree` | tool calls with call and result times, errors, compactions, permission decisions; per-request token usage; `turn_duration` | the agent's tool time, unattributed time, turn wall time, tokens, files written and test runs are `null`, not zero |
| `git log --no-merges --name-only` over local branches, bounded to the ledger rows analysed | commits with their `Pact-Agent` trailer and files: commits per attempt, file overlap, concurrent overlap, re-touch candidates | `git.note` says why; every git figure is `null` and nothing else in the report changes |

pact keeps `.pact/read/` local by default, so most repositories have no
receipts. A recipient with no receipt file is unknown. Counting a missing file
as a missing read would be exactly the confident wrong answer recount exists to
prevent.

A refusal names its holder in a `holder` field, or, on ledgers that do not
write one, only in its note (`held by <agent> …`). crucible's 124 refusals are
all of the second kind, so the holder is taken from the note when the field is
missing (`holder_from_detail` in `src/pact_events.rs`). Without that, a wait on
those ledgers had no counterpart, and a refusal of an agent's own lease could
not be told apart from a wait on a peer.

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

The orchestration detectors came later the same day. Re-run with them, seven of
the eight rows are unchanged. millrace adds `shared-identity`, 27 occurrences
across three agents. Each of the three wrote from worktrees named after itself
(`garner-millrace-8zo`, `-v5t`, `-iwo`), interleaved within minutes. The ledger
cannot say whether that was one agent acting for sub-agents or one agent moving
between its own bead worktrees. The names suggest the second, so the finding is
POSSIBLE there and its `why` says both readings are open: STRONG is kept for an
identity writing from worktrees named for other work. A transcript would settle
it; none is on this machine.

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
compactions, and re-reads. Where rows carry `bead`: merge lag, repeated merges,
lease windows, and the interval from a bead being ready to its first observed
activity. From pact 0.18: merge verdicts and verification time, reclaimed holds,
and the context the run was under.

**What would need instrumentation.** See [What pact records since Phase 2, and what is still
inferred](#what-pact-records-since-phase-2-and-what-is-still-inferred).

**What cannot be known from these records:**

- model reasoning time
- idle time
- task dependencies that never touched a lease; with `.pact/plan.json`, those
  that neither the plan nor a handoff wrote down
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

## Figures, and what the ledger cannot promise

A number a reader could act on is a **figure**: `value` (`null` when unknown,
never zero), `unit` (`seconds`, `count` or `ratio`), `kind` (`observed` — stated
by a source; `derived` — calculated from observed facts; `estimated` — at least
one input inferred; `proxy`), `sources` (every source it depends on:
`ledger`, `merged-row`, `mutex-note`, `context-row`, `plan.json`,
`bead-closed`, `handoff`, `last-release`, `read-receipt`, `transcript`,
`estimated-gap`, `messages` for the message findings, `git` for the optional git evidence, and `manifest` for a plan manifest's declared files), `coverage`
(`observed` of `eligible`, and the `population` in words; `null` for a figure
about one item) and `limitations`. A figure takes the weakest kind among its
inputs. Each finding carries `evidence_kind` and `sources` the same way (its
`kind` field names the detector), and some carry named `figures`, such as a
lease wait's `holder_remaining`. "Measured" in `measured_secs` is `derived`.

pact trims its ledger: past 5000 lines it keeps the last 4000 and marks
nothing. `sources.retention` says `bounded-retention` when the rows carry a
pact version, so the policy applies and earlier history may be gone, and
`completeness-unknown` when they do not. Nothing in a ledger proves a trim
happened, so recount never reports one.

## Time: measured, estimated, unknown

Three kinds of duration, never mixed:

- **Measured**: both ends were recorded.
  - A refusal and the acquisition that ended it.
  - A tool call and its result (`tool_use` and `tool_result`, matched by
    `tool_use_id`).
  - A send and its read receipt.
- **Estimated**: one end is an inference, and the finding's summary says which.
  The first case is a bead interval whose end is a close the tracker did not
  record: a handoff or a last release stands in for it, so the merge lag or
  the ready-to-first-activity interval built on it is estimated
  ([Beads, waves and the plan](#beads-waves-and-the-plan)).
  The second is an expired lease's dead time. It runs from the holder's
  last own ledger row, a lower bound on when it stopped, to the claim's real end:
  the last acquire or renew plus its `ttl_secs`. pact writes the `expired` row
  when someone sweeps it, which can be hours later, so the row's own time is
  used only when no TTL was recorded; the finding keeps it as `noticed_after`.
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

The same time is stated once more, as figures, in each agent's `time` map:
`tool` and `waiting_in_tool` (derived from the transcript), `unattributed`
(estimated: a remainder, not an observation), and `turn_wall`. That last one is
the sum of Claude Code's `turn_duration` lines, which
[format-notes.md](format-notes.md) §12 established to be a user turn's wall
time from its prompt, tools and subagents included. Each line is observed and
their sum is derived; it is not model time, and its coverage counts the transcripts that carry it: subagent
transcripts write none.

### Tokens

`tokens` follows the rules §12 of [format-notes.md](format-notes.md) measured:
Claude Code repeats one response's `usage` on every line of that response, so
each `message.id` is counted once; `<synthetic>` lines are not requests; a
subagent's requests are in its own transcript and never in its parent's, so the
two are summed apart and a request id met twice is counted once and reported in
`cross_transcript_duplicates`. Lines of one id that disagree are listed in
`conflicts` and the first line is kept. `input_tokens` is input plus cache reads
plus cache creation: everything sent. Coverage counts the transcripts that carry
usage at all; without any, the figures are `null`.

### Attempts, progress and stalls

An attempt is one agent on one bead: from its first ledger row naming the bead
to its last row before it names another or falls silent for `--gap`. Where the
rows carry the `attempt` the spawner declared (`PACT_ATTEMPT`, pact Phase 2),
that number decides instead of the silence: a resumed session is the same
attempt however long it was quiet, and `declared` says so. Each row
of `attempts` gives its commits (from git), the files it wrote and the test or
check commands it ran (from its transcript), and its longest quiet stretch: the
longest time with no write, no test run and no commit.

A `stall` is that stretch when it lasts `STALL_MIN_SECS` (20 minutes) or more
and the agent made `STALL_MIN_CALLS` (10) tool calls or more inside it: busy,
producing nothing this report can see. A long edit keeps writing and a single
long build is one call, so neither is a stall. It is retrospective and POSSIBLE:
reading and exploring are legitimate, and nothing here watches a live run.

### Git: overlap is a fact, re-touch a candidate

With git present, `git` reports commits in the window, the share carrying a
`Pact-Agent` trailer, and the share joined to an attempt (by trailer and time,
or, without a trailer, by a bead id in the message; never by hash, because an
amend or rebase changes it). Over attributed commits it counts **file overlap**
(files changed by two or more attempts), **concurrent overlap** (those whose
attempts overlapped in time), and the **re-touch rate**: files a later attempt
changed after an earlier one, over files changed. The rate is a `proxy` and
`retouch_candidates` lists the files. A file edited by three beads in a planned
sequence re-touches twice and contains no rework; recount never reports rework.

### Runs, agent-time and concurrency

A committed ledger accumulates months: arkanoid's spans 2,845 hours. The ledger
is split into **runs** at `--gap` (default 2 h) of silence, and also wherever a
row names a pact run id (`run`, from `PACT_RUN`, pact 0.20+) other than the one
the current run carries, however short the silence between them. A row with no
run id never starts a run by itself: it joins the run it falls inside, so a
ledger written before run ids existed splits exactly as it always did. Each run
reports its `run` id, `null` when its rows carry none. Every wall-clock figure
is per run.

Within a run, **observed agent-time** is the sum over agents of first→last ledger
row. It is the bounds of observed activity, not continuous work. It routinely
exceeds the wall-clock, because agents run concurrently: millrace's largest run
is 1h07m of wall-clock and 7h23m of agent-time, with up to 11 agents at
once. The two are reported side by side and never added. An `expired` row is
written by the sweeper on the holder's behalf, so it bounds the run but is not
the holder's activity.

**Time to the last verified merge** (`runs[].verification.time_to_last_verified_merge`)
is a run's makespan: from its first row to its last `merged` row whose verdict
is `verified`. It is derived from the ledger, its coverage is the verified
merges out of all merged rows, and it is `null` when the run has no verified
merge. It starts at the run's first row, which can be a context row written just
before the first spawn. `--compare` lists it as
`run.time_to_last_verified_merge` when each export holds exactly one run, and
as unknown otherwise.

**Peak concurrency** is the most agents whose activity on work paths overlaps at
one instant. Rows with no path (context) and rows on a `.pact/internal/` key
(the merge mutex) do not count: an orchestrator that only coordinates spans the
whole run, and counting it read one above `policy.concurrency-cap` in every run
of an experiment that never exceeded its cap. Such an agent stays in the run's
agents and in its agent-time.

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

Its `basis` is `ledger-waits`. When the run has no such chain and the plan's
bead critical path (below) has two or more beads that all started and landed
inside the run, the run's path is **reconstructed** from it instead: `basis`
becomes `plan-edges`, `beads` lists the path, `chain` names each bead's first
agent, and the note says it was not recorded by the run. It is still only
estimated: it assumes the plan's edges were the real dependencies. A plan path
that crosses the run's boundaries is not borrowed, and the note says why.

Along whichever path was chosen, `accounting` splits the path's span (earliest
start to latest landing, else last activity) into three parts that add up to
it, each a union of intervals so overlapping steps are counted once:

- `work`: each step's first observed row to its last release. The bounds of
  observed activity, not continuous work.
- `wait`: only what a record supports, a lease wait or a step released and not
  yet merged (which includes the merge verification run), and only outside
  work.
- `unattributed`: everything else, such as agent start-up, reading before a
  first lease or model time. It is never read as idle.

`start_delay` (first activity − ready) and `merge_delay` (landing − last
release) are summed over the steps that have both ends, and reported apart: a
start delay usually sits inside unattributed time, a merge delay inside wait.
All of them are `estimated`, because the path is. A step missing a timestamp
makes the span, and the three parts, `null` with the reason, never zero.

It is never "measured", because bead dependencies, dispatch order and handoffs
that never touched a lease are invisible to it. On millrace two runs have an
estimated path; on recount's own ledger none does, because its orchestrator
finished last and never waited. Where the ledger names beads, a second path is
built from task dependencies instead; see below.

### Beads, waves and the plan

The per-agent view assumes one identity is one worker. That stops being true
when an orchestrator holds leases for its sub-agents: pact files every hold
under the orchestrator's name, and no per-agent figure can tell the sub-agents
apart. The bead each row was written for still can. pact 0.12+ stamps `bead` on
those rows, a wave fleet commits `.pact/plan.json`, and pact's handoff messages
record which bead a close unblocked. `friction` reads all three and reports per
bead and per wave.

`.pact/plan.json` is the file `pact plan lint` checks, read by name rather than
through a shared crate:

```json
{"at": "…", "edges": {"<bead>": ["<dependency>", …]},
 "waves": {"<bead>": 3}, "gates": ["<bead>", …]}
```

Every key is optional: a plan with only waves still gives wave spans, and one
with only edges still gives a dependency path. A plan is context, never a
precondition. Absent or malformed, the beads still come from the ledger and
`plan.source` says `ledger`. With no plan and no row naming a bead, `plan` is
`null`.

Every time below is a ledger or message timestamp. What is inferred is what the
time *means*:

- **start**: the bead's first row, usually an acquire. From start to close is
  the bead's *lease window*, reported as its span. That is a lower bound on the
  work when leases are taken late, as orchestrators that lease only to commit
  do, and says nothing about the work when leases are held for a whole lane.
- **closed**: when bd closed it, read from `.beads/interactions.jsonl`
  (`closed_from: bead-closed`, observed). bd writes that file only when its
  audit trail is on (`BD_AUDIT_ENABLED=1`, or `bd config set audit.enabled
  true`, before the work), so this is often absent. Then the bead's first
  `handoff` stands in (`handoff`), else its last release (`last-release`), both
  estimates, else nothing (`null`). A handoff is not a close: pact sends one
  optionally, for beads with dependents, before, after or without `bd close`.
  The first handoff is kept in `handed_off` whatever dates the close. The
  report's summary carries `closure`: beads closed in the tracker out of beads
  in the plan snapshot, with the count from each other source beside it.
- **merged**: the `merged` row (pact 0.18) that names the bead or its branch and
  whose verdict is a landing (`merged_from: merged-row`). The row names the bead
  pact resolved, and decides when the mutex note says otherwise. A `reverted` or
  `revert-failed` verdict is not a landing: the bead keeps the verdict and no
  `merged`. On older ledgers: the first acquire of the merge mutex
  (`.pact/internal/merge-to-*`) whose note, `merging <branch>… into <target>`,
  names the bead's branch (`merged_from: mutex-note`, estimated). Once a
  ledger has a `merged` row on a mutex, a later acquire of it that left none
  did not land (git aborted it, on a conflict say) and is not read by its note. A
  branch `wt/<id>` belongs to bead `<id>` when the plan or the ledger knows that
  bead. Rows are sometimes stamped with one bead from another bead's worktree,
  so a majority vote can hand a branch to the wrong bead. Any other branch
  belongs to the bead most of its rows were written for. A planned bead that
  leased nothing, such as a read-only review gate, still gets merged this way,
  with no start. A merge made without the mutex is invisible.
- **available**: merged if known, else closed, because in a worktree fleet a
  dependent cannot see the work until it merges.

Rows on `.pact/internal/` paths and `expired` rows are not counted as a bead's
rows: the merge mutex belongs to whoever merges, and an expiry is written by
the sweeper.

A bead's dependencies are the plan's edges plus every handoff. A handoff from A
in thread `bead:B` is pact's record that B depended on A, and it covers the
beads a review created after the plan was written, which the plan cannot.

From those:

- **ready** is the latest `available` among the dependencies, `null` if any of
  them never appears in the ledger.
- **ready to first observed activity** (`ready_to_first_observed_activity`)
  is start − ready, less any ledger silence of `--gap` or more and any time
  under a declared `fleet-state paused` context between the two
  (`paused_secs`). It is **not a dispatch delay**: nothing records when an agent
  was started, and it may have worked before its first lease. It is derived
  when ready came from landings or tracker closes, estimated otherwise.
  Negative means the bead's first row came before its dependencies were in.
- **merge lag** is first landing − close. Its kind follows the close: derived
  from a tracker close, estimated from a handoff or a last release, and its
  `sources` name both.
- An **outcome** per bead, decided by the first record that applies:
  `verified-merged` (a `merged` row whose verify command passed),
  `merged-unverified` (landed without a passing command, or known only from a
  mutex note), `closed-unmerged` (closed in the tracker or handed off, never
  landed), `abandoned` (no landing and no close, and the last hold expired or
  was reclaimed, or the last merge was reverted), `open` (none of these).
  `outcome_why` names the record. `plan.outcomes` counts them, and
  `plan.outcome_figures` states each count as a figure: its kind is the
  weakest record behind a bead in it, and its coverage says how many of those
  beads a recorded row decided rather than the absence of one. The last three
  outcomes rest on a close *not* being recorded, which only the tracker's
  export can rule out, so without it they are `estimated`, even at zero. An
  export that is present but ends before a bead first became active saw
  nothing of that bead — a committed copy nobody updated reads exactly so —
  and makes those counts `estimated` as well, with a limitation naming its
  last row and how many beads it missed. It also fires on a live export: bd's
  audit sidecar records closes and not claims, so a bead started after the
  latest close is unseen by any export, stale or not, and its `open` is an
  estimate until something closes after it. With
  merges known only from mutex notes, which carry no verdict, the two merge
  outcomes are estimated too. `friction --compare` carries these figures, so a
  delta between a run with the tracker and one without says it is not like
  for like.
- A **handoff edge** per `pact handoff` (`plan.handoffs`): the bead it came
  from, the bead whose thread it was posted to, its form (`structured` when
  it carries any of `--state`, `--evidence`, `--remaining`, `--accept`, else
  `free-text`; presence only, never graded), and what the receiver did: its
  first recorded `read` of it and the seconds from the send to that read and to
  the receiving bead's first ledger row. The receiver is the agent of that first
  row; an orchestrator reading the thread is listed in `also_read_by`, because
  relaying a handoff is not receiving it. No `read` row is unknown, not unread
  (an MCP read and a pact before 0.19 write none). A receiver whose first row
  came before the send has no interval, never a negative one. This is the unit
  of the study's Experiment D, and the digest prints counts only: one run says
  nothing about which form works better.
- A **wave** runs from its earliest bead start to its latest bead becoming
  available. The gap to the next wave is negative when they overlapped, and the
  digest prints it as `overlap`.
- The **bead critical path** starts at the last bead with a dependency to
  become available, and steps back, each time to the dependency that became
  available latest. A late fix with no recorded dependency, typically one a
  review created, would otherwise make the path one bead long. It is
  always estimated: a cap on concurrent agents and a dependency nobody wrote
  down are both invisible to it.

The two critical paths answer different questions, so both are printed. On the
fixture below, the orchestrator finished last and never waited on a lease, so
the run has no lease-wait path; the bead path is four beads long.

`merge_count` counts the distinct merge rows naming a bead's branches, so two
branches of one bead in a single merge count once. Each bead row also lists the identities that wrote rows for it (`agents`), the
`model` values those rows carry, in first-seen order (`models`), and its
worktrees. The section is about the fleet, so `--agent` and `--category` do not
filter it. The findings it produces are filtered like any other.

On `tests/fixtures3/plan/` (four waves run by one orchestrator, batched merges,
handoffs, a bead a review created and one branch merged twice), the digest
section reads:

```text
WAVES AND BEADS (plan.json written 2026-12-08T07:55:00Z; 5 planned, 6 with ledger rows, 1 unplanned, 6 merge(s))
  wave  beads  start                 span       gap to next  gates
     1   1/1   2026-12-08T08:00:00Z        25m           5m  
     2   2/2   2026-12-08T08:30:00Z      1h50m           8m  
     3   1/1   2026-12-08T10:28:00Z        22m          15m  p-g
     4   1/1   2026-12-08T11:05:00Z        40m            —  
  longest lease windows (first row → close; a lower bound on the work when leases are taken late): p-b 40m · p-d 35m · p-x 35m · p-a 21m · p-c 20m
  outcomes: 0 verified-merged · 6 merged-unverified · 0 closed-unmerged · 0 abandoned · 0 open
    estimated, not recorded: verified-merged, merged-unverified, closed-unmerged, abandoned, open — some merges are known only from a merge-mutex note, which records no verdict: a verified landing among them counts as merged-unverified — the tracker's export (.beads/interactions.jsonl) is absent: a bead closed in the tracker without a handoff counts as open or abandoned here
  close times: 0 from the tracker (bead-closed), 4 estimated from a handoff, 2 estimated from the last release, 0 with no closure evidence
  ready to first observed activity ≥ 10m: 2 bead(s), median 1h05m, longest 1h05m (p-c) — not a dispatch delay; each bead's figure says derived or estimated
  merge lag ≥ 10m: 2 bead(s), median 1h10m, longest 1h10m (p-b) — from the close; estimated where the close is
  critical path (estimated, plan edges, 3h45m from first start to last available): p-d ← p-g ← p-c ← p-a
```

## Confidence and cause

| Confidence | Means |
|---|---|
| `CONFIRMED` | directly recorded: both ends of an interval, an error flag, a receipt, an expiry row |
| `STRONG INDICATION` | several signals agree, one step is inferred: a recipient with no activity after a message (that it "exited" is the inference), a failure repeated with nothing written in between |
| `POSSIBLE` | a pattern legitimate work also produces: a status-shaped subject, two agents reading one file, a file read three times |
| `UNKNOWN` | the records do not say: a tool call with no result |

**Cause** is set only where the record says so:

- `pact_mechanism`: a notice pact generated.
- `agent_behavior`: an agent's own address, retry or lapsed release, or one
  identity used from several worktrees.
- `runtime`: a compaction.
- `decomposition`: two agents needing one path at once, or work the plan did
  not contain.
- `environment`: a permission decision.
- `unattributed`: everything else.

## The detectors

| Kind | Category | Source | Confidence | Fires when | Is NOT flagged |
|---|---|---|---|---|---|
| `lease-wait` | waiting | ledger | CONFIRMED | a refusal is later followed by the same agent acquiring or stealing the path | a wait on a lease the agent itself held: that is `self-refusal` |
| `retry-storm` | coordination | ledger | CONFIRMED | three or more refusals in one wait (pact's `--check retry-storm` counts the same rows) | one or two refusals |
| `abandoned-wait` | waiting | ledger | POSSIBLE | refused, never acquired in the window | a refusal of a lease the agent itself held: that is `self-refusal`, and the "holder" it waited on was itself |
| `expired-hold` | coordination | ledger | CONFIRMED (dead time estimated) | a lease expired instead of being released; one finding per departing holder | — |
| `displaced-hold` | coordination | ledger | CONFIRMED | a steal of a live claim or a force-release; taking over a lapsed lease is not one | — |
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
| `self-refusal` | coordination | ledger | CONFIRMED | a refusal whose holder is the refused agent itself: one identity in two worktrees | — |
| `ready-to-first-activity` | orchestration | ledger + plan or handoffs | STRONG (derived or estimated, by its inputs) | a bead's first row comes `READY_MIN_SECS` or more after its last dependency became available, not counting fleet-wide silences of `--gap` or more or a declared pause | shorter intervals, which are scheduling noise; an interval that was all pause. It is not a dispatch delay |
| `started-before-dependency` | orchestration | ledger + plan or handoffs | POSSIBLE (duration estimated) | a bead's first row comes more than a minute before its last dependency became available | reading ahead is not distinguished from building on missing work, hence POSSIBLE |
| `merge-lag` | orchestration | ledger + tracker or handoffs | CONFIRMED with a tracker close, STRONG with an estimated one | a bead's branch landed `MERGE_LAG_MIN_SECS` or more after its close | shorter lags, which are the merge itself |
| `unverified-landing` | orchestration | `merged` row | CONFIRMED (observed) | a `merged` row's verdict is `unverified`: no merge verification command ran | ledgers before pact 0.18, whose verification is `null`, not zero |
| `reverted-merge` | rework | `merged` row | CONFIRMED (observed) | a verdict of `reverted` or `revert-failed`: the merge verification command failed on the merged result | — |
| `reclaimed-hold` | coordination | ledger | CONFIRMED | a `reclaimed` row: `pact lease sweep` took back the displaced holder's lease, a recovery and not a steal | — |
| `remerge` | rework | ledger | CONFIRMED | a bead's branch landed by more than one merge (a `merged` row, or on older ledgers a merge-mutex acquire); an attempt git aborted is not a landing; `count` is the merges after the first | — |
| `unplanned-work` | orchestration | ledger + plan | CONFIRMED (measured: the beads' spans summed) | beads with ledger rows that `.pact/plan.json` does not name; one finding for all of them | anything, when no plan was read |
| `stall` | orchestration | transcript + ledger (+ git) | POSSIBLE (estimated) | an attempt's longest stretch with no write, test run or commit lasts 20 minutes or more with 10 tool calls or more inside it | a long edit (it keeps writing); one long build or test (one call); an attempt without a transcript |
| `shared-identity` | orchestration | ledger | STRONG, or POSSIBLE when most of those worktrees carry the agent's own name | one agent writing rows from `PROXY_WORKTREES` or more worktrees, by `invoked_from` (`main` and `outside` not counted) | an agent in fewer worktrees |

The three thresholds are constants in `src/friction/plan.rs`. `remerge` does not
say why a branch landed twice: a merge reverted by `--verify` and work continued
on a branch already on main both leave the same two rows.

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

## What pact records since Phase 2, and what is still inferred

pact's Phase 2 rows turn several inferences into recorded facts. pact 0.19.0 is
the first release that writes them; 0.18.0 does not. recount tells them apart by the fields a row has, never by its `pact_version`,
because a development build between the two still stamps 0.18.0. It prefers
each recorded row and falls back to its inference on a ledger written before
it. On an older ledger the reports are unchanged, with two exceptions: a
`stolen` right after an `expired` on the same path now reads as a takeover
rather than a `displaced-hold`, and the JSON gains fields that are `null` or
empty there (`declared`, `handoff_fields`):

| Recorded by pact | recount uses it for | Without it |
|---|---|---|
| `waited` (`wait_secs`, `outcome`) | `lease-wait` is the command's own measurement, cited as "in one --wait"; its retries are not a `retry-storm` | refusal paired with the later acquire; three refusals read as a storm |
| `left` | a `*-after-exit` delivery after the recipient's `left` is CONFIRMED | STRONG: "after its last recorded activity" |
| `read` with a `message_id` | a read the receipts on this machine do not know about | unknown |
| `expired_at` | the end of an expired hold | last acquire or renew plus `ttl_secs` |
| `attempt` | where attempts split | a new bead or a silence of `--gap` |
| `id` | `explain --event-id` | the line number, which a trim moves |
| `cause` on `stolen` | a `stolen` whose `cause` is an `expired` row took over a lapsed lease: no `displaced-hold`, and the wait it ended "took it over" | an `expired` row on the same path at most a second before it, which pact writes before every takeover and never before a live `--steal` |
| `cause` on `waited` | the `waited` row that belongs to an acquire, whatever their timestamps | the same agent's `waited` on the same path within 5 seconds |
| `handoff_state`, `handoff_evidence`, `handoff_remaining`, `handoff_acceptance` on a handoff | the bead row's `handoff_fields`: which ones its first handoff carries, presence only | `[]`: a free-text handoff, not a worse one |

Still inferred, and why:

1. **The dependency a wait was for.** `holder_bead` now names the bead the holder
   was on, but nothing says the waiter's bead depended on it; the run critical
   path is still built from lease waits alone.
2. **A close for every bead.** That stays the tracker's
   (`.beads/interactions.jsonl`), on purpose; without its audit trail a close is
   a handoff or a last release, both estimates.
3. **Dispatch.** pact has deferred its `dispatched` row, so recount reports
   `ready_to_first_observed_activity`, an interval inferred from the bead's
   first row, and no dispatch delay at all.

`harness_subagent` needs no schema change, only adoption. It appears on none of
the 971 rows in pact's own ledger, the 242 written by 0.16 and 0.17 included, so
every transcript of that history falls back to the inferred join.

## The policy in force

pact's Phase 3 reads four thresholds an orchestrator records with `pact context
set`: `policy.concurrency-cap`, `policy.dispatch-max`, `policy.merge-lag-max` and
`policy.retry-max`. `recount friction` reports them under `policy`, and the text
report on one `policy` line.

- **A declaration, not a measurement.** `basis` is `declared`. Each value is a
  [figure](#figures-and-what-the-ledger-cannot-promise) of kind `observed` from
  the `context-row` that set it, and its last limitation says it is "a declared
  threshold, not a measure of whether the run kept to it". recount does not
  compare a policy with what happened, recommend one, or rank anyone by it.
- **Absent is `null`.** A key no row set has `value: null`, `recorded: null` and
  the limitation `not set`, never a default and never zero. An older ledger,
  written before Phase 3, reads that way for all four.
- **Unparseable is `null` too**, with the recorded text kept in `recorded` and
  the reason as a limitation. A count is a whole number; a duration takes pact's
  `--ttl` units, and a bare number is seconds.
- **Changes are history.** The value is the last one set; a key set more than
  once says how many times, and `history` lists every `policy.*` row — keys pact
  does not read included — with the interval it was in force and its ledger line.
- **A trimmed ledger may have lost the first row.** Past pact's keep size, a
  limitation says an earlier row may have set the key.

The scope is the whole ledger, like `context_in_force`, not the `--since`
window: a policy set before the window is still the one in force inside it.

## What the landed branches changed

`branches` reads the repository through the `merged` rows. A row names its merge
commit, and a merge commit keeps both parents, so a branch's own work can be
recovered after the branch is deleted: its tip is the second parent, and it
forked at the merge base of the two parents.

| Figure | What it counts | Kind |
|---|---|---|
| `branches` | landed branches whose change set git could give, over those the `merged` rows name | observed |
| `pairs` | pairs of those branches | derived |
| `file_overlap_pairs` | pairs that changed a common file | derived |
| `hunk_overlap_pairs` | of those, pairs that changed common lines of it | derived |
| `dry_run_conflicts` | of the file-overlapping pairs forked from one commit, those `git merge-tree` could not merge; its coverage says how many pairs were tried | derived |
| `identical_patches` | pairs with one `git patch-id` | proxy |
| `out_of_scope_beads` | beads whose branch changed a file its manifest entry does not list; `null` without `--manifest` | derived |

These are observations. recount builds no finding and no recommendation on
them. What they do not say:

- **A shared file is not a conflict.** Over 41 pact-bench runs, 90 pairs shared
  a file; none shared lines and none failed to merge.
- **A clean dry-run merge is not a safe merge.** Two changes that merge can
  still fail together; only a verification run answers that.
- **Only landed, committed work is seen.** Uncommitted changes, branches that
  never landed and squash merges (one parent) are outside it, and lower
  `branches`' coverage; they are never counted as zero.
- **Identical text is the only duplication found.**
- **A declared file list is an estimate.** A test or a generated file outside
  it is not a fault.

The dry run writes its result into a scratch directory, not the repository.

## The validation ladder

A finding is an observation, and most never become more. pact's study names
five levels: L0 an observation, L1 the same pattern in at least 3 runs, L2 a
hypothesis with a named mechanism and a predicted change, L3 in-run evidence
for that mechanism, and L4 a validated improvement: a comparison across runs
with the metric named in advance, at least 5 runs per arm, and no guardrail
worse. Each entry of `recommendations` carries its level, `L0` or `L1`, with
the base rate behind it (`runs_with` of `runs`) and the positions of its
findings (`evidence`). Where a finding kind bears on a policy, `policy` names
the key a trial would set and the value in force: `policy.concurrency-cap` for
lease waits and retry storms, `policy.dispatch-max` for a late first activity,
`policy.merge-lag-max` for merge lag, and `null` for every other kind. It
proposes no value: choosing one is the hypothesis a person writes, which is
what makes a recommendation L2. `recount friction` never states L4. Only
[`recount experiment`](cli.md#recount-experiment) can, over runs somebody set up
as arms, and it says why whenever it does not.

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
- **A bead is pact's reading of the lease note, taken as given.** On pact's own
  ledger (no plan, checked 2026-12-09) the longest lease window reported is
  `follow-ups`, at 303h50m. It is not a bead. pact parsed it from two notes
  about filing a study's follow-ups as beads, written 12 days apart, and the
  window runs from the first to the last. With a plan it would also be counted
  as unplanned work. Read the bead ids before the durations.
- **A bead's span is its lease window, not its work.** Leases taken only to
  commit make it a lower bound. Leases held for a whole lane make it nothing of
  the kind: on megablast a director acquired three lanes' leases at once and
  released them together, so all three beads show the director's 7h51m. Close
  comes from the tracker where bd recorded it; otherwise from a handoff or the
  last release, estimates, and `closed_from` says which.
- **A merge verdict is about the merge verification command, nothing more.**
  `verified` says the command passed on the merged result; it does not say the
  work is right, finished or reviewed.
- **The ready-to-first-activity interval says what was late, never why.** A cap on concurrent agents,
  a wave boundary, the orchestrator's attention and an unwritten dependency all
  look the same in the ledger.
- **The plan is a snapshot.** Beads created after its `at` are unplanned by
  construction, and whether that is discovered scope or rework is not recorded.
- **pact's audit goes further on the ledger alone.** `retry-storm`,
  `stale-holds`, `silent-contention` and `commit-correlation` are pact's own
  checks. `friction` measures the same mechanics as durations and joins them to
  messages and transcripts; it does not replace them.

## See also

- [cli.md](cli.md#recount-friction): the flags and the JSON shape
- [limitations.md](limitations.md): where attribution, and so every per-agent figure, is weak
- [format-notes.md](format-notes.md): the transcript fields `friction` reads
- [performance.md](performance.md): the friction ceiling
