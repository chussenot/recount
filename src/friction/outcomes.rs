//! Per-bead outcomes as figures.
//!
//! `plan::analyse` decides each bead's outcome from the first record that
//! applies (see `BeadRow::outcome`) and counts them. A count alone cannot say
//! how firm it is, and two runs cannot be compared honestly without that: a
//! bead counted `open` may be open, or closed where nothing recorded it. This
//! module states the evidence behind each count, once, so `friction --compare`
//! can carry it.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};

use super::figure::{Figure, Kind};
use super::plan::{BeadRow, PlanReport};

/// The five outcomes, in report order.
pub const OUTCOMES: [&str; 5] = [
    "verified-merged",
    "merged-unverified",
    "closed-unmerged",
    "abandoned",
    "open",
];

/// What the tracker's export can say: whether it was read, and how far it
/// reaches (`beads_log::Closes::last`).
#[derive(Debug, Clone, Copy, Default)]
pub struct Tracker {
    pub present: bool,
    pub last: Option<DateTime<Utc>>,
}

impl From<&crate::beads_log::Closes> for Tracker {
    fn from(c: &crate::beads_log::Closes) -> Self {
        Self {
            present: c.present,
            last: c.last,
        }
    }
}

impl Tracker {
    /// Whether the export can rule out a close for a bead first active at
    /// `since`: it was read, and it reaches at least to that moment. One that
    /// ends before the bead began saw nothing of it. That is the signature of
    /// an export committed once and never updated, which still reads as
    /// present — but not only of that: bd's audit sidecar records status
    /// changes to `closed` (and little else; a claim writes no row), so a live
    /// export also ends at the last close, and a bead started after it reads
    /// as unseen too. The rows cannot tell the two apart, so both get the
    /// weaker kind: this rule can only turn `derived` into `estimated`.
    fn speaks_for(&self, since: Option<DateTime<Utc>>) -> bool {
        self.present
            && match since {
                None => true,
                Some(t) => self.last.is_some_and(|l| l >= t),
            }
    }
}

/// What decided one bead's outcome: the weakest kind among the records it
/// rests on, those records' sources, and whether a recorded row decided it
/// rather than the absence of one. `closed-unmerged`, `abandoned` and `open`
/// all rest on a close NOT being recorded, which only the tracker's export can
/// rule out: without it they are estimates.
fn outcome_evidence(row: &BeadRow, tracker_present: bool) -> (Kind, Vec<&'static str>, bool) {
    let absence = if tracker_present {
        Kind::Derived
    } else {
        Kind::Estimated
    };
    let mut no_close: Vec<&'static str> = Vec::new();
    if tracker_present {
        no_close.push("bead-closed");
    }
    match row.outcome {
        "verified-merged" | "merged-unverified" => match row.merged_from {
            Some("mutex-note") => (Kind::Estimated, vec!["mutex-note"], false),
            _ => (Kind::Observed, vec!["merged-row"], true),
        },
        "closed-unmerged" => match row.closed_from {
            Some("bead-closed") => (Kind::Observed, vec!["bead-closed", "ledger"], true),
            _ => (Kind::Estimated, vec!["handoff", "ledger"], false),
        },
        "abandoned" => {
            let by = if matches!(row.verdict.as_deref(), Some("reverted" | "revert-failed")) {
                "merged-row"
            } else {
                "ledger"
            };
            no_close.push(by);
            (absence, no_close, tracker_present)
        }
        _ => {
            no_close.push("ledger");
            (absence, no_close, false)
        }
    }
}

