//! Bead, wave and plan analysis: the orchestration layer of a fleet run.
//!
//! The ledger says who held which path; it does not say which piece of work a
//! hold was for. pact 0.12+ stamps `bead` on the rows written for one, and a
//! wave fleet commits `.pact/plan.json` with the dependency edges, the wave of
//! every bead and the gates that close each wave. Together they answer what
//! the per-agent view cannot, above all when one orchestrator identity acts
//! for many sub-agents and pact files every hold under that one name:
//!
//! - when each bead was first seen, closed and merged, and so how long after
//!   its last dependency became available its first ledger row came;
//! - how long each wave and each gate took, and the gap between waves;
//! - which work the plan did not contain;
//! - the chain of dependencies that bounded the run.
//!
//! Every time here is a ledger or message timestamp. What is inferred is what
//! a time MEANS, and each figure says so:
//!
//! - **start**: the bead's first row (an acquire, usually).
//! - **closed**: when bd closed it (`.beads/interactions.jsonl`, observed);
//!   else its first `handoff`, else its last release, both estimates, and the
//!   row says which. A handoff is not a close: pact sends one optionally, for
//!   beads with dependents, before, after or without `bd close`.
//! - **merged**: the `merged` row (pact 0.18) that lands it; on older ledgers
//!   the merge-mutex acquire whose note names the bead's branch.
//! - **available**: merged if known, else closed: in a worktree fleet a
//!   dependent cannot see the work until it merges.
//!
//! Dependencies are the plan's edges plus every handoff: a handoff from A in
//! thread `bead:B` is pact's own record that B depended on A, which covers the
//! beads a review created after the plan was written.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use serde::Serialize;

use super::figure::Figure;
use super::outcomes::OUTCOMES;
use super::{human, Category, Cause, Confidence, Evidence, Finding, EVIDENCE_CAP};
use crate::pact_events::Event;
use crate::pact_messages::Message;
use crate::pact_plan::Plan;

/// A ready-to-first-activity interval shorter than this is scheduling noise.
pub const READY_MIN_SECS: i64 = 600;
/// A merge lag shorter than this is the merge itself.
pub const MERGE_LAG_MIN_SECS: i64 = 600;
/// An identity writing from this many worktrees is acting for others.
pub const PROXY_WORKTREES: usize = 3;

