//! `recount friction --compare <a.json> <b.json>`: two `--json` exports side
//! by side on a fixed list of metric keys. The list is the contract: a key is
//! never added or renamed without a test change, so a comparison scripted
//! today reads the same keys tomorrow. A value missing from either side stays
//! `null` and so does its delta: an unknown is never compared as zero.
//!
//! Every side carries the evidence behind its number, as the export states it:
//! `kind`, `sources` and `coverage`. A figure-valued key copies its figure's.
//! A key the export states as a plain number gets the evidence its definition
//! fixes (a count of ledger rows is `derived` from the `ledger`), with coverage
//! computed where the export lets it be (how many agents had a transcript). A
//! row whose two sides differ in kind or coverage, or where an export states no
//! evidence for the key, carries a `caution`: the delta is then not like for
//! like, and the comparison says so instead of leaving it to the reader.

use anyhow::{bail, Context, Result};
use serde::Serialize;
use serde_json::{json, Value};

/// Where a key's number comes from, and what evidence goes with it.
enum How {
    /// A figure object at this pointer: its `value`, `kind`, `sources` and
    /// `coverage`, all as the export states them.
    Figure(&'static str),
    /// A figure at the first pointer where the export carries one; else the
    /// plain number at the second, with no evidence (an export written before
    /// the figure existed).
    FigureOr(&'static str, &'static str),
    /// The length of the array at this pointer: a count of rows recount
    /// derived from the ledger.
    Len(&'static str),
    /// The length of the findings array, whose kind is the weakest
    /// `evidence_kind` among the findings and whose sources are theirs.
    Findings,
    /// The beads in the report, derived from the plan snapshot or, without
    /// one, from the ledger (`/plan/source` says which).
    Beads,
    /// A plain count of ledger rows at this pointer.
    LedgerCount(&'static str),
    /// A figure at this pointer under the export's only run. An export with
    /// several runs has no single value for it: unknown.
    OneRun(&'static str),
    /// Σ of one field over the agent rows; `null` if any row's is. The second
    /// field says which input it is built from.
    AgentSum(&'static str, Input),
}

#[derive(Clone, Copy)]
enum Input {
    /// Lease rows: every agent in the table has them.
    Ledger,
    /// Transcripts: only agents with an attributed transcript have a value.
    Transcript,
}

/// The fixed key list, in output order.
const METRICS: &[(&str, How)] = &[
    ("runs", How::Len("/runs")),
    (
        "run.time_to_last_verified_merge",
        How::OneRun("/verification/time_to_last_verified_merge"),
    ),
    ("findings", How::Findings),
    ("plan.beads", How::Beads),
    ("plan.merges", How::LedgerCount("/plan/merges")),
    (
        "plan.outcomes.verified-merged",
        How::FigureOr(
            "/plan/outcome_figures/verified-merged",
            "/plan/outcomes/verified-merged",
        ),
    ),
    (
        "plan.outcomes.merged-unverified",
        How::FigureOr(
            "/plan/outcome_figures/merged-unverified",
            "/plan/outcomes/merged-unverified",
        ),
    ),
    (
        "plan.outcomes.closed-unmerged",
        How::FigureOr(
            "/plan/outcome_figures/closed-unmerged",
            "/plan/outcomes/closed-unmerged",
        ),
    ),
    (
        "plan.outcomes.abandoned",
        How::FigureOr(
            "/plan/outcome_figures/abandoned",
            "/plan/outcomes/abandoned",
        ),
    ),
    (
        "plan.outcomes.open",
        How::FigureOr("/plan/outcome_figures/open", "/plan/outcomes/open"),
    ),
    ("closure.coverage", How::Figure("/closure/coverage")),
    ("tokens.requests", How::Figure("/tokens/requests")),
    ("tokens.output", How::Figure("/tokens/output_tokens")),
    ("tokens.input", How::Figure("/tokens/input_tokens")),
    (
        "agents.lease_held_secs",
        How::AgentSum("lease_held_secs", Input::Ledger),
    ),
    (
        "agents.lease_blocked_secs",
        How::AgentSum("lease_blocked_secs", Input::Ledger),
    ),
    ("agents.refusals", How::AgentSum("refusals", Input::Ledger)),
    (
        "agents.tool_secs",
        How::AgentSum("tool_secs", Input::Transcript),
    ),
    (
        "agents.unattributed_secs",
        How::AgentSum("unattributed_secs", Input::Transcript),
    ),
    (
        "agents.failed_tool_calls",
        How::AgentSum("failed_tool_calls", Input::Transcript),
    ),
];

/// One export's number for one key, with the evidence behind it.
#[derive(Debug, Serialize)]
pub struct Side {
    pub value: Option<f64>,
    /// `observed`, `derived`, `estimated` or `proxy`; `null` only when the
    /// export states no evidence for this key.
    pub kind: Option<String>,
    /// Every source the number depends on; empty only with `kind` null.
    pub sources: Vec<String>,
    /// `{ observed, eligible, population }`, or `null` for a count over the
    /// whole window that samples no population.
    pub coverage: Option<Value>,
}

#[derive(Debug, Serialize)]
pub struct Row {
    pub key: &'static str,
    pub a: Side,
    pub b: Side,
    /// `b − a`; `null` when either side is.
    pub delta: Option<f64>,
    /// Why the delta is not like for like, when it is not: the sides differ
    /// in kind or in coverage, or an export states no evidence for the key.
    pub caution: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Comparison {
    pub command: &'static str,
    pub schema: u32,
    pub a: String,
    pub b: String,
    pub a_window: Value,
    pub b_window: Value,
    pub metrics: Vec<Row>,
}

const KINDS: [&str; 4] = ["proxy", "estimated", "derived", "observed"];

fn strength(kind: &str) -> usize {
    KINDS.iter().position(|k| *k == kind).unwrap_or(0)
}

fn strs(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn plain(value: Option<f64>, kind: &str, sources: &[&str], coverage: Option<Value>) -> Side {
    Side {
        value,
        kind: Some(kind.into()),
        sources: sources.iter().map(|s| s.to_string()).collect(),
        coverage,
    }
}

fn figure(f: &Value) -> Side {
    Side {
        value: f.get("value").and_then(Value::as_f64),
        kind: f.get("kind").and_then(Value::as_str).map(str::to_string),
        sources: strs(f.get("sources")),
        coverage: f.get("coverage").filter(|c| !c.is_null()).cloned(),
    }
}

fn side(doc: &Value, how: &How) -> Side {
    match how {
        How::Figure(p) => match doc.pointer(p).filter(|f| f.is_object()) {
            Some(f) => figure(f),
            // The export has no such figure (no transcript: no token report).
            // Unknown, and nothing stands behind it.
            None => Side {
                value: None,
                kind: None,
                sources: Vec::new(),
                coverage: None,
            },
        },
        How::FigureOr(fig, fallback) => match doc.pointer(fig).filter(|f| f.is_object()) {
            Some(f) => figure(f),
            None => Side {
                value: doc.pointer(fallback).and_then(Value::as_f64),
                kind: None,
                sources: Vec::new(),
                coverage: None,
            },
        },
        How::OneRun(p) => {
            let runs = doc.pointer("/runs").and_then(Value::as_array);
            match runs.filter(|r| r.len() == 1).and_then(|r| r[0].pointer(p)) {
                Some(f) if f.is_object() => figure(f),
                _ => Side {
                    value: None,
                    kind: None,
                    sources: Vec::new(),
                    coverage: None,
                },
            }
        }
        How::Len(p) => plain(
            doc.pointer(p)
                .and_then(Value::as_array)
                .map(|a| a.len() as f64),
            "derived",
            &["ledger"],
            None,
        ),
        How::LedgerCount(p) => plain(
            doc.pointer(p).and_then(Value::as_f64),
            "derived",
            &["ledger"],
            None,
        ),
        How::Beads => {
            let source = doc
                .pointer("/plan/source")
                .and_then(Value::as_str)
                .unwrap_or("ledger");
            plain(
                doc.pointer("/plan/beads")
                    .and_then(Value::as_array)
                    .map(|a| a.len() as f64),
                "derived",
                &[source],
                None,
            )
        }
        How::Findings => {
            let rows = doc.pointer("/findings").and_then(Value::as_array);
            // A count is calculated, so never stronger than derived; it takes
            // the weakest kind of what it counts.
            let mut kind = "derived";
            let mut sources: std::collections::BTreeSet<String> = ["ledger".to_string()].into();
            for f in rows.into_iter().flatten() {
                if let Some(k) = f.get("evidence_kind").and_then(Value::as_str) {
                    if strength(k) < strength(kind) {
                        kind = KINDS[strength(k)];
                    }
                }
                sources.extend(strs(f.get("sources")));
            }
            Side {
                value: rows.map(|a| a.len() as f64),
                kind: Some(kind.into()),
                sources: sources.into_iter().collect(),
                coverage: None,
            }
        }
        How::AgentSum(field, input) => {
            let rows = doc.pointer("/agents").and_then(Value::as_array);
            // One unknown row makes the total unknown: summing the rest would
            // report a smaller number as if it were complete.
            let vals: Option<Vec<f64>> = rows.and_then(|rows| {
                rows.iter()
                    .map(|r| r.get(*field).and_then(Value::as_f64))
                    .collect()
            });
            let value = vals.filter(|v| !v.is_empty()).map(|v| v.iter().sum());
            let n = rows.map_or(0, Vec::len);
            match input {
                Input::Ledger => plain(
                    value,
                    "derived",
                    &["ledger"],
                    Some(json!({
                        "observed": n, "eligible": n,
                        "population": "agents with ledger rows in the window",
                    })),
                ),
                Input::Transcript => {
                    let with = rows.map_or(0, |rows| {
                        rows.iter()
                            .filter(|r| r.get(*field).and_then(Value::as_f64).is_some())
                            .count()
                    });
                    plain(
                        value,
                        "derived",
                        &["transcript"],
                        Some(json!({
                            "observed": with, "eligible": n,
                            "population": "agents in the window with an attributed transcript",
                        })),
                    )
                }
            }
        }
    }
}

/// The share a coverage object covers, for telling two coverages apart.
fn share(c: &Value) -> Option<(u64, u64)> {
    Some((c.get("observed")?.as_u64()?, c.get("eligible")?.as_u64()?))
}

fn caution(a: &Side, b: &Side) -> Option<String> {
    let mut why = Vec::new();
    let missing: Vec<&str> = [("a", a), ("b", b)]
        .iter()
        .filter(|(_, s)| s.kind.is_none() && s.value.is_some())
        .map(|(n, _)| *n)
        .collect();
    if !missing.is_empty() {
        why.push(format!(
            "{} states no evidence for this key (an export from a recount that predates it)",
            missing.join(" and ")
        ));
    }
    if let (Some(ka), Some(kb)) = (&a.kind, &b.kind) {
        if ka != kb && a.value.is_some() && b.value.is_some() {
            why.push(format!(
                "a is {ka} and b is {kb}: the delta mixes evidence of different strength"
            ));
        }
    }
    let (ca, cb) = (
        a.coverage.as_ref().and_then(share),
        b.coverage.as_ref().and_then(share),
    );
    if let (Some((oa, ea)), Some((ob, eb))) = (ca, cb) {
        // Different shares of their populations: the two numbers do not rest
        // on the same completeness of evidence.
        if oa * eb != ob * ea {
            why.push(format!("coverage differs: a {oa} of {ea}, b {ob} of {eb}"));
        }
    }
    (!why.is_empty()).then(|| why.join("; "))
}

pub(crate) fn load(path: &str) -> Result<Value> {
    let text = std::fs::read_to_string(path).with_context(|| format!("reading {path}"))?;
    let doc: Value = serde_json::from_str(&text).with_context(|| format!("{path} is not JSON"))?;
    if doc.get("command").and_then(Value::as_str) != Some("friction") {
        bail!("{path} is not a `recount friction --json` export");
    }
    Ok(doc)
}

/// The fixed metric keys, in output order.
pub(crate) fn keys() -> impl Iterator<Item = &'static str> {
    METRICS.iter().map(|(k, _)| *k)
}

/// One export's number for one of [`keys`]; `None` for a key not in the list.
pub(crate) fn metric(doc: &Value, key: &str) -> Option<Side> {
    METRICS
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, how)| side(doc, how))
}

pub fn compare(a_path: &str, b_path: &str) -> Result<Comparison> {
    let (a, b) = (load(a_path)?, load(b_path)?);
    if a.get("schema") != b.get("schema") {
        bail!(
            "schema {} against {}: the exports are not comparable",
            a.get("schema").unwrap_or(&Value::Null),
            b.get("schema").unwrap_or(&Value::Null)
        );
    }
    Ok(compare_docs(a_path, &a, b_path, &b))
}

fn compare_docs(a_path: &str, a: &Value, b_path: &str, b: &Value) -> Comparison {
    let metrics = METRICS
        .iter()
        .map(|(key, how)| {
            let (sa, sb) = (side(a, how), side(b, how));
            Row {
                key,
                delta: sa
                    .value
                    .zip(sb.value)
                    .map(|(x, y)| ((y - x) * 1000.0).round() / 1000.0),
                caution: caution(&sa, &sb),
                a: sa,
                b: sb,
            }
        })
        .collect();
    Comparison {
        command: "friction-compare",
        schema: 1,
        a: a_path.into(),
        b: b_path.into(),
        a_window: a.get("window").cloned().unwrap_or(Value::Null),
        b_window: b.get("window").cloned().unwrap_or(Value::Null),
        metrics,
    }
}

pub fn digest(c: &Comparison, w: &mut dyn std::io::Write) -> std::io::Result<()> {
    let f = |s: &Side| {
        let Some(v) = s.value else {
            // An unknown that samples a population still says how much of it
            // was known: partial coverage is why a sum is unknown.
            return match s.coverage.as_ref().and_then(share) {
                Some((o, e)) => format!("unknown ({o}/{e})"),
                None => "unknown".to_string(),
            };
        };
        let kind = s.kind.as_deref().unwrap_or("no evidence");
        match s.coverage.as_ref().and_then(share) {
            Some((o, e)) => format!("{v} ({kind}, {o}/{e})"),
            None => format!("{v} ({kind})"),
        }
    };
    writeln!(w, "FRICTION COMPARE\n  a  {}\n  b  {}\n", c.a, c.b)?;
    writeln!(
        w,
        "  {:<32} {:>24} {:>24} {:>10}",
        "metric", "a", "b", "b − a"
    )?;
    let mut notes = Vec::new();
    for r in &c.metrics {
        let mark = match &r.caution {
            Some(why) => {
                notes.push((r.key, why));
                format!(" [{}]", notes.len())
            }
            None => String::new(),
        };
        writeln!(
            w,
            "  {:<32} {:>24} {:>24} {:>10}{mark}",
            r.key,
            f(&r.a),
            f(&r.b),
            r.delta.map_or("—".into(), |d| format!("{d:+}"))
        )?;
    }
    writeln!(
        w,
        "\n  each value: (kind, observed/eligible when it samples a population)"
    )?;
    writeln!(
        w,
        "  unknown is not zero: a key either side could not state has no delta"
    )?;
    if !notes.is_empty() {
        writeln!(w, "\n  not like for like:")?;
        for (i, (key, why)) in notes.iter().enumerate() {
            writeln!(w, "  [{}] {key}: {why}", i + 1)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agents(rows: Value) -> Value {
        json!({ "agents": rows })
    }

    #[test]
    fn a_sum_with_one_unknown_row_is_unknown_not_partial() {
        let sum = |doc: Value| side(&doc, &How::AgentSum("tool_secs", Input::Transcript));
        let s = sum(agents(json!([{"tool_secs": 100}, {"tool_secs": 50}])));
        assert_eq!(s.value, Some(150.0));
        assert_eq!(s.coverage.as_ref().and_then(share), Some((2, 2)));
        let s = sum(agents(json!([{"tool_secs": 100}, {"tool_secs": null}])));
        assert_eq!(s.value, None);
        assert_eq!(
            s.coverage.as_ref().and_then(share),
            Some((1, 2)),
            "the unknown total says how much was known"
        );
        assert_eq!(sum(agents(json!([]))).value, None, "no agents: unknown");
        assert_eq!(sum(json!({})).value, None, "no key: unknown");
    }

    /// A minimal export: one plan bead per outcome, figures as recount writes them.
    fn export(kind: &str, observed: u64, with_figures: bool) -> Value {
        let fig = |v: u64| {
            json!({ "value": v, "unit": "count", "kind": kind,
                    "sources": ["bead-closed", "ledger", "plan.json"],
                    "coverage": { "observed": observed, "eligible": 2, "population": "p" },
                    "limitations": [] })
        };
        let mut plan = json!({
            "source": "plan.json", "beads": [{}, {}], "merges": 1,
            "outcomes": { "verified-merged": 1, "merged-unverified": 0,
                          "closed-unmerged": 0, "abandoned": 0, "open": 1 },
        });
        if with_figures {
            plan["outcome_figures"] = json!({
                "verified-merged": fig(1), "merged-unverified": fig(0),
                "closed-unmerged": fig(0), "abandoned": fig(0), "open": fig(1),
            });
        }
        json!({
            "command": "friction", "schema": 1, "runs": [{}],
            "findings": [{ "evidence_kind": "estimated", "sources": ["ledger", "last-release"] }],
            "plan": plan,
            "closure": { "coverage": fig(1) },
            "tokens": null,
            "agents": [{ "lease_held_secs": 3, "lease_blocked_secs": 0, "refusals": 0,
                         "tool_secs": null, "unattributed_secs": null, "failed_tool_calls": null }],
        })
    }

    #[test]
    fn every_known_number_carries_kind_sources_and_its_coverage() {
        let doc = export("derived", 2, true);
        let c = compare_docs("a", &doc, "b", &doc);
        assert_eq!(c.metrics.len(), METRICS.len());
        for r in &c.metrics {
            for s in [&r.a, &r.b] {
                if s.value.is_some() {
                    assert!(s.kind.is_some(), "{}: a known value names its kind", r.key);
                    assert!(!s.sources.is_empty(), "{}: and its sources", r.key);
                }
            }
            assert!(r.caution.is_none(), "{}: one export against itself", r.key);
        }
        let row = |k: &str| c.metrics.iter().find(|r| r.key == k).unwrap();
        assert_eq!(
            row("findings").a.kind.as_deref(),
            Some("estimated"),
            "a count takes the weakest kind of what it counts"
        );
        assert!(row("findings")
            .a
            .sources
            .contains(&"last-release".to_string()));
        assert_eq!(
            row("plan.outcomes.open")
                .a
                .coverage
                .as_ref()
                .and_then(share),
            Some((2, 2))
        );
        assert_eq!(
            row("tokens.output").a.value,
            None,
            "no token report: unknown"
        );
        assert_eq!(row("tokens.output").delta, None);
    }

    /// recount-e16.1: the makespan is one run's figure. An export holding
    /// several runs has no single value for it, so it is unknown.
    #[test]
    fn the_makespan_is_read_from_an_export_with_exactly_one_run() {
        let run = |secs: f64| {
            json!({"verification": {"time_to_last_verified_merge": {
                "value": secs, "unit": "seconds", "kind": "derived",
                "sources": ["ledger", "merged-row"],
                "coverage": {"observed": 15, "eligible": 15, "population": "merged rows in the run"},
            }}})
        };
        let a = json!({"runs": [run(158.5)]});
        let b = json!({"runs": [run(193.0), run(10.0)]});
        let c = compare_docs("a", &a, "b", &b);
        let row = c
            .metrics
            .iter()
            .find(|r| r.key == "run.time_to_last_verified_merge")
            .expect("row");
        assert_eq!(row.a.value, Some(158.5));
        assert_eq!(row.a.kind.as_deref(), Some("derived"));
        assert_eq!(row.b.value, None);
        assert_eq!(row.delta, None);
    }

    #[test]
    fn a_delta_between_unlike_evidence_says_so() {
        let a = export("derived", 2, true);
        let b = export("estimated", 0, true);
        let c = compare_docs("a", &a, "b", &b);
        let open = c
            .metrics
            .iter()
            .find(|r| r.key == "plan.outcomes.open")
            .unwrap();
        assert_eq!(open.delta, Some(0.0), "the delta is still stated");
        let why = open.caution.as_deref().unwrap();
        assert!(why.contains("a is derived and b is estimated"), "{why}");
        assert!(
            why.contains("coverage differs: a 2 of 2, b 0 of 2"),
            "{why}"
        );
    }

    #[test]
    fn an_export_without_outcome_figures_reads_its_counts_and_says_it_has_no_evidence() {
        let old = export("derived", 2, false);
        let new = export("derived", 2, true);
        let c = compare_docs("old", &old, "new", &new);
        let v = c
            .metrics
            .iter()
            .find(|r| r.key == "plan.outcomes.verified-merged")
            .unwrap();
        assert_eq!((v.a.value, v.a.kind.as_deref()), (Some(1.0), None));
        assert!(v.a.sources.is_empty());
        assert_eq!(v.delta, Some(0.0));
        assert!(v
            .caution
            .as_deref()
            .unwrap()
            .starts_with("a states no evidence"));
    }

    #[test]
    fn the_digest_prints_kind_coverage_and_numbered_cautions() {
        let c = compare_docs(
            "a",
            &export("derived", 2, true),
            "b",
            &export("estimated", 0, true),
        );
        let mut out = Vec::new();
        digest(&c, &mut out).unwrap();
        let out = String::from_utf8(out).unwrap();
        assert!(out.contains("1 (derived, 2/2)"), "{out}");
        assert!(out.contains("1 (estimated, 0/2)"), "{out}");
        assert!(out.contains("not like for like:"), "{out}");
        assert!(
            out.contains("plan.outcomes.open: a is derived and b is estimated"),
            "{out}"
        );
    }
}
