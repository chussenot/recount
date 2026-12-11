# CLI reference

Every command, every flag, every exit code, every `--json` shape. This is the
page to look things up in; [../README.md](../README.md) is the page that says
why any of it is shaped this way.

Verified against `recount 0.3.0`. `scripts/check-docs.sh` compares the
`Commands` block below against the built binary in both directions, so a flag
that is missing here, or offered here and rejected by the parser, fails the
build.

## Exit codes

| code | meaning |
|---:|---|
| 0 | answered |
| 1 | no confident match (`at`, `explain`, `testify`), or a hard error |
| 2 | usage error from the parser (clap) |

**A refusal is an answer, not a failure.** `at`, `explain` and `testify` exit 1
when they decline to name a session, and they print the reason and the evidence while
doing it. A caller that treats exit 1 as an error has it backwards: the tool
exists because a confident wrong answer is worse than a scored one, and exit 1
is where the scoring shows. Distinguish the two cases by the payload — under
`--json`, `outcome` is `"low_confidence"` or `"refused"` for a reasoned
non-answer, and a hard error writes a single `recount: …` line to stderr with
no document at all.

`doctor` is the exception with the opposite bias: it **always exits 0**, on
every input, including a `--repo` that is not a git repository or does not
exist. Everything it finds is reported as a finding rather than raised. A
doctor that exits non-zero gets wrapped in `|| true` by every script that calls
it, and then its exit code means nothing. The machine-readable verdict is
`.join_readiness.ready`.

`friction` exits 0 whenever the analysis ran, whatever it found — friction is a
report, not a verdict, and a fleet with no findings is an answer. It exits 1
only on a hard error (`--repo` is not a git repository).

## The `--json` contract

`--json` is a global flag; it is accepted before or after the subcommand.

| mode | stdout | stderr |
|---|---|---|
| with `--json` | exactly one JSON document | the human digest, second |
| without | the human digest, alone | nothing |

Both streams always carry the same answer, and the digest is byte-identical
between the two modes: `tests/degradation.rs` asserts `json.stderr ==
plain.stdout` for every command against every hostile tree it builds. That is a
stronger statement than "both modes work" — it means adding a fact to one
stream cannot silently skip the other.

Every document is the same envelope: `{"command": …, "schema": 1, …payload}`.
`schema` bumps only when a field changes meaning or disappears; added fields do
not bump it, so a reader must ignore what it does not recognise.

Never half a document: on a hard error the JSON document is not written at all,
rather than truncated. A partial document that parses is worse than none.

