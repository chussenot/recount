//! Phase 0 acceptance: `recount friction --json` over the ledger pact 0.18.0
//! wrote (`tests/fixtures4/pact-0.18/`), compared item by item with the
//! hand-written `tests/fixtures4/truth.json`. Expectations come from that file
//! and from `serde_json` alone — never from recount's own readers.

mod common;

use chrono::{DateTime, Utc};
use common::Fixture;
use serde_json::{json, Value};

const KINDS: &[&str] = &["observed", "derived", "estimated", "proxy"];
const UNITS: &[&str] = &["seconds", "count", "ratio"];
const SOURCES: &[&str] = &[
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
    "messages",
    "git",
    "manifest",
];

fn truth() -> Value {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures4/truth.json");
    serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
}

fn fleet() -> Fixture {
    let f = Fixture::new();
    for name in [
        "events.jsonl",
        "messages.jsonl",
        "plan.json",
        "read/a1.json",
    ] {
        f.file4(&format!(".pact/{name}"), &format!("pact-0.18/{name}"));
    }
    f.file4(
        ".beads/interactions.jsonl",
        "pact-0.18/beads/interactions.jsonl",
    );
    f
}

fn friction(f: &Fixture, json: bool) -> (Value, String) {
    let mut args = vec!["friction", "--repo", ".", "--since", "100000h"];
    if json {
        args.insert(0, "--json");
    }
    let run = f.run(&args);
    assert_eq!(run.code, 0, "stderr:\n{}", run.stderr);
    if json {
        (serde_json::from_str(&run.stdout).unwrap(), run.stderr)
    } else {
        (Value::Null, run.stdout)
    }
}

fn ts(v: &Value) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(v.as_str().unwrap_or_else(|| panic!("not a time: {v}")))
        .unwrap()
        .with_timezone(&Utc)
}

fn bead<'a>(doc: &'a Value, id: &str) -> &'a Value {
    doc["plan"]["beads"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["bead"] == id)
        .unwrap_or_else(|| panic!("no bead {id}"))
}

fn findings<'a>(doc: &'a Value, kind: &str) -> Vec<&'a Value> {
    doc["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["kind"] == kind)
        .collect()
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1.0
}

#[test]
fn merges_and_verification_match_the_truth() {
    let (doc, _) = friction(&fleet(), true);
    let t = truth();
    let v = &doc["runs"][0]["verification"];
    let merges = v["merges"].as_array().unwrap();
    for m in t["merges"].as_array().unwrap() {
        let got = merges
            .iter()
            .find(|g| g["line"] == m["line"])
            .unwrap_or_else(|| panic!("no merge on line {}", m["line"]));
        assert_eq!(got["verdict"], m["verdict"]);
        assert_eq!(got["branches"][0], m["branch"]);
        assert_eq!(got["beads"][0], m["bead"]);
        assert_eq!(ts(&got["at"]), ts(&m["at"]));
        match m["verify_secs"].as_f64() {
            Some(s) => assert_eq!(got["verify_secs"].as_f64(), Some(s)),
            None => assert!(got["verify_secs"].is_null(), "line {}", m["line"]),
        }
        let b = bead(&doc, m["bead"].as_str().unwrap());
        assert_eq!(b["merged_from"], "merged-row");
        if m["landed"] == true {
            assert_eq!(ts(&b["merged"]), ts(&m["at"]), "{}", m["bead"]);
        } else {
            assert!(b["merged"].is_null(), "{} did not land", m["bead"]);
            assert_eq!(b["verdict"], m["verdict"]);
        }
    }
    // The mutex note named fx-del; the merged row decided fx-eps.
    assert!(bead(&doc, "fx-del")["merged"].is_null());
    assert_eq!(v["verdicts"], t["verdict_counts"]);
    let total = &v["verify_secs_total"];
    assert!(
        (total["value"].as_f64().unwrap() - t["verify_secs_total"].as_f64().unwrap()).abs() < 1e-9
    );
    assert_eq!(total["coverage"]["observed"], t["verify_secs_observed"]);
    assert_eq!(findings(&doc, "unverified-landing").len(), 1);
    assert_eq!(findings(&doc, "reverted-merge").len(), 1);
    for k in ["unverified-landing", "reverted-merge"] {
        let f = findings(&doc, k)[0];
        assert_eq!(f["confidence"], "CONFIRMED");
        assert_eq!(f["evidence_kind"], "observed");
        assert_eq!(f["sources"], serde_json::json!(["merged-row"]));
    }
}