#[derive(Debug, Clone, Default, Serialize)]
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
    /// `bead-closed` when bd's export records the close (observed);
    /// `handoff` when the bead's first handoff stands in for it, `last-release`
    /// when its last release does (both estimated); `null` when nothing does.
    /// A handoff is not a close: pact sends one optionally, for beads with
    /// dependents, before, after or without `bd close`.
    pub closed_from: Option<&'static str>,
    /// The bead's first handoff message, whatever dates `closed`.
    pub handed_off: Option<DateTime<Utc>>,
    /// The structured fields that first handoff carries (pact's `--state`,
    /// `--evidence`, `--remaining`, `--accept`); empty for a free-text one
    /// or none. Presence only, for comparing the two (study Experiment D).
    pub handoff_fields: Vec<&'static str>,
    /// When `pact plan add` added it to the plan; `null` for a bead the plan
    /// had from the start.
    pub added: Option<DateTime<Utc>>,
    pub merged: Option<DateTime<Utc>>,
    /// `merged-row` when a `merged` row (pact 0.18+) dates the merge,
    /// `mutex-note` when only the merge-mutex acquire's note names the
    /// branch, `null` when nothing records a merge.
    pub merged_from: Option<&'static str>,
    /// The verdict of the `merged` row that landed it, else of the last one
    /// that named it (a `reverted` bead has a verdict and no `merged`).
    pub verdict: Option<String>,
    /// That row's `verify_secs`: observed, `null` when no command ran.
    pub verify_secs: Option<f64>,
    pub available: Option<DateTime<Utc>>,
    /// start → closed (or last release).
    pub span_secs: Option<i64>,
    /// The latest `available` among its dependencies; `null` when one of them
    /// never appears in the ledger.
    pub ready: Option<DateTime<Utc>>,
    /// First observed activity − ready, less any pause in between
    /// (`paused_secs`). Not a dispatch delay: nothing records when the agent
    /// was started, and it may have worked before its first lease. Negative:
    /// its first row came before its dependencies were in.
    pub ready_to_first_activity_secs: Option<i64>,
    /// The same interval as a figure.
    pub ready_to_first_observed_activity: Option<Figure>,
    /// Ledger silence of at least the run-split gap, and time under a declared
    /// `fleet-state paused`, between ready and first activity.
    pub paused_secs: Option<i64>,
    /// merged − closed.
    pub merge_lag_secs: Option<i64>,
    /// The same interval as a figure, whose kind follows the closure source.
    pub merge_lag: Option<Figure>,
    #[serde(skip)]
    first_line: usize,
    /// How many merge-mutex acquires named its branch. More than one is a
    /// branch that landed on main and then needed more work.
    pub merge_count: usize,
    #[serde(skip)]
    merge_lines: Vec<usize>,
    /// What became of the bead: `verified-merged` (landed, the merge
    /// verification command passed), `merged-unverified` (landed without a
    /// passing command, or known only from a mutex note), `closed-unmerged`
    /// (closed in the tracker or handed off, never landed), `abandoned` (no
    /// landing and no close, and its last hold expired or was reclaimed, or its
    /// last merge was reverted), `open` (none of these: in progress, or not
    /// started, as far as the records go).
    pub outcome: &'static str,
    /// The record that decided `outcome`, in words.
    pub outcome_why: String,
    /// How the bead's last hold ended, by row kind; `null` without holds.
    #[serde(skip)]
    last_hold_end: Option<&'static str>,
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
    /// Outcome → beads, over every bead in the report.
    pub outcomes: BTreeMap<&'static str, usize>,
    /// The same counts as figures, so a comparison can carry their evidence:
    /// each outcome's kind is the weakest record that decided a bead in it,
    /// and its coverage says how many of them a recorded row decided rather
    /// than the absence of one. Filled by [`outcome_figures`] once the caller
    /// knows whether the tracker's export was read.
    pub outcome_figures: BTreeMap<&'static str, Figure>,
    /// Every handoff as an edge to the bead it was posted to ([`super::handoff`]).
    pub handoffs: Vec<super::handoff::Handoff>,
    pub critical_path: Vec<PathStep>,
    pub critical_path_note: &'static str,
}

