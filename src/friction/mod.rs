//! Where a fleet lost time: friction findings with their evidence, and an
//! account of where the time went that never pretends to know more than the
//! records say.
//!
//! # Three kinds of time, kept apart
//!
//! * **Measured**: both ends were recorded — a lease refused at one ledger line
//!   and acquired at another, a tool call and its result on two stamped
//!   transcript lines, a message and its read receipt.
//! * **Estimated**: one end is an inference, and the finding says which.
//! * **Unknown**: everything else. A gap between two transcript lines is not
//!   idle time and not work; it is reported as unattributed, and an unknown
//!   duration is `null`, never zero.
//!
//! Nothing here computes a productivity score. Every number in the report is a
//! count or a duration with a stated source, and every finding carries the
//! ledger lines, message lines or transcript lines it was read from.
//!
//! # What it reuses
//!
//! The ledger is [`crate::pact_events`], the session attribution is `sessions`'
//! own ([`crate::cmd::sessions::collect`]) — keyed where the ledger names the
//! transcript, inferred and scored where it does not — and the transcript
//! reading is [`crate::activity`]. This module only reasons over what they read.

pub mod branches;
pub mod compare;
pub mod experiment;
pub mod figure;
pub mod handoff;
pub mod ledger;
pub mod outcomes;
pub mod path;
pub mod plan;
pub mod policy;
pub mod progress;
pub mod tokens;
pub mod transcript;

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use clap::ValueEnum;
use serde::Serialize;

use crate::pact_events::Event;

/// The six families of friction the report distinguishes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    /// Blocked on a path, on a message, inside a waiting tool call.
    Waiting,
    /// Messages, notices, refusals and displaced holds: the cost of coordinating.
    Coordination,
    /// Failed tool calls, retries, denials, repeated build failures.
    Tool,
    /// Work done twice or undone: interleaved edits, duplicate discovery.
    Rework,
    /// Re-reading after context was lost or summarised away.
    Context,
    /// What sequencing the work costs: dispatch after a dependency closed,
    /// merge batching, one identity shared across worktrees, work the plan
    /// did not contain.
    Orchestration,
}

impl Category {
    pub fn label(self) -> &'static str {
        match self {
            Category::Waiting => "waiting",
            Category::Coordination => "coordination",
            Category::Tool => "tool",
            Category::Rework => "rework",
            Category::Context => "context",
            Category::Orchestration => "orchestration",
        }
    }
}

/// How much the evidence supports a finding. Ordered strongest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum Confidence {
    /// Directly recorded: both ends of an interval, a receipt, an error flag.
    #[serde(rename = "CONFIRMED")]
    Confirmed,
    /// Several independent signals agree, but one step is an inference.
    #[serde(rename = "STRONG_INDICATION")]
    Strong,
    /// A pattern worth a human look; legitimate explanations exist.
    #[serde(rename = "POSSIBLE")]
    Possible,
    /// Not enough information to say.
    #[serde(rename = "UNKNOWN")]
    Unknown,
}

impl Confidence {
    pub fn label(self) -> &'static str {
        match self {
            Confidence::Confirmed => "CONFIRMED",
            Confidence::Strong => "STRONG INDICATION",
            Confidence::Possible => "POSSIBLE",
            Confidence::Unknown => "UNKNOWN",
        }
    }
}

/// Where a friction point comes from — only when the evidence says so.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Cause {
    /// A pact mechanism produced it (a notice pact generated, a lease rule).
    PactMechanism,
    /// An agent's own choice (an address, a retry, a lapsed release).
    AgentBehavior,
    /// The harness did it (a compaction, a permission decision).
    Runtime,
    /// Two agents' work needed the same thing at the same time.
    Decomposition,
    /// The repository or machine (a failing build, a missing tool).
    Environment,
    /// The records do not say.
    Unattributed,
}

impl Cause {
    pub fn label(self) -> &'static str {
        match self {
            Cause::PactMechanism => "pact mechanism",
            Cause::AgentBehavior => "agent behaviour",
            Cause::Runtime => "Claude Code runtime",
            Cause::Decomposition => "task decomposition",
            Cause::Environment => "environment",
            Cause::Unattributed => "unattributed",
        }
    }
}

/// One line of evidence: which file, which line, what it says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Evidence {
    /// `ledger`, `messages`, `receipts` or `transcript`.
    pub source: &'static str,
    /// The file, for a transcript; omitted for the ledger and the store,
    /// whose path is in the report's `sources`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// 1-based line in that file, when the evidence is a line.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    pub detail: String,
}

