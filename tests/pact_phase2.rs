//! Phase 2: recount prefers the rows pact now records over its own inference.
//! The ledger in `tests/fixtures5/pact-phase2/` was written by pact itself;
//! expectations come from the hand-written `tests/fixtures5/truth.json`.

mod common;

use common::Fixture;
use serde_json::Value;

fn truth() -> Value {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures5/truth.json");
    serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
}

fn fleet() -> Fixture {
    let f = Fixture::new();
    for name in ["events.jsonl", "messages.jsonl"] {
        f.file5(&format!(".pact/{name}"), &format!("pact-phase2/{name}"));
    }
    f
}

fn report(f: &Fixture) -> Value {
    let run = f.run(&["--json", "friction", "--repo", ".", "--since", "100000h"]);
    assert_eq!(run.code, 0, "stderr:\n{}", run.stderr);
    serde_json::from_str(&run.stdout).unwrap()
}

fn findings<'a>(r: &'a Value, kind: &str) -> Vec<&'a Value> {
    r["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["kind"] == kind)
        .collect()
}

#[test]
fn a_recorded_wait_is_measured_by_its_waited_row_and_is_not_a_storm() {
    let t = truth();
    let r = report(&fleet());
    let waits = findings(&r, "lease-wait");
    assert_eq!(waits.len(), 1, "{waits:?}");
    let w = waits[0];
    assert_eq!(w["agent"], t["lease_wait"]["agent"]);
    assert_eq!(w["measured_secs"], t["lease_wait"]["measured_secs"]);
    assert!(
        w["evidence"].to_string().contains("one --wait"),
        "the waited row is cited: {w}"
    );
    let storms: Vec<_> = findings(&r, "retry-storm")
        .into_iter()
        .filter(|f| f["agent"] == "w1")
        .collect();
    assert_eq!(
        !storms.is_empty(),
        t["retry_storm_for_w1"].as_bool().unwrap(),
        "{storms:?}"
    );
}

#[test]
fn an_expiry_ends_at_the_recorded_expired_at_not_the_sweep() {
    let t = truth();
    let r = report(&fleet());
    let holds = findings(&r, "expired-hold");
    assert_eq!(holds.len(), 1, "{holds:?}");
    let end = holds[0]["end"].as_str().unwrap();
    let want: chrono::DateTime<chrono::Utc> =
        t["expired_hold"]["end"].as_str().unwrap().parse().unwrap();
    let got: chrono::DateTime<chrono::Utc> = end.parse().unwrap();
    assert_eq!(got, want);
}

#[test]
fn mail_after_a_left_row_is_confirmed() {
    let t = truth();
    let r = report(&fleet());
    let mail = findings(&r, "mail-after-exit");
    assert_eq!(mail.len(), 1, "{mail:?}");
    assert_eq!(mail[0]["agent"], t["mail_after_exit"]["agent"]);
    assert_eq!(mail[0]["count"], t["mail_after_exit"]["count"]);
    assert_eq!(mail[0]["confidence"], t["mail_after_exit"]["confidence"]);
}

#[test]
fn attempts_carry_the_declared_number() {
    let t = truth();
    let r = report(&fleet());
    let mut got: Vec<(String, String, Value)> = r["attempts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| {
            (
                a["agent"].as_str().unwrap().to_string(),
                a["bead"].as_str().unwrap().to_string(),
                a["declared"].clone(),
            )
        })
        .collect();
    got.sort_by(|a, b| a.0.cmp(&b.0));
    let want: Vec<(String, String, Value)> = t["attempts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| {
            (
                a["agent"].as_str().unwrap().to_string(),
                a["bead"].as_str().unwrap().to_string(),
                a["declared"].clone(),
            )
        })
        .collect();
    assert_eq!(got, want);
}

#[test]
fn explain_finds_a_row_by_its_id_prefix() {
    let t = truth();
    let f = fleet();
    let prefix = t["event_id"]["prefix"].as_str().unwrap();
    let run = f.run(&["explain", "--repo", ".", "--event-id", prefix]);
    // `at` may find no session (exit non-zero); the header is what is asserted.
    let line = t["event_id"]["line"].as_u64().unwrap();
    assert!(
        run.stdout.contains(&format!("line {line} · id {prefix}")),
        "stdout:\n{}\nstderr:\n{}",
        run.stdout,
        run.stderr
    );
    assert!(
        run.stdout.contains("waited   7.017s · acquired"),
        "{}",
        run.stdout
    );
    let short = f.run(&["explain", "--repo", ".", "--event-id", "8a0a"]);
    assert_ne!(short.code, 0);
    assert!(
        short.stderr.contains("at least 6 characters"),
        "{}",
        short.stderr
    );
}
