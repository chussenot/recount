# Changelog
All notable changes to this project will be documented in this file. See [conventional commits](https://www.conventionalcommits.org/) for commit guidelines.

- - -
## 0.9.0 - 2026-12-11
#### Features
- (**friction**) what the landed branches changed, pair by pair, from the merge commits - (572cce9) - Clement Hussenot
#### Miscellaneous Chores
- (**pact**) coordination log - (df1ccf8) - Clement Hussenot

- - -

## 0.8.0 - 2026-12-11
#### Features
- (**experiment**) compare runs grouped by arm on a metric named in advance - (07c294b) - Clement Hussenot
- (**friction**) recommendations carry their evidence, a level and a policy key - (d88e1ae) - Clement Hussenot
- (**friction**) a run's time to its last verified merge, and compare reads it - (831b4c6) - Clement Hussenot
#### Bug Fixes
- (**friction**) peak concurrency counts work paths, not the merge mutex - (ec2cce7) - Clement Hussenot
#### Miscellaneous Chores
- (**pact**) coordination log - (92a7cee) - Clement Hussenot

- - -

## 0.7.0 - 2026-12-11
#### Features
- (**friction**) split runs at pact run ids; plan-edges critical path with work/wait accounting - (7dcdc58) - Clement Hussenot
#### Bug Fixes
- (**testify**) read the ledger rows a finding names in a `lines` array - (9ed381e) - Clement Hussenot
#### Miscellaneous Chores
- (**pact**) coordination log - (c2ef5f7) - Clement Hussenot
- (**pact**) coordination log - (2a4e153) - Clement Hussenot

- - -

## 0.6.0 - 2026-12-10
#### Features
- (**friction**) add the policy module the report reads - (2212b86) - Clement Hussenot
- (**friction**) report the policy.* context in force - (31a1746) - Clement Hussenot
#### Miscellaneous Chores
- (**pact**) coordination log - (01a814b) - Clement Hussenot
- (**pact**) coordination log - (89abc5e) - Clement Hussenot
- Configure pact for OTEL output - (f3702f4) - Clement Hussenot

- - -

## 0.5.0 - 2026-12-10
#### Features
- (**friction**) handoffs as edges, with the receiver's read and first activity - (01618a8) - Claude, *Claude Opus 5.5*
#### Bug Fixes
- (**friction**) a stale tracker export does not make "no close" derived - (4784e2c) - Claude, *Claude Opus 5.5*
- (**friction**) compare carries every number's kind, sources and coverage - (9f7afae) - Claude, *Claude Opus 5.5*
- (**friction**) find the transcripts of worktrees a fleet has removed - (950a488) - Clement Hussenot
- (**friction**) an aborted merge attempt is not a landing - (352b80e) - Clement Hussenot
#### Documentation
- (**friction**) the freshness rule also fires on a live export; say so - (f1c8bc5) - Claude, *Claude Opus 5.5*
- (**friction**) aborted merge attempts and removed worktrees - (1ea70a6) - Clement Hussenot
#### Miscellaneous Chores
- (**pact**) coordination log - (6a7b48e) - Claude, *Claude Opus 5.5*
- (**pact**) coordination log for the Phase 1 closure - (007b8ec) - Claude, *Claude Opus 5.5*
- (**pact**) coordination log - (79e112e) - Clement Hussenot

- - -

## 0.4.1 - 2026-12-10
#### Features
- (**friction**) use pact's recorded cause and report handoff field presence - (2f71d9d) - Clement Hussenot
- (**friction**) prefer the rows pact records since phase 2 - (2fbd516) - Clement Hussenot
#### Bug Fixes
- (**friction**) phase 2 rows read as pact writes them, and a fixture that carries cause - (dd1aa21) - Clement Hussenot
#### Documentation
- (**friction**) no dispatch delay, a left row, and which pact writes the Phase 2 rows - (92c92d3) - Clement Hussenot
#### Miscellaneous Chores
- (**pact**) coordination log for the integration review - (e7a1996) - Clement Hussenot

- - -

## 0.4.0 - 2026-12-10
#### Features
- (**friction**) phase 1 execution intelligence - (556fe70) - Clement Hussenot
- <span style="background-color: #d73a49; color: white; padding: 2px 6px; border-radius: 3px; font-weight: bold; font-size: 0.85em;">BREAKING</span>(**friction**) phase 0 evidence integrity for pact 0.18 ledgers - (31ea620) - Clement Hussenot
#### Bug Fixes
- (**friction**) keep unknowns unknown in compare, tokens and attempt signals - (00dc945) - Clement Hussenot
#### Tests
- (**claude_code**) sample only settled transcripts from the live corpus - (c0d45c7) - Clement Hussenot
- (**worktree**) assert the observed directory names, not this machine's - (b37ba23) - Clement Hussenot
#### Miscellaneous Chores
- (**pact**) ignore pact runtime state - (47463f8) - Clement Hussenot

- - -

## 0.3.0 - 2026-12-09

recount 0.2.0 answered *who did this, and why*. 0.3.0 adds the other question
a fleet's owner asks afterwards: **where did the time go?** It also stops a
keyed answer from claiming more than a shared session can prove, and ships as a
prebuilt binary through mise.

### `recount friction`: where a fleet's time went

`recount friction` reads the pact ledger, the message store, read receipts and,
where present, Claude Code transcripts. It reports what slowed the fleet down:

- lease waits and retry storms;
- expired and displaced holds;
- mail read after its reader had stopped;
- failed and blindly retried tool calls;
- work done twice;
- files re-read after a compaction.

It gives **no score**. Every finding carries:

- the lines it was read from;
- a confidence: CONFIRMED, STRONG_INDICATION or POSSIBLE;
- a duration that is *measured*, *estimated* or *unknown*, never zero-filled.

A gap between transcript lines is never classified as waste or as reasoning,
because nothing on disk says which it was. When the ledger and a transcript see
the same wait, it is counted once.

### Orchestrated fleets, per bead and per wave

The first real fleets this was pointed at ran under one orchestrator that leased
on behalf of its sub-agents. That files every hold under one name, so per-agent
friction cannot tell the work apart. When `.pact/plan.json` exists, friction now
reads it (edges, waves, gates) alongside each row's `bead` and `worktree` and
each handoff's `thread`. From those it builds a row per bead and per wave:

- start;
- close, from the first handoff or else the last release;
- first merge through the merge mutex;
- readiness, from plan edges and handoff threads;
- an estimated critical path.

New findings in category `orchestration`:

- `dispatch-delay`, net of any silence across the whole fleet;
- `started-before-dependency`;
- `merge-lag`;
- `remerge`;
- `unplanned-work`;
- `shared-identity`;
- `self-refusal`.

A refusal of a lease the agent itself held is now a `self-refusal` only, not
also a wait on a peer. A refusal row with no holder field takes the holder from
its note.

Checked against two pact 0.17.0 ledgers from one 11-hour, two-repository build
(2,189 rows):

- 135 of the 251 beads seen were not in the plan;
- 53 beads waited 10 minutes or more for dispatch or merge;
- one orchestrator identity wrote rows from 73 worktrees.

None of that was visible per agent.

### Keyed answers on a shared session are leads

pact 0.11.0's `harness_session` keys an event to its transcript. But a sub-agent
inherits its parent's session id, so a row carrying only a session cannot prove
that a top-level agent wrote it. When the ledger shows more than one agent
writing session-only rows under the same session, the keyed answer is now a
**lead**:

- same file, still keyed;
- not confident, exit 1;
- transcript withheld;
- the evidence names the agents.

recount's own ledger trips this: 36 rows now answer as leads.

`testify` reads a single finding object as one finding rather than as an empty
audit that exits 0. JSON that cannot hold a finding is a hard error instead of a
clean audit.

### Installing and building

- **Prebuilt binary through mise.** `mise use -g github:chussenot/recount`
  installs the static binary with no Rust toolchain ([install.md](docs/install.md)).
- **Release tooling.**
  - `cog bump` now sets `Cargo.toml` and `Cargo.lock` itself, through a
    pre-bump hook.
  - cocogitto is pinned at 7.0.0.
  - The release smoke test reads its command list from `docs/cli.md`.
- **Build cache.** Builds go through the mbx build cache, locally and in cloud
  sessions.

#### Features
- (**friction**) read plan.json and diagnose orchestrated fleets per bead - (da16bb3) - Claude, *Claude Opus 5.5*
- (**friction**) agent execution and friction analytics - (4ee2a00) - Claude, *Claude Opus 5.5*
#### Bug Fixes
- (**friction**) start the bead critical path at a bead with a dependency - (557ecf6) - Claude, *Claude Opus 5.5*
- keyed lead on contested sessions, testify input shapes, release smoke list - (974e1f1) - Claude, *Claude Opus 5.5*
#### Documentation
- (**install**) install the prebuilt binary through mise - (667360f) - Claude, *Claude Opus 5.5*
- point version references at 0.3.0 - (a0b6e08) - Claude, *Claude Opus 5.5*
- audit, drift, validate and author pass with microsoft/hve-core's documentation skill - (9fee364) - Claude, *Claude Opus 5.5*
- align join, worked example, install and development with 0.2.0 - (dd0eb8c) - Claude, *Claude Opus 5.5*
- README keeps only the why; how moves to docs/ and is checked against the code - (3849447) - Claude, *Claude Opus 5.5*
#### Build system
- (**deps**) bump the cargo-minor-and-patch group across 1 directory with 3 updates - (b9fa990) - dependabot[bot]
- (**deps**) bump Swatinem/rust-cache - (6adbd19) - dependabot[bot]
- (**deps**) bump the cargo-minor-and-patch group across 1 directory with 3 updates - (b0b4906) - dependabot[bot]
- (**deps**) bump actions/download-artifact from 8.0.1 to 8.0.2 - (5aeb731) - dependabot[bot]
- (**deps**) bump actions/upload-artifact from 7.0.1 to 7.0.2 - (dcf595e) - dependabot[bot]
- (**deps**) bump Swatinem/rust-cache - (c46657a) - dependabot[bot]
- (**deps**) bump actions/attest-build-provenance from 4.1.1 to 4.2.2 - (979ab61) - dependabot[bot]
- cache Rust compiles with mbx (mr boxington), locally and in cloud sessions - (e3df11e) - Claude, *Claude Opus 5.5*
#### Miscellaneous Chores
- (**orchestration**) final checkpoint and audit export for v0.2.0 - (6975d07) - Clement HUSSENOT-DESENONGES
- (**pact**) checkpoint the lease log after the install docs - (8681429) - Claude, *Claude Opus 5.5*
- (**release**) make cog bump cut a complete 0.3.0, and record which pact it reads - (cea03cf) - Claude, *Claude Opus 5.5*

- - -

## 0.2.0 - 2026-08-20

recount now consumes pact 0.11.0's attribution chain, and — having built the
tooling to interrogate coordination ledgers — was pointed at four of them,
including its own. It found more wrong with itself than with anything else it
was auditing. Both halves are below, because the second half is the one that
changed the software.

### An event can now name its transcript

pact 0.11.0 stamps `harness`, `model`, `harness_session`, `harness_subagent`
and `branch` on every event. Where a `harness_subagent` is present, recount
resolves the transcript by **filename** — one path join and one `stat` — and
reports it as an **identity rather than a score**:

    tier keyed · no score, and none is missing: the event named this transcript

`Tier` is an enum whose keyed arm holds no `f64`, so a caller cannot print a
confidence for an identity even by accident. In JSON a keyed answer writes
`{"tier":"keyed","confidence":null}` — an explicit null, so a script
thresholding `.confidence` fails loudly instead of quietly ranking an identity
against a guess. A top-level agent, which has a session and is nobody's
subagent, keys to its own session transcript by the same mechanism.

`recount testify` closes the loop: `pact audit --json | recount testify` takes
findings in and emits them annotated with testimony and its tier.

`at` and `explain` print the whole chain, with `model` marked `(declared)`
because `PACT_MODEL` is what the spawner *asked for*, not what answered.
Against what the session actually recorded there are three verdicts, not two:
`agrees`, `differs`, and **`switched`** — folding a mid-run model change into
`agrees` would hide it, folding it into `differs` would accuse an agent that
obeyed its declaration.

### What it found when pointed at itself

Across pact, quern, millrace and arkanoid, the **topological tier scored one
correct match out of thirteen verifiable ones — and printed `CONFIDENT`.**
Eighteen of pact's forty-five stale-hold findings collapsed onto a single
thirteen-day, 14,129-turn session that overlaps every window and mentions every
agent.

Two independent readers then misdiagnosed the cause, both from a *true*
evidence sentence that reported the session's span — because the span was what
the scorer looked at. Three things were wrong and all three are fixed:

- **Overlap now means a turn inside the window**, not a span that straddles it.
  `Match` carries the turns it found, so a scored answer with an empty window is
  now unrepresentable rather than merely unlikely.
- **The repo root names no one.** Resolving `invoked_from: main` to the main
  checkout no longer counts as the chain discriminating, however few candidates
  happen to sit there. `sessions` already told users this; the join now agrees.
- **A mention-decided answer is a LEAD, not a confident answer**, and says so in
  words rather than leaving it to be inferred from a number.

The cost, stated plainly: **48 previously-confident answers across pact and
quern are now leads.** Every candidate is still found, scored and printed with
its evidence — nothing is hidden, and no refusal changed. The release answers
fewer questions and lies about none of them.

### Also

Agents can discover their own transcript id (`docs/format-notes.md` §10), by a
marker grep with a one-match guard. The obvious alternative — newest file by
mtime — was tested with two agents spawned simultaneously and **each resolved to
the other's transcript**; it must never ship, because an absent id is honest and
a wrong one is a corrupted attribution chain that looks correct.

`docs/session-learnings.md` records what the older ledgers actually said, and
seven findings are filed in the pact repo. All three behavioural questions this
run set out to answer were answered by killing their premise — most notably,
the red-master rule agents were thought to have defied was committed
thirty-eight minutes after the agent it concerns had already parked.

#### Bug Fixes
- **(explain)** print the attribution chain once, in at's header only - (384bf08) - Clement HUSSENOT-DESENONGES
- **(explain)** fill the new Event fields in a test literal - (1079303) - Clement HUSSENOT-DESENONGES
- **(join)** the repo root names no one, and a mention-decided answer is a lead - (719bede) - Clement HUSSENOT-DESENONGES
- **(join)** time overlap means a turn in the window, not a span that straddles it - (6072606) - Clement HUSSENOT-DESENONGES
#### Documentation
- **(cli)** the chain header, the tier field and the model comparison - (4c8ca93) - Clement HUSSENOT-DESENONGES
- **(format-notes)** record whether a subagent can learn its own transcript id - (ff4bf1f) - Clement HUSSENOT-DESENONGES
- **(join,connectors)** the keyed tier, and what it does not fix - (9249959) - Clement HUSSENOT-DESENONGES
- **(learnings)** turn recount on four older ledgers, and on itself - (ac1e19c) - Clement HUSSENOT-DESENONGES
- **(model)** a top-level row keys on harness_session alone - (a8c2c98) - Clement HUSSENOT-DESENONGES
- remove the third-party credit from the documentation - (b3f9d9e) - Clement HUSSENOT-DESENONGES
#### Features
- **(at)** the testimony header names the whole chain, and checks the model - (d889b50) - Clement HUSSENOT-DESENONGES
- **(claude_code)** key a transcript by subagent id, and report the model it recorded - (49080eb) - Clement HUSSENOT-DESENONGES
- **(explain)** pass the event's attribution chain into the join - (b67bc92) - Clement HUSSENOT-DESENONGES
- **(explain)** pass the event's attribution chain into the join - (0651f39) - Clement HUSSENOT-DESENONGES
- **(join)** key a top-level agent to its own session transcript - (d94acd2) - Clement HUSSENOT-DESENONGES
- **(join)** a keyed tier above the topological ladder - (4a2e5e2) - Clement HUSSENOT-DESENONGES
- **(model)** a confidence tier, so an answer says how it was reached - (395603e) - Clement HUSSENOT-DESENONGES
- **(pact_events)** carry pact 0.11.0's attribution chain on Event - (60fb8fd) - Clement HUSSENOT-DESENONGES
- **(sessions)** a known identity is not a guess - (6854cb5) - Clement HUSSENOT-DESENONGES
- **(testify)** an audit finding in, the reason why out - (963bb60) - Clement HUSSENOT-DESENONGES
#### Miscellaneous Chores
- **(model,at,claude_code)** the minimum to keep the tree green on Tier - (e05bf96) - Clement HUSSENOT-DESENONGES
- **(orchestration)** checkpoint before the honesty2 barrier - (0f23381) - Clement HUSSENOT-DESENONGES
- **(orchestration)** checkpoint before the overlapfix barrier - (daa1d8b) - Clement HUSSENOT-DESENONGES
- **(orchestration)** checkpoint before the phase-3 barrier - (6237d2b) - Clement HUSSENOT-DESENONGES
- **(orchestration)** checkpoint before the wave-5 barrier - (c7aea9f) - Clement HUSSENOT-DESENONGES
- **(orchestration)** checkpoint ledger after wave 4 - (7929c23) - Clement HUSSENOT-DESENONGES
- **(orchestration)** checkpoint before the wave-4 barrier - (09607d5) - Clement HUSSENOT-DESENONGES
- **(orchestration)** checkpoint ledger after wave 3 - (6a78562) - Clement HUSSENOT-DESENONGES
- **(orchestration)** checkpoint before the wave-3 barrier - (cadea2f) - Clement HUSSENOT-DESENONGES
- **(orchestration)** checkpoint ledger after wave 2 - (6c412a7) - Clement HUSSENOT-DESENONGES
- **(orchestration)** checkpoint before the wave-2 barrier - (b6dd794) - Clement HUSSENOT-DESENONGES
- **(orchestration)** checkpoint ledger after wave 1 - (e88db8b) - Clement HUSSENOT-DESENONGES
- **(orchestration)** checkpoint before the wave-1 barrier - (8a727e8) - Clement HUSSENOT-DESENONGES
- **(orchestration)** checkpoint ledger before wave 1 - (3296219) - Clement HUSSENOT-DESENONGES
#### Tests
- **(fixtures)** keyed tree, model transcripts, canned audits, keyed bench - (aedb57d) - Clement HUSSENOT-DESENONGES

- - -
## 0.1.0 - 2026-08-19
#### Continuous Integration
- add the release pipeline and dependabot, adapted from pact - (9df6849) - Clement HUSSENOT-DESENONGES
#### Documentation
- restructure around why, and add the gate that keeps it honest - (0481175) - Clement HUSSENOT-DESENONGES
#### Features
- **(cli)** add `completion`, deepen --help, and reconcile the docs with both - (4a43241) - Clement HUSSENOT-DESENONGES
#### Miscellaneous Chores
- **(agents)** add the cli-surface-auditor, ported from pact - (457a254) - Clement HUSSENOT-DESENONGES

- - -
## 0.0.1 - 2026-08-19
#### Bug Fixes
- **(at)** set declined on the test fixture so recount-hwk.45 can land - (2bad33b) - Clement HUSSENOT-DESENONGES
- **(connector)** claim by recognition, apply the window once in discover_all - (751fe10) - Clement HUSSENOT-DESENONGES
- **(integration)** one connector per path, one --json contract, cwd as a set - (7b589b1) - Clement HUSSENOT-DESENONGES
- **(model)** a line we declined is not a line that was damaged - (1b64216) - Clement HUSSENOT-DESENONGES
- **(orchestration)** refuse to close a worktree whose branch is unmerged - (0d69a96) - Clement HUSSENOT-DESENONGES
#### Build system
- add mise tasks for build, test, lint, bench, install and check - (e65a4c3) - Clement HUSSENOT-DESENONGES
#### Continuous Integration
- enforce fmt, clippy -D warnings and test on every push - (90540df) - Clement HUSSENOT-DESENONGES
#### Documentation
- **(format-notes)** reconcile the observations with the shipped connector - (ddbb742) - Clement HUSSENOT-DESENONGES
- **(format-notes)** empirical ~/.claude/projects layout observed 2026-08-19 - (e13629b) - Clement HUSSENOT-DESENONGES
- **(worked-example)** replay this repo's own ledger, right answer and wrong one - (f9ec523) - Clement HUSSENOT-DESENONGES
- README — the refusals are the feature - (5196e98) - Clement HUSSENOT-DESENONGES
- commit the recount spec verbatim as the fleet contract - (26121d6) - Clement HUSSENOT-DESENONGES
#### Features
- **(at)** resolve the session driving an identity, or refuse with a reason - (b1181ee) - Clement HUSSENOT-DESENONGES
- **(connector)** claude_code, implementing the observed session format - (7a0750e) - Clement HUSSENOT-DESENONGES
- **(connector)** best-effort generic_jsonl reader - (1c19e18) - Clement HUSSENOT-DESENONGES
- **(connector)** fill in the registry and the candidate walk - (4924322) - Clement HUSSENOT-DESENONGES
- **(doctor)** report connector roots, session counts, tallies and join-readiness - (de58cd1) - Clement HUSSENOT-DESENONGES
- **(explain)** one command from a ledger finding to the agent's own words - (d30e185) - Clement HUSSENOT-DESENONGES
- **(grep)** case-insensitive substring hits with their coordinates - (6f87962) - Clement HUSSENOT-DESENONGES
- **(join)** topological scoring with degeneracy detection - (7016abb) - Clement HUSSENOT-DESENONGES
- **(pact_events)** tolerant reader for .pact/events.jsonl - (0969080) - Clement HUSSENOT-DESENONGES
- **(prune)** mtime lower-bound windowing that skips files unopened - (4c103d7) - Clement HUSSENOT-DESENONGES
- **(sessions)** list a repo's transcripts with fleet-identity guesses - (907e83d) - Clement HUSSENOT-DESENONGES
- **(skeleton)** declare the module tree and the whole CLI surface - (42e293a) - Clement HUSSENOT-DESENONGES
- **(worktree)** resolve --repo to its encoded session directories - (1c0db50) - Clement HUSSENOT-DESENONGES
#### Miscellaneous Chores
- **(orchestration)** final checkpoint and audit export - (c8aea86) - Clement HUSSENOT-DESENONGES
- **(orchestration)** checkpoint coordination logs after wave 7 - (afb82b9) - Clement HUSSENOT-DESENONGES
- **(orchestration)** checkpoint coordination logs after wave 6 - (28243c9) - Clement HUSSENOT-DESENONGES
- **(orchestration)** checkpoint plan before the wave-6 barrier - (d72e7ff) - Clement HUSSENOT-DESENONGES
- **(orchestration)** checkpoint coordination logs after wave 4 - (4685e58) - Clement HUSSENOT-DESENONGES
- **(orchestration)** checkpoint coordination logs after wave 3 - (3e6faa9) - Clement HUSSENOT-DESENONGES
- **(orchestration)** checkpoint coordination logs after wave 2 - (ef6146f) - Clement HUSSENOT-DESENONGES
- **(orchestration)** checkpoint coordination logs after wave 1 - (a89928c) - Clement HUSSENOT-DESENONGES
- **(orchestration)** checkpoint coordination logs after wave 0 - (0a45d62) - Clement HUSSENOT-DESENONGES
- **(orchestration)** add the wave helper the orchestrator lands branches with - (36b976c) - Clement HUSSENOT-DESENONGES
- **(pact)** sync the coordination protocol block - (dc5922e) - Clement HUSSENOT-DESENONGES
- track Cargo.lock - (095df2f) - Clement HUSSENOT-DESENONGES
- ignore agent worktrees under wt/ - (b366a16) - Clement HUSSENOT-DESENONGES
- scaffold cargo crate, beads store, and pact protocol - (499a019) - Clement HUSSENOT-DESENONGES
- Setup - (9c22ac7) - Clement HUSSENOT-DESENONGES
- Root commit - (f86b159) - Clement HUSSENOT-DESENONGES
#### Performance Improvements
- **(grep)** meet the spec's 2s ceiling by removing two redundant passes - (6db3268) - Clement HUSSENOT-DESENONGES
#### Tests
- **(bench)** the two ceilings the spec puts on at and grep - (ebaef30) - Clement HUSSENOT-DESENONGES
- **(degradation)** every command against events with no sessions - (a52d2e0) - Clement HUSSENOT-DESENONGES
- **(fixtures)** a known join, and the pruned worktree at must refuse - (57b53af) - Clement HUSSENOT-DESENONGES

- - -

Changelog generated by [cocogitto](https://github.com/cocogitto/cocogitto).