fn internal(e: &Event) -> bool {
    e.path
        .as_deref()
        .is_some_and(|p| p.starts_with(".pact/internal/"))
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
/// ready-to-first-activity interval it falls inside.
pub fn analyse(
    events: &[&Event],
    msgs: &[&Message],
    plan: Option<&Plan>,
    pause_secs: i64,
    closes: &BTreeMap<String, DateTime<Utc>>,
    declared: &[super::Interval],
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
        handed_off: None,
        handoff_fields: Vec::new(),
        added: plan.and_then(|p| p.additions.iter().find(|a| a.bead == b).and_then(|a| a.at)),
        merged: None,
        merged_from: None,
        verdict: None,
        verify_secs: None,
        available: None,
        span_secs: None,
        ready: None,
        ready_to_first_activity_secs: None,
        ready_to_first_observed_activity: None,
        paused_secs: None,
        merge_lag_secs: None,
        merge_lag: None,
        first_line: 0,
        merge_count: 0,
        merge_lines: Vec::new(),
        outcome: "open",
        outcome_why: String::new(),
        last_hold_end: None,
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
    // Each merge attempt is a merge-mutex acquire. A `merged` row written
    // while that acquire's mutex is held supersedes the acquire's note: the
    // row names the branch AND the bead pact resolved for it, so it decides
    // the attribution when the two disagree, and its verdict says whether
    // anything landed.
    let mut merges = 0;
    let mut by_note: Vec<&Event> = Vec::new();
    let mut rows: Vec<&Event> = Vec::new();
    let mut open: BTreeMap<&str, (&Event, bool)> = BTreeMap::new();
    let mut sorted: Vec<&&Event> = events.iter().collect();
    sorted.sort_by_key(|e| (e.at, e.line));
    for e in sorted {
        let Some(path) = e
            .path
            .as_deref()
            .filter(|p| p.starts_with(".pact/internal/merge-to-"))
        else {
            continue;
        };
        match e.kind.as_deref() {
            Some("acquired") => {
                merges += 1;
                if let Some((a, false)) = open.insert(path, (e, false)) {
                    by_note.push(a);
                }
            }
            Some("merged") => {
                rows.push(e);
                if let Some(o) = open.get_mut(path) {
                    o.1 = true;
                }
            }
            _ => {}
        }
    }
    by_note.extend(open.into_values().filter(|(_, seen)| !seen).map(|(a, _)| a));
    // Once a pact writes `merged` rows on a mutex (0.18+), an attempt that
    // left none did not land: git aborted it, on a conflict say. Only the
    // attempts before the first such row are read by their note.
    by_note.retain(|a| {
        !rows
            .iter()
            .any(|m| m.path == a.path && (m.at, m.line) <= (a.at, a.line))
    });
    by_note.sort_by_key(|e| e.line);
    let mut merged_into: Vec<(String, &Event, &'static str)> = Vec::new();
    for e in &rows {
        for m in &e.merged {
            if let Some(b) = m.bead.clone().or_else(|| bead_of(&m.branch)) {
                merged_into.push((b, e, "merged-row"));
            }
        }
    }
    for e in by_note {
        for br in merged_branches(e.detail.as_deref().unwrap_or("")) {
            if let Some(b) = bead_of(br) {
                merged_into.push((b, e, "mutex-note"));
            }
        }
    }
    merged_into.sort_by_key(|(_, e, _)| (e.at, e.line));
    for (b, e, from) in merged_into {
        // A planned bead seen only in a merge (a read-only review that leased
        // nothing) still exists: it was merged.
        let row = beads.entry(b.clone()).or_insert_with(|| blank(&b));
        let landed = !matches!(e.verdict.as_deref(), Some("reverted" | "revert-failed"));
        if row.merged.is_none() {
            row.verdict = e.verdict.clone();
            row.verify_secs = e.verify_secs;
            row.merged_from = Some(from);
        }
        if !landed {
            continue;
        }
        if row.merged.is_none() {
            row.merged = Some(e.at);
        }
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
            if row.handed_off.is_none_or(|c| m.at < c) {
                row.handed_off = Some(m.at);
                row.handoff_fields = m.handoff_fields.clone();
            }
        }
    }
    for (b, row) in beads.iter_mut() {
        (row.closed, row.closed_from) = if let Some(c) = closes.get(b) {
            (Some(*c), Some("bead-closed"))
        } else if row.handed_off.is_some() {
            (row.handed_off, Some("handoff"))
        } else if row.last_release.is_some() {
            (row.last_release, Some("last-release"))
        } else {
            (None, None)
        };
        row.available = row.merged.or(row.closed);
        row.span_secs = row
            .start
            .zip(row.closed)
            .map(|(s, c)| (c - s).num_seconds());
        let lag = row.merged.zip(row.closed).map(|(m, c)| m - c);
        row.merge_lag_secs = lag.map(|d| d.num_seconds());
        if let (Some(d), Some(m), Some(c)) = (lag, row.merged_from, row.closed_from) {
            row.merge_lag = Some(Figure::derived_seconds(Some(secs(d)), &[m, c]));
        }
    }
    // How each bead's last hold ended. Ending rows (an expiry, a reclaim)
    // carry no bead, so they are tied to the acquire they close, by path.
    let mut holding: BTreeMap<&str, &str> = BTreeMap::new();
    let mut ordered: Vec<&&Event> = events.iter().collect();
    ordered.sort_by_key(|e| (e.at, e.line));
    for e in ordered {
        let Some(path) = e.path.as_deref().filter(|_| !internal(e)) else {
            continue;
        };
        let end: Option<&'static str> = match e.kind.as_deref() {
            Some("acquired") => {
                if let Some(b) = e.bead.as_deref() {
                    holding.insert(path, b);
                }
                None
            }
            Some("released") => Some("released"),
            Some("expired") => Some("expired"),
            Some("reclaimed") => Some("reclaimed"),
            Some("stolen") => Some("stolen"),
            Some("force-released") => Some("force-released"),
            _ => None,
        };
        if let Some(k) = end {
            if let Some(b) = holding.remove(path) {
                if let Some(row) = beads.get_mut(b) {
                    row.last_hold_end = Some(k);
                }
            }
        }
    }
    for row in beads.values_mut() {
        (row.outcome, row.outcome_why) = outcome(row);
    }
    let mut silences = silences(events, pause_secs);
    silences.extend(declared.iter().copied());
    let silences = super::union(silences);
    // What dated each bead's availability: its landing's source, else its
    // closure's.
    let from_of: BTreeMap<String, Option<&'static str>> = beads
        .iter()
        .map(|(b, r)| {
            (
                b.clone(),
                if r.merged.is_some() {
                    r.merged_from
                } else {
                    r.closed_from
                },
            )
        })
        .collect();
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
            let d = (s - r).num_milliseconds() as f64 / 1000.0 - paused as f64;
            row.ready_to_first_activity_secs = Some((s - r).num_seconds() - paused);
            // Ready is a landing (merged row or note) or a close of some kind;
            // the first activity is a ledger row.
            let mut src: Vec<&'static str> = vec!["plan.json", "ledger"];
            for dep in &row.deps {
                if let Some(f) = from_of.get(dep).copied().flatten() {
                    src.push(f);
                }
            }
            if paused > 0 && !declared.is_empty() {
                src.push("context-row");
            }
            row.ready_to_first_observed_activity = Some(
                Figure::derived_seconds((d >= 0.0).then_some(d), &src)
                    .limited("the first ledger row naming the bead is not its dispatch: the agent may have started earlier and leased late")
                    .limited_if(d < 0.0, "its first row came before its dependencies were in: no wait to measure"),
            );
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
    let outcomes: BTreeMap<&'static str, usize> = {
        let mut m: BTreeMap<&'static str, usize> = OUTCOMES.into_iter().map(|k| (k, 0)).collect();
        for b in beads.values() {
            *m.entry(b.outcome).or_default() += 1;
        }
        m
    };
    Some(PlanReport {
        source: if plan.is_some() { "plan.json" } else { "ledger" },
        plan_at: plan.and_then(|p| p.at),
        beads: beads.into_values().collect(),
        waves,
        unplanned,
        merges,
        outcomes,
        outcome_figures: BTreeMap::new(),
        handoffs: Vec::new(),
        critical_path,
        critical_path_note: "estimated: follows the plan's dependency edges (and handoff threads) back from the last bead with a dependency to become available, taking at each step the dependency that became available latest. Dependencies outside the plan, and any limit on how many beads ran at once, are not visible to it.",
    })
}

