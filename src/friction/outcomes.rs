//! Per-bead outcomes as figures.
//!
//! `plan::analyse` decides each bead's outcome from the first record that
//! applies (see `BeadRow::outcome`) and counts them. A count alone cannot say
//! how firm it is, and two runs cannot be compared honestly without that: a
//! bead counted `open` may be open, or closed where nothing recorded it. This
//! module states the evidence behind each count, once, so `friction --compare`
//! can carry it.

use std::collections::{BTreeMap, BTreeSet};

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
pub fn outcome_figures(
    report: &PlanReport,
    tracker_present: bool,
) -> BTreeMap<&'static str, Figure> {
    let population = if report.source == "plan.json" {
        "plan.json"
    } else {
        "ledger"
    };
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
            if (!merge_based && !tracker_present) || (merge_based && pre_verdict) {
                kind = Kind::Estimated;
            }
            let mut sources: BTreeSet<&'static str> = BTreeSet::from([population]);
            if !merge_based && tracker_present {
                sources.insert("bead-closed");
            }
            let mut decided = 0;
            for b in &rows {
                let (k, s, by_record) = outcome_evidence(b, tracker_present);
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
