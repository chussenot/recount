//! Bead, wave and plan analysis: the orchestration layer of a fleet run.
//!
//! The ledger says who held which path; it does not say which piece of work a
//! hold was for. pact 0.12+ stamps `bead` on the rows written for one, and a
//! wave fleet commits `.pact/plan.json` with the dependency edges, the wave of
//! every bead and the gates that close each wave. Together they answer what
//! the per-agent view cannot, above all when one orchestrator identity acts
//! for many sub-agents and pact files every hold under that one name:
//!
//! - when each bead started, closed and merged, and so how long it waited to
//!   be dispatched after its last dependency became available;
//! - how long each wave and each gate took, and the gap between waves;
//! - which work the plan did not contain;
//! - the chain of dependencies that bounded the run.
//!
//! Every time here is a ledger or message timestamp. What is inferred is what
//! a time MEANS, and each figure says so:
//!
//! - **start**: the bead's first row (an acquire, usually).
//! - **closed**: its first `handoff` message, which pact writes when the bead
//!   is closed in bd. A bead with no dependents writes none; its close is then
//!   approximated by its last release, and the row says which.
//! - **merged**: the merge-mutex acquire whose note names the bead's branch.
//! - **available**: merged if known, else closed: in a worktree fleet a
//!   dependent cannot see the work until it merges.
//!
//! Dependencies are the plan's edges plus every handoff: a handoff from A in
//! thread `bead:B` is pact's own record that B depended on A, which covers the
//! beads a review created after the plan was written.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use serde::Serialize;

use super::{human, Category, Cause, Confidence, Evidence, Finding, EVIDENCE_CAP};
use crate::pact_events::Event;
use crate::pact_messages::Message;
use crate::pact_plan::Plan;

/// A dispatch delay shorter than this is scheduling noise.
pub const DISPATCH_MIN_SECS: i64 = 600;
/// A merge lag shorter than this is the merge itself.
pub const MERGE_LAG_MIN_SECS: i64 = 600;
/// An identity writing from this many worktrees is acting for others.
pub const PROXY_WORKTREES: usize = 3;