/// Every stretch of ledger silence at least `min_secs` long.
fn outcome(row: &BeadRow) -> (&'static str, String) {
    if row.merged.is_some() {
        return match (row.verdict.as_deref(), row.merged_from) {
            (Some("verified"), _) => ("verified-merged", "a merged row with verdict verified".into()),
            (Some(v), _) => ("merged-unverified", format!("a merged row with verdict {v}")),
            (None, Some("mutex-note")) => (
                "merged-unverified",
                "landed by a merge-mutex note; no merged row says whether a verification command ran"
                    .into(),
            ),
            (None, _) => ("merged-unverified", "landed; no verdict recorded".into()),
        };
    }
    if let Some(src @ ("bead-closed" | "handoff")) = row.closed_from {
        return (
            "closed-unmerged",
            format!("closed ({src}) and never landed"),
        );
    }
    if matches!(row.verdict.as_deref(), Some("reverted" | "revert-failed")) {
        return (
            "abandoned",
            "its last merge was reverted and nothing landed after".into(),
        );
    }
    if let Some(k @ ("expired" | "reclaimed")) = row.last_hold_end {
        return (
            "abandoned",
            format!("no landing and no close; its last hold was {k}"),
        );
    }
    (
        "open",
        if row.start.is_none() {
            "no ledger row names it".into()
        } else {
            "no landing, no close, and its last hold was not lost".into()
        },
    )
}

fn secs(d: chrono::Duration) -> f64 {
    d.num_milliseconds() as f64 / 1000.0
}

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
        evidence_kind: None,
        sources: Vec::new(),
        figures: BTreeMap::new(),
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