impl Evidence {
    pub fn ledger(e: &Event, detail: impl Into<String>) -> Self {
        Evidence {
            source: "ledger",
            file: None,
            line: Some(e.line),
            detail: detail.into(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Finding {
    pub category: Category,
    /// Stable identifier of the detector: `lease-wait`, `blind-retry`, …
    pub kind: &'static str,
    /// The agent the finding is about; `None` for a fleet-level finding.
    pub agent: Option<String>,
    /// The other agent involved: the holder a waiter was refused by, the
    /// sender of a late-read message, the agent a steal displaced.
    pub counterpart: Option<String>,
    /// The files the finding is about.
    pub paths: Vec<String>,
    /// How the agent was tied to a transcript: `ledger` (the finding came from
    /// pact's own records), `keyed`, `inferred 0.70`, or `unattributed`.
    pub attribution: String,
    pub start: DateTime<Utc>,
    pub end: Option<DateTime<Utc>>,
    /// A duration with both ends recorded.
    pub measured_secs: Option<i64>,
    /// A duration with one inferred end; the summary says which.
    pub estimated_secs: Option<i64>,
    /// How many occurrences this finding aggregates.
    pub count: usize,
    pub confidence: Confidence,
    /// What was observed.
    pub summary: String,
    /// Why it may be friction — and what would make it not friction.
    pub why: String,
    /// What could change, in pact or in how the fleet uses it.
    pub improvement: String,
    pub cause: Cause,
    pub evidence: Vec<Evidence>,
    /// How the finding's figure was obtained (the evidence contract's `kind`;
    /// `kind` above names the detector). Filled by [`label`] when a detector
    /// leaves it unset.
    pub evidence_kind: Option<figure::Kind>,
    /// Every source the finding depends on, from [`figure::SOURCES`].
    pub sources: Vec<&'static str>,
    /// Named figures beside the finding's duration, e.g. a lease wait's
    /// `holder_remaining` — `null` inside when the row does not say.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub figures: BTreeMap<&'static str, figure::Figure>,
}

impl Finding {
    /// Strongest evidence first, then the longest measured cost, then volume.
    fn rank(&self) -> (Confidence, std::cmp::Reverse<i64>, std::cmp::Reverse<usize>) {
        (
            self.confidence,
            std::cmp::Reverse(self.measured_secs.or(self.estimated_secs).unwrap_or(0)),
            std::cmp::Reverse(self.count),
        )
    }
}

/// One value of one `pact context set` key, from the row that set it until the
/// next row for the same key (`null`: still in force at the end of the ledger).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ContextSpan {
    pub key: String,
    pub value: String,
    pub from: DateTime<Utc>,
    pub until: Option<DateTime<Utc>>,
    /// The `context` row that set it.
    pub line: usize,
}

/// The context timeline from `context` rows, in ledger order.
pub fn context(events: &[Event]) -> Vec<ContextSpan> {
    let mut rows: Vec<&Event> = events
        .iter()
        .filter(|e| e.kind.as_deref() == Some("context"))
        .collect();
    rows.sort_by_key(|e| (e.at, e.line));
    let mut out: Vec<ContextSpan> = Vec::new();
    for e in rows {
        let (Some(k), Some(v)) = (&e.context_key, &e.context_value) else {
            continue;
        };
        if let Some(prev) = out.iter_mut().rev().find(|c| &c.key == k) {
            prev.until.get_or_insert(e.at);
        }
        out.push(ContextSpan {
            key: k.clone(),
            value: v.clone(),
            from: e.at,
            until: None,
            line: e.line,
        });
    }
    out
}

/// The value of every key at the end of the timeline.
pub fn context_in_force(spans: &[ContextSpan]) -> BTreeMap<String, String> {
    spans
        .iter()
        .filter(|c| c.until.is_none())
        .map(|c| (c.key.clone(), c.value.clone()))
        .collect()
}

/// The intervals the orchestrator declared the fleet paused
/// (`fleet-state paused`). One still open ends at `end`.
pub fn declared_pauses(spans: &[ContextSpan], end: DateTime<Utc>) -> Vec<Interval> {
    spans
        .iter()
        .filter(|c| c.key == "fleet-state" && c.value == "paused")
        .map(|c| (c.from, c.until.unwrap_or(end).max(c.from)))
        .collect()
}

/// Fill each finding's evidence kind and sources where its detector left them
/// unset. Sources come from its evidence; the kind is `derived` for a duration
/// with both ends recorded, `estimated` for one with an inferred end, and
/// otherwise the weakest of its sources — and never stronger than `estimated`
/// when the finding is itself less than CONFIRMED.
pub fn label(findings: &mut [Finding]) {
    for f in findings {
        if f.sources.is_empty() {
            for e in &f.evidence {
                let s = match e.source {
                    "receipts" => "read-receipt",
                    "plan" => "plan.json",
                    "messages" => "messages",
                    "transcript" => "transcript",
                    _ => "ledger",
                };
                if !f.sources.contains(&s) {
                    f.sources.push(s);
                }
            }
            if f.sources.is_empty() {
                f.sources.push(if f.attribution == "ledger" {
                    "ledger"
                } else {
                    "transcript"
                });
            }
        }
        if f.evidence_kind.is_none() {
            let by_shape = if f.measured_secs.is_some() {
                figure::Kind::Derived
            } else if f.estimated_secs.is_some() {
                figure::Kind::Estimated
            } else {
                figure::Kind::Observed
            };
            let mut k = by_shape.min(figure::weakest(&f.sources));
            if f.confidence != Confidence::Confirmed {
                k = k.min(figure::Kind::Estimated);
            }
            f.evidence_kind = Some(k);
        }
    }
}

/// One wait seen twice — as a refused/acquired pair in the ledger and as a
/// blocking call in the same agent's transcript — is one wait. The transcript
/// finding becomes evidence on the ledger one, so the summary never adds the
/// same minutes up twice.
pub fn corroborate(mut findings: Vec<Finding>) -> Vec<Finding> {
    let overlaps = |a: &Finding, b: &Finding| match (a.end, b.end) {
        (Some(ae), Some(be)) => a.start < be && b.start < ae,
        _ => false,
    };
    let mut merged = vec![false; findings.len()];
    for i in 0..findings.len() {
        if findings[i].kind != "waited-in-tool" {
            continue;
        }
        let target = (0..findings.len()).find(|&j| {
            findings[j].kind == "lease-wait"
                && findings[j].agent == findings[i].agent
                && overlaps(&findings[i], &findings[j])
        });
        if let Some(j) = target {
            let mut extra: Vec<Evidence> = findings[i]
                .evidence
                .iter()
                .map(|e| Evidence {
                    detail: format!("corroborated by the agent's transcript: {}", e.detail),
                    ..e.clone()
                })
                .collect();
            findings[j].evidence.append(&mut extra);
            merged[i] = true;
        }
    }
    let mut keep = merged.into_iter();
    findings.retain(|_| !keep.next().unwrap_or(false));

    // A wait on a claim whose holder had already stopped: the lease-wait and
    // the expired-hold are the same delay seen from both ends. Both findings
    // keep their own numbers; each names the other, and the wait's cause moves
    // to the holder's behaviour, because a released lease would have ended it.
    // (finding index, holder, paths, dead from, dead until)
    type Dead = (usize, String, Vec<String>, DateTime<Utc>, DateTime<Utc>);
    let dead: Vec<Dead> = findings
        .iter()
        .enumerate()
        .filter(|(_, f)| f.kind == "expired-hold")
        .filter_map(|(i, f)| Some((i, f.agent.clone()?, f.paths.clone(), f.start, f.end?)))
        .collect();
    for (ei, holder, paths, ds, de) in dead {
        for wi in 0..findings.len() {
            let w = &findings[wi];
            if w.kind != "lease-wait"
                || w.counterpart.as_deref() != Some(holder.as_str())
                || !w.paths.iter().any(|p| paths.contains(p))
            {
                continue;
            }
            let Some(we) = w.end else { continue };
            let overlap = (we.min(de) - w.start.max(ds)).num_seconds();
            if overlap <= 0 {
                continue;
            }
            let waiter = w.agent.clone().unwrap_or_default();
            let line = |f: &Finding| f.evidence.first().and_then(|e| e.line);
            let (wl, el) = (line(&findings[wi]), line(&findings[ei]));
            let w = &mut findings[wi];
            w.cause = Cause::AgentBehavior;
            w.summary = format!(
                "{}; {} of it was on a claim its holder had stopped exercising",
                w.summary,
                human(overlap)
            );
            w.evidence.push(Evidence {
                source: "ledger",
                file: None,
                line: el,
                detail: format!(
                    "{holder}'s claim later expired unreleased (expired-hold): its last own row \
                     came {} before this wait ended",
                    human(overlap)
                ),
            });
            findings[ei].evidence.push(Evidence {
                source: "ledger",
                file: None,
                line: wl,
                detail: format!("{waiter} waited on this dead claim for {}", human(overlap)),
            });
        }
    }
    findings
}

/// Order findings for the report. Stable, so equal ranks keep detector order.
pub fn rank(findings: &mut [Finding]) {
    findings.sort_by(|a, b| a.rank().cmp(&b.rank()).then(a.start.cmp(&b.start)));
}

/// Evidence lists are capped so one storm cannot flood the report; the count
/// still says how many there were.
pub const EVIDENCE_CAP: usize = 5;

/// A run: a burst of ledger activity separated from the next by a gap of at
/// least `gap`, or by a row stamped with a different pact run id. A committed
/// ledger accumulates months of runs, and the wall-clock of a fleet is only
/// meaningful inside one.
#[derive(Debug, Clone, Serialize)]
pub struct Run {
    pub index: usize,
    /// The pact run id (`PACT_RUN`) its rows carry; `null` for rows that carry
    /// none (pact before 0.20, or a shell without `PACT_RUN`).
    pub run: Option<String>,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub wall_secs: i64,
    pub events: usize,
    /// Per agent: first and last ledger activity inside the run.
    pub agents: BTreeMap<String, Span>,
    /// Σ over agents of (last − first). Bounds of observed activity, not
    /// continuous work.
    pub agent_span_secs: i64,
    /// Most agents whose spans of activity on work paths overlap at one
    /// instant. Rows with no path (context) and rows on a `.pact/internal/`
    /// key (the merge mutex) are left out: an orchestrator that only
    /// coordinates is not a concurrent worker, and counting it made this read
    /// one above `policy.concurrency-cap` (recount-90g).
    pub peak_concurrency: usize,
    /// Agents in the order their last ledger activity happened.
    pub completion_order: Vec<String>,
    pub critical_path: CriticalPath,
    /// What the run's `merged` rows say about merge verification.
    pub verification: Verification,
}

/// Merge verification in one run, from `merged` rows only. A verdict says
/// whether the merge verification command passed; it never says the work is
/// right. A ledger with no `merged` rows has `null` here, not zero verified.
#[derive(Debug, Clone, Serialize)]
pub struct Verification {
    /// Merge attempts (merge-mutex acquires) that a `merged` row reports on,
    /// out of all attempts in the run.
    pub merged_rows: figure::Figure,
    /// Verdict → how many rows state it; `null` when no row does.
    pub verdicts: Option<BTreeMap<String, usize>>,
    /// Σ `verify_secs` over the rows that carry it.
    pub verify_secs_total: figure::Figure,
    /// The run's first row to its last `merged` row with verdict `verified`:
    /// the makespan an experiment compares. `null` with no verified merge.
    pub time_to_last_verified_merge: figure::Figure,
    pub merges: Vec<MergeVerdict>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MergeVerdict {
    pub line: usize,
    pub at: DateTime<Utc>,
    pub verdict: Option<String>,
    pub branches: Vec<String>,
    pub beads: Vec<Option<String>>,
    /// `observed`; `null` when no verification command ran.
    pub verify_secs: Option<f64>,
}

pub fn verification(events: &[&Event]) -> Verification {
    let attempts = events
        .iter()
        .filter(|e| {
            e.kind.as_deref() == Some("acquired")
                && e.path
                    .as_deref()
                    .is_some_and(|p| p.starts_with(".pact/internal/merge-to-"))
        })
        .count();
    let rows: Vec<&&Event> = events
        .iter()
        .filter(|e| e.kind.as_deref() == Some("merged"))
        .collect();
    let merges: Vec<MergeVerdict> = rows
        .iter()
        .map(|e| MergeVerdict {
            line: e.line,
            at: e.at,
            verdict: e.verdict.clone(),
            branches: e.merged.iter().map(|m| m.branch.clone()).collect(),
            beads: e.merged.iter().map(|m| m.bead.clone()).collect(),
            verify_secs: e.verify_secs,
        })
        .collect();
    let mut verdicts: BTreeMap<String, usize> = BTreeMap::new();
    for m in &merges {
        *verdicts
            .entry(m.verdict.clone().unwrap_or_else(|| "unstated".into()))
            .or_default() += 1;
    }
    let timed: Vec<f64> = merges.iter().filter_map(|m| m.verify_secs).collect();
    let merged_rows = figure::Figure::count(
        (!rows.is_empty()).then_some(rows.len()),
        figure::Kind::Observed,
        &["merged-row"],
    )
    .covering(rows.len(), attempts.max(rows.len()), "merge-mutex acquires in the run")
    .limited_if(
        rows.is_empty() && attempts > 0,
        "no merged rows (pact before 0.18): the merges are known from mutex notes only, and their verification is unknown",
    );
    let verify_secs_total = figure::Figure::seconds(
        (!timed.is_empty()).then(|| timed.iter().sum()),
        figure::Kind::Derived,
        &["merged-row"],
    )
    .covering(timed.len(), rows.len(), "merged rows in the run")
    .limited_if(
        timed.len() < rows.len(),
        "a merge without a verification command records no verify time",
    );
    let verified: Vec<&MergeVerdict> = merges
        .iter()
        .filter(|m| m.verdict.as_deref() == Some("verified"))
        .collect();
    let start = events.first().map(|e| e.at);
    let time_to_last_verified_merge = figure::Figure::seconds(
        verified
            .iter()
            .map(|m| m.at)
            .max()
            .zip(start)
            .map(|(last, start)| (last - start).num_milliseconds() as f64 / 1000.0),
        figure::Kind::Derived,
        &["ledger", "merged-row"],
    )
    .covering(verified.len(), rows.len(), "merged rows in the run")
    .limited("starts at the run's first row, which can precede the first spawn (context rows)")
    .limited_if(
        verified.len() < rows.len(),
        "merges that were not verified do not extend it",
    );
    Verification {
        merged_rows,
        verdicts: (!verdicts.is_empty()).then_some(verdicts),
        verify_secs_total,
        time_to_last_verified_merge,
        merges,
    }
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Span {
    pub first: DateTime<Utc>,
    pub last: DateTime<Utc>,
    pub events: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct CriticalPath {
    /// `estimated` when a path was built, otherwise `unavailable`. Never
    /// `measured`: no record states a critical path.
    pub status: &'static str,
    /// What the path was built from: `ledger-waits` (this run's recorded lease
    /// waits) or `plan-edges` (reconstructed from the plan's dependency edges,
    /// used only when no lease wait chains into the last finisher). `null` when
    /// unavailable.
    pub basis: Option<&'static str>,
    /// Last finisher first, then the holders it waited on, and so on. On a
    /// `plan-edges` path, the first agent of each bead, last bead first.
    pub chain: Vec<String>,
    /// The beads on a `plan-edges` path, last first; empty otherwise.
    pub beads: Vec<String>,
    pub note: String,
    /// Work, wait and unattributed time along the path; `null` when unavailable.
    pub accounting: Option<path::Accounting>,
}

/// Split events (already filtered to the window) into runs at gaps ≥
/// `gap_secs`, and wherever a row names a pact run id other than the one the
/// current run carries. A row with no run id never starts a run by itself.
pub fn runs(events: &[&Event], gap_secs: i64, waits: &[ledger::Wait]) -> Vec<Run> {
    let mut sorted: Vec<&Event> = events.to_vec();
    sorted.sort_by_key(|e| (e.at, e.line));
    let mut out: Vec<Run> = Vec::new();
    let mut chunk: Vec<&Event> = Vec::new();
    let mut current: Option<&str> = None;
    for e in sorted {
        if let Some(prev) = chunk.last() {
            let new_id = matches!((current, e.run.as_deref()), (Some(c), Some(r)) if c != r);
            if new_id || (e.at - prev.at).num_seconds() >= gap_secs {
                out.push(build_run(out.len() + 1, &chunk, waits));
                chunk.clear();
                current = None;
            }
        }
        current = current.or(e.run.as_deref());
        chunk.push(e);
    }
    if !chunk.is_empty() {
        out.push(build_run(out.len() + 1, &chunk, waits));
    }
    out
}

fn build_run(index: usize, events: &[&Event], waits: &[ledger::Wait]) -> Run {
    let start = events.first().map(|e| e.at).expect("a run is never empty");
    let end = events.last().map(|e| e.at).expect("a run is never empty");
    let mut agents: BTreeMap<String, Span> = BTreeMap::new();
    // An `expired` row names the holder but is written by whoever swept it:
    // it bounds the run, never the holder's own activity.
    for e in events
        .iter()
        .filter(|e| e.kind.as_deref() != Some("expired"))
    {
        agents
            .entry(e.agent.clone())
            .and_modify(|s| {
                s.first = s.first.min(e.at);
                s.last = s.last.max(e.at);
                s.events += 1;
            })
            .or_insert(Span {
                first: e.at,
                last: e.at,
                events: 1,
            });
    }
    let mut working: BTreeMap<&str, (DateTime<Utc>, DateTime<Utc>)> = BTreeMap::new();
    for e in events.iter().filter(|e| {
        e.kind.as_deref() != Some("expired")
            && e.path
                .as_deref()
                .is_some_and(|p| !p.starts_with(".pact/internal/"))
    }) {
        working
            .entry(e.agent.as_str())
            .and_modify(|s| *s = (s.0.min(e.at), s.1.max(e.at)))
            .or_insert((e.at, e.at));
    }
    let agent_span_secs = agents
        .values()
        .map(|s| (s.last - s.first).num_seconds())
        .sum();
    let mut order: Vec<(&String, &Span)> = agents.iter().collect();
    order.sort_by_key(|(name, s)| (s.last, (*name).clone()));
    let completion_order: Vec<String> = order.iter().map(|(n, _)| (*n).clone()).collect();
    let critical_path = critical_path(&completion_order, &agents, waits, start, end);
    Run {
        index,
        run: events.iter().find_map(|e| e.run.clone()),
        start,
        end,
        wall_secs: (end - start).num_seconds(),
        events: events.len(),
        peak_concurrency: peak(working.values().copied()),
        agent_span_secs,
        agents,
        completion_order,
        critical_path,
        verification: verification(events),
    }
}

/// The most intervals open at one instant. Closed intervals: a span that ends
/// at the instant another begins overlaps it.
pub fn peak(spans: impl Iterator<Item = (DateTime<Utc>, DateTime<Utc>)>) -> usize {
    let mut edges: Vec<(DateTime<Utc>, i32)> = Vec::new();
    for (a, b) in spans {
        edges.push((a, 1));
        edges.push((b, -1));
    }
    // Opens before closes at the same instant.
    edges.sort_by_key(|(t, d)| (*t, -*d));
    let (mut open, mut best) = (0i32, 0i32);
    for (_, d) in edges {
        open += d;
        best = best.max(open);
    }
    best.max(0) as usize
}

/// Follow lease waits backwards from the last finisher: it waited on a holder,
/// who may have waited on another. The ledger records no task dependencies, so
/// this is the only dependency evidence the run itself has, and the path is an
/// estimate. [`path::adopt_plan_path`] falls back to the plan when it finds none.
fn critical_path(
    order: &[String],
    agents: &BTreeMap<String, Span>,
    waits: &[ledger::Wait],
    start: DateTime<Utc>,
    end: DateTime<Utc>,
) -> CriticalPath {
    let unavailable = |chain: Vec<String>, note: &str| CriticalPath {
        status: "unavailable",
        basis: None,
        chain,
        beads: Vec::new(),
        note: note.into(),
        accounting: None,
    };
    let Some(last) = order.last() else {
        return unavailable(Vec::new(), "no agent activity in this run");
    };
    let mut chain = vec![last.clone()];
    let mut used: Vec<Interval> = Vec::new();
    let mut seen: BTreeSet<String> = chain.iter().cloned().collect();
    let mut current = last.clone();
    while let Some(w) = waits
        .iter()
        .filter(|w| w.waiter == current && w.start >= start && w.start <= end)
        .max_by_key(|w| w.secs())
    {
        let Some(holder) = w.holder.clone() else {
            break;
        };
        if !seen.insert(holder.clone()) {
            break;
        }
        used.push((w.start, w.end));
        chain.push(holder.clone());
        current = holder;
    }
    if chain.len() < 2 {
        return unavailable(
            chain,
            "the last agent to finish never waited on a lease in this run, and the ledger \
             records no other dependency; the critical path cannot be reconstructed",
        );
    }
    let steps: Vec<path::Step> = chain
        .iter()
        .filter_map(|a| agents.get(a))
        .map(|s| path::Step {
            start: Some(s.first),
            work_end: Some(s.last),
            ..Default::default()
        })
        .collect();
    CriticalPath {
        status: "estimated",
        basis: Some("ledger-waits"),
        accounting: Some(path::account(
            &steps,
            &used,
            figure::Kind::Estimated,
            &["ledger"],
        )),
        chain,
        beads: Vec::new(),
        note: "built from lease waits only: each agent in the chain waited on a path the \
               next one held. Task dependencies and dispatch order are not in the ledger, so \
               a dependency that never touched a lease is invisible here"
            .into(),
    }
}

/// A closed time interval.
pub type Interval = (DateTime<Utc>, DateTime<Utc>);

/// Merge intervals and return their total length in seconds.
pub fn union_secs(v: Vec<Interval>) -> i64 {
    union(v).iter().map(|(s, e)| (*e - *s).num_seconds()).sum()
}

/// Overlapping intervals merged, sorted.
pub fn union(mut v: Vec<Interval>) -> Vec<Interval> {
    v.retain(|(a, b)| b >= a);
    v.sort();
    let mut out: Vec<Interval> = Vec::new();
    for (a, b) in v {
        match out.last_mut() {
            Some((_, e)) if a <= *e => *e = (*e).max(b),
            _ => out.push((a, b)),
        }
    }
    out
}

/// A short human duration: `42s`, `7m`, `3h12m`.
pub fn human(secs: i64) -> String {
    match secs {
        s if s < 60 => format!("{s}s"),
        s if s < 3600 => format!("{}m", s / 60),
        s => format!("{}h{:02}m", s / 3600, (s % 3600) / 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::parse_ts;

    pub(crate) fn ev(line: usize, at: &str, agent: &str, kind: &str, path: Option<&str>) -> Event {
        Event {
            line,
            at: parse_ts(at).unwrap(),
            agent: agent.into(),
            path: path.map(str::to_string),
            invoked_from: None,
            detail: None,
            harness: None,
            model: None,
            harness_session: None,
            harness_subagent: None,
            branch: None,
            kind: Some(kind.into()),
            holder: None,
            ttl_secs: None,
            bead: None,
            worktree: None,
            ..Default::default()
        }
    }

    #[test]
    fn concurrent_agents_sum_past_the_wall_clock_and_runs_split_on_gaps() {
        let events = [
            ev(1, "2026-08-19T07:00:00Z", "a", "acquired", Some("x")),
            ev(2, "2026-08-19T07:00:00Z", "b", "acquired", Some("y")),
            ev(3, "2026-08-19T07:30:00Z", "a", "released", Some("x")),
            ev(4, "2026-08-19T07:40:00Z", "b", "released", Some("y")),
            // Three hours later: a different run.
            ev(5, "2026-08-19T10:40:00Z", "c", "acquired", Some("z")),
        ];
        let refs: Vec<&Event> = events.iter().collect();
        let r = runs(&refs, 7200, &[]);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].wall_secs, 2400);
        assert_eq!(
            r[0].agent_span_secs,
            1800 + 2400,
            "agent-time exceeds wall-clock"
        );
        assert_eq!(r[0].peak_concurrency, 2);
        assert_eq!(r[0].completion_order, ["a", "b"]);
        assert_eq!(r[0].critical_path.status, "unavailable");
        assert_eq!(r[1].wall_secs, 0);
        assert_eq!(r[1].agents.len(), 1);
    }

    #[test]
    fn a_wait_on_a_dead_claim_is_named_from_both_ends() {
        let mut events = [
            ev(1, "2026-08-19T07:00:00Z", "h", "acquired", Some("x")),
            ev(2, "2026-08-19T07:05:00Z", "w", "refused", Some("x")),
            ev(3, "2026-08-19T07:40:00Z", "h", "expired", Some("x")),
            ev(4, "2026-08-19T07:41:00Z", "w", "acquired", Some("x")),
        ];
        events[0].ttl_secs = Some(1800);
        events[1].holder = Some("h".into());
        let refs: Vec<&Event> = events.iter().collect();
        let (_, mut f) = ledger::waits(&refs);
        f.extend(ledger::holds(&refs).1);
        let f = corroborate(f);
        let wait = f.iter().find(|f| f.kind == "lease-wait").unwrap();
        // h's last own row is 07:00; its claim ran to 07:30 (the TTL), so 25
        // minutes of w's 07:05→07:41 wait were on a claim nobody exercised.
        assert!(wait.summary.contains("25m of it"), "{}", wait.summary);
        assert_eq!(wait.cause, Cause::AgentBehavior);
        let hold = f.iter().find(|f| f.kind == "expired-hold").unwrap();
        assert_eq!(hold.estimated_secs, Some(30 * 60));
        assert!(hold.evidence.iter().any(|e| e.detail.contains("w waited")));
    }

    fn with_run(mut e: Event, run: Option<&str>) -> Event {
        e.run = run.map(Into::into);
        e
    }

    #[test]
    fn a_new_run_id_starts_a_new_run_even_without_a_gap() {
        let events = [
            with_run(
                ev(1, "2026-12-10T21:49:00Z", "w1", "acquired", Some("x")),
                Some("r1"),
            ),
            with_run(
                ev(2, "2026-12-10T21:51:48Z", "o", "released", Some("m")),
                Some("r1"),
            ),
            // Eleven minutes later, well under the 2 h gap: the next run.
            with_run(
                ev(3, "2026-12-10T22:02:50Z", "o", "context", None),
                Some("r2"),
            ),
            with_run(
                ev(4, "2026-12-10T22:03:36Z", "w2", "acquired", Some("y")),
                Some("r2"),
            ),
        ];
        let refs: Vec<&Event> = events.iter().collect();
        let r = runs(&refs, 7200, &[]);
        assert_eq!(r.len(), 2);
        assert_eq!(
            (r[0].run.as_deref(), r[1].run.as_deref()),
            (Some("r1"), Some("r2"))
        );
        assert_eq!(r[1].start, parse_ts("2026-12-10T22:02:50Z").unwrap());
        assert!(
            !r[1].agents.contains_key("w1"),
            "no evidence crosses the boundary"
        );
    }

    #[test]
    fn legacy_rows_without_a_run_id_split_on_silence_only() {
        let events = [
            ev(1, "2026-08-19T07:00:00Z", "a", "acquired", Some("x")),
            ev(2, "2026-08-19T07:10:00Z", "b", "acquired", Some("y")),
            ev(3, "2026-08-19T07:20:00Z", "a", "released", Some("x")),
        ];
        let refs: Vec<&Event> = events.iter().collect();
        let r = runs(&refs, 7200, &[]);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].run, None);
        assert_eq!(r[0].wall_secs, 1200);
    }

    #[test]
    fn several_run_ids_in_one_continuous_session_are_separate_runs() {
        // One agent and one harness session, rows a minute apart, three ids in
        // turn; a row with no id stays in the run it falls inside.
        let mut events = [
            with_run(
                ev(1, "2026-12-10T22:00:00Z", "o", "acquired", Some("x")),
                Some("r1"),
            ),
            with_run(
                ev(2, "2026-12-10T22:01:00Z", "o", "released", Some("x")),
                Some("r1"),
            ),
            with_run(
                ev(3, "2026-12-10T22:02:00Z", "o", "acquired", Some("y")),
                Some("r2"),
            ),
            with_run(
                ev(4, "2026-12-10T22:03:00Z", "o", "acquired", Some(".beads/")),
                None,
            ),
            with_run(
                ev(5, "2026-12-10T22:04:00Z", "o", "released", Some("y")),
                Some("r2"),
            ),
            with_run(
                ev(6, "2026-12-10T22:05:00Z", "o", "acquired", Some("z")),
                Some("r1"),
            ),
        ];
        for e in &mut events {
            e.harness_session = Some("s".into());
        }
        let refs: Vec<&Event> = events.iter().collect();
        let r = runs(&refs, 7200, &[]);
        let ids: Vec<_> = r.iter().map(|r| (r.run.as_deref(), r.events)).collect();
        assert_eq!(ids, [(Some("r1"), 2), (Some("r2"), 3), (Some("r1"), 1)]);
    }

    /// recount-e16.1: the makespan runs from the run's first row to its last
    /// VERIFIED merge; a reverted merge after it does not extend it, and a run
    /// with no verified merge has none (unknown, not zero).
    #[test]
    fn makespan_ends_at_the_last_verified_merge() {
        let merged = |line, at, verdict: &str| {
            let mut e = ev(line, at, "orch", "merged", None);
            e.verdict = Some(verdict.into());
            e
        };
        let events = [
            ev(1, "2026-08-19T07:00:00Z", "a", "acquired", Some("x")),
            merged(2, "2026-08-19T07:02:00Z", "verified"),
            merged(3, "2026-08-19T07:03:30Z", "verified"),
            merged(4, "2026-08-19T07:05:00Z", "reverted"),
        ];
        let refs: Vec<&Event> = events.iter().collect();
        let f = verification(&refs).time_to_last_verified_merge;
        assert_eq!(f.value.and_then(|v| v.as_f64()), Some(210.0));
        let c = f.coverage.expect("coverage");
        assert_eq!((c.observed, c.eligible), (2, 3));

        let none = [events[0].clone(), events[3].clone()];
        let refs: Vec<&Event> = none.iter().collect();
        assert_eq!(verification(&refs).time_to_last_verified_merge.value, None);
    }

    /// recount-90g: an orchestrator that only records context and holds the
    /// merge mutex spans the whole run. Under cap 1 the peak is 1, not 2.
    #[test]
    fn peak_concurrency_counts_work_paths_not_the_merge_mutex() {
        let m = ".pact/internal/merge-to-main";
        let events = [
            ev(1, "2026-08-19T07:00:00Z", "orch", "context", None),
            ev(2, "2026-08-19T07:00:01Z", "a", "acquired", Some("x")),
            ev(3, "2026-08-19T07:05:00Z", "a", "released", Some("x")),
            ev(4, "2026-08-19T07:05:01Z", "orch", "acquired", Some(m)),
            ev(5, "2026-08-19T07:05:02Z", "b", "acquired", Some("y")),
            ev(6, "2026-08-19T07:05:03Z", "orch", "released", Some(m)),
            ev(7, "2026-08-19T07:09:00Z", "b", "released", Some("y")),
        ];
        let refs: Vec<&Event> = events.iter().collect();
        let r = runs(&refs, 7200, &[]);
        assert_eq!(r[0].peak_concurrency, 1);
        assert_eq!(
            r[0].agents.len(),
            3,
            "the orchestrator is still an agent of the run"
        );
    }

    /// a (wt/a) then b (wt/b, depends on a), each merged by `o` through the
    /// mutex; `o` finishes last.
    fn chain_events() -> Vec<Event> {
        let row = |line, at, agent, kind, path, bead: Option<&str>, branch: &str, detail: &str| {
            let mut e = ev(line, at, agent, kind, Some(path));
            e.bead = bead.map(Into::into);
            e.branch = Some(branch.into());
            e.worktree = Some(branch.trim_start_matches("wt/").into());
            e.detail = (!detail.is_empty()).then(|| detail.into());
            e
        };
        let m = ".pact/internal/merge-to-main";
        vec![
            row(
                1,
                "2026-12-08T08:00:00Z",
                "wa",
                "acquired",
                "x",
                Some("a"),
                "wt/a",
                "",
            ),
            row(
                2,
                "2026-12-08T08:10:00Z",
                "wa",
                "released",
                "x",
                Some("a"),
                "wt/a",
                "",
            ),
            row(
                3,
                "2026-12-08T08:12:00Z",
                "o",
                "acquired",
                m,
                None,
                "main",
                "merging wt/a into main",
            ),
            row(
                4,
                "2026-12-08T08:20:00Z",
                "wb",
                "acquired",
                "y",
                Some("b"),
                "wt/b",
                "",
            ),
            row(
                5,
                "2026-12-08T08:30:00Z",
                "wb",
                "released",
                "y",
                Some("b"),
                "wt/b",
                "",
            ),
            row(
                6,
                "2026-12-08T08:31:00Z",
                "o",
                "acquired",
                m,
                None,
                "main",
                "merging wt/b into main",
            ),
        ]
    }

    fn chain_plan() -> crate::pact_plan::Plan {
        match crate::pact_plan::parse(
            r#"{"edges":{"a":[],"b":["a"]},"waves":{"a":1,"b":2},"gates":[]}"#,
        ) {
            crate::pact_plan::Read::Present(p) => p,
            _ => unreachable!(),
        }
    }

    fn secs_of(f: &figure::Figure) -> Option<f64> {
        f.value.as_ref().and_then(|n| n.as_f64())
    }

    #[test]
    fn with_no_lease_wait_the_run_path_is_reconstructed_from_the_plan_and_says_so() {
        let events = chain_events();
        let refs: Vec<&Event> = events.iter().collect();
        let p = chain_plan();
        let report = plan::analyse(&refs, &[], Some(&p), 7200, &BTreeMap::new(), &[]).unwrap();
        let mut r = runs(&refs, 7200, &[]);
        assert_eq!(r[0].critical_path.status, "unavailable");
        path::adopt_plan_path(&mut r, Some(&report), &[]);
        let cp = &r[0].critical_path;
        assert_eq!((cp.status, cp.basis), ("estimated", Some("plan-edges")));
        assert_eq!(cp.beads, ["b", "a"]);
        assert_eq!(cp.chain, ["wb", "wa"]);
        assert!(cp.note.contains("not recorded by the run"));
        let a = cp.accounting.as_ref().unwrap();
        assert_eq!(
            a.duration.kind,
            figure::Kind::Estimated,
            "never presented as observed"
        );
        assert_eq!(secs_of(&a.duration), Some(31.0 * 60.0));
        assert_eq!(secs_of(&a.work), Some(20.0 * 60.0));
        assert_eq!(
            secs_of(&a.wait),
            Some(3.0 * 60.0),
            "08:10→08:12 and 08:30→08:31"
        );
        assert_eq!(secs_of(&a.unattributed), Some(8.0 * 60.0));
        assert_eq!(secs_of(&a.start_delay), Some(8.0 * 60.0));
        assert_eq!(secs_of(&a.merge_delay), Some(3.0 * 60.0));
    }

    #[test]
    fn a_recorded_lease_wait_keeps_the_ledger_path() {
        let mut events = chain_events();
        // o waits on y, which wb holds, from 08:25 until it gets it at 08:30.
        let mut refused = ev(7, "2026-12-08T08:25:00Z", "o", "refused", Some("y"));
        refused.holder = Some("wb".into());
        events.push(refused);
        events.push(ev(8, "2026-12-08T08:30:30Z", "o", "acquired", Some("y")));
        events.push(ev(9, "2026-12-08T08:32:00Z", "o", "released", Some("y")));
        let refs: Vec<&Event> = events.iter().collect();
        let (waits, _) = ledger::waits(&refs);
        let p = chain_plan();
        let report = plan::analyse(&refs, &[], Some(&p), 7200, &BTreeMap::new(), &[]).unwrap();
        let mut r = runs(&refs, 7200, &waits);
        path::adopt_plan_path(&mut r, Some(&report), &waits);
        let cp = &r[0].critical_path;
        assert_eq!(cp.basis, Some("ledger-waits"));
        assert_eq!(cp.chain, ["o", "wb"]);
        assert!(cp.beads.is_empty());
        let a = cp.accounting.as_ref().unwrap();
        assert_eq!(
            secs_of(&a.merge_delay),
            None,
            "a ledger path knows no landings"
        );
    }

    #[test]
    fn a_plan_path_outside_the_run_is_not_borrowed() {
        let events = chain_events();
        let refs: Vec<&Event> = events.iter().collect();
        let p = chain_plan();
        let report = plan::analyse(&refs, &[], Some(&p), 7200, &BTreeMap::new(), &[]).unwrap();
        // Only the last two rows form this run (a 5-minute gap splits it).
        let mut r = runs(&refs, 300, &[]);
        let last = r.len() - 1;
        path::adopt_plan_path(&mut r, Some(&report), &[]);
        assert_eq!(r[last].critical_path.basis, None);
        assert!(r[last]
            .critical_path
            .note
            .contains("does not lie inside this run"));
        assert!(r[last].critical_path.accounting.is_none());
    }

    #[test]
    fn unions_merge_and_never_double_count() {
        let t = |s: &str| parse_ts(s).unwrap();
        let v = vec![
            (t("2026-08-19T07:00:00Z"), t("2026-08-19T07:10:00Z")),
            (t("2026-08-19T07:05:00Z"), t("2026-08-19T07:20:00Z")),
            (t("2026-08-19T08:00:00Z"), t("2026-08-19T08:01:00Z")),
        ];
        assert_eq!(union_secs(v), 20 * 60 + 60);
        assert_eq!(human(42), "42s");
        assert_eq!(human(7 * 60 + 3), "7m");
        assert_eq!(human(3 * 3600 + 12 * 60), "3h12m");
    }
}