**`completion` is the one deviation.** The spec's rule is "all `--json`; human
digest second", and `completion` does not follow it: its output is a shell
program, and a digest printed beside it on the same run would be sourced as
code by the very redirect the command is designed for. `--json` is therefore
accepted and ignored there — the script goes to stdout alone, byte-identical
with and without the flag, and stderr stays empty. This deviation is recorded
in [architecture.md](architecture.md#departures-from-the-spec) rather than
patched into `spec.md`, which is treated as frozen.

## Commands

Eight subcommands. `--json` is global and works on all of them.

### `recount sessions`

```text
recount sessions --repo <PATH> [--since <WHEN>] [--until <WHEN>] [--json]
```

Sessions whose cwd resolves into the repo or its worktrees, each with a
fleet identity attached — *stated* where the repo's ledger names the
transcript, *guessed* everywhere else. `--repo` is required and is resolved to
the encoded session directories of the repo and its worktrees before any file
is opened.

`--since` and `--until` take RFC 3339 (`2026-08-19T07:13:57Z`) or a duration
ago (`2h`, `1d`). Only `--since` prunes files unopened: transcripts are
append-only, so mtime bounds the *last* turn and never the first — see
[performance.md](performance.md).

The key is `fleet_identity`, and its `tier` says which kind of answer it is.
`keyed` means pact's ledger stamped this transcript's id on an event
(`harness_subagent`), so the identity is stated rather than inferred: the
evidence names the `.pact/events.jsonl` line that says so, and `confidence` is
`null`, because there is no number to give. `topological` is the guess it
always was, with the score it always had. `agent` is never null on a keyed
row — the ledger named it — and may be null on a topological one; `evidence`
is never empty, and when the agent is null the evidence says why it could not
be told, which is itself the answer. Only a subagent transcript
(`agent-<id>.jsonl`) can be keyed here, because the id is read off the
filename. A ledger that names two different agents for one transcript is not a
statement of identity: that row stays `topological`, with a `keyed` evidence
line saying the ledger contradicted itself. See [join.md](join.md).

Most sessions are `topological` and that is the expected result — pact only
began stamping the chain in 0.11.0, and no later version can key a row written
before it.

> **Changed in 0.2.0** (`schema` 1 → 2): the key was `fleet_identity_guess`
> and carried a bare `confidence`. A stated fact under a key called *guess*
> would be the same error this output exists to avoid, so it was renamed and
> the tier added. Readers that thresholded `confidence` must handle `null`.

### `recount at`

```text
recount at --repo <PATH> --agent <NAME> --ts <RFC3339> [--window <DURATION>] [--json]
```

Resolve the session driving a fleet identity at a moment, and print the
transcript window around it. `--agent` is the identity as it appears in the
pact ledger; `--ts` is RFC 3339. `--window` is the **half-width** either side
of `--ts`, default `5m`, so the default window is ten minutes wide. A
duration is `30s`, `45m`, `2h`, `1d`, `2w`, or a bare number of seconds.

Three outcomes behind two exit codes:

| `outcome` | exit | printed |
|---|---:|---|
| `match` | 0 | session, tier, evidence, transcript window |
| `low_confidence` | 1 | session, tier, evidence — no transcript |
| `refused` | 1 | the reason and its detail |

Every answer names **which tier** produced it. `tier keyed` means the event
named its own transcript and it was found by one path join and one `stat` —
there is no confidence beside it and none is missing. `tier topological ·
confidence 0.95 · threshold 0.50` is the scored ladder, against `threshold`. See
[join.md](join.md).

The three refusals are not interchangeable: `no cwd match` sends you to the
topology, `no overlap` to the clock, and `no keyed transcript` to the transcript
store — an event that named a file which is not on disk was either pruned or
written on another machine.

`low_confidence` prints the candidate on purpose: both structural gates passed,
and what fell short was either the arithmetic or the chain itself — a *lead*,
where the chain could not tell this session from its siblings and only the
transcript mention picked it out, so no score it reaches counts (see `lead`
under [JSON shapes](#at-and-explain)). A keyed answer can be a lead too, from
`explain` or `testify`: the event named a top-level transcript, but the ledger
records more than one agent writing session-only rows under that session, so
the file is the session's and may not be this agent's. Either way that evidence is what tells an
auditor where to look next. It withholds the *transcript* on purpose too —
under a topology where every session in the repo overlaps every moment, a
non-confident candidate's transcript is *a* transcript, not *the* one, and
printing it under a heading that reads like testimony is exactly the
misdiagnosis recount was built to prevent. The path is printed, so
`recount grep` is one command away for a reader who decides the evidence
justifies it.

`refused` prints no candidate, also on purpose: the chain produced nobody to
score.

#### The chain header

Run through [`recount explain`](#recount-explain), which is the only command
that has an event, `at` prints what pact 0.11.0 stamped on that event before it
prints its own answer:

```text
  chain    what pact stamped on the event itself
    harness           claude-code
    model             claude-opus-5 (declared — the PACT_MODEL the spawner asked for, …)
    harness_session   cd7c75eb-c39f-4be4-92ae-29efda5d7d69
    harness_subagent  aaadf026f08b25971
    branch            wt/joinkeyed
```

All five links are printed, absent ones as `—`: which link a ledger could not
stamp is a fact about the ledger. A plain `recount at` has no event and prints
no header at all.

**`(declared)` is not decoration.** `model` is `PACT_MODEL` — what the spawner
*asked for*. It is not evidence that any model answered, and the two come apart.

#### Declared model versus recorded model

When the event declares a model *and* the answering transcript recorded one,
`at` prints one line comparing them:

| verdict | line | means |
|---|---|---|
| `agrees` | `declared X, session records X — they agree` | every value the transcript recorded is the declared model |
| `switched` | `declared X, session records X, then Y — the run SWITCHED model mid-transcript` | the declaration held for part of the run and something changed the model under it |
| `differs` | `declared X, session records Y — ORCHESTRATION DRIFT` | the declared model is not in the transcript at all |

`switched` is its own verdict rather than a footnote on either neighbour: a
transcript honestly holds more than one model (a session can change model
part-way through), so folding it into `agrees` would hide the switch and folding
it into `differs` would accuse an agent that was obeying its declaration. The
recorded values are ordered most-frequent-first, **not chronologically**.

A trailing release date is not a difference: `claude-haiku-4-5-20251001` and a
declared `claude-haiku-4-5` agree. `<synthetic>` — the stub Claude Code writes
on its own API-error records — is never a recorded model, so an agent that was
merely rate-limited is never reported as drift.

The comparison is **silent**, never an error, whenever it cannot be made: no
declared model, no recorded model, a connector that reads none, or a match below
the threshold — the recorded model of a session that is not confidently this
agent's would be an accusation dressed as a finding.

### `recount grep`

```text
recount grep <NEEDLE> --repo <PATH> [--agent <NAME>] [--since <WHEN>] [--until <WHEN>] [--json]
```

Case-insensitive substring hits with their coordinates: session, line, ts,
role, snippet. Not a regex, by design — the README's refusals list "no fuzzy
search" as a feature, and there is no flag to turn it into one.

`--agent` restricts to sessions attributed to that fleet identity; sessions
whose identity could not be guessed are reported separately rather than
silently dropped. An empty needle is the one input `grep` refuses (exit 1):
every line contains the empty string, so that is not a search. No hits is exit
0, not an error.

### `recount explain`

```text
recount explain --repo <PATH> (--event-line <N> | --event-id <ID>) [--window <DURATION>] [--json]
```

Read one event out of `.pact/events.jsonl` and run `at` on it: one command from
an audit finding to the agent's own words. `--event-line` is 1-based over
*physical* lines, so `--event-line 5` is the line `sed -n 5p` shows, whether or
not line 5 parsed. A line past the end is a hard error naming the ledger's
length, exit 1. So are line 0, a line that did not parse, and a repo with no
`.pact/events.jsonl` at all — the last named as a missing ledger rather than as
"the ledger has 0 lines", which would send you looking for a truncated file.

`--event-id` names the row by the `id` pact stamps on rows it writes since its
Phase 2 release; a unique prefix of 6 characters or more will do. An id survives
the trim that renumbers every line past 5000, so prefer it where the row has
one. The header says which reference was used, and `(positional: no id)` for a
row written before ids existed. A prefix shorter than 6, unknown, or matching
several rows is an error, exit 1.

`explain` resolves more than `at` can from the command line, because it is the
only command that reads an event. The row carries the worktree it was invoked
from and any bead id in its `detail` — signals `at` has no flags for — and, on a
pact 0.11.0 ledger, the whole attribution chain: `harness`, `model`,
`harness_session`, `harness_subagent`, `branch`. The two harness ids are not
signals to score at all. They *name* the transcript, which is the keyed tier: a
path join and a `stat`, no cwd, no clock, no number. **The keyed tier is
reachable only through `explain`**, because no `at` flag can name a transcript.

The chain is also what makes the [declared-versus-recorded model
comparison](#declared-model-versus-recorded-model) possible, and `at` prints
both under its own header.

Exit codes are inherited from `at` unchanged, and so is the JSON envelope: the
document says `"command": "at"`, with the explain header appearing only in the
digest.

### `recount testify`

```text
recount testify --repo <PATH> [--file <PATH>] [--window <DURATION>] [--json]
```

Read a `pact audit --json` document from **stdin** or `--file`, and for every
finding that carries an agent and a timestamp, run the join and attach the
transcript window and the tier that produced it. This is the line the whole
release exists to make possible:

```bash
pact audit --check double-win --json | recount testify --repo .
```

`--repo` is the repository whose sessions — and whose `.pact/events.jsonl` —
the findings are joined against. Inside a worktree that ledger is a stale git
copy, so point `--repo` at the main checkout. `--window` is the half-width
either side of each finding's own moment, default `5m`, exactly as on
[`recount at`](#recount-at).

**It annotates; it does not summarise.** Every finding comes back out verbatim
under `finding`, with the testimony beside it, so `testify` is a stage in a
pipeline rather than the end of one: whatever the caller was going to do with
`pact audit --json` it can still do.

#### What counts as a finding

pact's audit document has no `findings` key. Each check writes its own array —
`double_wins`, `stale_holds`, `topology_mismatches`, twelve of them today — and
the element shapes differ per check. So the reader is structural, not
schematic:

- every top-level array is a finding list **except** the four statistics arrays
  `agents`, `annotations`, `per_agent` and `top_contended`;
- inside an element the agent and the moment are found by *name shape* —
  `agent`, `*_agent`, plus the aliases pact's own structs use (`incoming_agent`,
  `refused_agent`, `acquired_by`, `released_by`, `holder`, `author`); `at`,
  `*_at`, `since`;
- a positive `line`, or any `*_line` (`incoming_line`, `opened_line` and
  `since_line` first), is taken as a ledger line, which is
  how a finding reaches the whole attribution chain and, with it, the **keyed
  tier** — see [join.md](join.md). A finding with no such field that names its
  rows in an array (`lines`, or any `*_lines`, as retry-storm's elements do)
  gives the first of those rows written by the finding's own agent.

A check pact adds tomorrow is testified without a change to recount. A bare
JSON array is read as a findings list too, which is what `jq '.stale_holds'`
hands over, under the check name `"findings"`. So is a single finding object —
what `jq '.stale_holds[0]'` hands over — under `"finding"`. An object counts as
one finding when it carries an agent and a moment, or when it holds no array at
all; otherwise it is an audit document and its arrays are the checks. (Before
this was written down, a single finding object read as an empty audit and exited
0.)

`opened_at` beats `closed_at` deliberately: the moment worth reading a
transcript around is when the agent *took* the lease, not when the sweep closed
it.

#### Findings with nobody in them

A topology mismatch names a checkout, not an agent, and carries no moment. It
is a real finding and it is **not** an error: it is passed through untouched
and counted under `passed_through`. Nothing was asked of the join, so nothing
is reported as unanswered.

#### Exit codes

| | |
|---:|---|
| 0 | every finding that could be testified was — **including an empty findings set**, because a clean audit is not a failure |
| 1 | some finding had an agent and a moment and still got no confident match. `untestified` lists exactly which, and why, on both streams |

Malformed input is neither: it is a hard error, one sentence on stderr and no
document at all. That includes JSON that cannot hold a finding — a number, a
string, a boolean, `null` — which used to read as a clean audit and exit 0.

A candidate that is not confident — below the bar, or a lead — counts as
untestified and is printed with its evidence and **without** its transcript,
for the reason [`at`](#recount-at) withholds it: a guess under a heading that reads like
testimony is the misdiagnosis recount was built to prevent.

The declared-versus-recorded [model comparison](#declared-model-versus-recorded-model)
is not run here. `testify` prints the ledger line each finding came from, and
`recount explain --event-line <N>` is one command away for a finding worth that
much attention.

### `recount doctor`

```text
recount doctor [--repo <PATH>] [--json]
```

Connector roots, session counts, declined-versus-damaged tallies, and both
join-readiness questions: is there a ledger, are the worktrees still alive.
`--repo` defaults to `.` rather than being required, because the spec writes
`recount doctor` bare.

`declined` and `parse_failures` are separate counters and the distinction is
load-bearing. `doctor` once reported 12 declined lines as *"those transcripts
are damaged"* on a corpus with zero corruption — a line over the size cap, or
of a shape a connector does not take, is a line recount **chose** not to read,
not a broken one. See [connectors.md](connectors.md).

Always exits 0. See [Exit codes](#exit-codes).

### `recount friction`

```text
recount friction --repo <PATH> [--since <WHEN>] [--until <WHEN>] [--agent <NAME>]
                 [--category <CATEGORY>]... [--gap <DURATION>] [--timeline] [--manifest <PATH>] [--json]
recount friction --compare <A_JSON> <B_JSON> [--json]
```

Where a pact execution lost time: waits, coordination overhead, tool failures,
rework, context re-reads and orchestration, each finding with its evidence, a
confidence and a time account that keeps measured, estimated and unknown apart.
Reads the ledger, `.pact/messages.jsonl`, the read receipts in `.pact/read/` and
`.pact/plan.json` where they exist, and every transcript attributed to the repo exactly as [`sessions`](#recount-sessions)
attributes it. [friction.md](friction.md) explains every detector, what each
input's absence costs, and what was found on real fleets.

- `--since` / `--until` bound the ledger rows, messages and tool calls analysed.
  An agent's last activity is still taken from the whole record, so a window
  edge never manufactures an agent that "exited".
- `--agent <NAME>` reports only findings about that agent and only its row of the
  per-agent table. The analysis itself is unfiltered: a wait is still measured
  from both agents' rows.
- `--category <CATEGORY>`, repeatable: `waiting`, `coordination`, `tool`,
  `rework`, `context`, `orchestration`.
- `--gap <DURATION>`, default `2h`: the ledger silence that splits two runs, the
  silence that ends an active stretch of a transcript, and the fleet-wide pause
  left out of the interval from a bead being ready to its first observed activity. A committed ledger holds months of runs;
  wall-clock time only means something inside one.
- `--timeline` adds each run's chronology: agents' first and last rows and every
  finding, in time order.
- `--manifest <PATH>` gives a plan manifest (JSON lines with `id` and `files`,
  the file `pact plan next --manifest` reads). With it, `branches` compares each
  bead's declared files with what its branch changed; without it that figure is
  `null`. A manifest that cannot be read leaves it `null` and says why in
  `branches.note`.
- `--compare <A_JSON> <B_JSON>` reads no repository: it puts two saved
  `recount friction --json` exports side by side on a fixed list of metric keys
  (runs, findings, plan beads, merges and outcomes, closure coverage, tokens,
  summed lease and transcript time per agent) and prints `a`, `b` and `b − a`
  for each. A value either export could not state stays `null`, and so does its
  delta. Every side carries the evidence behind its number: `kind`, `sources`
  and `coverage`, copied from the figure where the export states one (closure
  coverage, tokens, and each outcome count from `plan.outcome_figures`) and
  fixed by the key's definition otherwise (a count of ledger rows is `derived`
  from the `ledger`; a per-agent transcript sum covers the agents that had a
  transcript). A row whose sides differ in kind or in coverage, or where an
  export states no evidence for the key (an export from a recount before
  `outcome_figures`), carries a `caution`, and the digest numbers it under
  `not like for like`. A file that is not a friction export, or two exports of
  different `schema`, is an error. The JSON is
  `{ "command": "friction-compare", "schema": 1, "a", "b", "a_window",
  "b_window", "metrics": [ { "key", "a": { "value", "kind", "sources",
  "coverage" }, "b": { … }, "delta", "caution" } ] }`; `kind` is `null` only
  when an export states no evidence for the key, and `coverage` is `null` for a
  count over the whole window that samples no population. Changing the key
  list is a schema change.

The digest has up to eight sections: `FLEET EXECUTION` (per run: wall-clock,
agents, observed agent-time, peak concurrency, completion order, critical path),
`WAVES AND BEADS` (only when a row names a bead or a plan was read: per wave
start, span, gap and gates; the longest lease windows; how close times were dated;
ready-to-first-activity intervals and merge lag; the bead critical path; never filtered by
`--agent` or `--category`), `FRICTION SUMMARY` (per category: findings, occurrences, measured, estimated,
and how many are of unknown duration), `TOP FINDINGS` (the ten strongest, with
evidence lines), `PER AGENT`, `RECOMMENDATIONS FOR PACT AND THE FLEET`, the
optional `TIMELINE`, and `NOT MEASURABLE FROM THESE INPUTS`. When
`.pact/plan.json` was read, that last list's line on task dependencies becomes
the narrower one: dependencies outside the plan and the handoff threads.

Confidence is one of `CONFIRMED`, `STRONG INDICATION`, `POSSIBLE`, `UNKNOWN`.
There is no aggregate score. Always exits 0 when the analysis ran; see
[Exit codes](#exit-codes).

### `recount experiment`

```text
recount experiment <EXPORT>... --metric <KEY> --better <DIRECTION>
                   [--by <CONTEXT_KEY>] [--id <EXPERIMENT>] [--json]
```

Groups `recount friction --json` exports by arm and compares one metric named
in advance. It reads only the files named and writes nothing.

- Each `<EXPORT>` must hold **exactly one run** and an `experiment` context row
  (`pact context set experiment <id>` before the first spawn). Exports of two
  experiments are refused unless `--id` keeps one.
- `--by` names the context key whose value is a run's arm: `arm` by default,
  or the policy the experiment varies, such as `policy.concurrency-cap`.
- `--metric` is one of `friction --compare`'s keys, for example
  `run.time_to_last_verified_merge`; an unknown key is an error that lists them.
  `--better` is `lower` or `higher`.
- Per arm it prints n, median and range. **A run whose value is unknown makes
  its arm's statistics unknown**; the run is neither dropped nor read as zero.
- With two arms it states a verdict: `difference` when their ranges do not
  overlap, `no-difference-found` when they do. With any other number of arms
  it prints the table and `not-evaluated`.
- Three guardrails are fixed: `verified_tasks`, `first_pass_verification_rate`
  (verified merges over all merged rows) and `output_tokens_per_verified_task`.
  Each is `worse` when the favoured arm's range lies wholly on the bad side of
  the other's.
- **The level is `L4` only when** there are two arms with at least 5 runs each,
  the metric is known in every run and of one evidence kind, the verdict is
  `difference`, and no guardrail is `worse` or `unknown`. Otherwise it is
  `L2`, and every reason is listed. This is the only place recount states L4
  (see [friction.md](friction.md#the-validation-ladder)).

A difference describes these runs on their workload. Promoting a policy from
it is a person's decision, made with `pact context set`.

### `recount completion`

```text
recount completion <SHELL>
```

Print a shell completion script to stdout. `<SHELL>` is one of `bash`,
`elvish`, `fish`, `powershell`, `zsh`. Generated from the same clap command
tree the parser uses, so it cannot offer a subcommand or a flag the binary does
not have. An unknown shell is a usage error, exit 2.

This is the command that does not follow the `--json` rule; see
[The `--json` contract](#the---json-contract) above. Installation and refresh
are in [install.md](install.md).

## JSON shapes

Elisions are marked `…`; everything else is the real key set, taken from
running each command. `null` in a position means the field is present and null,
never absent.

### `sessions`

```jsonc
{ "command": "sessions", "schema": 2,
  "repo": "/abs/path",                      // canonical
  "window": { "since": <rfc3339|null>, "until": <rfc3339|null> },
  "session_dirs": ["/home/u/.claude/projects/-abs-path", …],
  "discovered": 4,                          // before the cwd filter
  "excluded_by_cwd": 0,                     // said a cwd, outside the repo
  "sessions": [ {
      "path": "…/-abs-path/<uuid>.jsonl",
      "connector": "claude_code",
      "cwd": <path|null>,
      "first_ts": <rfc3339|null>, "last_ts": <rfc3339|null>,
      "turn_count": 660, "parse_failures": 0, "declined": 0,
      "worktree": <name|null>,              // null: the cwd did not say
      "repo_match": "cwd" | "session_dir",
      "fleet_identity": {
        "agent": <name|null>,               // null: we cannot tell
        "tier": "keyed",       "confidence": null,   // the ledger names it
        "tier": "topological", "confidence": 0.0,    // …or one of these two
        "evidence": [ { "signal": "topology", "detail": "…" }, … ] } } ],
  "warnings": [] }                          // e.g. a worktree git lists but is gone
```

### `at`, and `explain`

```jsonc
{ "command": "at", "schema": 1,             // "at" for `explain` too
  "repo": "/abs/path", "agent": "skeleton",
  "ts": "2026-08-19T07:13:57Z",
  "window": { "since": "…T07:08:57Z", "until": "…T07:18:57Z" },
  "session_dirs": ["/home/u/.claude/projects/-abs-path", …],
  "considered": 29,                         // sessions the window could not rule out
  "threshold": 0.5,
  "chain": {                                // null: no event, i.e. a plain `at`
      "harness": <str|null>,                // what pact 0.11.0 stamped, verbatim
      "declared_model": <str|null>,         // PACT_MODEL — an intent, not an observation
      "harness_session": <str|null>,
      "harness_subagent": <str|null>,       // null on a top-level agent's row
      "branch": <str|null> },
  "model_check": {                          // null whenever the comparison cannot be made
      "declared": "claude-opus-5",
      "recorded": ["claude-opus-5"],        // distinct, most-frequent-first, NOT chronological
      "verdict": "agrees" | "switched" | "differs" },
  "outcome": "match" | "low_confidence" | "refused",
  "best": { "session": { "path": …, "cwd": …, "first_ts": …, "last_ts": …,
                         "turn_count": …, "parse_failures": …, "declined": …,
                         "connector": "claude_code" },
            "tier": "keyed" | "topological",
            "confidence": 0.95,             // null when "tier" is "keyed"
            "confident": true,
            "lead": false,                  // true = nothing structural picked it out: never confident
            "evidence": [ { "signal": "keyed" | "topology" | "time_overlap"
                                    | "transcript_mention", "detail": "…" }, … ],
            "transcript": [ { "ts": …, "role": …, "text": …, "line": … }, … ] },
  "refusal": { "reason": "no cwd match" | "no overlap" | "no keyed transcript",
               "detail": "…" } }
```

`best` and `refusal` are exactly one non-null each. `transcript` is `[]` unless
`outcome` is `"match"`. `threshold` is emitted rather than assumed, so a reader
never has to know where `CONFIDENT` lives in `src/join.rs` to interpret
`confidence`.

`tier` and `confidence` are one answer in two fields. A keyed answer writes an
explicit `null` where the number would be, rather than a number nobody computed:
`confidence` keeps its meaning, and a reader that finds `null` there knows there
was nothing to be uncertain about. Apply `threshold` to `confidence` only when
`tier` is `"topological"` — a keyed answer clears every bar, including 1.0.

`confident` is **not** just `confidence >= threshold`. It is also false when
`lead` is true — the chain filtered without discriminating, so the transcript
mention is what picked this session out of its siblings, and no score reachable
that way is an answer. The score is still computed and still printed; the
digest's verdict reads `LEAD — NOT CONFIDENT` and the topology evidence line
says why in words. See [join.md](join.md) for the measurement behind the rule.
Branch on `confident`; `lead` tells you *which* of the two ways it failed.

A **keyed** answer is a lead in one case: the event is session-only (a
`harness_session`, no `harness_subagent`) and the ledger records more than one
agent writing session-only rows under that session. `tier` stays `"keyed"` and
`confidence` stays `null` — nothing was inferred — but `confident` is false, the
exit is 1, the transcript is withheld, and the `keyed` evidence line names the
agents. A subagent inherits its parent's session id, so a subagent that never
resolved its own transcript id writes a row exactly like its parent's; see
[limitations.md](limitations.md#a-keyed-answer-is-only-as-honest-as-the-row-that-named-it).

`model_check` is null, and the digest silent, whenever either side is missing or
`confident` is false. Never an error: a comparison that cannot be made is not a
failed comparison.

### `grep`

```jsonc
{ "command": "grep", "schema": 1,
  "needle": "arkanoid", "repo": "/abs/path",
  "window": { "since": <rfc3339|null>, "until": <rfc3339|null> },
  "agent": <name|null>,
  "session_dirs": [ … ],
  "sessions_searched": 3,
  "sessions_skipped_by_agent": 0,
  "sessions_skipped_unknown_identity": [],  // paths, not a count: not silently dropped
  "turns_searched": 98,
  "hits": [ { "session": "…/<uuid>.jsonl",
              "line": 7,                    // 1-based, physical: `sed -n 7p`
              "ts": "2026-08-19T07:00:48.575Z",
              "role": "user",
              "snippet": "…",
              "occurrences": 17,            // in that turn; nothing is hidden
              "block_guess": <"tool_result"|…|null> } ] }
```

### `testify`

```jsonc
{ "command": "testify", "schema": 1,
  "repo": "/abs/path",
  "source": "stdin",                        // or the --file path
  "check": "stale-holds",                   // the audit document's own `check`; null for a summary
  "window_secs": 300,                       // --window, the half-width each side
  "session_dirs": [ … ],
  "considered": 44,                         // sessions discovered; unwindowed, once for all findings
  "threshold": 0.5,
  "totals": { "findings": 2, "testified": 1,
              "untestified": 1,             // had an agent and a moment, got no confident match
              "passed_through": 0 },        // had neither; not a failure
  "findings": [ {
      "check": "stale_holds",               // the array it came out of; "findings" for a bare array, "finding" for one object
      "index": 0,
      "agent": <name|null>,                 // null on a pass-through
      "ts": <rfc3339|null>,
      "event_line": <n|null>,               // the ledger line it named, if it named one
      "outcome": "match" | "low_confidence" | "refused" | "passed_through",
      "testimony": {                        // null when refused or passed through
          "session": { "path": …, "cwd": …, "connector": "claude_code", … },
          "tier": "keyed" | "topological",
          "confidence": null,               // null when "tier" is "keyed"
          "confident": true,
          "lead": false,                    // true = nothing structural picked it out: never confident
          "evidence": [ { "signal": …, "detail": "…" }, … ],
          "window": { "since": …, "until": … },
          "transcript": [ { "ts": …, "role": …, "text": …, "line": … }, … ] },
      "refusal": { "reason": "no cwd match" | "no overlap" | "no keyed transcript",
                   "detail": "…" },         // null unless "outcome" is "refused"
      "finding": { … }                      // the finding as pact wrote it, unchanged
    } ],
  "untestified": [ "stale_holds[1] agent `integration` at … — no cwd match: …" ] }
```

`finding` is the whole point: nothing pact wrote is dropped, so a later stage of
the pipeline still sees the document it expected. `transcript` is `[]` unless
`outcome` is `"match"`. The exit code is 1 if and only if `untestified` is
non-empty.

### `doctor`

```jsonc
{ "command": "doctor", "schema": 1,
  "repo": "/abs/path",
  "connectors": [ { "name": "claude_code",
                    "roots": [ { "path": "/home/u/.claude/projects", "exists": true } ],
                    "sessions": 843, "parse_failures": 0, "declined": 12 },
                  { "name": "generic_jsonl", "roots": [], … } ],
  "join_readiness": {
    "ready": true,                          // the machine-readable verdict
    "repo_is_git": true,
    "events_path": "/abs/path/.pact/events.jsonl",
    "events_present": true, "events": 177, "event_parse_failures": 0,
    "worktrees": [ { "name": "main", "path": "/abs/path", "alive": true,
                     "session_dir": "/home/u/.claude/projects/-abs-path",
                     "session_dir_exists": true, "sessions": 29 } ],
    "repo_sessions": 29 },
  "findings": [ "connector claude_code: 12 lines declined across 6 of 843 sessions — …" ] }
```

### `friction`

```jsonc
{ "command": "friction", "schema": 1,
  "repo": "/abs/path",
  "window": { "since": <rfc3339|null>, "until": <rfc3339|null> },
  "gap_secs": 7200,
  "sources": { "events_path": "…", "events": 890, "events_in_window": 890,
               "event_parse_failures": 0,
               "retention": { "state": "bounded-retention" | "completeness-unknown",
                              "line_count": 890, "max_lines": 5000, "keep_lines": 4000,
                              "note": "…" },
               "messages_path": "…", "messages_present": true, "messages_in_window": 369,
               "read_receipts": false,           // false: every read status is unknown
               "plan": "present" | "absent" | "unreadable: <reason>",
               "transcripts": 0, "transcripts_keyed": 0,
               "transcripts_inferred": 0, "transcripts_unattributed": 0 },
  "runs": [ { "index": 1, "run": "<PACT_RUN id>" | null, "start": …, "end": …, "wall_secs": 4032, "events": 412,
              "agents": { "<name>": { "first": …, "last": …, "events": 31 }, … },
              "agent_span_secs": 26580,          // Σ first→last per agent: bounds, not work
              "peak_concurrency": 11,
              "completion_order": [ "<name>", … ],
              "critical_path": { "status": "estimated" | "unavailable",
                                 "basis": "ledger-waits" | "plan-edges" | null,
                                 "chain": [ "<last finisher>", "<holder it waited on>", … ],
                                 "beads": [ "<last bead>", … ],   // plan-edges only
                                 "note": "…",
                                 "accounting": {                  // null when unavailable
                                     "duration": <figure>, "work": <figure>,
                                     "wait": <figure>, "unattributed": <figure>,  // sum to duration
                                     "start_delay": <figure>, "merge_delay": <figure> } | null },
              "verification": {                  // from `merged` rows (pact 0.18+)
                  "merged_rows": <figure>,       // count; coverage: of merge-mutex acquires
                  "verdicts": { "verified": 2, "reverted": 1 } | null,  // null: no merged row
                  "verify_secs_total": <figure>,
                  "time_to_last_verified_merge": <figure>,   // first row → last verified merge
                  "merges": [ { "line": 12, "at": …, "verdict": "verified",
                                "branches": [ "wt/x" ], "beads": [ "x-abc" ],
                                "verify_secs": <n|null> } ] } } ],
  "plan": {                                      // null: no row names a bead and no plan was read
      "source": "plan.json" | "ledger",          // ledger: no readable plan, beads from rows alone
      "plan_at": <rfc3339|null>,
      "beads": [ { "bead": "p-b", "wave": <n|null>, "gate": false, "planned": true,
                   "deps": [ "p-a" ],            // plan edges plus handoff threads
                   "agents": [ … ], "models": [ … ], "worktrees": [ … ], "rows": 4,
                   "start": <rfc3339|null>, "last_release": <rfc3339|null>,
                   "closed": <rfc3339|null>,
                   "closed_from": "bead-closed" | "handoff" | "last-release" | null,
                   "handed_off": <rfc3339|null>, // first handoff; not a close
                   "handoff_fields": [ "state", "evidence", "remaining", "acceptance" ], // those it carries; [] for free text
                   "added": <rfc3339|null>,      // `pact plan add` time
                   "merged": <rfc3339|null>,     // the first landing
                   "merged_from": "merged-row" | "mutex-note" | null,
                   "verdict": <string|null>,     // a reverted bead has one and no `merged`
                   "verify_secs": <n|null>,
                   "available": <rfc3339|null>,  // merged, else closed
                   "span_secs": <n|null>,        // start → closed: the lease window
                   "ready": <rfc3339|null>,      // null if a dependency never appears
                   "ready_to_first_activity_secs": <n|null>,  // start − ready − paused; not a dispatch delay
                   "ready_to_first_observed_activity": <figure|null>,
                   "paused_secs": <n|null>,      // silence ≥ --gap, or a declared pause, in between
                   "merge_lag_secs": <n|null>,   // first landing − close
                   "merge_lag": <figure|null>,   // kind follows the closure source
                   "merge_count": 1,             // > 1: see `remerge`
                   "outcome": "verified-merged" | "merged-unverified" | "closed-unmerged"
                            | "abandoned" | "open",
                   "outcome_why": "…" } ],       // the record that decided it
      "waves": [ { "wave": 2, "planned": 2, "seen": 2, "gates": [ … ],
                   "start": <rfc3339|null>, "end": <rfc3339|null>, "span_secs": <n|null>,
                   "gap_after_secs": <n|null> } ],  // negative: the waves overlapped
      "unplanned": [ "p-x" ],                    // empty without a plan
      "merges": 6,
      "outcomes": { "verified-merged": 3, "merged-unverified": 1, "closed-unmerged": 0,
                    "abandoned": 1, "open": 2 },
      "outcome_figures": { "verified-merged": <figure>, … },  // the same counts with
                    // their kind, sources and coverage (beads a recorded row decided)
      "handoffs": [ { "message": "pact-msg-…", "line": 1, "at": <rfc3339>,
                      "from_bead": "p-a", "from_agent": "w1", "to_bead": "p-b",
                      "form": "structured" | "free-text",
                      "fields": [ "state", "evidence", "remaining", "acceptance" ],
                      "receiver": "w2" | null,       // agent of to_bead's first row
                      "read_at": <rfc3339|null>,     // its first `read` row; null = none recorded
                      "sent_to_read_secs": <int|null>,
                      "also_read_by": [ "orch" ],    // other agents' recorded reads
                      "receiver_start": <rfc3339|null>,
                      "sent_to_first_activity_secs": <int|null>,  // observed activity, not dispatch
                      "started_before": false }, … ],  // first row before the send: no interval
      "critical_path": [ { "bead": "p-d", "start": <rfc3339|null>,
                           "available": <rfc3339|null> }, … ],  // last available first
      "critical_path_note": "estimated: …" },
  "context": [ { "key": "fleet-state", "value": "paused", "from": …,
                 "until": <rfc3339|null>, "line": 26 } ],   // from `context` rows
  "context_in_force": { "fleet-state": "running" },
  "policy": { "basis": "declared",             // what the orchestrator recorded, not what happened
      "in_force": [ { "key": "policy.concurrency-cap" | "policy.dispatch-max"
                             | "policy.merge-lag-max" | "policy.retry-max",
                      "recorded": "20m" | null,  // the row's text; null: never set
                      …<figure> } ],             // value: count or seconds, null when unset or unparseable;
                                                 // kind observed, source context-row
      "history": [ <context span>, … ] },        // every policy.* row, known key or not
  "agents": [ { "agent": "…", "events": 31, "first": …, "last": …,
                "span_secs": 3720, "lease_held_secs": 1800, "lease_blocked_secs": 960,
                "refusals": 3, "mail_sent": 1, "mail_received": 2, "notices_received": 40,
                "transcripts": 1,
                "tool_secs": 540,                // null without an attributed transcript
                "waiting_tool_secs": 0, "unattributed_secs": 3100,
                "tool_calls": 412, "failed_tool_calls": 7, "compactions": 1,
                "time": { "tool": <figure>, "waiting_in_tool": <figure>,
                          "unattributed": <figure>,   // estimated
                          "turn_wall": <figure> },    // from turn_duration; absent without a transcript
                "findings": 4 } ],
  "closure": { "tracker": "present" | "absent",  // .beads/interactions.jsonl
               "coverage": <figure>,             // ratio: tracker closes / beads in the plan snapshot
               "by_source": { "bead-closed": 2, "handoff": 0, "last-release": 2, "none": 3 },
               "note": <string|null> },          // how to make bd record closes
  "tokens": { "requests": <figure>, "output_tokens": <figure>,
              "input_tokens": <figure>,          // input + cache read + cache creation
              "by_model": { "<model>": { "requests", "input", "output", "cache_read",
                                         "cache_creation" } },
              "by_agent": { "<agent>": { … } },  // a subagent never in its parent
              "conflicts": [ "<message id>" ], "cross_transcript_duplicates": 0,
              "usage_without_id": 0, "synthetic": 1 } | null,  // null without transcripts
  "git": { "note": <string|null>,                // why git said nothing, else null
           "shallow": false,
           "commits": <figure>, "trailer_coverage": <figure>, "attempt_coverage": <figure>,
           "file_overlap": <figure>, "concurrent_overlap": <figure>,
           "retouch_rate": <figure>,             // proxy: candidates, never rework
           "overlaps": [ { "path", "attempts": [ "agent/bead" ], "concurrent": true } ],
           "retouch_candidates": [ { "path", "earlier", "later", "at", "sha" } ] },
  "branches": { "note": <string|null>,           // why the figures are null, else null
                "branches": <figure>,            // landed branches git could still read
                "pairs": <figure>, "file_overlap_pairs": <figure>,
                "hunk_overlap_pairs": <figure>, "dry_run_conflicts": <figure>,
                "identical_patches": <figure>,   // proxy for duplicated work
                "out_of_scope_beads": <figure>,  // null without --manifest
                "overlaps": [ { "a", "b", "files": [ … ], "hunks_overlap": false,
                                "dry_run_conflict": <bool|null> } ],
                "out_of_scope": [ { "bead", "branch", "files": [ … ] } ] },
  "attempts": [ { "agent", "bead", "start", "end",
                  "declared": <n|null>,           // PACT_ATTEMPT, when the spawner declared it
                  "commits": <n|null>,            // null without git
                  "files_written": <n|null>, "test_runs": <n|null>,  // null without a transcript
                  "longest_quiet_secs": <n|null>, "quiet_calls": <n|null> } ],
  "summary": [ { "category": "waiting", "findings": 19, "occurrences": 19,
                 "measured_secs": 5820, "estimated_secs": 0,
                 "duration_unknown": 6 } ],       // NOT counted as zero above
  "findings": [ {
      "category": "waiting" | "coordination" | "tool" | "rework" | "context"
                | "orchestration",
      "kind": "lease-wait",                     // the detector; friction.md lists them
      "agent": <name|null>,                     // null for a fleet-level finding
      "counterpart": <name|null>,               // the holder, the sender, the displaced
      "paths": [ "src/api.rs" ],
      "attribution": "ledger" | "keyed" | "inferred 0.70" | "unattributed" | "fleet"
                   | "bead <id>" | "plan",
      "start": <rfc3339>, "end": <rfc3339|null>,
      "measured_secs": <n|null>,                // both ends recorded
      "estimated_secs": <n|null>,               // one end inferred; the summary says which
      "count": 3,
      "confidence": "CONFIRMED" | "STRONG_INDICATION" | "POSSIBLE" | "UNKNOWN",
      "summary": "…", "why": "…", "improvement": "…",
      "cause": "pact_mechanism" | "agent_behavior" | "runtime" | "decomposition"
             | "environment" | "unattributed",
      "evidence": [ { "source": "ledger" | "messages" | "receipts" | "transcript" | "plan",
                      "file": <path, transcript only>, "line": <n>,
                      "detail": "…" } ],
      "evidence_kind": "observed" | "derived" | "estimated" | "proxy",
      "sources": [ "ledger", … ],               // from the figure vocabulary
      "figures": { "holder_remaining": <figure> } } ],  // present on some kinds only
  "recommendations": [ { "kind": "notice-after-exit", "category": "coordination",
                         "cause": "pact_mechanism", "findings": 6, "occurrences": 267,
                         "agents": [ … ], "suggestion": "…",
                         "evidence": [ 0, 4, … ],        // positions in `findings`
                         "runs_with": 2, "runs": 5,      // runs showing this kind, of the window's
                         "level": "L0",                  // or "L1": the kind in three runs or more
                         "policy": { "key": "policy.concurrency-cap", "in_force": "4" | null,
                                     "change": "set" | "lower" } | null } ],
  "unknowable": [ "model reasoning time: …", … ] }
```

A `<figure>` is `{ "value": <n|null>, "unit": "seconds" | "count" | "ratio",
"kind": …, "sources": [ … ], "coverage": { "observed", "eligible",
"population" } | null, "limitations": [ … ] }`; [friction.md](friction.md#figures-and-what-the-ledger-cannot-promise)
defines it. `null` is unknown, never zero.

Findings are ordered strongest first: confidence, then the longest measured or
estimated duration, then the count. Evidence lists are capped at five entries per
finding; `count` still says how many there were.

### `completion`

No JSON. See [The `--json` contract](#the---json-contract).

## See also

- [install.md](install.md) — building, installing, completions
- [join.md](join.md) — the keyed and topological tiers, the score ladder, the three refusals
- [connectors.md](connectors.md) — what each connector claims and declines
- [performance.md](performance.md) — the mtime prune and the three ceilings
- [worked-example.md](worked-example.md) — one real finding, replayed
- [friction.md](friction.md) — the friction detectors, the time model, and what they found on real fleets
- [development.md](development.md) — the gates, and why each exists
