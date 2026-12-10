//! `recount friction --compare <a.json> <b.json>`: two `--json` exports side
//! by side on a fixed list of metric keys. The list is the contract: a key is
//! never added or renamed without a test change, so a comparison scripted
//! today reads the same keys tomorrow. A value missing from either side stays
//! `null` and so does its delta: an unknown is never compared as zero.

use anyhow::{bail, Context, Result};
use serde::Serialize;
use serde_json::Value;

enum How {
    /// A plain number at this JSON pointer.
    At(&'static str),
    /// A figure object at this pointer: its `value`, with its `kind`.
    Figure(&'static str),
    /// The length of the array at this pointer.
    Len(&'static str),
    /// Σ of one field over the array at this pointer; `null` if every row's
    /// field is `null`.
    Sum(&'static str, &'static str),
}

/// The fixed key list, in output order.
const METRICS: &[(&str, How)] = &[
    ("runs", How::Len("/runs")),
    ("findings", How::Len("/findings")),
    ("plan.beads", How::Len("/plan/beads")),
    ("plan.merges", How::At("/plan/merges")),
    (
        "plan.outcomes.verified-merged",
        How::At("/plan/outcomes/verified-merged"),
    ),
    (
        "plan.outcomes.merged-unverified",
        How::At("/plan/outcomes/merged-unverified"),
    ),
    (
        "plan.outcomes.closed-unmerged",
        How::At("/plan/outcomes/closed-unmerged"),
    ),
    (
        "plan.outcomes.abandoned",
        How::At("/plan/outcomes/abandoned"),
    ),
    ("plan.outcomes.open", How::At("/plan/outcomes/open")),
    ("closure.coverage", How::Figure("/closure/coverage")),
    ("tokens.requests", How::Figure("/tokens/requests")),
    ("tokens.output", How::Figure("/tokens/output_tokens")),
    ("tokens.input", How::Figure("/tokens/input_tokens")),
    (
        "agents.lease_held_secs",
        How::Sum("/agents", "lease_held_secs"),
    ),
    (
        "agents.lease_blocked_secs",
        How::Sum("/agents", "lease_blocked_secs"),
    ),
    ("agents.refusals", How::Sum("/agents", "refusals")),
    ("agents.tool_secs", How::Sum("/agents", "tool_secs")),
    (
        "agents.unattributed_secs",
        How::Sum("/agents", "unattributed_secs"),
    ),
    (
        "agents.failed_tool_calls",
        How::Sum("/agents", "failed_tool_calls"),
    ),
];

#[derive(Debug, Serialize)]
pub struct Side {
    pub value: Option<f64>,
    /// The figure's kind, for figure-valued keys.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Row {
    pub key: &'static str,
    pub a: Side,
    pub b: Side,
    /// `b − a`; `null` when either side is.
    pub delta: Option<f64>,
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

fn side(doc: &Value, how: &How) -> Side {
    let (value, kind) = match how {
        How::At(p) => (doc.pointer(p).and_then(Value::as_f64), None),
        How::Figure(p) => {
            let f = doc.pointer(p);
            (
                f.and_then(|f| f.get("value")).and_then(Value::as_f64),
                f.and_then(|f| f.get("kind"))
                    .and_then(Value::as_str)
                    .map(str::to_string),
            )
        }
        How::Len(p) => (
            doc.pointer(p)
                .and_then(Value::as_array)
                .map(|a| a.len() as f64),
            None,
        ),
        How::Sum(p, field) => {
            // One unknown row makes the total unknown: summing the rest would
            // report a smaller number as if it were complete.
            let vals: Option<Vec<f64>> =
                doc.pointer(p).and_then(Value::as_array).and_then(|rows| {
                    rows.iter()
                        .map(|r| r.get(*field).and_then(Value::as_f64))
                        .collect()
                });
            (
                vals.filter(|v: &Vec<f64>| !v.is_empty())
                    .map(|v| v.iter().sum()),
                None,
            )
        }
    };
    Side { value, kind }
}

fn load(path: &str) -> Result<Value> {
    let text = std::fs::read_to_string(path).with_context(|| format!("reading {path}"))?;
    let doc: Value = serde_json::from_str(&text).with_context(|| format!("{path} is not JSON"))?;
    if doc.get("command").and_then(Value::as_str) != Some("friction") {
        bail!("{path} is not a `recount friction --json` export");
    }
    Ok(doc)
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
    let metrics = METRICS
        .iter()
        .map(|(key, how)| {
            let (sa, sb) = (side(&a, how), side(&b, how));
            Row {
                key,
                delta: sa.value.zip(sb.value).map(|(x, y)| y - x),
                a: sa,
                b: sb,
            }
        })
        .collect();
    Ok(Comparison {
        command: "friction-compare",
        schema: 1,
        a: a_path.into(),
        b: b_path.into(),
        a_window: a.get("window").cloned().unwrap_or(Value::Null),
        b_window: b.get("window").cloned().unwrap_or(Value::Null),
        metrics,
    })
}

pub fn digest(c: &Comparison, w: &mut dyn std::io::Write) -> std::io::Result<()> {
    let f = |s: &Side| match (&s.value, &s.kind) {
        (None, _) => "unknown".to_string(),
        (Some(v), Some(k)) => format!("{v} ({k})"),
        (Some(v), None) => v.to_string(),
    };
    writeln!(w, "FRICTION COMPARE\n  a  {}\n  b  {}\n", c.a, c.b)?;
    writeln!(
        w,
        "  {:<34} {:>18} {:>18} {:>12}",
        "metric", "a", "b", "b − a"
    )?;
    for r in &c.metrics {
        writeln!(
            w,
            "  {:<34} {:>18} {:>18} {:>12}",
            r.key,
            f(&r.a),
            f(&r.b),
            r.delta.map_or("—".into(), |d| format!("{d:+}"))
        )?;
    }
    writeln!(
        w,
        "\n  unknown is not zero: a key either side could not state has no delta"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sum_with_one_unknown_row_is_unknown_not_partial() {
        let sum = |doc: Value| side(&doc, &How::Sum("/agents", "tool_secs")).value;
        let doc = |rows: Value| serde_json::json!({ "agents": rows });
        assert_eq!(
            sum(doc(
                serde_json::json!([{"tool_secs": 100}, {"tool_secs": 50}])
            )),
            Some(150.0)
        );
        assert_eq!(
            sum(doc(
                serde_json::json!([{"tool_secs": 100}, {"tool_secs": null}])
            )),
            None
        );
        assert_eq!(sum(doc(serde_json::json!([]))), None, "no agents: unknown");
        assert_eq!(sum(serde_json::json!({})), None, "no key: unknown");
    }
}
