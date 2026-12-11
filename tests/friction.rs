//! `recount friction` end to end, against `tests/fixtures3/friction/`: one
//! small fleet run that contains every friction pattern the command claims to
//! find, and the patterns it must not mistake for friction.
//!
//! The run, at a glance (2026-08-19, all UTC):
//!
//! * `api` holds `src/api.rs` 10:00–10:20 while changing an interface; `impl`
//!   is refused it three times from 10:05 and acquires it at 10:21 — a lease
//!   wait, a retry storm, and the dependency the critical path is built from.
//!   `impl`'s transcript waits inside `pact lease acquire --wait` over the same
//!   16 minutes: one wait, seen twice, counted once.
//! * `api` mails `impl` the interface change at 10:19; `impl`'s receipt says it
//!   read it at 10:40 — 21 minutes, measured.
//! * `late` finishes at 10:40; a mail (10:46) and a watch notice (10:45) reach
//!   it afterwards, and its receipt lists neither.
//! * `docs` takes `docs/guide.md` with a 15-minute TTL and never releases it;
//!   `late` is refused by the dead claim; the sweeper's expiry row is at 10:55.
//! * `orch` sends `human` "starting wave 1" and "done with wave 1".
//! * `impl`'s transcript: `cargo build` fails twice with nothing written in
//!   between (a blind retry), then again after an edit with the same error (a
//!   fix loop that did not converge); `cargo test` then passes three times —
//!   verification, which must NOT be flagged; a file read, a compaction, and
//!   the same file read twice more; a permission denial; a line with no
//!   timestamp; a final call with no result and a truncated last line.
//! * An unattributed transcript reads `src/core.rs` two minutes after `impl`
//!   did, and edits `src/shared.rs` between two edits of `impl`'s.

mod common;

use common::Fixture;
use serde_json::Value;

const SESSION: &str = "22222222-3333-4444-5555-666666666666";

fn fleet() -> Fixture {
    let f = Fixture::new();
    f.file3(".pact/events.jsonl", "friction/events.jsonl");
    f.file3(".pact/messages.jsonl", "friction/messages.jsonl");
    f.file3(".pact/read/impl.json", "friction/read-impl.json");
    f.file3(".pact/read/late.json", "friction/read-late.json");
    let repo = f.repo().to_path_buf();
    f.session3(
        &repo,
        &format!("{SESSION}/subagents/agent-aimpl0000000001.jsonl"),
        "friction/impl.jsonl",
    );
    f.session3(
        &repo,
        "99999999-0000-0000-0000-000000000000.jsonl",
        "friction/docs.jsonl",
    );
    f
}

fn friction(f: &Fixture, extra: &[&str]) -> Value {
    let mut args = vec!["--json", "friction", "--repo", "."];
    args.extend_from_slice(extra);
    let run = f.run(&args);
    assert_eq!(run.code, 0, "stderr:\n{}", run.stderr);
    run.json()
}

fn findings<'a>(doc: &'a Value, kind: &str) -> Vec<&'a Value> {
    doc["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["kind"] == kind)
        .collect()
}

fn one<'a>(doc: &'a Value, kind: &str) -> &'a Value {
    let v = findings(doc, kind);
    assert_eq!(v.len(), 1, "expected one {kind}, got {v:#?}");
    v[0]
}

#[test]
fn every_source_is_read_and_attributed() {
    let doc = friction(&fleet(), &[]);
    let s = &doc["sources"];
    assert_eq!(s["events"], 17);
    assert_eq!(s["event_parse_failures"], 1, "one bad ledger line, counted");
    assert_eq!(s["messages_in_window"], 5);
    assert_eq!(s["read_receipts"], true);
    assert_eq!(s["transcripts"], 2);
    assert_eq!(
        s["transcripts_keyed"], 1,
        "impl's transcript is named by the ledger"
    );
    assert_eq!(
        s["transcripts_unattributed"], 1,
        "the repo-root cwd names no one"
    );
}