#[test]
fn hold_endings_match_the_truth() {
    let (doc, _) = friction(&fleet(), true);
    let t = truth();
    let held = |agent: &str| {
        doc["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["agent"] == agent)
            .unwrap()["lease_held_secs"]
            .as_f64()
            .unwrap()
    };
    for h in t["holds"].as_array().unwrap() {
        let agent = h["agent"].as_str().unwrap();
        match h["ending"].as_str() {
            Some("reclaimed") => {
                let f = findings(&doc, "reclaimed-hold");
                assert_eq!(f.len(), 1);
                assert_eq!(f[0]["agent"], h["displaced"]);
                assert_eq!(f[0]["counterpart"], h["by"]);
                assert!(close(held(agent), h["secs"].as_f64().unwrap()));
            }
            Some("expired") => {
                let f = findings(&doc, "expired-hold");
                assert_eq!(f.len(), 1);
                assert_eq!(f[0]["agent"], agent);
                assert_eq!(ts(&f[0]["end"]), ts(&h["ended_at"]));
                assert_eq!(
                    f[0]["figures"]["hold"]["value"].as_f64(),
                    h["secs"].as_f64()
                );
                assert_eq!(f[0]["figures"]["hold"]["kind"], "derived");
                let noticed =
                    (ts(&h["noticed_at"]) - ts(&h["ended_at"])).num_milliseconds() as f64 / 1000.0;
                assert!(close(
                    f[0]["figures"]["noticed_after"]["value"].as_f64().unwrap(),
                    noticed
                ));
                assert_eq!(held(agent), h["secs"].as_f64().unwrap());
            }
            Some("released") => assert!(close(held(agent), h["secs"].as_f64().unwrap()), "{agent}"),
            _ => {}
        }
    }
    assert!(
        findings(&doc, "displaced-hold").is_empty(),
        "a reclaim is not a steal"
    );
    let r = &t["refusals"][0];
    let w = findings(&doc, "abandoned-wait");
    assert_eq!(w.len(), 1);
    assert_eq!(w[0]["agent"], r["agent"]);
    assert_eq!(w[0]["counterpart"], r["holder"]);
    assert_eq!(
        w[0]["figures"]["holder_remaining"]["value"].as_f64(),
        r["holder_remaining_secs"].as_f64()
    );
}

#[test]
fn plan_context_and_closure_match_the_truth() {
    let (doc, _) = friction(&fleet(), true);
    let t = truth();
    let mut planned: Vec<&str> = doc["plan"]["beads"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|b| b["planned"] == true)
        .map(|b| b["bead"].as_str().unwrap())
        .collect();
    planned.sort();
    let want: Vec<&str> = t["plan"]["beads"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b.as_str().unwrap())
        .collect();
    assert_eq!(planned, want);
    assert_eq!(doc["plan"]["unplanned"], t["plan"]["unplanned"]);
    let add = &t["plan"]["addition"];
    let b = bead(&doc, add["bead"].as_str().unwrap());
    assert_eq!(ts(&b["added"]), ts(&add["at"]));
    assert_eq!(b["deps"], add["depends_on"]);

    let ctx = doc["context"].as_array().unwrap();
    let want = t["context"].as_array().unwrap();
    assert_eq!(ctx.len(), want.len());
    for (g, w) in ctx.iter().zip(want) {
        assert_eq!(
            (&g["key"], &g["value"], &g["line"]),
            (&w["key"], &w["value"], &w["from_line"])
        );
        assert_eq!(g["until"].is_null(), w["until_line"].is_null());
    }
    assert_eq!(doc["context_in_force"], t["context_in_force"]);

    for (id, c) in t["closure"].as_object().unwrap() {
        let b = bead(&doc, id);
        assert_eq!(b["closed_from"], c["closed_from"], "{id}");
        match c["closed"].as_str() {
            Some(_) => assert_eq!(ts(&b["closed"]), ts(&c["closed"]), "{id}"),
            None => assert!(b["closed"].is_null(), "{id}"),
        }
        match c["handed_off"].as_str() {
            Some(_) => assert_eq!(ts(&b["handed_off"]), ts(&c["handed_off"]), "{id}"),
            None => assert!(b["handed_off"].is_null(), "{id}"),
        }
    }
    let cov = &doc["closure"];
    let want = &t["closure_coverage"];
    assert_eq!(cov["coverage"]["coverage"]["observed"], want["observed"]);
    assert_eq!(cov["coverage"]["coverage"]["eligible"], want["eligible"]);
    assert_eq!(
        cov["coverage"]["coverage"]["population"],
        "beads in the plan snapshot"
    );
    assert_eq!(cov["by_source"], want["by_source"]);
    assert_eq!(cov["tracker"], "present");
    assert!(cov["note"].is_null(), "the tracker recorded closes");

    for (id, m) in t["merge_lag"].as_object().unwrap() {
        let fig = &bead(&doc, id)["merge_lag"];
        match m["secs"].as_f64() {
            None => assert!(fig.is_null(), "{id}"),
            Some(s) => {
                assert!(
                    (fig["value"].as_f64().unwrap() - s).abs() < 0.002,
                    "{id}: {fig}"
                );
                assert_eq!(fig["kind"], m["kind"], "{id}");
                assert_eq!(fig["sources"], m["sources"], "{id}");
            }
        }
    }
    for (id, want) in t["outcome"].as_object().unwrap() {
        if id.starts_with('_') {
            continue;
        }
        assert_eq!(&bead(&doc, id)["outcome"], want, "{id}");
    }
    assert_eq!(doc["plan"]["outcomes"]["abandoned"], 2);
    let r = &t["ready_to_first_observed_activity"]["fx-gam"];
    let fig = &bead(&doc, "fx-gam")["ready_to_first_observed_activity"];
    assert!((fig["value"].as_f64().unwrap() - r["secs"].as_f64().unwrap()).abs() < 0.002);
    assert!(fig["limitations"][0]
        .as_str()
        .unwrap()
        .contains("not its dispatch"));
}

/// Every figure in the document keeps the contract.
fn walk<'a>(v: &'a Value, out: &mut Vec<&'a Value>) {
    match v {
        Value::Object(m) => {
            if m.contains_key("value") && m.contains_key("unit") && m.contains_key("kind") {
                out.push(v);
            }
            m.values().for_each(|x| walk(x, out));
        }
        Value::Array(a) => a.iter().for_each(|x| walk(x, out)),
        _ => {}
    }
}

