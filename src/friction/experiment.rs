//! `recount experiment`: several `friction --json` exports, one run each,
//! grouped by a context key (the arm) and compared on one metric named in
//! advance, with three fixed guardrails.
//!
//! It states a validation level, and it is the only place recount states L4:
//! a comparison somebody asked for, with at least [`MIN_RUNS`] runs per arm,
//! the metric known in every run, the arms' ranges apart, and no guardrail
//! worse. Anything less is L2, with the reasons. An unknown value makes its
//! arm's statistics unknown; it is never read as zero and never dropped.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{bail, Result};
use serde::Serialize;
use serde_json::Value;

use super::compare;

/// Runs per arm below which no comparison is a level-4 result (the study's
/// validation ladder).
pub const MIN_RUNS: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Better {
    Lower,
    Higher,
}

#[derive(Debug, Serialize)]
pub struct RunValue {
    pub export: String,
    pub run: Option<String>,
    pub value: Option<f64>,
    pub kind: Option<String>,
    pub coverage: Option<Value>,
}

#[derive(Debug, Serialize)]
pub struct Arm {
    pub arm: String,
    pub n: usize,
    /// Runs whose value is known. The statistics below exist only when this
    /// equals `n`.
    pub known: usize,
    pub median: Option<f64>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub runs: Vec<RunValue>,
}

#[derive(Debug, Serialize)]
pub struct Metric {
    pub key: String,
    pub better: Better,
    /// Every evidence kind among the runs' values; more than one means the
    /// arms are not measured alike.
    pub kinds: BTreeSet<String>,
    pub arms: Vec<Arm>,
}

#[derive(Debug, Serialize)]
pub struct Guardrail {
    #[serde(flatten)]
    pub metric: Metric,
    /// `not-worse`, `worse` or `unknown`, for the arm the primary metric
    /// favours; `not-evaluated` when no arm is favoured.
    pub verdict: &'static str,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub command: &'static str,
    pub schema: u32,
    pub experiment: String,
    pub by: String,
    pub primary: Metric,
    /// The arm the primary metric favours, when two arms' ranges are apart.
    pub favoured: Option<String>,
    /// `difference`, `no-difference-found` or `not-evaluated`.
    pub verdict: &'static str,
    pub guardrails: Vec<Guardrail>,
    /// `L4` or `L2`.
    pub level: &'static str,
    /// Why the level is not L4; empty when it is.
    pub reasons: Vec<String>,
}

fn stats(arm: &str, runs: Vec<RunValue>) -> Arm {
    let mut vals: Vec<f64> = runs.iter().filter_map(|r| r.value).collect();
    vals.sort_by(f64::total_cmp);
    let known = vals.len();
    let all = known == runs.len() && known > 0;
    let median = all.then(|| {
        let m = known / 2;
        if known % 2 == 1 {
            vals[m]
        } else {
            (vals[m - 1] + vals[m]) / 2.0
        }
    });
    Arm {
        arm: arm.to_string(),
        n: runs.len(),
        known,
        median,
        min: all.then(|| vals[0]),
        max: all.then(|| vals[known - 1]),
        runs,
    }
}

/// One export's value for a guardrail, as a compare-style side.
fn guardrail_value(doc: &Value, key: &str) -> compare::Side {
    let verified = compare::metric(doc, "plan.outcomes.verified-merged");
    match key {
        "verified_tasks" => verified.expect("a pinned compare key"),
        "first_pass_verification_rate" => {
            let runs = doc.pointer("/runs").and_then(Value::as_array);
            let verdicts = runs
                .filter(|r| r.len() == 1)
                .and_then(|r| r[0].pointer("/verification/verdicts"))
                .and_then(Value::as_object);
            let total: f64 = verdicts
                .map(|v| v.values().filter_map(Value::as_f64).sum())
                .unwrap_or(0.0);
            let ok = verdicts
                .and_then(|v| v.get("verified"))
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            compare::Side {
                value: (total > 0.0).then(|| ok / total),
                kind: (total > 0.0).then(|| "derived".to_string()),
                sources: vec!["merged-row".into()],
                coverage: None,
            }
        }
        _ => {
            let tokens = compare::metric(doc, "tokens.output").expect("a pinned compare key");
            let n = verified.and_then(|v| v.value).filter(|n| *n > 0.0);
            compare::Side {
                value: tokens.value.zip(n).map(|(t, n)| (t / n).round()),
                ..tokens
            }
        }
    }
}