#[derive(Debug, Clone, Serialize)]
pub struct BeadRow {
    pub bead: String,
    pub wave: Option<u32>,
    pub gate: bool,
    pub planned: bool,
    pub deps: Vec<String>,
    /// The pact identities that wrote rows for it.
    pub agents: Vec<String>,
    /// The `model` values its rows carry (`PACT_MODEL`), in first-seen order.
    pub models: Vec<String>,
    pub worktrees: Vec<String>,
    pub rows: usize,
    pub start: Option<DateTime<Utc>>,
    pub last_release: Option<DateTime<Utc>>,
    pub closed: Option<DateTime<Utc>>,
    /// `handoff` when a handoff message dates the close, `last-release`
    /// when the last release stands in for it, `null` when neither exists.
    pub closed_from: Option<&'static str>,
    pub merged: Option<DateTime<Utc>>,
    pub available: Option<DateTime<Utc>>,
    /// start → closed (or last release).
    pub span_secs: Option<i64>,
    /// The latest `available` among its dependencies; `null` when one of them
    /// never appears in the ledger.
    pub ready: Option<DateTime<Utc>>,
    /// start − ready, less any fleet-wide pause in between (`paused_secs`).
    /// Negative: it started before its dependencies were in.
    pub dispatch_secs: Option<i64>,
    /// Ledger silence of at least the run-split gap between ready and start:
    /// time nobody worked, so not time this bead waited for dispatch.
    pub paused_secs: Option<i64>,
    /// merged − last release.
    pub merge_lag_secs: Option<i64>,
    #[serde(skip)]
    first_line: usize,
    /// How many merge-mutex acquires named its branch. More than one is a
    /// branch that landed on main and then needed more work.
    pub merge_count: usize,
    #[serde(skip)]
    merge_lines: Vec<usize>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WaveRow {
    pub wave: u32,
    pub planned: usize,
    pub seen: usize,
    pub gates: Vec<String>,
    pub start: Option<DateTime<Utc>>,
    pub end: Option<DateTime<Utc>>,
    pub span_secs: Option<i64>,
    /// Next wave's start − this wave's end. Negative: the waves overlapped.
    pub gap_after_secs: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PathStep {
    pub bead: String,
    pub start: Option<DateTime<Utc>>,
    pub available: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PlanReport {
    /// `plan.json`, or `ledger` when no plan was readable and beads come from
    /// the rows alone.
    pub source: &'static str,
    pub plan_at: Option<DateTime<Utc>>,
    pub beads: Vec<BeadRow>,
    pub waves: Vec<WaveRow>,
    pub unplanned: Vec<String>,
    pub merges: usize,
    pub critical_path: Vec<PathStep>,
    pub critical_path_note: &'static str,
}

fn internal(e: &Event) -> bool {
    e.path
        .as_deref()
        .is_some_and(|p| p.starts_with(".pact/internal/"))
}

fn merge_acquire(e: &Event) -> bool {
    e.kind.as_deref() == Some("acquired")
        && e.path
            .as_deref()
            .is_some_and(|p| p.starts_with(".pact/internal/merge-to-"))
}

/// The branches a merge note names: `merging wt/a wt/b into main`.
fn merged_branches(detail: &str) -> Vec<&str> {
    let Some(rest) = detail.strip_prefix("merging ") else {
        return Vec::new();
    };
    let rest = rest.rsplit_once(" into ").map_or(rest, |(b, _)| b);
    rest.split_whitespace().collect()
}

/// Bead analysis over the window's rows and messages. `None` when no row
/// names a bead and no plan was read: there is nothing to say.
/// `pause_secs`: ledger silence at least this long is a pause of the whole
/// fleet (the same threshold that splits runs), and is taken out of every
/// dispatch delay it falls inside.
pub fn analyse(
    events: &[&Event],
    msgs: &[&Message],
    plan: Option<&Plan>,
    pause_secs: i64,
) -> Option<PlanReport> {
    let mut beads: BTreeMap<String, BeadRow> = BTreeMap::new();
    let mut branch_bead: BTreeMap<String, BTreeMap<String, usize>> = BTreeMap::new();
    let blank = |b: &str| BeadRow {
        bead: b.to_string(),
        wave: plan.and_then(|p| p.waves.get(b).copied()),
        gate: plan.is_some_and(|p| p.gates.contains(b)),
        planned: plan.is_some_and(|p| p.beads().contains(b)),
        deps: plan.map(|p| p.deps(b).to_vec()).unwrap_or_default(),
        agents: Vec::new(),
        models: Vec::new(),
        worktrees: Vec::new(),
        rows: 0,
        start: None,
        last_release: None,
        closed: None,
        closed_from: None,
        merged: None,
        available: None,
        span_secs: None,
        ready: None,
        dispatch_secs: None,
        paused_secs: None,
        merge_lag_secs: None,
        first_line: 0,
        merge_count: 0,
        merge_lines: Vec::new(),
    };
    if let Some(p) = plan {
        for b in p.beads() {
            beads.insert(b.to_string(), blank(b));
        }
    }
    for e in events {
        let Some(b) = e.bead.as_deref() else { continue };
        if internal(e) || e.kind.as_deref() == Some("expired") {
            continue;
        }
        let row = beads.entry(b.to_string()).or_insert_with(|| blank(b));
        row.rows += 1;
        if row.start.is_none() {
            row.start = Some(e.at);
            row.first_line = e.line;
        }
        if !row.agents.contains(&e.agent) {
            row.agents.push(e.agent.clone());
        }
        if let Some(m) = &e.model {
            if !row.models.contains(m) {
                row.models.push(m.clone());
            }
        }
        if let Some(w) = &e.worktree {
            if !row.worktrees.contains(w) {
                row.worktrees.push(w.clone());
            }
        }
        if e.kind.as_deref() == Some("released") {
            row.last_release = Some(e.at);
        }
        if let Some(br) = e
            .branch
            .as_deref()
            .filter(|br| *br != "main" && *br != "master")
        {
            *branch_bead
                .entry(br.to_string())
                .or_default()
                .entry(b.to_string())
                .or_default() += 1;
        }
    }
    if beads.is_empty() {
        return None;
    }
    // A branch `wt/<id>` belongs to bead `<id>` when that is a bead the plan
    // or the ledger knows: rows are sometimes stamped with one bead from
    // another bead's worktree, so a majority vote can hand a branch to the
    // wrong bead. Any other branch belongs to the bead most of its rows were
    // written for.
    let known = |b: &str| beads.contains_key(b) || plan.is_some_and(|p| p.beads().contains(b));
    let owner: BTreeMap<String, String> = branch_bead
        .iter()
        .filter_map(|(br, m)| {
            m.iter()
                .max_by_key(|(_, n)| **n)
                .map(|(b, _)| (br.clone(), b.clone()))
        })
        .collect();
    let bead_of = |br: &str| -> Option<String> {
        br.strip_prefix("wt/")
            .filter(|b| known(b))
            .map(str::to_string)
            .or_else(|| owner.get(br).cloned())
    };
    let mut merges = 0;
    let mut merged_into: Vec<(String, &Event)> = Vec::new();
    for e in events.iter().filter(|e| merge_acquire(e)) {
        merges += 1;
        for br in merged_branches(e.detail.as_deref().unwrap_or("")) {
            if let Some(b) = bead_of(br) {
                merged_into.push((b, e));
            }
        }
    }
    for (b, e) in merged_into {
        // A planned bead seen only in a merge note (a read-only review that
        // leased nothing) still exists: it was merged.
        let row = beads.entry(b.clone()).or_insert_with(|| blank(&b));
        row.merged.get_or_insert(e.at);
        if !row.merge_lines.contains(&e.line) {
            row.merge_count += 1;
            row.merge_lines.push(e.line);
        }
    }
    for m in msgs.iter().filter(|m| m.kind == "handoff") {
        let from = m.handoff_from.as_deref().unwrap_or(&m.from);
        // A handoff from A in thread `bead:B` is pact recording that B
        // depended on A: an edge, even for beads the plan never contained.
        if let Some(to) = m.thread_bead() {
            if to != from && beads.contains_key(to) {
                let row = beads.get_mut(to).expect("checked");
                if !row.deps.iter().any(|d| d == from) {
                    row.deps.push(from.to_string());
                }
            }
        }
        if let Some(row) = beads.get_mut(from) {
            if row.closed.is_none_or(|c| m.at < c) {
                row.closed = Some(m.at);
                row.closed_from = Some("handoff");
            }
        }
    }
    for row in beads.values_mut() {
        if row.closed.is_none() && row.last_release.is_some() {
            row.closed = row.last_release;
            row.closed_from = Some("last-release");
        }
        row.available = row.merged.or(row.closed);
        row.span_secs = row
            .start
            .zip(row.closed)
            .map(|(s, c)| (c - s).num_seconds());
        row.merge_lag_secs = row
            .merged
            .zip(row.last_release)
            .map(|(m, r)| (m - r).num_seconds());
    }
    let silences = silences(events, pause_secs);
    let avail: BTreeMap<String, Option<DateTime<Utc>>> = beads
        .iter()
        .map(|(b, r)| (b.clone(), r.available))
        .collect();
    for row in beads.values_mut() {
        if row.deps.is_empty() {
            continue;
        }
        let ready: Option<Vec<DateTime<Utc>>> = row
            .deps
            .iter()
            .map(|d| avail.get(d).copied().flatten())
            .collect();
        row.ready = ready.and_then(|v| v.into_iter().max());
        if let (Some(s), Some(r)) = (row.start, row.ready) {
            let paused = paused_between(&silences, r, s);
            row.paused_secs = (paused > 0).then_some(paused);
            row.dispatch_secs = Some((s - r).num_seconds() - paused);
        }
    }

    let mut wave_rows: BTreeMap<u32, WaveRow> = BTreeMap::new();
    for row in beads.values() {
        let Some(w) = row.wave else { continue };
        let wr = wave_rows.entry(w).or_insert(WaveRow {
            wave: w,
            planned: 0,
            seen: 0,
            gates: Vec::new(),
            start: None,
            end: None,
            span_secs: None,
            gap_after_secs: None,
        });
        wr.planned += 1;
        if row.gate {
            wr.gates.push(row.bead.clone());
        }
        if let Some(s) = row.start {
            wr.seen += 1;
            wr.start = Some(wr.start.map_or(s, |x| x.min(s)));
        }
        if let Some(a) = row.available.or(row.closed) {
            wr.end = Some(wr.end.map_or(a, |x| x.max(a)));
        }
    }
    let mut waves: Vec<WaveRow> = wave_rows.into_values().collect();
    for w in &mut waves {
        w.span_secs = w.start.zip(w.end).map(|(s, e)| (e - s).num_seconds());
    }
    for i in 0..waves.len().saturating_sub(1) {
        let next = waves[i + 1..].iter().find_map(|w| w.start);
        waves[i].gap_after_secs = waves[i].end.zip(next).map(|(e, n)| (n - e).num_seconds());
    }

    let unplanned: Vec<String> = match plan {
        Some(_) => beads
            .values()
            .filter(|r| !r.planned)
            .map(|r| r.bead.clone())
            .collect(),
        None => Vec::new(),
    };
    let critical_path = critical_path(&beads);
    Some(PlanReport {
        source: if plan.is_some() { "plan.json" } else { "ledger" },
        plan_at: plan.and_then(|p| p.at),
        beads: beads.into_values().collect(),
        waves,
        unplanned,
        merges,
        critical_path,
        critical_path_note: "estimated: follows the plan's dependency edges (and handoff threads) back from the last bead with a dependency to become available, taking at each step the dependency that became available latest. Dependencies outside the plan, and any limit on how many beads ran at once, are not visible to it.",
    })
}

/// Every stretch of ledger silence at least `min_secs` long.
fn silences(events: &[&Event], min_secs: i64) -> Vec<(DateTime<Utc>, DateTime<Utc>)> {
    let mut at: Vec<DateTime<Utc>> = events.iter().map(|e| e.at).collect();
    at.sort();
    at.windows(2)
        .filter(|w| (w[1] - w[0]).num_seconds() >= min_secs)
        .map(|w| (w[0], w[1]))
        .collect()
}

/// Seconds of `silences` inside `[from, to]`.
fn paused_between(
    silences: &[(DateTime<Utc>, DateTime<Utc>)],
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> i64 {
    silences
        .iter()
        .map(|(a, b)| ((*b).min(to) - (*a).max(from)).num_seconds().max(0))
        .sum()
}

fn critical_path(beads: &BTreeMap<String, BeadRow>) -> Vec<PathStep> {
    // Start from the last bead to become available among those with any
    // dependency: a late fix with none (typically created by a review, so
    // outside the plan) is a path of one, which says nothing.
    let last = |with_deps: bool| {
        beads
            .values()
            .filter(|r| r.available.is_some() && (!with_deps || !r.deps.is_empty()))
            .max_by_key(|r| r.available)
    };
    let Some(mut cur) = last(true).or_else(|| last(false)) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    loop {
        out.push(PathStep {
            bead: cur.bead.clone(),
            start: cur.start,
            available: cur.available,
        });
        seen.insert(cur.bead.clone());
        let next = cur
            .deps
            .iter()
            .filter_map(|d| beads.get(d))
            .filter(|r| r.available.is_some() && !seen.contains(&r.bead))
            .max_by_key(|r| r.available);
        match next {
            Some(n) => cur = n,
            None => break,
        }
    }
    out
}

fn base(kind: &'static str, row: &BeadRow, start: DateTime<Utc>) -> Finding {
    Finding {
        category: Category::Orchestration,
        kind,
        agent: row.agents.first().cloned(),
        counterpart: None,
        paths: Vec::new(),
        attribution: format!("bead {}", row.bead),
        start,
        end: None,
        measured_secs: None,
        estimated_secs: None,
        count: 1,
        confidence: Confidence::Strong,
        summary: String::new(),
        why: String::new(),
        improvement: String::new(),
        cause: Cause::Unattributed,
        evidence: Vec::new(),
    }
}

/// Findings from the bead analysis, plus the two identity findings that need
/// only the ledger.
pub fn findings(report: Option<&PlanReport>, events: &[&Event]) -> Vec<Finding> {
    let mut out = identity(events);
    let Some(r) = report else { return out };
    let by_bead: BTreeMap<&str, &BeadRow> = r.beads.iter().map(|b| (b.bead.as_str(), b)).collect();
    let first_row = |b: &BeadRow| events.iter().find(|e| e.line == b.first_line).copied();
    for b in &r.beads {
        if let (Some(d), Some(start), Some(ready)) = (b.dispatch_secs, b.start, b.ready) {
            let gating = b
                .deps
                .iter()
                .filter_map(|d| by_bead.get(d.as_str()))
                .max_by_key(|r| r.available)
                .map(|r| r.bead.clone());
            if d >= DISPATCH_MIN_SECS {
                let mut f = base("dispatch-delay", b, ready);
                f.end = Some(start);
                f.estimated_secs = Some(d);
                f.counterpart = gating.clone();
                f.summary = format!(
                    "{} started {} after its last dependency{} became available{}",
                    b.bead,
                    human(d),
                    gating
                        .as_deref()
                        .map(|g| format!(" ({g})"))
                        .unwrap_or_default(),
                    b.paused_secs
                        .map(|p| format!(", not counting {} the whole fleet was silent", human(p)))
                        .unwrap_or_default()
                );
                f.why = "every dependency the plan lists had closed (and merged, where the ledger shows a merge); nothing recorded says what the bead waited for: a limit on concurrent agents, a wave boundary, the orchestrator's attention, or a dependency the plan does not list".into();
                f.improvement = "dispatch a bead when its dependencies merge (`bd ready`) rather than when its wave opens; if a concurrency cap is the reason, the cap, not the plan, sets the pace".into();
                if let Some(e) = first_row(b) {
                    f.evidence
                        .push(Evidence::ledger(e, format!("first row for {}", b.bead)));
                }
                f.evidence.push(Evidence {
                    source: "plan",
                    file: None,
                    line: None,
                    detail: format!("depends on {}", b.deps.join(", ")),
                });
                out.push(f);
            } else if d < -60 {
                let mut f = base("started-before-dependency", b, start);
                f.end = Some(ready);
                f.confidence = Confidence::Possible;
                f.counterpart = gating.clone();
                f.estimated_secs = Some(-d);
                f.summary = format!(
                    "{} started {} before its dependency{} became available",
                    b.bead,
                    human(-d),
                    gating
                        .as_deref()
                        .map(|g| format!(" {g}"))
                        .unwrap_or_default()
                );
                f.why = "in a worktree fleet a branch cut before its dependency merged does not contain it; that is rework if the bead built on the dependency, and nothing at all if it only read ahead".into();
                f.improvement = "start dependent beads from a base that contains their dependencies, or record why early start was safe".into();
                if let Some(e) = first_row(b) {
                    f.evidence
                        .push(Evidence::ledger(e, format!("first row for {}", b.bead)));
                }
                out.push(f);
            }
        }
        if let (Some(lag), Some(rel), Some(merged)) = (b.merge_lag_secs, b.last_release, b.merged) {
            if lag >= MERGE_LAG_MIN_SECS {
                let mut f = base("merge-lag", b, rel);
                f.end = Some(merged);
                f.measured_secs = Some(lag);
                f.confidence = Confidence::Confirmed;
                f.summary = format!(
                    "{} was merged {} after its last release",
                    b.bead,
                    human(lag)
                );
                f.why = "the work was finished and released, and sat outside the main branch, invisible to every bead that depends on it, until the merge".into();
                f.improvement = "merge each branch when its bead closes (`pact merge --verify`) instead of batching merges".into();
                out.push(f);
            }
        }
    }
    for b in r.beads.iter().filter(|b| b.merge_count > 1) {
        let lines: Vec<&Event> = b
            .merge_lines
            .iter()
            .filter_map(|l| events.iter().find(|e| e.line == *l).copied())
            .collect();
        let (Some(first), Some(last)) = (lines.first(), lines.last()) else {
            continue;
        };
        let mut f = base("remerge", b, first.at);
        f.category = Category::Rework;
        f.end = Some(last.at);
        f.count = b.merge_count - 1;
        f.confidence = Confidence::Confirmed;
        f.summary = format!(
            "{}'s branch went through the merge mutex {} times",
            b.bead, b.merge_count
        );
        f.evidence = lines
            .iter()
            .map(|e| Evidence::ledger(e, "merge-to-main naming this branch"))
            .collect();
        f.why = "the branch landed, then landed again: either the first merge was reverted by `--verify`, or work continued on a branch already on main. The ledger records the merges, not which".into();
        f.improvement = "close a bead's branch once it merges; route follow-up work to a new bead so its cost is visible".into();
        out.push(f);
    }
    if !r.unplanned.is_empty() {
        let rows: Vec<&BeadRow> = r
            .unplanned
            .iter()
            .filter_map(|b| by_bead.get(b.as_str()).copied())
            .collect();
        let start = rows
            .iter()
            .filter_map(|b| b.start)
            .min()
            .unwrap_or_else(Utc::now);
        let spans: i64 = rows.iter().filter_map(|b| b.span_secs).sum();
        let mut f = Finding {
            category: Category::Orchestration,
            kind: "unplanned-work",
            agent: None,
            counterpart: None,
            paths: Vec::new(),
            attribution: "plan".into(),
            start,
            end: rows.iter().filter_map(|b| b.closed).max(),
            measured_secs: Some(spans),
            estimated_secs: None,
            count: rows.len(),
            confidence: Confidence::Confirmed,
            summary: format!(
                "{} bead(s) in the ledger are not in the plan; their spans add up to {}",
                rows.len(),
                human(spans)
            ),
            why: "the plan is what was intended when it was written; these beads were created after it, most often by a review gate. Whether that is discovered scope or rework is not recorded".into(),
            improvement: "label review-created beads with the gate that created them, so the retro can tell discovered scope from rework".into(),
            cause: Cause::Decomposition,
            evidence: Vec::new(),
        };
        for b in rows.iter().take(EVIDENCE_CAP) {
            f.evidence.push(Evidence {
                source: "ledger",
                file: None,
                line: Some(b.first_line),
                detail: format!("{}: first row, not in plan.json", b.bead),
            });
        }
        out.push(f);
    }
    out
}

/// Two identity findings: one identity writing from many worktrees, and pact
/// refusing an identity's own lease because two worktrees share it.
fn identity(events: &[&Event]) -> Vec<Finding> {
    let mut out = Vec::new();
    let mut from: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    let mut rows: BTreeMap<&str, Vec<&Event>> = BTreeMap::new();
    for e in events {
        if let Some(w) = e
            .invoked_from
            .as_deref()
            .filter(|w| *w != "main" && *w != "outside")
        {
            from.entry(&e.agent).or_default().insert(w);
            rows.entry(&e.agent).or_default().push(e);
        }
    }
    for (agent, wts) in &from {
        if wts.len() < PROXY_WORKTREES {
            continue;
        }
        let rs = &rows[agent];
        // Worktrees named after the agent itself (`garner-millrace-8zo`) look
        // just as much like one agent moving between its own beads; only
        // worktrees named for something else point at an orchestrator.
        let own = wts.iter().filter(|w| w.contains(*agent)).count();
        let (confidence, why) = if own * 2 >= wts.len() {
            (
                Confidence::Possible,
                "most of these worktrees carry the agent's own name, so this is as likely one agent moving between its own beads as an orchestrator holding leases for sub-agents; the ledger cannot tell the two apart",
            )
        } else {
            (
                Confidence::Strong,
                "one identity acting from many worktrees named for other work is an orchestrator holding leases for its sub-agents; pact files every one of those holds under that name, so per-agent figures cannot tell the sub-agents apart (the per-bead table can)",
            )
        };
        out.push(Finding {
            category: Category::Orchestration,
            kind: "shared-identity",
            agent: Some(agent.to_string()),
            counterpart: None,
            paths: Vec::new(),
            attribution: "ledger".into(),
            start: rs[0].at,
            end: rs.last().map(|e| e.at),
            measured_secs: None,
            estimated_secs: None,
            count: rs.len(),
            confidence,
            summary: format!(
                "{agent} wrote {} rows from {} different worktrees",
                rs.len(),
                wts.len()
            ),
            why: why.into(),
            improvement: "give every worktree its own PACT_AGENT, even when the orchestrator commits for it, so holds, waits and expiries are attributed to the work that caused them".into(),
            cause: Cause::AgentBehavior,
            evidence: rs
                .iter()
                .take(EVIDENCE_CAP)
                .map(|e| Evidence::ledger(e, format!("from worktree {}", e.invoked_from.as_deref().unwrap_or("?"))))
                .collect(),
        });
    }
    let mut collisions: BTreeMap<&str, Vec<&Event>> = BTreeMap::new();
    for e in events {
        if e.kind.as_deref() == Some("refused") && e.holder.as_deref() == Some(e.agent.as_str()) {
            collisions.entry(&e.agent).or_default().push(e);
        }
    }
    for (agent, rs) in collisions {
        let paths: BTreeSet<String> = rs.iter().filter_map(|e| e.path.clone()).collect();
        out.push(Finding {
            category: Category::Coordination,
            kind: "self-refusal",
            agent: Some(agent.to_string()),
            counterpart: None,
            paths: paths.into_iter().collect(),
            attribution: "ledger".into(),
            start: rs[0].at,
            end: rs.last().map(|e| e.at),
            measured_secs: None,
            estimated_secs: None,
            count: rs.len(),
            confidence: Confidence::Confirmed,
            summary: format!(
                "pact refused {agent} {} time(s) a lease {agent} itself held from another worktree",
                rs.len()
            ),
            why: "two worktrees under one identity look to pact exactly like one agent resuming, so it cannot tell the holder from the requester and refuses; the work behind the refusal waits on itself".into(),
            improvement: "one PACT_AGENT per worktree; pact's own refusal message says the same".into(),
            cause: Cause::AgentBehavior,
            evidence: rs
                .iter()
                .take(EVIDENCE_CAP)
                .map(|e| Evidence::ledger(e, format!("refused {}", e.path.as_deref().unwrap_or("?"))))
                .collect(),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pact_plan::{parse, Read};

    #[allow(clippy::too_many_arguments)]
    fn ev(
        line: usize,
        at: &str,
        agent: &str,
        kind: &str,
        path: &str,
        bead: Option<&str>,
        branch: &str,
        detail: &str,
    ) -> Event {
        Event {
            line,
            at: crate::model::parse_ts(at).unwrap(),
            agent: agent.into(),
            path: Some(path.into()),
            invoked_from: Some(branch.trim_start_matches("wt/").into()),
            detail: Some(detail.into()),
            harness: None,
            model: None,
            harness_session: None,
            harness_subagent: None,
            branch: Some(branch.into()),
            kind: Some(kind.into()),
            holder: None,
            ttl_secs: None,
            bead: bead.map(Into::into),
            worktree: Some(branch.trim_start_matches("wt/").into()),
        }
    }

    fn plan() -> Plan {
        let Read::Present(p) =
            parse(r#"{"edges":{"a":[],"b":["a"]},"waves":{"a":1,"b":2},"gates":[]}"#)
        else {
            unreachable!()
        };
        p
    }

    #[test]
    fn a_bead_dispatched_long_after_its_dependency_merged_is_flagged() {
        let events = [
            ev(
                1,
                "2026-12-08T08:00:00Z",
                "o",
                "acquired",
                "x",
                Some("a"),
                "wt/a",
                "",
            ),
            ev(
                2,
                "2026-12-08T08:10:00Z",
                "o",
                "released",
                "x",
                Some("a"),
                "wt/a",
                "",
            ),
            ev(
                3,
                "2026-12-08T08:30:00Z",
                "o",
                "acquired",
                ".pact/internal/merge-to-main",
                Some("a"),
                "main",
                "merging wt/a into main",
            ),
            ev(
                4,
                "2026-12-08T09:30:00Z",
                "o",
                "acquired",
                "y",
                Some("b"),
                "wt/b",
                "",
            ),
            ev(
                5,
                "2026-12-08T09:40:00Z",
                "o",
                "released",
                "y",
                Some("b"),
                "wt/b",
                "",
            ),
        ];
        let refs: Vec<&Event> = events.iter().collect();
        let p = plan();
        let r = analyse(&refs, &[], Some(&p), 7200).unwrap();
        let a = r.beads.iter().find(|b| b.bead == "a").unwrap();
        assert_eq!(a.merge_lag_secs, Some(1200));
        assert_eq!(a.closed_from, Some("last-release"));
        let b = r.beads.iter().find(|b| b.bead == "b").unwrap();
        assert_eq!(b.dispatch_secs, Some(3600));
        assert_eq!(r.waves.len(), 2);
        assert_eq!(r.waves[0].gap_after_secs, Some(3600));
        assert_eq!(
            r.critical_path
                .iter()
                .map(|s| s.bead.as_str())
                .collect::<Vec<_>>(),
            ["b", "a"]
        );
        let f = findings(Some(&r), &refs);
        assert!(f
            .iter()
            .any(|f| f.kind == "dispatch-delay" && f.estimated_secs == Some(3600)));
        assert!(f
            .iter()
            .any(|f| f.kind == "merge-lag" && f.measured_secs == Some(1200)));
        // "o" wrote from two worktrees only: not a shared-identity finding.
        assert!(!f.iter().any(|f| f.kind == "shared-identity"));
    }

    #[test]
    fn beads_outside_the_plan_are_unplanned_work() {
        let events = [
            ev(
                1,
                "2026-12-08T08:00:00Z",
                "o",
                "acquired",
                "x",
                Some("a"),
                "wt/a",
                "",
            ),
            ev(
                2,
                "2026-12-08T08:00:00Z",
                "o",
                "acquired",
                "z",
                Some("x9"),
                "wt/x9",
                "",
            ),
            ev(
                3,
                "2026-12-08T08:20:00Z",
                "o",
                "released",
                "z",
                Some("x9"),
                "wt/x9",
                "",
            ),
        ];
        let refs: Vec<&Event> = events.iter().collect();
        let p = plan();
        let r = analyse(&refs, &[], Some(&p), 7200).unwrap();
        assert_eq!(r.unplanned, ["x9"]);
        let f = findings(Some(&r), &refs);
        let u = f.iter().find(|f| f.kind == "unplanned-work").unwrap();
        assert_eq!(u.measured_secs, Some(1200));
    }

    #[test]
    fn one_identity_refused_its_own_lease_from_another_worktree() {
        let mut r = ev(
            1,
            "2026-12-08T08:00:00Z",
            "o",
            "refused",
            "README.md",
            None,
            "wt/c",
            "",
        );
        r.holder = Some("o".into());
        let others = [
            ev(
                2,
                "2026-12-08T08:01:00Z",
                "o",
                "acquired",
                "a",
                None,
                "wt/d",
                "",
            ),
            ev(
                3,
                "2026-12-08T08:02:00Z",
                "o",
                "acquired",
                "b",
                None,
                "wt/e",
                "",
            ),
        ];
        let mut refs: Vec<&Event> = vec![&r];
        refs.extend(others.iter());
        let f = identity(&refs);
        assert!(f.iter().any(|f| f.kind == "self-refusal" && f.count == 1));
        assert!(f
            .iter()
            .any(|f| f.kind == "shared-identity" && f.count == 3));
    }

    #[test]
    fn merge_notes_name_their_branches() {
        assert_eq!(
            merged_branches("merging wt/a wt/b into main"),
            ["wt/a", "wt/b"]
        );
        assert!(merged_branches("something else").is_empty());
    }

    #[test]
    fn a_branch_name_wins_over_a_majority_and_a_merge_note_alone_makes_a_bead() {
        let Read::Present(p) = parse(
            r#"{"edges":{"a":[],"b":["a"],"r":["a"]},"waves":{"a":1,"b":2,"r":2},"gates":["r"]}"#,
        ) else {
            unreachable!()
        };
        // b's files are released from a's worktree: two of wt/a's three rows
        // carry bead b, which must not hand wt/a to b.
        let mut e = vec![
            ev(
                1,
                "2026-12-08T08:00:00Z",
                "o",
                "acquired",
                "x",
                Some("a"),
                "wt/a",
                "",
            ),
            ev(
                2,
                "2026-12-08T08:05:00Z",
                "o",
                "released",
                "y",
                Some("b"),
                "wt/a",
                "",
            ),
            ev(
                3,
                "2026-12-08T08:05:00Z",
                "o",
                "released",
                "z",
                Some("b"),
                "wt/a",
                "",
            ),
            ev(
                4,
                "2026-12-08T08:06:00Z",
                "o",
                "acquired",
                "w",
                Some("b"),
                "wt/b",
                "",
            ),
            ev(
                5,
                "2026-12-08T08:07:00Z",
                "o",
                "released",
                "w",
                Some("b"),
                "wt/b",
                "",
            ),
        ];
        // One batch merging both branches and a read-only review that
        // leased nothing; then b's branch lands a second time.
        for (line, at) in [(6, "2026-12-08T08:10:00Z"), (7, "2026-12-08T08:30:00Z")] {
            let detail = if line == 6 {
                "merging wt/a wt/b wt/r into main"
            } else {
                "merging wt/b into main"
            };
            e.push(ev(
                line,
                at,
                "o",
                "acquired",
                ".pact/internal/merge-to-main",
                Some("a"),
                "main",
                detail,
            ));
        }
        let refs: Vec<&Event> = e.iter().collect();
        let r = analyse(&refs, &[], Some(&p), 7200).unwrap();
        let get = |id: &str| r.beads.iter().find(|b| b.bead == id).unwrap();
        assert_eq!(get("a").merge_count, 1);
        assert_eq!(get("b").merge_count, 2);
        assert_eq!(get("r").merge_count, 1, "seen only in the merge note");
        assert!(get("r").start.is_none());
        let f = findings(Some(&r), &refs);
        let remerge: Vec<&Finding> = f.iter().filter(|f| f.kind == "remerge").collect();
        assert_eq!(remerge.len(), 1);
        assert_eq!(remerge[0].attribution, "bead b");
    }

    #[test]
    fn a_fleet_wide_pause_is_not_a_dispatch_delay() {
        let p = plan();
        let e = [
            ev(
                1,
                "2026-12-08T08:00:00Z",
                "o",
                "acquired",
                "x",
                Some("a"),
                "wt/a",
                "",
            ),
            ev(
                2,
                "2026-12-08T08:10:00Z",
                "o",
                "released",
                "x",
                Some("a"),
                "wt/a",
                "",
            ),
            // Three hours of silence, then b starts 20 minutes later.
            ev(
                3,
                "2026-12-08T11:10:00Z",
                "o",
                "acquired",
                "q",
                Some("q"),
                "wt/q",
                "",
            ),
            ev(
                4,
                "2026-12-08T11:30:00Z",
                "o",
                "acquired",
                "y",
                Some("b"),
                "wt/b",
                "",
            ),
        ];
        let refs: Vec<&Event> = e.iter().collect();
        let r = analyse(&refs, &[], Some(&p), 7200).unwrap();
        let b = r.beads.iter().find(|b| b.bead == "b").unwrap();
        assert_eq!(b.paused_secs, Some(3 * 3600));
        assert_eq!(b.dispatch_secs, Some(20 * 60));
        let f = findings(Some(&r), &refs);
        let d = f.iter().find(|f| f.kind == "dispatch-delay").unwrap();
        assert_eq!(d.estimated_secs, Some(20 * 60));
        assert!(d.summary.contains("not counting 3h"), "{}", d.summary);
    }
}