#[test]
fn every_figure_keeps_the_evidence_contract() {
    let (doc, _) = friction(&fleet(), true);
    let mut figs = Vec::new();
    walk(&doc, &mut figs);
    assert!(figs.len() >= 8, "found {} figures", figs.len());
    for f in figs {
        for k in [
            "value",
            "unit",
            "kind",
            "sources",
            "coverage",
            "limitations",
        ] {
            assert!(f.get(k).is_some(), "{k} missing in {f}");
        }
        assert!(KINDS.contains(&f["kind"].as_str().unwrap()), "{f}");
        assert!(UNITS.contains(&f["unit"].as_str().unwrap()), "{f}");
        let s = f["sources"].as_array().unwrap();
        assert!(!s.is_empty(), "{f}");
        assert!(
            s.iter().all(|s| SOURCES.contains(&s.as_str().unwrap())),
            "{f}"
        );
        if !f["coverage"].is_null() {
            assert!(
                !f["coverage"]["population"].as_str().unwrap().is_empty(),
                "{f}"
            );
        }
        // A count git observed can be a true zero (no commit in the window),
        // and so can a count of the report's beads by outcome: its kind and
        // coverage say how firm that zero is.
        let git_count =
            f["unit"] == "count" && f["sources"].as_array().unwrap().iter().any(|s| s == "git");
        let outcome_count = f["unit"] == "count"
            && f["coverage"]["population"]
                .as_str()
                .is_some_and(|p| p.starts_with("beads with this outcome"));
        if !git_count && !outcome_count {
            assert_ne!(f["value"], 0, "zero is suspicious for an unknown: {f}");
        }
    }
    for f in doc["findings"].as_array().unwrap() {
        assert!(KINDS.contains(&f["evidence_kind"].as_str().unwrap()), "{f}");
        let s = f["sources"].as_array().unwrap();
        assert!(
            !s.is_empty() && s.iter().all(|s| SOURCES.contains(&s.as_str().unwrap())),
            "{f}"
        );
    }
    // No estimate is ever reported as an observed close.
    for b in doc["plan"]["beads"].as_array().unwrap() {
        if b["closed_from"] == "bead-closed" {
            assert!(["fx-alp", "fx-gam"].contains(&b["bead"].as_str().unwrap()));
        }
    }
    assert_eq!(doc["sources"]["retention"]["state"], truth()["retention"]);
}