const GUARDRAILS: [(&str, Better); 3] = [
    ("verified_tasks", Better::Higher),
    ("first_pass_verification_rate", Better::Higher),
    ("output_tokens_per_verified_task", Better::Lower),
];

/// `a` is wholly on the good side of `b`: their ranges do not overlap.
fn apart(a: &Arm, b: &Arm, better: Better) -> bool {
    match (a.min, a.max, b.min, b.max) {
        (Some(a_min), Some(a_max), Some(b_min), Some(b_max)) => match better {
            Better::Lower => a_max < b_min,
            Better::Higher => a_min > b_max,
        },
        _ => false,
    }
}

fn metric_of(
    key: &str,
    better: Better,
    docs: &[(String, String, &Value)],
    value: impl Fn(&Value) -> compare::Side,
) -> Metric {
    let mut by_arm: BTreeMap<&str, Vec<RunValue>> = BTreeMap::new();
    let mut kinds = BTreeSet::new();
    for (path, arm, doc) in docs {
        let side = value(doc);
        kinds.extend(side.kind.clone());
        by_arm.entry(arm).or_default().push(RunValue {
            export: path.clone(),
            run: doc
                .pointer("/runs/0/run")
                .and_then(Value::as_str)
                .map(str::to_string),
            value: side.value,
            kind: side.kind,
            coverage: side.coverage,
        });
    }
    Metric {
        key: key.to_string(),
        better,
        kinds,
        arms: by_arm.into_iter().map(|(a, r)| stats(a, r)).collect(),
    }
}

pub fn experiment(
    paths: &[String],
    key: &str,
    better: Better,
    by: &str,
    id: Option<&str>,
) -> Result<Report> {
    if !compare::keys().any(|k| k == key) {
        bail!(
            "unknown metric {key:?}; one of: {}",
            compare::keys().collect::<Vec<_>>().join(", ")
        );
    }
    let loaded: Vec<(String, Value)> = paths
        .iter()
        .map(|p| Ok((p.clone(), compare::load(p)?)))
        .collect::<Result<_>>()?;
    let mut docs: Vec<(String, String, &Value)> = Vec::new();
    let mut experiments = BTreeSet::new();
    for (path, doc) in &loaded {
        let ctx = |k: &str| {
            doc.pointer("/context_in_force")
                .and_then(|c| c.get(k))
                .and_then(Value::as_str)
        };
        let Some(e) = ctx("experiment") else {
            bail!("{path}: no `experiment` context row, so it belongs to no experiment");
        };
        if id.is_some_and(|id| id != e) {
            continue;
        }
        let runs = doc
            .pointer("/runs")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        if runs != 1 {
            bail!("{path}: {runs} runs in one export; an experiment compares one run per export");
        }
        let Some(arm) = ctx(by) else {
            bail!("{path}: no `{by}` context row to group it by");
        };
        experiments.insert(e.to_string());
        docs.push((path.clone(), arm.to_string(), doc));
    }
    if experiments.len() != 1 {
        bail!(
            "{} experiments among the exports ({}); name one with --id",
            experiments.len(),
            experiments.into_iter().collect::<Vec<_>>().join(", ")
        );
    }

    let primary = metric_of(key, better, &docs, |d| {
        compare::metric(d, key).expect("checked above")
    });
    let mut reasons = Vec::new();
    for a in &primary.arms {
        if a.n < MIN_RUNS {
            reasons.push(format!("arm {}: {} run(s), below {MIN_RUNS}", a.arm, a.n));
        }
        if a.known < a.n {
            reasons.push(format!(
                "arm {}: {key} is unknown in {} of {} run(s)",
                a.arm,
                a.n - a.known,
                a.n
            ));
        }
    }
    if primary.kinds.len() > 1 {
        reasons.push(format!("{key} mixes evidence kinds: {:?}", primary.kinds));
    }
    let (favoured, verdict) = match primary.arms.as_slice() {
        [a, b] if a.median.is_some() && b.median.is_some() => {
            if apart(a, b, better) {
                (Some(a.arm.clone()), "difference")
            } else if apart(b, a, better) {
                (Some(b.arm.clone()), "difference")
            } else {
                reasons.push("the arms' ranges overlap".into());
                (None, "no-difference-found")
            }
        }
        arms => {
            if arms.len() != 2 {
                reasons.push(format!("{} arms: a verdict is stated for two", arms.len()));
            }
            (None, "not-evaluated")
        }
    };

    let guardrails: Vec<Guardrail> = GUARDRAILS
        .iter()
        .map(|(g, dir)| {
            let metric = metric_of(g, *dir, &docs, |d| guardrail_value(d, g));
            let verdict = match &favoured {
                None => "not-evaluated",
                Some(f) => {
                    let mine = metric.arms.iter().find(|a| &a.arm == f);
                    let other = metric.arms.iter().find(|a| &a.arm != f);
                    match (mine, other) {
                        (Some(m), Some(o)) if m.median.is_some() && o.median.is_some() => {
                            if apart(o, m, *dir) {
                                "worse"
                            } else {
                                "not-worse"
                            }
                        }
                        _ => "unknown",
                    }
                }
            };
            if verdict == "worse" || verdict == "unknown" {
                reasons.push(format!("guardrail {g} is {verdict} in the favoured arm"));
            }
            Guardrail { metric, verdict }
        })
        .collect();

    Ok(Report {
        command: "experiment",
        schema: 1,
        experiment: experiments.into_iter().next().expect("exactly one"),
        by: by.to_string(),
        primary,
        favoured,
        verdict,
        guardrails,
        level: if reasons.is_empty() { "L4" } else { "L2" },
        reasons,
    })
}