/// `outcomes` as figures. A count is calculated, so never stronger than
/// `derived`; it takes the weakest kind of the beads in it, and an outcome
/// that rests on a close not being recorded is `estimated` without the
/// tracker's export even when it counts no bead, because a zero there is
/// inferred too.
pub fn outcome_figures(report: &PlanReport, tracker: Tracker) -> BTreeMap<&'static str, Figure> {
    let population = if report.source == "plan.json" {
        "plan.json"
    } else {
        "ledger"
    };
    // A bead that never started is dated from the run's first start: the
    // export must reach into the run at least.
    let run_start = report.beads.iter().filter_map(|b| b.start).min();
    let speaks = |b: &BeadRow| tracker.speaks_for(b.start.or(run_start));
    let tracker_present = tracker.present;
    let unspoken = report
        .beads
        .iter()
        .filter(|b| tracker.present && !speaks(b))
        .count();
    let pre_verdict = report
        .beads
        .iter()
        .any(|b| b.merged_from == Some("mutex-note"));
    OUTCOMES
        .into_iter()
        .map(|o| {
            let rows: Vec<&BeadRow> = report.beads.iter().filter(|b| b.outcome == o).collect();
            let merge_based = matches!(o, "verified-merged" | "merged-unverified");
            let mut kind = Kind::Derived;
            if (!merge_based && (!tracker_present || unspoken > 0))
                || (merge_based && pre_verdict)
            {
                kind = Kind::Estimated;
            }
            let mut sources: BTreeSet<&'static str> = BTreeSet::from([population]);
            // Listed only if it spoke for some bead: a stale export was read
            // but nothing here rests on it.
            if !merge_based && tracker_present && unspoken < report.beads.len().max(1) {
                sources.insert("bead-closed");
            }
            let mut decided = 0;
            for b in &rows {
                let (k, s, by_record) = outcome_evidence(b, speaks(b));
                kind = kind.min(k);
                sources.extend(s);
                decided += usize::from(by_record);
            }
            let sources: Vec<&'static str> = sources.into_iter().collect();
            let figure = Figure::count(Some(rows.len()), kind, &sources)
                .covering(
                    decided,
                    rows.len(),
                    "beads with this outcome decided by a recorded row, not by the absence of one",
                )
                .limited_if(
                    !merge_based && !tracker_present,
                    "the tracker's export (.beads/interactions.jsonl) is absent: a bead closed in the tracker without a handoff counts as open or abandoned here",
                )
                .limited_if(
                    !merge_based && unspoken > 0,
                    format!(
                        "the tracker's export ends at {}, before {unspoken} bead(s) first became active: a close it never saw cannot be ruled out, so a count resting on no close is an estimate",
                        tracker.last.map_or_else(|| "no dated row".to_string(), |l| l.to_rfc3339())
                    ),
                )
                .limited_if(
                    merge_based && pre_verdict,
                    "some merges are known only from a merge-mutex note, which records no verdict: a verified landing among them counts as merged-unverified",
                )
                .limited_if(
                    o == "open",
                    "open is what is left when no landing, close or lost hold is recorded: in progress, not started, or closed where nothing recorded it",
                )
                .limited_if(
                    o == "abandoned",
                    "an expired or reclaimed last hold is read as giving up; the agent may have finished without releasing",
                );
            (o, figure)
        })
        .collect()
}

/// The human digest's line for the counts that are estimates, and why: the
/// first limitation of each estimated figure is the reason it was downgraded.
/// `None` when every count is derived.
pub fn estimated_note(figures: &BTreeMap<&'static str, Figure>) -> Option<String> {
    let est: Vec<(&str, &Figure)> = OUTCOMES
        .into_iter()
        .filter_map(|o| figures.get(o).map(|f| (o, f)))
        .filter(|(_, f)| f.kind == Kind::Estimated)
        .collect();
    if est.is_empty() {
        return None;
    }
    let names: Vec<&str> = est.iter().map(|(o, _)| *o).collect();
    let why: BTreeSet<&str> = est
        .iter()
        .filter_map(|(_, f)| f.limitations.first().map(String::as_str))
        .collect();
    let why: String = why.into_iter().map(|y| format!(" — {y}")).collect();
    Some(format!(
        "estimated, not recorded: {}{why}",
        names.join(", ")
    ))
}