/// `unverified-landing` and `reverted-merge`, from `merged` rows alone: the
/// row states its verdict, so both are CONFIRMED and observed. Neither says
/// anything about whether the work is right — only whether the merge
/// verification command ran and passed.
pub fn verification_findings(events: &[&Event]) -> Vec<Finding> {
    let mut out = Vec::new();
    for e in events
        .iter()
        .filter(|e| e.kind.as_deref() == Some("merged"))
    {
        let (kind, summary, why) = match e.verdict.as_deref() {
            Some("unverified") => (
                "unverified-landing",
                "landed without a merge verification command",
                "nothing ran at the merge, so the record cannot say whether the merge verification command would have passed",
            ),
            Some(v @ ("reverted" | "revert-failed")) => (
                "reverted-merge",
                if v == "reverted" {
                    "was reverted: the merge verification command failed on the merged result"
                } else {
                    "failed the merge verification command and the revert failed too"
                },
                "the branch did not land; the work behind it is waiting on a fix",
            ),
            _ => continue,
        };
        let branches: Vec<&str> = e.merged.iter().map(|m| m.branch.as_str()).collect();
        let beads: Vec<&str> = e.merged.iter().filter_map(|m| m.bead.as_deref()).collect();
        out.push(Finding {
            evidence_kind: Some(super::figure::Kind::Observed),
            sources: vec!["merged-row"],
            figures: BTreeMap::new(),
            category: if kind == "reverted-merge" { Category::Rework } else { Category::Orchestration },
            kind,
            agent: Some(e.agent.clone()),
            counterpart: None,
            paths: Vec::new(),
            attribution: "ledger".into(),
            start: e.at,
            end: None,
            measured_secs: None,
            estimated_secs: None,
            count: 1,
            confidence: Confidence::Confirmed,
            summary: format!(
                "{}{} {summary}",
                branches.join(", "),
                if beads.is_empty() { String::new() } else { format!(" ({})", beads.join(", ")) }
            ),
            why: why.into(),
            improvement: if kind == "unverified-landing" {
                "merge with `pact merge --verify '<command>'` so each landing records whether the merge verification command passed".into()
            } else {
                "fix the branch and merge it again; the verdict row names what failed".into()
            },
            cause: Cause::AgentBehavior,
            evidence: vec![Evidence::ledger(e, e.detail.clone().unwrap_or_default())],
        });
    }
    out
}