fn num(v: Option<f64>) -> String {
    v.map_or("unknown".into(), |v| {
        if v.fract() == 0.0 {
            format!("{v:.0}")
        } else {
            format!("{v:.3}")
        }
    })
}

fn table(m: &Metric, w: &mut dyn std::io::Write) -> std::io::Result<()> {
    for a in &m.arms {
        writeln!(
            w,
            "    {:<12} n={:<2} median {:>10}  range {} – {}{}",
            a.arm,
            a.n,
            num(a.median),
            num(a.min),
            num(a.max),
            if a.known < a.n {
                format!("  ({} of {} known)", a.known, a.n)
            } else {
                String::new()
            }
        )?;
    }
    Ok(())
}

pub fn digest(r: &Report, w: &mut dyn std::io::Write) -> std::io::Result<()> {
    writeln!(w, "EXPERIMENT {}  (arms by `{}`)", r.experiment, r.by)?;
    writeln!(
        w,
        "\n  {}  ({} is better; {})",
        r.primary.key,
        if r.primary.better == Better::Lower {
            "lower"
        } else {
            "higher"
        },
        r.primary
            .kinds
            .iter()
            .cloned()
            .collect::<Vec<_>>()
            .join("/")
    )?;
    table(&r.primary, w)?;
    writeln!(
        w,
        "  verdict: {}{}",
        r.verdict,
        r.favoured
            .as_ref()
            .map_or(String::new(), |f| format!(", favouring {f}"))
    )?;
    writeln!(w, "\n  guardrails")?;
    for g in &r.guardrails {
        writeln!(w, "  {}: {}", g.metric.key, g.verdict)?;
        table(&g.metric, w)?;
    }
    writeln!(w, "\n  level: {}", r.level)?;
    for why in &r.reasons {
        writeln!(w, "    not L4: {why}")?;
    }
    writeln!(
        w,
        "\n  a difference means the arms' ranges do not overlap in these runs; it says nothing\n  about other workloads. unknown is not zero."
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// One export: `makespan` seconds, `tokens` output tokens, 15 verified.
    fn export(
        dir: &std::path::Path,
        name: &str,
        arm: &str,
        makespan: Option<f64>,
        tokens: f64,
    ) -> String {
        let fig = |v: Value| {
            json!({"value": v, "unit": "seconds", "kind": "derived",
            "sources": ["ledger"], "coverage": {"observed": 15, "eligible": 15, "population": "p"}})
        };
        let doc = json!({
            "command": "friction", "schema": 1,
            "context_in_force": {"experiment": "x", "arm": arm},
            "runs": [{"run": name, "verification": {
                "verdicts": {"verified": 15},
                "time_to_last_verified_merge": fig(json!(makespan)),
            }}],
            "plan": {"outcome_figures": {"verified-merged": fig(json!(15))}},
            "tokens": {"output_tokens": fig(json!(tokens))},
        });
        let p = dir.join(format!("{name}.json"));
        std::fs::write(&p, doc.to_string()).unwrap();
        p.to_string_lossy().into_owned()
    }

    fn arms(dir: &std::path::Path, n: usize, a: f64, b: f64, tok_b: f64) -> Vec<String> {
        (0..n)
            .flat_map(|i| {
                let i = i as f64;
                [
                    export(dir, &format!("a{i}"), "A", Some(a + i), 1000.0 + i),
                    export(dir, &format!("b{i}"), "B", Some(b + i), tok_b + i),
                ]
            })
            .collect()
    }

    const KEY: &str = "run.time_to_last_verified_merge";

    /// The roadmap's test: ten runs in two arms, one known difference and one
    /// known null. The command finds the first and not the second.
    #[test]
    fn ten_runs_find_the_known_difference_and_not_the_known_null() {
        let tmp = tempfile::tempdir().unwrap();
        let diff = experiment(
            &arms(tmp.path(), 5, 100.0, 150.0, 1000.0),
            KEY,
            Better::Lower,
            "arm",
            None,
        )
        .unwrap();
        assert_eq!(
            (diff.verdict, diff.level),
            ("difference", "L4"),
            "{:?}",
            diff.reasons
        );
        assert_eq!(diff.favoured.as_deref(), Some("A"));
        assert_eq!(diff.primary.arms[0].median, Some(102.0));

        let null = experiment(
            &arms(tmp.path(), 5, 100.0, 101.0, 1000.0),
            KEY,
            Better::Lower,
            "arm",
            None,
        )
        .unwrap();
        assert_eq!((null.verdict, null.level), ("no-difference-found", "L2"));
        assert_eq!(null.favoured, None);
    }

    #[test]
    fn below_five_runs_per_arm_is_never_level_four() {
        let tmp = tempfile::tempdir().unwrap();
        let r = experiment(
            &arms(tmp.path(), 4, 100.0, 150.0, 1000.0),
            KEY,
            Better::Lower,
            "arm",
            None,
        )
        .unwrap();
        assert_eq!((r.verdict, r.level), ("difference", "L2"));
        assert!(
            r.reasons.iter().any(|w| w.contains("below 5")),
            "{:?}",
            r.reasons
        );
    }

    /// An unknown value is not dropped and not zero: its arm has no median,
    /// and no verdict is stated.
    #[test]
    fn one_unknown_run_makes_its_arm_unknown() {
        let tmp = tempfile::tempdir().unwrap();
        let mut paths = arms(tmp.path(), 5, 100.0, 150.0, 1000.0);
        paths.push(export(tmp.path(), "b-unknown", "B", None, 1000.0));
        let r = experiment(&paths, KEY, Better::Lower, "arm", None).unwrap();
        let b = &r.primary.arms[1];
        assert_eq!((b.n, b.known, b.median), (6, 5, None));
        assert_eq!((r.verdict, r.level), ("not-evaluated", "L2"));
    }

    #[test]
    fn a_guardrail_worse_in_the_favoured_arm_blocks_level_four() {
        let tmp = tempfile::tempdir().unwrap();
        // A is faster and B spends far fewer tokens per task: A is favoured,
        // and its token guardrail is worse.
        let r = experiment(
            &arms(tmp.path(), 5, 100.0, 150.0, 500.0),
            KEY,
            Better::Lower,
            "arm",
            None,
        )
        .unwrap();
        assert_eq!((r.verdict, r.level), ("difference", "L2"));
        let g = r
            .guardrails
            .iter()
            .find(|g| g.metric.key == "output_tokens_per_verified_task")
            .unwrap();
        assert_eq!(g.verdict, "worse");
    }

    #[test]
    fn exports_of_two_experiments_are_refused_without_an_id() {
        let tmp = tempfile::tempdir().unwrap();
        let mut paths = arms(tmp.path(), 1, 100.0, 150.0, 1000.0);
        let other = tmp.path().join("other.json");
        std::fs::write(
            &other,
            json!({"command": "friction", "schema": 1,
            "context_in_force": {"experiment": "y", "arm": "A"}, "runs": [{}]})
            .to_string(),
        )
        .unwrap();
        paths.push(other.to_string_lossy().into_owned());
        assert!(experiment(&paths, KEY, Better::Lower, "arm", None).is_err());
        assert!(experiment(&paths, KEY, Better::Lower, "arm", Some("x")).is_ok());
    }
}