#[test]
fn the_words_say_no_more_than_the_records() {
    let f = fleet();
    let (doc, _) = friction(&f, true);
    let (_, text) = friction(&f, false);
    let all = format!("{doc}\n{text}").to_lowercase();
    assert!(!all.contains("dispatch-delay") && !all.contains("dispatch_secs"));
    assert!(!all.contains("truncation-confirmed"));
    for claim in [
        "work is correct",
        "is correct",
        "accepted",
        "work is complete",
        "verified correct",
    ] {
        assert!(!all.contains(claim), "output claims {claim:?}");
    }
    assert!(text.contains("the merge verification command did not pass or did not run for"));
    let docs = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs");
    for e in std::fs::read_dir(docs).unwrap() {
        let p = e.unwrap().path();
        let body = std::fs::read_to_string(&p)
            .unwrap_or_default()
            .to_lowercase();
        for line in body.lines() {
            assert!(
                !(line.contains("verif")
                    && (line.contains("is correct") || line.contains("work is complete"))),
                "{}: {line}",
                p.display()
            );
        }
    }
}

#[test]
fn a_ledger_without_versions_says_what_it_cannot_know() {
    let f = Fixture::new();
    f.file4(".pact/events.jsonl", "synthetic-0.10/events.jsonl");
    let (doc, _) = friction(&f, true);
    let t = &truth()["synthetic-0.10"];
    assert_eq!(doc["sources"]["retention"]["state"], t["retention"]);
    let v = &doc["runs"][0]["verification"];
    assert!(v["verdicts"].is_null() && v["merged_rows"]["value"].is_null());
    let w = findings(&doc, "abandoned-wait");
    assert!(w[0]["figures"]["holder_remaining"]["value"].is_null());
    assert_eq!(
        findings(&doc, "expired-hold")[0]["figures"]["hold"]["kind"],
        "estimated"
    );
    assert_eq!(doc["closure"]["tracker"], "absent");
}

