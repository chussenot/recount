//! The policy in force: the `policy.*` context rows an orchestrator records with
//! `pact context set` (pact's Phase 3).
//!
//! A policy is a **declaration**, not an observation of behaviour: it says what
//! threshold the run was meant to respect, never whether it did. So each value is
//! `observed` — the row states it — and nothing here compares it with what
//! happened, recommends one, or scores anyone. An absent policy is `null` with a
//! limitation saying so, never a default.

use serde::Serialize;

use super::figure::{Figure, Kind, PACT_KEEP_LINES};
use super::ContextSpan;

/// The keys pact reads, and the unit of each: a count, or a duration in seconds.
pub const KEYS: &[(&str, bool)] = &[
    ("policy.concurrency-cap", false),
    ("policy.dispatch-max", true),
    ("policy.merge-lag-max", true),
    ("policy.retry-max", false),
];

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PolicyFigure {
    pub key: &'static str,
    /// The text the row recorded; `null` when no row set it.
    pub recorded: Option<String>,
    #[serde(flatten)]
    pub figure: Figure,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PolicyReport {
    /// Always `declared`: what the orchestrator recorded, not what the fleet did.
    pub basis: &'static str,
    /// The four keys pact reads, each as its value at the end of the ledger.
    pub in_force: Vec<PolicyFigure>,
    /// Every `policy.*` row, known key or not, in ledger order, with the
    /// interval it was in force and the line that set it.
    pub history: Vec<ContextSpan>,
}

/// A count, or a duration in seconds with `--ttl`'s units; a bare number is seconds.
fn parse(value: &str, duration: bool) -> Option<u64> {
    let t = value.trim();
    if t.chars().all(|c| c.is_ascii_digit()) {
        return t.parse().ok();
    }
    if !duration {
        return None;
    }
    crate::model::parse_duration(t)
        .ok()
        .and_then(|d| u64::try_from(d.num_seconds()).ok())
}

/// From the context timeline. `line_count` decides whether an earlier row may
/// have been trimmed away.
pub fn report(spans: &[ContextSpan], line_count: usize) -> PolicyReport {
    let history: Vec<ContextSpan> = spans
        .iter()
        .filter(|c| c.key.starts_with("policy."))
        .cloned()
        .collect();
    let trimmed = line_count >= PACT_KEEP_LINES;
    let in_force = KEYS
        .iter()
        .map(|&(key, duration)| {
            let rows: Vec<&ContextSpan> = history.iter().filter(|c| c.key == key).collect();
            let last = rows.iter().find(|c| c.until.is_none());
            let recorded = last.map(|c| c.value.clone());
            let value = recorded.as_deref().and_then(|v| parse(v, duration));
            let figure = if duration {
                Figure::seconds(value.map(|v| v as f64), Kind::Observed, &["context-row"])
            } else {
                Figure::count(value.map(|v| v as usize), Kind::Observed, &["context-row"])
            };
            let figure = figure
                .covering(rows.len().min(1), 1, "the key, set by a context row")
                .limited_if(
                    last.is_none(),
                    format!("not set: no context row records {key}"),
                )
                .limited_if(
                    recorded.is_some() && value.is_none(),
                    format!(
                        "recorded {:?} is not {}",
                        recorded.as_deref().unwrap_or_default(),
                        if duration {
                            "a duration like 30m"
                        } else {
                            "a whole number"
                        }
                    ),
                )
                .limited_if(
                    rows.len() > 1,
                    format!(
                        "set {} times during the ledger; this is the last value, the others are in `history`",
                        rows.len()
                    ),
                )
                .limited_if(
                    trimmed,
                    "the ledger is long enough to have been trimmed: an earlier row may have set it",
                )
                .limited("a declared threshold, not a measure of whether the run kept to it");
            PolicyFigure {
                key,
                recorded,
                figure,
            }
        })
        .collect();
    PolicyReport {
        basis: "declared",
        in_force,
        history,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};

    fn span(key: &str, value: &str, from: i64, until: Option<i64>, line: usize) -> ContextSpan {
        ContextSpan {
            key: key.into(),
            value: value.into(),
            from: Utc.timestamp_opt(from, 0).unwrap(),
            until: until.map(|u| Utc.timestamp_opt(u, 0).unwrap()),
            line,
        }
    }

    fn get<'a>(r: &'a PolicyReport, key: &str) -> &'a PolicyFigure {
        r.in_force.iter().find(|p| p.key == key).unwrap()
    }

    #[test]
    fn an_absent_policy_is_null_never_zero_and_says_so() {
        let r = report(&[span("commit-policy", "per-bead", 0, None, 1)], 10);
        assert_eq!(r.basis, "declared");
        assert!(r.history.is_empty(), "only policy.* rows are history");
        for (key, _) in KEYS {
            let p = get(&r, key);
            assert_eq!(p.figure.value, None, "{key}");
            assert_eq!(p.recorded, None);
            assert_eq!(p.figure.coverage.as_ref().unwrap().observed, 0);
            assert!(p.figure.limitations[0].starts_with("not set"), "{key}");
        }
    }

    #[test]
    fn values_parse_by_unit_and_keep_their_provenance() {
        let r = report(
            &[
                span("policy.concurrency-cap", "4", 0, None, 3),
                span("policy.dispatch-max", "20m", 0, None, 4),
                span("policy.merge-lag-max", "900", 0, None, 5),
                span("policy.retry-max", "two", 0, None, 6),
                span("policy.unknown-to-pact", "x", 0, None, 7),
            ],
            10,
        );
        let cap = get(&r, "policy.concurrency-cap");
        assert_eq!(cap.figure.value, Some(4.into()));
        assert_eq!(cap.figure.kind, Kind::Observed);
        assert_eq!(cap.figure.sources, ["context-row"]);
        assert_eq!(cap.figure.coverage.as_ref().unwrap().observed, 1);
        let j = serde_json::to_value(get(&r, "policy.dispatch-max")).unwrap();
        assert_eq!(j["value"], 1200.0);
        assert_eq!(j["unit"], "seconds");
        assert_eq!(j["recorded"], "20m");
        assert_eq!(
            get(&r, "policy.merge-lag-max").figure.value,
            Some(serde_json::Number::from_f64(900.0).unwrap())
        );
        let retry = get(&r, "policy.retry-max");
        assert_eq!(retry.figure.value, None);
        assert_eq!(retry.recorded.as_deref(), Some("two"));
        assert!(retry
            .figure
            .limitations
            .iter()
            .any(|l| l.contains("not a whole number")));
        // An unknown policy key stays in the history, with its line.
        assert_eq!(r.history.len(), 5);
        assert_eq!(r.history[4].line, 7);
    }

    #[test]
    fn several_changes_report_the_last_and_keep_every_interval() {
        let r = report(
            &[
                span("policy.concurrency-cap", "2", 100, Some(200), 3),
                span("policy.concurrency-cap", "6", 200, None, 9),
            ],
            10,
        );
        let cap = get(&r, "policy.concurrency-cap");
        assert_eq!(cap.figure.value, Some(6.into()));
        assert!(cap
            .figure
            .limitations
            .iter()
            .any(|l| l.starts_with("set 2 times")));
        let lines: Vec<usize> = r.history.iter().map(|c| c.line).collect();
        assert_eq!(lines, [3, 9]);
        assert!(r.history[0].until.is_some() && r.history[1].until.is_none());
    }

    #[test]
    fn a_long_ledger_warns_that_an_earlier_row_may_be_gone() {
        let r = report(&[], PACT_KEEP_LINES);
        assert!(get(&r, "policy.retry-max")
            .figure
            .limitations
            .iter()
            .any(|l| l.contains("trimmed")));
    }
}