/// Transcripts without usage lines make tokens unknown, never zero.
#[test]
fn tokens_without_usage_lines_are_unknown_not_zero() {
    let doc = friction(&fleet(), &[]);
    let t = &doc["tokens"];
    assert!(t["output_tokens"]["value"].is_null(), "{t:#}");
    assert_eq!(t["output_tokens"]["coverage"]["observed"], 0);
    assert_eq!(t["output_tokens"]["coverage"]["eligible"], 2);
}

/// Each agent's time is stated once, every part labelled by how it is known.
#[test]
fn agent_time_is_stated_once_with_its_kind() {
    let doc = friction(&fleet(), &[]);
    let a = doc["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["agent"] == "impl")
        .unwrap();
    let t = &a["time"];
    assert_eq!(t["tool"]["kind"], "derived");
    assert_eq!(t["tool"]["value"].as_f64(), a["tool_secs"].as_f64());
    assert_eq!(t["unattributed"]["kind"], "estimated");
    assert_eq!(
        t["unattributed"]["value"].as_f64(),
        a["unattributed_secs"].as_f64()
    );
    assert!(
        t["turn_wall"]["value"].is_null(),
        "no turn_duration lines: unknown, not 0"
    );
    assert_eq!(t["turn_wall"]["coverage"]["observed"], 0);
}

/// Git is read inside the ledger's window: trailers counted, untrailered
/// commits unattributed, never guessed.
#[test]
fn git_commits_in_the_window_are_read_as_optional_evidence() {
    let f = fleet();
    let commit = |file: &str, when: &str, trailer: Option<&str>| {
        std::fs::write(f.repo().join(file), when).unwrap();
        let mut c = std::process::Command::new("git");
        c.arg("-C").arg(f.repo());
        c.env("GIT_COMMITTER_DATE", when)
            .env("GIT_AUTHOR_DATE", when);
        c.env("GIT_AUTHOR_NAME", "t").env("GIT_AUTHOR_EMAIL", "t@t");
        c.env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t");
        let add = std::process::Command::new("git")
            .arg("-C")
            .arg(f.repo())
            .args(["add", file])
            .status()
            .unwrap();
        assert!(add.success());
        c.args(["commit", "-q", "-m", file]);
        if let Some(t) = trailer {
            c.args(["--trailer", &format!("Pact-Agent={t}")]);
        }
        assert!(c.status().unwrap().success());
    };
    commit("one.txt", "2026-08-19T10:30:00Z", Some("impl"));
    commit("two.txt", "2026-08-19T11:00:00Z", None);
    commit("late.txt", "2026-09-30T11:00:00Z", Some("impl")); // outside the window
    let doc = friction(&f, &[]);
    let g = &doc["git"];
    assert!(g["note"].is_null(), "{g:#}");
    assert_eq!(g["commits"]["value"], 2);
    assert_eq!(g["trailer_coverage"]["value"], 0.5);
    assert_eq!(g["retouch_rate"]["kind"], "proxy");
    assert!(doc["attempts"].is_array());
}

/// Ten agents working at once must not read as ten times the elapsed time.
#[test]
fn concurrent_agent_time_is_not_wall_clock_and_runs_split_on_silence() {
    let doc = friction(&fleet(), &[]);
    let runs = doc["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 2, "14:00 is more than --gap after 10:55");
    let run = &runs[0];
    assert_eq!(run["wall_secs"], 55 * 60);
    assert!(
        run["agent_span_secs"].as_i64().unwrap() > run["wall_secs"].as_i64().unwrap(),
        "{run:#}"
    );
    assert!(run["peak_concurrency"].as_u64().unwrap() >= 3);
    // The sweeper's expiry row is not docs' activity: impl finished last.
    assert_eq!(
        run["completion_order"].as_array().unwrap().last().unwrap(),
        "impl"
    );
    assert_eq!(run["critical_path"]["status"], "estimated");
    assert_eq!(
        run["critical_path"]["chain"],
        serde_json::json!(["impl", "api"])
    );
}

/// 1 and 8: an interface change read late, and the dependency wait behind it.
#[test]
fn a_dependency_wait_is_measured_once_and_the_late_read_is_measured() {
    let doc = friction(&fleet(), &[]);
    let wait = one(&doc, "lease-wait");
    assert_eq!(wait["agent"], "impl");
    assert_eq!(wait["confidence"], "CONFIRMED");
    assert_eq!(wait["measured_secs"], 16 * 60);
    // The transcript's blocking call over the same interval corroborates it
    // rather than adding the same 16 minutes a second time.
    assert!(findings(&doc, "waited-in-tool").is_empty());
    assert!(wait["evidence"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["source"] == "transcript"
            && e["detail"].as_str().unwrap().contains("corroborated")));
    let storm = one(&doc, "retry-storm");
    assert_eq!(storm["count"], 3);

    let read = one(&doc, "slow-read");
    assert_eq!(read["agent"], "impl");
    assert_eq!(read["measured_secs"], 21 * 60);
    assert_eq!(read["confidence"], "CONFIRMED");
}

/// 2 and 3: a message to an agent that had finished, and status pings.
/// recount-e16.3: a recommendation points at its findings, states a level
/// with the base rate behind it, and names a policy key only where one applies.
#[test]
fn recommendations_carry_their_evidence_level_and_policy_key() {
    let doc = friction(&fleet(), &[]);
    let all = doc["findings"].as_array().unwrap();
    let recs = doc["recommendations"].as_array().unwrap();
    assert!(!recs.is_empty());
    for r in recs {
        let positions = r["evidence"].as_array().unwrap();
        assert_eq!(positions.len() as u64, r["findings"].as_u64().unwrap());
        for p in positions {
            assert_eq!(all[p.as_u64().unwrap() as usize]["kind"], r["kind"]);
        }
        let with = r["runs_with"].as_u64().unwrap();
        assert!(with <= r["runs"].as_u64().unwrap());
        assert_eq!(r["level"], if with >= 3 { "L1" } else { "L0" });
        assert!(
            r.get("policy").is_some(),
            "{}: policy is stated, even as null",
            r["kind"]
        );
    }
    let wait = recs.iter().find(|r| r["kind"] == "lease-wait").unwrap();
    assert_eq!(wait["policy"]["key"], "policy.concurrency-cap");
    assert_eq!(wait["policy"]["in_force"], Value::Null);
    assert_eq!(wait["policy"]["change"], "set");
    let ping = recs.iter().find(|r| r["policy"].is_null()).unwrap();
    assert!(ping["kind"] != "lease-wait");
}

#[test]
fn mail_after_exit_is_confirmed_by_the_receipt_and_pings_are_only_possible() {
    let doc = friction(&fleet(), &[]);
    let mail = one(&doc, "mail-after-exit");
    assert_eq!(mail["agent"], "late");
    assert_eq!(mail["confidence"], "CONFIRMED", "late's receipt lacks it");
    assert_eq!(mail["cause"], "agent_behavior");
    let notice = one(&doc, "notice-after-exit");
    assert_eq!(notice["cause"], "pact_mechanism");
    let pings = one(&doc, "status-ping");
    assert_eq!(pings["agent"], "orch");
    assert_eq!(pings["count"], 2);
    assert_eq!(pings["confidence"], "POSSIBLE");
}

/// 4, 5 and 12: a blind retry, a fix loop that did not converge, and
/// verification that is not waste.
#[test]
fn retries_and_build_loops_are_found_and_passing_verification_is_not() {
    let doc = friction(&fleet(), &[]);
    let retry = one(&doc, "blind-retry");
    assert_eq!(retry["count"], 2);
    assert_eq!(retry["confidence"], "STRONG_INDICATION");
    assert_eq!(retry["attribution"], "keyed");
    let build = one(&doc, "repeated-build-failure");
    assert_eq!(build["count"], 3);
    assert!(build["summary"].as_str().unwrap().contains("E0425"));
    // `cargo test` ran three times and passed: no finding may cite it.
    for f in doc["findings"].as_array().unwrap() {
        if f["kind"] == "call-without-result" {
            continue; // the unanswered `cargo test --release`, a different call
        }
        for e in f["evidence"].as_array().unwrap() {
            assert!(
                !e["detail"].as_str().unwrap().contains("`cargo test`"),
                "passing verification flagged: {f:#}"
            );
        }
    }
}

/// 6 and 7: two agents investigating one file, and re-reads after compaction.
#[test]
fn duplicate_discovery_and_rereads_after_compaction() {
    let doc = friction(&fleet(), &[]);
    let disc = one(&doc, "concurrent-discovery");
    assert_eq!(disc["confidence"], "POSSIBLE");
    assert!(disc["summary"].as_str().unwrap().contains("src/core.rs"));
    let after = one(&doc, "reread-after-compaction");
    assert_eq!(after["confidence"], "STRONG_INDICATION");
    assert!(after["summary"].as_str().unwrap().contains("160000"));
    let reread = one(&doc, "repeated-read");
    assert_eq!(reread["count"], 3);
    let edits = one(&doc, "interleaved-edits");
    assert!(edits["summary"].as_str().unwrap().contains("src/shared.rs"));
}

/// 10 and 11: a line with no timestamp, a call with no result, a truncated
/// tail — counted or marked UNKNOWN, never fatal, never a guessed duration.
#[test]
fn incomplete_transcripts_are_unknown_not_zero() {
    let doc = friction(&fleet(), &[]);
    let open = one(&doc, "call-without-result");
    assert_eq!(open["confidence"], "UNKNOWN");
    assert_eq!(open["measured_secs"], Value::Null);
    let denied = one(&doc, "permission-denied");
    assert_eq!(denied["cause"], "environment");
    let expired = one(&doc, "expired-hold");
    assert_eq!(expired["agent"], "docs");
    assert_eq!(
        expired["measured_secs"],
        Value::Null,
        "the end is the TTL, not a row"
    );
    assert_eq!(expired["estimated_secs"], 15 * 60);
    // An agent with no transcript has an unknown tool time, not zero.
    let late = doc["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["agent"] == "late")
        .unwrap();
    assert_eq!(late["tool_secs"], Value::Null);
    assert_eq!(late["unattributed_secs"], Value::Null);
    // Every summary keeps unknown durations out of the sums.
    for c in doc["summary"].as_array().unwrap() {
        assert!(c["duration_unknown"].is_u64());
    }
}

#[test]
fn filters_narrow_the_report_and_output_is_deterministic() {
    let f = fleet();
    let first = f.run(&["--json", "friction", "--repo", "."]);
    let second = f.run(&["--json", "friction", "--repo", "."]);
    assert_eq!(first.stdout, second.stdout, "same input, same report");
    assert_eq!(first.stderr, second.stderr);

    let only = friction(&f, &["--agent", "impl"]);
    assert!(only["findings"]
        .as_array()
        .unwrap()
        .iter()
        .all(|f| f["agent"] == "impl"));
    assert_eq!(only["agents"].as_array().unwrap().len(), 1);

    let waiting = friction(&f, &["--category", "waiting"]);
    assert!(waiting["findings"]
        .as_array()
        .unwrap()
        .iter()
        .all(|f| f["category"] == "waiting"));

    // The digest: the sections a reader looks for, and evidence lines.
    let plain = f.run(&["friction", "--repo", ".", "--timeline"]);
    for section in [
        "FLEET EXECUTION",
        "FRICTION SUMMARY",
        "TOP FINDINGS",
        "PER AGENT",
        "RECOMMENDATIONS",
        "TIMELINE",
        "NOT MEASURABLE",
    ] {
        assert!(
            plain.stdout.contains(section),
            "{section} missing:\n{}",
            plain.stdout
        );
    }
    assert!(plain.stdout.contains("ledger line"), "{}", plain.stdout);
}

#[test]
fn transcripts_alone_still_report_and_an_empty_repo_is_calm() {
    let f = Fixture::new();
    let repo = f.repo().to_path_buf();
    f.session3(
        &repo,
        &format!("{SESSION}/subagents/agent-aimpl0000000001.jsonl"),
        "friction/impl.jsonl",
    );
    let doc = friction(&f, &[]);
    assert_eq!(doc["runs"].as_array().unwrap().len(), 0);
    assert!(!findings(&doc, "blind-retry").is_empty());
    let plain = f.run(&["friction", "--repo", "."]);
    assert!(plain
        .stdout
        .contains("findings below come from transcripts alone"));

    let empty = Fixture::new();
    let run = empty.run(&["friction", "--repo", "."]);
    assert_eq!(run.code, 0);
    assert!(run.stdout.contains("nothing to analyse"), "{}", run.stdout);
}

/// `tests/fixtures3/plan/`: a four-wave plan run by one orchestrator that
/// holds leases for its sub-agents, with batched merges, handoff messages,
/// one review-created bead the plan never listed (and merged twice), and one
/// lease refused to the agent that held it, named only in the refusal's note
/// as pact writes it. Every expected figure below was worked out by hand
/// from those three files.
fn planned() -> Fixture {
    let f = Fixture::new();
    f.file3(".pact/events.jsonl", "plan/events.jsonl");
    f.file3(".pact/messages.jsonl", "plan/messages.jsonl");
    f.file3(".pact/plan.json", "plan/plan.json");
    f
}

fn bead<'a>(doc: &'a Value, id: &str) -> &'a Value {
    doc["plan"]["beads"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["bead"] == id)
        .unwrap_or_else(|| panic!("no bead {id}"))
}

#[test]
fn waves_beads_and_the_critical_path_come_from_the_plan_and_the_ledger() {
    let doc = friction(&planned(), &["--since", "100000h"]);
    assert_eq!(doc["sources"]["plan"], "present");
    let plan = &doc["plan"];
    assert_eq!(plan["source"], "plan.json");
    assert_eq!(plan["merges"], 6);
    assert_eq!(plan["unplanned"], serde_json::json!(["p-x"]));

    let waves: Vec<(u64, u64, Option<u64>)> = plan["waves"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| {
            (
                w["wave"].as_u64().unwrap(),
                w["span_secs"].as_u64().unwrap(),
                w["gap_after_secs"].as_u64(),
            )
        })
        .collect();
    assert_eq!(
        waves,
        [
            (1, 1500, Some(300)),
            (2, 6600, Some(480)),
            (3, 1320, Some(900)),
            (4, 2400, None)
        ]
    );
    assert_eq!(plan["waves"][2]["gates"], serde_json::json!(["p-g"]));

    // Closed by its own handoff, merged in a batch 70 minutes later.
    let b = bead(&doc, "p-b");
    assert_eq!(b["closed_from"], "handoff");
    assert_eq!(b["merge_lag_secs"], 4200);
    assert_eq!(b["ready_to_first_activity_secs"], 300);
    // A ledger from before `merged` rows: merges are known from mutex notes,
    // and verification is unknown — null, with 0 of 6 merges covered.
    assert_eq!(b["merged_from"], "mutex-note");
    // Known only from a mutex note: landed, verification unknown.
    assert_eq!(b["outcome"], "merged-unverified");
    assert_eq!(doc["plan"]["outcomes"]["verified-merged"], 0);
    assert!(b["verdict"].is_null());
    let v = &doc["runs"][0]["verification"];
    assert!(v["verdicts"].is_null());
    assert!(v["merged_rows"]["value"].is_null());
    assert_eq!(v["merged_rows"]["coverage"]["observed"], 0);
    assert!(v["merged_rows"]["coverage"]["eligible"].as_u64().unwrap() > 0);
    assert!(findings(&doc, "unverified-landing").is_empty());
    assert!(doc.to_string().find("dispatch_secs").is_none());
    // No handoff from p-d: its close falls back to the last release.
    assert_eq!(bead(&doc, "p-d")["closed_from"], "last-release");
    // A handoff into bead:p-x from p-g is a dependency the plan never had.
    assert_eq!(bead(&doc, "p-x")["deps"], serde_json::json!(["p-g"]));

    let path: Vec<&str> = plan["critical_path"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["bead"].as_str().unwrap())
        .collect();
    assert_eq!(path, ["p-d", "p-g", "p-c", "p-a"]);
}

#[test]
fn orchestration_findings_are_measured_or_estimated_and_never_double_counted() {
    let doc = friction(&planned(), &["--since", "100000h"]);

    // No tracker export here: every close is a handoff or a last release, so
    // every lag is an estimate, with the closure source in its sources.
    let lags: Vec<(String, u64)> = findings(&doc, "merge-lag")
        .iter()
        .map(|f| {
            assert!(f["measured_secs"].is_null());
            assert_eq!(f["evidence_kind"], "estimated");
            (
                f["attribution"].as_str().unwrap().to_string(),
                f["estimated_secs"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        lags,
        [
            ("bead p-b".to_string(), 4200),
            ("bead p-c".to_string(), 1800)
        ]
    );

    assert!(!doc.to_string().contains("dispatch-delay"));
    let delays: Vec<(String, u64)> = findings(&doc, "ready-to-first-activity")
        .iter()
        .map(|f| {
            assert_eq!(f["confidence"], "STRONG_INDICATION");
            (
                f["attribution"].as_str().unwrap().to_string(),
                f["measured_secs"]
                    .as_u64()
                    .or(f["estimated_secs"].as_u64())
                    .unwrap(),
            )
        })
        .collect();
    assert_eq!(
        delays,
        [
            ("bead p-c".to_string(), 3900),
            ("bead p-d".to_string(), 900)
        ]
    );

    let unplanned = one(&doc, "unplanned-work");
    assert_eq!(unplanned["category"], "orchestration");
    assert_eq!(unplanned["measured_secs"], 2100);

    let remerge = one(&doc, "remerge");
    assert_eq!(remerge["category"], "rework");
    assert_eq!(remerge["count"], 1);
    assert_eq!(bead(&doc, "p-x")["merge_count"], 2);
    // Its first merge is when it became available, not its second.
    assert_eq!(bead(&doc, "p-x")["merged"], "2026-12-08T11:35:00Z");

    let shared = one(&doc, "shared-identity");
    assert_eq!(shared["agent"], "orch");

    // A refusal of a lease the agent itself held is one finding, not also a
    // wait on somebody that never ended.
    assert_eq!(one(&doc, "self-refusal")["agent"], "orch");
    assert!(findings(&doc, "abandoned-wait").is_empty());
    assert!(findings(&doc, "started-before-dependency").is_empty());

    let unknowable: Vec<&str> = doc["unknowable"]
        .as_array()
        .unwrap()
        .iter()
        .map(|u| u.as_str().unwrap())
        .collect();
    assert!(unknowable
        .iter()
        .any(|u| u.contains("outside .pact/plan.json")));
}

#[test]
fn without_a_plan_the_ledger_still_yields_beads_and_says_where_they_came_from() {
    let f = planned();
    std::fs::remove_file(f.repo().join(".pact/plan.json")).unwrap();
    let doc = friction(&f, &["--since", "100000h"]);
    assert_eq!(doc["sources"]["plan"], "absent");
    assert_eq!(doc["plan"]["source"], "ledger");
    assert!(doc["plan"]["unplanned"].as_array().unwrap().is_empty());
    assert!(findings(&doc, "unplanned-work").is_empty());
    // Handoff threads alone still give p-d a dependency to be late for.
    assert_eq!(bead(&doc, "p-d")["deps"], serde_json::json!(["p-g"]));

    std::fs::write(f.repo().join(".pact/plan.json"), "{not json").unwrap();
    let doc = friction(&f, &["--since", "100000h"]);
    assert!(doc["sources"]["plan"]
        .as_str()
        .unwrap()
        .starts_with("unreadable"));
}