/// `--compare` reads two exports on a fixed key list. The list is the
/// contract: changing it must change this test.
/// recount-e16.2: `experiment` end to end on the binary. Two exports are one
/// run per arm: a table, and never level 4.
#[test]
fn experiment_groups_exports_by_arm_and_refuses_level_four_on_two_runs() {
    let f = fleet();
    for (name, arm, secs) in [("a", "A", 100.0), ("b", "B", 150.0)] {
        let doc = json!({
            "command": "friction", "schema": 1,
            "context_in_force": {"experiment": "x", "arm": arm},
            "runs": [{"verification": {"time_to_last_verified_merge": {
                "value": secs, "unit": "seconds", "kind": "derived",
                "sources": ["ledger", "merged-row"], "coverage": null,
            }}}],
        });
        std::fs::write(f.repo().join(format!("{name}.json")), doc.to_string()).unwrap();
    }
    let run = f.run(&[
        "--json",
        "experiment",
        "a.json",
        "b.json",
        "--metric",
        "run.time_to_last_verified_merge",
        "--better",
        "lower",
    ]);
    assert_eq!(run.code, 0, "stderr:\n{}", run.stderr);
    let r: Value = serde_json::from_str(&run.stdout).unwrap();
    assert_eq!(r["verdict"], "difference");
    assert_eq!(r["favoured"], "A");
    assert_eq!(r["level"], "L2");
    assert_eq!(r["primary"]["arms"][1]["median"], 150.0);
}

