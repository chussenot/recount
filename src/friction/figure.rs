//! The evidence contract: one shape for every number a reader could act on.
//!
//! A [`Figure`] says what it is (`value`, `unit`), how it was obtained (`kind`),
//! from what (`sources`), over how much of what should have had evidence
//! (`coverage`), and why it may mislead (`limitations`). An unknown value is
//! `null`, never zero. A figure built from several inputs takes the WEAKEST
//! kind among them: an observed merge and an estimated close give an estimated
//! lag. This is recount's own JSON shape, not a schema shared with pact.

use serde::Serialize;

use crate::pact_events::Event;

/// How a value was obtained, weakest first, so `min` is "the weakest".
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// A related signal stands in for the fact of interest. Part of the
    /// contract's vocabulary; nothing in Phase 0 reports one.
    Proxy,
    /// At least one input is inferred.
    Estimated,
    /// Calculated from observed facts only.
    Derived,
    /// Stated by a source.
    Observed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Unit {
    Seconds,
    Count,
    Ratio,
}

/// The only source names a figure may carry.
pub const SOURCES: &[&str] = &[
    "ledger",
    "merged-row",
    "mutex-note",
    "context-row",
    "plan.json",
    "bead-closed",
    "handoff",
    "last-release",
    "read-receipt",
    "transcript",
    "estimated-gap",
    // Not in the spec's Phase 0 list: the existing message findings read the
    // store itself, and no listed name says that truthfully.
    "messages",
    // Phase 1 (D18): `git log --no-merges`, optional; absent git is `null`.
    "git",
    // recount-e16.4: a plan manifest's declared files, given with `--manifest`.
    "manifest",
];