/// Findings from the bead analysis, plus the two identity findings that need
/// only the ledger.
pub fn findings(report: Option<&PlanReport>, events: &[&Event]) -> Vec<Finding> {
    let mut out = identity(events);
    let Some(r) = report else { return out };
    let by_bead: BTreeMap<&str, &BeadRow> = r.beads.iter().map(|b| (b.bead.as_str(), b)).collect();
    let first_row = |b: &BeadRow| events.iter().find(|e| e.line == b.first_line).copied();
    for b in &r.beads {
        if let (Some(d), Some(start), Some(ready)) =
            (b.ready_to_first_activity_secs, b.start, b.ready)
        {
            let gating = b
                .deps
                .iter()
                .filter_map(|d| by_bead.get(d.as_str()))
                .max_by_key(|r| r.available)
                .map(|r| r.bead.clone());
            if d >= READY_MIN_SECS {
                let mut f = base("ready-to-first-activity", b, ready);
                f.end = Some(start);
                if let Some(fig) = &b.ready_to_first_observed_activity {
                    f.evidence_kind = Some(fig.kind);
                    f.sources = fig.sources.clone();
                }
                // Both ends recorded only when ready came from a landing or an
                // observed close; a handoff or last release makes it an estimate.
                if f.evidence_kind == Some(super::figure::Kind::Derived) {
                    f.measured_secs = Some(d);
                } else {
                    f.estimated_secs = Some(d);
                }
                f.counterpart = gating.clone();
                f.summary = format!(
                    "{}'s first ledger row came {} after its last dependency{} became available{} (not a dispatch delay: nothing records when its agent started)",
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
                f.improvement = "start a bead when its dependencies merge (`bd ready`) rather than when its wave opens; if a concurrency cap is the reason, the cap, not the plan, sets the pace".into();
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
        if let (Some(lag), Some(closed), Some(merged)) = (b.merge_lag_secs, b.closed, b.merged) {
            if lag >= MERGE_LAG_MIN_SECS {
                let mut f = base("merge-lag", b, closed);
                f.end = Some(merged);
                let observed = b.closed_from == Some("bead-closed");
                if observed {
                    f.measured_secs = Some(lag);
                    f.confidence = Confidence::Confirmed;
                } else {
                    f.estimated_secs = Some(lag);
                    f.confidence = Confidence::Strong;
                }
                if let Some(fig) = &b.merge_lag {
                    f.evidence_kind = Some(fig.kind);
                    f.sources = fig.sources.clone();
                }
                f.summary = format!(
                    "{} was merged {} after {}",
                    b.bead,
                    human(lag),
                    match b.closed_from {
                        Some("bead-closed") => "it was closed in the tracker",
                        Some("handoff") => "its handoff (the tracker records no close)",
                        _ => "its last release (the tracker records no close)",
                    }
                );
                f.why = "the work was finished and released, and sat outside the main branch, invisible to every bead that depends on it, until the merge".into();
                f.improvement = "merge each branch when its bead closes (`pact merge --verify`) instead of batching merges".into();
                out.push(f);
            }
        }
    }
    out.extend(verification_findings(events));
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
            evidence_kind: None,
            sources: Vec::new(),
            figures: BTreeMap::new(),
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
            evidence_kind: None,
            sources: Vec::new(),
            figures: BTreeMap::new(),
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
            evidence_kind: None,
            sources: Vec::new(),
            figures: BTreeMap::new(),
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
            ..Default::default()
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
        let r = analyse(&refs, &[], Some(&p), 7200, &BTreeMap::new(), &[]).unwrap();
        let a = r.beads.iter().find(|b| b.bead == "a").unwrap();
        assert_eq!(a.merge_lag_secs, Some(1200));
        assert_eq!(a.closed_from, Some("last-release"));
        let b = r.beads.iter().find(|b| b.bead == "b").unwrap();
        assert_eq!(b.ready_to_first_activity_secs, Some(3600));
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
        assert!(f.iter().any(|f| f.kind == "ready-to-first-activity"
            && f.estimated_secs == Some(3600)
            && f.evidence_kind == Some(super::super::figure::Kind::Estimated)));
        assert!(
            f.iter().any(|f| f.kind == "merge-lag"
                && f.estimated_secs == Some(1200)
                && f.evidence_kind == Some(super::super::figure::Kind::Estimated)
                && f.sources == ["mutex-note", "last-release"]),
            "a close known only from the last release makes the lag an estimate"
        );
        // "o" wrote from two worktrees only: not a shared-identity finding.
        assert!(!f.iter().any(|f| f.kind == "shared-identity"));
    }

    #[test]
    fn outcome_figures_estimate_what_rests_on_a_missing_record() {
        use crate::friction::figure::Kind;
        // a: landed by a merge-mutex note only; b: held and released, no close.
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
        let r = analyse(&refs, &[], Some(&p), 7200, &BTreeMap::new(), &[]).unwrap();
        assert_eq!(r.outcomes["merged-unverified"], 1);
        assert_eq!(r.outcomes["open"], 1);

        let read = |last: &str| super::super::outcomes::Tracker {
            present: true,
            last: Some(crate::model::parse_ts(last).unwrap()),
        };
        let f = super::super::outcomes::outcome_figures(&r, read("2026-12-08T10:00:00Z"));
        for o in OUTCOMES {
            assert_eq!(
                f[o].value,
                Some(r.outcomes[o].into()),
                "{o}: the figure is the count"
            );
        }
        assert_eq!(
            f["verified-merged"].kind,
            Kind::Estimated,
            "a mutex note records no verdict: zero verified landings is not known"
        );
        assert_eq!(f["merged-unverified"].kind, Kind::Estimated);
        assert_eq!(f["merged-unverified"].sources, ["mutex-note", "plan.json"]);
        assert_eq!(f["open"].kind, Kind::Derived, "the tracker was read");
        assert_eq!(f["open"].coverage.as_ref().unwrap().observed, 0);
        assert!(f["open"].sources.contains(&"bead-closed"));

        let f = super::super::outcomes::outcome_figures(&r, Default::default());
        assert_eq!(
            f["open"].kind,
            Kind::Estimated,
            "no tracker: a close cannot be ruled out"
        );
        assert!(!f["open"].sources.contains(&"bead-closed"));
        assert_eq!(f["closed-unmerged"].kind, Kind::Estimated, "even a zero");

        // Committed once and never updated: present, but it ends before
        // either bead began, so it saw nothing that could rule out a close.
        let f = super::super::outcomes::outcome_figures(&r, read("2026-08-20T00:00:00Z"));
        assert_eq!(
            f["open"].kind,
            Kind::Estimated,
            "a stale export is not evidence"
        );
        assert!(!f["open"].sources.contains(&"bead-closed"));
        assert!(f["open"]
            .limitations
            .iter()
            .any(|l| l.contains("before 2 bead(s) first became active")));
        let note = super::super::outcomes::estimated_note(&f).unwrap();
        assert!(note.starts_with("estimated, not recorded: verified-merged, merged-unverified, closed-unmerged, abandoned, open — "), "{note}");
        assert!(
            note.contains("ends at 2026-08-20"),
            "the digest says why: {note}"
        );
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
        let r = analyse(&refs, &[], Some(&p), 7200, &BTreeMap::new(), &[]).unwrap();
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
        let r = analyse(&refs, &[], Some(&p), 7200, &BTreeMap::new(), &[]).unwrap();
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
    fn a_merge_git_aborted_is_not_a_landing_once_pact_writes_merged_rows() {
        // Fleet run 2026-12-10-p2fleet: b's first attempt conflicted and was
        // aborted (mutex taken and given back, no merged row); the retry landed.
        let p = plan();
        let m = ".pact/internal/merge-to-main";
        let merged = |line, at: &str, bead: &str| Event {
            verdict: Some("verified".into()),
            merged: vec![crate::pact_events::MergedBranch {
                branch: format!("wt/{bead}"),
                bead: Some(bead.into()),
            }],
            ..ev(line, at, "o", "merged", m, None, "main", "")
        };
        let attempt = |line, at: &str, bead: &str| {
            ev(
                line,
                at,
                "o",
                "acquired",
                m,
                None,
                "main",
                &format!("merging wt/{bead} into main"),
            )
        };
        let e = [
            attempt(1, "2026-12-10T17:05:00Z", "a"),
            merged(2, "2026-12-10T17:05:30Z", "a"),
            attempt(3, "2026-12-10T17:06:20Z", "b"),
            attempt(4, "2026-12-10T17:06:40Z", "b"),
            merged(5, "2026-12-10T17:07:14Z", "b"),
        ];
        let refs: Vec<&Event> = e.iter().collect();
        let r = analyse(&refs, &[], Some(&p), 7200, &BTreeMap::new(), &[]).unwrap();
        let b = r.beads.iter().find(|x| x.bead == "b").unwrap();
        assert_eq!(b.merge_count, 1);
        assert_eq!(b.outcome, "verified-merged", "{}", b.outcome_why);
        let f = findings(Some(&r), &refs);
        assert!(!f.iter().any(|f| f.kind == "remerge"), "{f:?}");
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
        let r = analyse(&refs, &[], Some(&p), 7200, &BTreeMap::new(), &[]).unwrap();
        let b = r.beads.iter().find(|b| b.bead == "b").unwrap();
        assert_eq!(b.paused_secs, Some(3 * 3600));
        assert_eq!(b.ready_to_first_activity_secs, Some(20 * 60));
        let f = findings(Some(&r), &refs);
        let d = f
            .iter()
            .find(|f| f.kind == "ready-to-first-activity")
            .unwrap();
        // Ready rests on a last release here, so the interval is an estimate.
        assert_eq!(d.estimated_secs, Some(20 * 60));
        assert!(d.summary.contains("not counting 3h"), "{}", d.summary);
    }

    #[test]
    fn a_handoff_is_never_a_close_and_the_lag_kind_follows_the_close() {
        let Read::Present(p) = parse(r#"{"edges":{"a":[],"b":[],"c":[]}}"#) else {
            unreachable!()
        };
        let merged = |line, at: &str, bead: &str| Event {
            kind: Some("merged".into()),
            verdict: Some("verified".into()),
            merged: vec![crate::pact_events::MergedBranch {
                branch: format!("wt/{bead}"),
                bead: Some(bead.into()),
            }],
            ..ev(
                line,
                at,
                "m",
                "merged",
                ".pact/internal/merge-to-main",
                None,
                "main",
                "",
            )
        };
        let e = [
            ev(
                1,
                "2026-12-10T09:00:00Z",
                "x",
                "acquired",
                "a.rs",
                Some("a"),
                "wt/a",
                "",
            ),
            ev(
                2,
                "2026-12-10T09:10:00Z",
                "x",
                "released",
                "a.rs",
                Some("a"),
                "wt/a",
                "",
            ),
            ev(
                3,
                "2026-12-10T09:00:00Z",
                "y",
                "acquired",
                "b.rs",
                Some("b"),
                "wt/b",
                "",
            ),
            ev(
                4,
                "2026-12-10T09:10:00Z",
                "y",
                "released",
                "b.rs",
                Some("b"),
                "wt/b",
                "",
            ),
            ev(
                5,
                "2026-12-10T09:00:00Z",
                "z",
                "acquired",
                "c.rs",
                Some("c"),
                "wt/c",
                "",
            ),
            merged(6, "2026-12-10T10:00:00Z", "a"),
            merged(7, "2026-12-10T10:00:00Z", "b"),
        ];
        let handoff = |line, at: &str, from: &str| Message {
            line,
            id: format!("m{line}"),
            at: crate::model::parse_ts(at).unwrap(),
            from: from.into(),
            to: Vec::new(),
            subject: String::new(),
            kind: "handoff".into(),
            about: Vec::new(),
            in_reply_to: None,
            thread: Some("bead:later".into()),
            handoff_from: Some(from.into()),
            handoff_fields: Vec::new(),
        };
        let msgs = [
            handoff(1, "2026-12-10T09:20:00Z", "a"),
            handoff(2, "2026-12-10T09:30:00Z", "b"),
        ];
        let m: Vec<&Message> = msgs.iter().collect();
        let closes: BTreeMap<String, DateTime<Utc>> = [(
            "a".to_string(),
            crate::model::parse_ts("2026-12-10T09:15:00Z").unwrap(),
        )]
        .into();
        let refs: Vec<&Event> = e.iter().collect();
        let r = analyse(&refs, &m, Some(&p), 7200, &closes, &[]).unwrap();
        let row = |b: &str| r.beads.iter().find(|r| r.bead == b).unwrap();
        // Closed in the tracker before its handoff: the tracker dates the close.
        assert_eq!(row("a").closed_from, Some("bead-closed"));
        assert_eq!(
            row("a").closed,
            Some(crate::model::parse_ts("2026-12-10T09:15:00Z").unwrap())
        );
        assert!(row("a").handed_off.is_some());
        let lag = row("a").merge_lag.as_ref().unwrap();
        assert_eq!(lag.kind, super::super::figure::Kind::Derived);
        assert_eq!(lag.sources, ["merged-row", "bead-closed"]);
        // Handed off, never closed: an estimate, and the lag says so.
        assert_eq!(row("b").closed_from, Some("handoff"));
        let lag = row("b").merge_lag.as_ref().unwrap();
        assert_eq!(lag.kind, super::super::figure::Kind::Estimated);
        assert_eq!(lag.sources, ["merged-row", "handoff"]);
        // Neither a close, a handoff nor a release: no closure evidence at all.
        assert_eq!(row("c").closed_from, None);
        assert_eq!(row("c").closed, None);
        assert!(row("c").merge_lag.is_none());
    }

    #[test]
    fn a_declared_pause_is_taken_out_of_the_ready_interval() {
        let p = plan();
        let e = [
            ev(
                1,
                "2026-12-10T09:00:00Z",
                "x",
                "acquired",
                "a.rs",
                Some("a"),
                "wt/a",
                "",
            ),
            ev(
                2,
                "2026-12-10T09:10:00Z",
                "x",
                "released",
                "a.rs",
                Some("a"),
                "wt/a",
                "",
            ),
            ev(
                3,
                "2026-12-10T10:10:00Z",
                "y",
                "acquired",
                "b.rs",
                Some("b"),
                "wt/b",
                "",
            ),
        ];
        let refs: Vec<&Event> = e.iter().collect();
        let t = |s| crate::model::parse_ts(s).unwrap();
        // Ready at 09:10 (a's last release), first activity at 10:10: one hour,
        // of which the orchestrator declared 30 minutes paused.
        let pause = [(t("2026-12-10T09:30:00Z"), t("2026-12-10T10:00:00Z"))];
        let r = analyse(&refs, &[], Some(&p), 7200, &BTreeMap::new(), &pause).unwrap();
        let b = r.beads.iter().find(|b| b.bead == "b").unwrap();
        assert_eq!(b.paused_secs, Some(1800));
        assert_eq!(b.ready_to_first_activity_secs, Some(1800));
        let fig = b.ready_to_first_observed_activity.as_ref().unwrap();
        assert!(fig.sources.contains(&"context-row"));
        assert!(fig
            .limitations
            .iter()
            .any(|l| l.contains("not its dispatch")));
    }
}