#[test]
fn compare_reads_two_exports_on_a_pinned_key_list() {
    let f = fleet();
    let (doc, _) = friction(&f, true);
    let a = f.repo().join("a.json");
    let b = f.repo().join("b.json");
    std::fs::write(&a, doc.to_string()).unwrap();
    // b: the same run with one more verified merge and its tokens unknown.
    let mut later = doc.clone();
    let one_more = doc["plan"]["outcomes"]["verified-merged"].as_u64().unwrap() + 1;
    later["plan"]["outcomes"]["verified-merged"] = one_more.into();
    later["plan"]["outcome_figures"]["verified-merged"]["value"] = one_more.into();
    std::fs::write(&b, later.to_string()).unwrap();

    let run = f.run(&["--json", "friction", "--compare", "a.json", "b.json"]);
    assert_eq!(run.code, 0, "stderr:\n{}", run.stderr);
    let c: Value = serde_json::from_str(&run.stdout).unwrap();
    let keys: Vec<&str> = c["metrics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["key"].as_str().unwrap())
        .collect();
    assert_eq!(
        keys,
        [
            "runs",
            "run.time_to_last_verified_merge",
            "findings",
            "plan.beads",
            "plan.merges",
            "plan.outcomes.verified-merged",
            "plan.outcomes.merged-unverified",
            "plan.outcomes.closed-unmerged",
            "plan.outcomes.abandoned",
            "plan.outcomes.open",
            "closure.coverage",
            "tokens.requests",
            "tokens.output",
            "tokens.input",
            "agents.lease_held_secs",
            "agents.lease_blocked_secs",
            "agents.refusals",
            "agents.tool_secs",
            "agents.unattributed_secs",
            "agents.failed_tool_calls",
        ]
    );
    let m = |k: &str| {
        c["metrics"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["key"] == k)
            .unwrap()
            .clone()
    };
    assert_eq!(m("plan.outcomes.verified-merged")["delta"], 1.0);
    assert_eq!(m("plan.beads")["delta"], 0.0);
    assert_eq!(
        m("closure.coverage")["a"]["kind"],
        doc["closure"]["coverage"]["kind"]
    );
    // No transcript in this fixture: tokens are null on both sides, and so is the delta.
    assert!(m("tokens.output")["a"]["value"].is_null());
    assert!(m("tokens.output")["delta"].is_null());
    assert!(run.stderr.contains("FRICTION COMPARE"));

    std::fs::write(f.repo().join("x.json"), r#"{"command":"testify"}"#).unwrap();
    let bad = f.run(&["friction", "--compare", "a.json", "x.json"]);
    assert_ne!(bad.code, 0);
    assert!(
        bad.stderr
            .contains("not a `recount friction --json` export"),
        "{}",
        bad.stderr
    );
}

/// Phase 1's definition of done: two runs of one plan compare with one
/// command, and every number carries its kind, source and coverage. The second
/// export is the same plan read without the tracker's export, so the outcomes
/// that rest on a close not being recorded become estimates; the comparison
/// must say so instead of diffing them as if they were alike.
#[test]
fn two_runs_of_one_plan_compare_with_every_number_carrying_its_evidence() {
    let with = fleet();
    let without = Fixture::new();
    for name in [
        "events.jsonl",
        "messages.jsonl",
        "plan.json",
        "read/a1.json",
    ] {
        without.file4(&format!(".pact/{name}"), &format!("pact-0.18/{name}"));
    }
    let (a, _) = friction(&with, true);
    let (b, _) = friction(&without, true);
    assert_eq!(a["closure"]["tracker"], "present");
    assert_eq!(b["closure"]["tracker"], "absent");

    for doc in [&a, &b] {
        let figures = &doc["plan"]["outcome_figures"];
        for (outcome, n) in doc["plan"]["outcomes"].as_object().unwrap() {
            let f = &figures[outcome];
            assert_eq!(&f["value"], n, "{outcome}: the figure is the count");
            assert!(KINDS.contains(&f["kind"].as_str().unwrap()), "{outcome}");
            assert!(f["coverage"].is_object(), "{outcome}: coverage is stated");
            let sources = f["sources"].as_array().unwrap();
            assert!(!sources.is_empty(), "{outcome}");
            assert!(sources
                .iter()
                .all(|s| SOURCES.contains(&s.as_str().unwrap())));
        }
    }
    let kind = |doc: &Value, o: &str| doc["plan"]["outcome_figures"][o]["kind"].clone();
    // A landing is a landing whether or not the tracker was read.
    assert_eq!(kind(&a, "verified-merged"), "derived");
    assert_eq!(kind(&b, "verified-merged"), "derived");
    // "Open" and "abandoned" rest on no close being recorded.
    for o in ["open", "abandoned", "closed-unmerged"] {
        assert_eq!(kind(&a, o), "derived", "{o} with the tracker read");
        assert_eq!(kind(&b, o), "estimated", "{o} without it");
        assert!(
            b["plan"]["outcome_figures"][o]["limitations"]
                .as_array()
                .unwrap()
                .iter()
                .any(|l| l.as_str().unwrap().contains("tracker's export")),
            "{o}: the estimate says why"
        );
    }

    std::fs::write(with.repo().join("a.json"), a.to_string()).unwrap();
    std::fs::write(with.repo().join("b.json"), b.to_string()).unwrap();
    let run = with.run(&["--json", "friction", "--compare", "a.json", "b.json"]);
    assert_eq!(run.code, 0, "stderr:\n{}", run.stderr);
    let c: Value = serde_json::from_str(&run.stdout).unwrap();
    let metrics = c["metrics"].as_array().unwrap();
    assert_eq!(metrics.len(), 20, "the pinned key list");
    for m in metrics {
        for s in [&m["a"], &m["b"]] {
            assert!(s.get("coverage").is_some(), "{}: coverage key", m["key"]);
            if s["value"].is_null() {
                continue;
            }
            assert!(
                KINDS.contains(&s["kind"].as_str().unwrap_or("none")),
                "{}: a known number names its kind",
                m["key"]
            );
            let sources = s["sources"].as_array().unwrap();
            assert!(!sources.is_empty(), "{}: and its sources", m["key"]);
            assert!(sources
                .iter()
                .all(|x| SOURCES.contains(&x.as_str().unwrap())));
        }
    }
    let m = |k: &str| metrics.iter().find(|m| m["key"] == k).unwrap();
    assert!(m("plan.outcomes.verified-merged")["caution"].is_null());
    let open = m("plan.outcomes.open");
    assert_eq!(open["delta"], 0.0, "the delta is still stated");
    assert!(
        open["caution"]
            .as_str()
            .unwrap()
            .contains("a is derived and b is estimated"),
        "{open}"
    );
    // No transcript on either side: unknown, never zero, and the coverage says why.
    let tool = m("agents.tool_secs");
    assert!(tool["a"]["value"].is_null() && tool["delta"].is_null());
    assert_eq!(tool["a"]["coverage"]["observed"], 0);
    assert!(m("tokens.requests")["delta"].is_null());

    let digest = with.run(&["friction", "--compare", "a.json", "b.json"]);
    assert!(
        digest.stdout.contains("not like for like:"),
        "{}",
        digest.stdout
    );
    assert!(
        digest.stdout.contains("(estimated, 0/2)"),
        "{}",
        digest.stdout
    );
}

/// Phase 3: the policy in force, read from `context` rows. The 0.18 ledger
/// declares none of the four keys, so every one is `null` with a limitation —
/// an older ledger reads as "not set", never as zero.
#[test]
fn an_older_ledger_reports_every_policy_as_not_set() {
    let f = fleet();
    let (doc, _) = friction(&f, true);
    let p = &doc["policy"];
    assert_eq!(p["basis"], "declared");
    let keys: Vec<&str> = p["in_force"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["key"].as_str().unwrap())
        .collect();
    assert_eq!(
        keys,
        [
            "policy.concurrency-cap",
            "policy.dispatch-max",
            "policy.merge-lag-max",
            "policy.retry-max"
        ]
    );
    for x in p["in_force"].as_array().unwrap() {
        if x["recorded"].is_null() {
            assert!(x["value"].is_null(), "{x}");
            assert!(
                x["limitations"][0].as_str().unwrap().starts_with("not set"),
                "{x}"
            );
        }
        assert_eq!(x["kind"], "observed");
        assert_eq!(x["sources"], serde_json::json!(["context-row"]));
    }
    let (_, text) = friction(&f, false);
    assert!(text.contains("  policy   "), "{text}");
}

/// Two cap changes in one run: the last value is in force, both rows are in
/// the history with the line that set each, and a value that is not a number
/// stays `null` with the text it recorded.
#[test]
fn policy_changes_keep_their_history_and_provenance() {
    let f = fleet();
    let path = f.repo().join(".pact/events.jsonl");
    let mut text = std::fs::read_to_string(&path).unwrap();
    let base = text.lines().count();
    for (k, v) in [
        ("policy.concurrency-cap", "2"),
        ("policy.concurrency-cap", "4"),
        ("policy.retry-max", "a few"),
    ] {
        text.push_str(&format!(
            "{{\"at\":\"2026-12-30T00:00:0{}Z\",\"agent\":\"orch\",\"kind\":\"context\",\"context_key\":\"{k}\",\"context_value\":\"{v}\",\"pact_version\":\"0.21.0\"}}\n",
            text.lines().count() - base
        ));
    }
    std::fs::write(&path, text).unwrap();
    let (doc, _) = friction(&f, true);
    let p = &doc["policy"];
    let get = |k: &str| {
        p["in_force"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["key"] == k)
            .unwrap()
            .clone()
    };
    let cap = get("policy.concurrency-cap");
    assert_eq!(cap["value"], 4, "{cap}");
    assert_eq!(cap["unit"], "count");
    assert!(
        cap["limitations"].to_string().contains("set 2 times"),
        "{cap}"
    );
    let retry = get("policy.retry-max");
    assert!(retry["value"].is_null());
    assert_eq!(retry["recorded"], "a few");
    let caps: Vec<&Value> = p["history"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|h| h["key"] == "policy.concurrency-cap")
        .collect();
    assert_eq!(caps.len(), 2);
    assert_eq!(caps[0]["line"].as_u64().unwrap() as usize, base + 1);
    assert!(!caps[0]["until"].is_null() && caps[1]["until"].is_null());
}