/// The kind a source contributes on its own.
pub fn source_kind(source: &str) -> Kind {
    match source {
        "mutex-note" | "handoff" | "last-release" | "estimated-gap" => Kind::Estimated,
        _ => Kind::Observed,
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Coverage {
    pub observed: usize,
    pub eligible: usize,
    /// In words: what was eligible.
    pub population: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Figure {
    pub value: Option<serde_json::Number>,
    pub unit: Unit,
    pub kind: Kind,
    pub sources: Vec<&'static str>,
    pub coverage: Option<Coverage>,
    pub limitations: Vec<String>,
}

impl Figure {
    fn new(
        value: Option<serde_json::Number>,
        unit: Unit,
        kind: Kind,
        sources: &[&'static str],
    ) -> Self {
        debug_assert!(!sources.is_empty(), "a figure names its sources");
        debug_assert!(
            sources.iter().all(|s| SOURCES.contains(s)),
            "unknown source in {sources:?}"
        );
        let mut sources = sources.to_vec();
        sources.dedup();
        Figure {
            value,
            unit,
            kind,
            sources,
            coverage: None,
            limitations: Vec::new(),
        }
    }

    /// Seconds, with the millisecond precision the ledger's timestamps give.
    pub fn seconds(value: Option<f64>, kind: Kind, sources: &[&'static str]) -> Self {
        let v = value.and_then(|s| serde_json::Number::from_f64((s * 1000.0).round() / 1000.0));
        Self::new(v, Unit::Seconds, kind, sources)
    }

    pub fn count(value: Option<usize>, kind: Kind, sources: &[&'static str]) -> Self {
        Self::new(value.map(Into::into), Unit::Count, kind, sources)
    }

    pub fn ratio(value: Option<f64>, kind: Kind, sources: &[&'static str]) -> Self {
        let v = value.and_then(|r| serde_json::Number::from_f64((r * 10000.0).round() / 10000.0));
        Self::new(v, Unit::Ratio, kind, sources)
    }

    /// A value computed from the named sources: the weakest of their kinds,
    /// and never stronger than `derived`, because it was calculated.
    pub fn derived_seconds(value: Option<f64>, sources: &[&'static str]) -> Self {
        Self::seconds(value, weakest(sources).min(Kind::Derived), sources)
    }

    /// The value as a count; `None` when unknown.
    pub fn value_usize(&self) -> Option<usize> {
        self.value.as_ref()?.as_u64().map(|v| v as usize)
    }

    pub fn covering(mut self, observed: usize, eligible: usize, population: &str) -> Self {
        self.coverage = Some(Coverage {
            observed,
            eligible,
            population: population.into(),
        });
        self
    }

    pub fn limited_if(self, when: bool, why: impl Into<String>) -> Self {
        if when {
            self.limited(why)
        } else {
            self
        }
    }

    pub fn limited(mut self, why: impl Into<String>) -> Self {
        self.limitations.push(why.into());
        self
    }
}

/// The weakest kind among some sources.
pub fn weakest(sources: &[&str]) -> Kind {
    sources
        .iter()
        .map(|s| source_kind(s))
        .min()
        .unwrap_or(Kind::Estimated)
}

/// pact rewrites a ledger that passes `MAX_LINES` keeping the last
/// `KEEP_LINES`, and writes no marker when it does (pact `src/events.rs`).
pub const PACT_MAX_LINES: usize = 5000;
pub const PACT_KEEP_LINES: usize = 4000;

/// What can be said about whether the ledger holds its whole history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Retention {
    /// `bounded-retention` or `completeness-unknown`. `truncation-confirmed`
    /// needs direct evidence of removed rows, which no ledger alone holds, so
    /// nothing here ever reports it.
    pub state: &'static str,
    pub line_count: usize,
    pub max_lines: usize,
    pub keep_lines: usize,
    pub note: &'static str,
}

/// The retention state of a ledger. Every pact that stamps `pact_version`
/// (0.7.1+) also applies the trim (0.1.0+), so a last row carrying a version
/// means the policy applies; whether it fired is not known.
pub fn retention(events: &[Event], line_count: usize) -> Retention {
    let versioned = events.last().is_some_and(|e| e.pact_version.is_some());
    Retention {
        state: if versioned {
            "bounded-retention"
        } else {
            "completeness-unknown"
        },
        line_count,
        max_lines: PACT_MAX_LINES,
        keep_lines: PACT_KEEP_LINES,
        note: if versioned {
            "pact keeps the last 4000 rows once the file passes 5000 and marks nothing; \
             earlier history may have been removed, and nothing here can show whether it was"
        } else {
            "the rows carry no pact version, so nothing establishes whether this history is whole"
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_figure_takes_the_weakest_kind_of_its_sources() {
        assert_eq!(weakest(&["merged-row", "bead-closed"]), Kind::Observed);
        assert_eq!(weakest(&["merged-row", "handoff"]), Kind::Estimated);
        let f = Figure::derived_seconds(Some(12.0), &["merged-row", "bead-closed"]);
        assert_eq!(f.kind, Kind::Derived, "calculated, so never observed");
        let f = Figure::derived_seconds(Some(12.0), &["merged-row", "last-release"]);
        assert_eq!(f.kind, Kind::Estimated);
        assert_eq!(f.sources, ["merged-row", "last-release"]);
    }

    #[test]
    fn unknown_is_null_never_zero() {
        let j = serde_json::to_value(Figure::count(None, Kind::Observed, &["merged-row"])).unwrap();
        assert!(j["value"].is_null());
        assert!(j["coverage"].is_null());
        assert_eq!(j["kind"], "observed");
        assert_eq!(j["unit"], "count");
        let j = serde_json::to_value(Figure::count(Some(2), Kind::Derived, &["ledger"])).unwrap();
        assert_eq!(j["value"], 2);
    }

    #[test]
    fn retention_is_bounded_only_with_a_version_and_never_confirmed() {
        let mut e = Event::default();
        assert_eq!(retention(&[], 0).state, "completeness-unknown");
        assert_eq!(retention(&[e.clone()], 1).state, "completeness-unknown");
        e.pact_version = Some("0.18.0".into());
        let r = retention(&[e], 1);
        assert_eq!(r.state, "bounded-retention");
        assert_eq!((r.max_lines, r.keep_lines), (5000, 4000));
    }
}
