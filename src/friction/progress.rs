//! Attempts, their progress, and git as optional evidence (study D18, metric
//! X9).
//!
//! An attempt is one agent on one bead: from its first ledger row naming the
//! bead to its last row before it names another, or falls silent for the run
//! gap. Commits join an attempt by their `Pact-Agent` trailer and time, or,
//! without a trailer, by a bead id in their message; anything else stays
//! unattributed.
//!
//! The words matter (metrics-catalog.md, "Overlap is not rework"): file overlap
//! and concurrent overlap are facts; a re-touch is a *candidate* — a file a
//! later attempt changed after an earlier one had — and never rework. A file
//! edited by three beads in a planned sequence re-touches twice and is fine.
//!
//! A stall is retrospective: a stretch of at least [`STALL_MIN_SECS`] inside an
//! attempt where the agent kept calling tools ([`STALL_MIN_CALLS`] or more) but
//! wrote no file, ran no test and made no commit. A long edit keeps writing,
//! and a single long build is one call: neither is a stall.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use serde::Serialize;

use super::figure::{Figure, Kind};
use super::transcript::Session;
use super::{Category, Cause, Confidence, Evidence, Finding};
use crate::git::{Commit, History};
use crate::pact_events::Event;

pub const STALL_MIN_SECS: i64 = 20 * 60;
pub const STALL_MIN_CALLS: usize = 10;
const CAP: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Attempt {
    pub agent: String,
    pub bead: String,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    /// The attempt number the spawner declared (`PACT_ATTEMPT`, pact Phase 2).
    /// When present it decides where attempts split; `null` means the split
    /// was inferred from a new bead or a silence.
    pub declared: Option<u32>,
}

impl Attempt {
    fn name(&self) -> String {
        format!("{}/{}", self.agent, self.bead)
    }
}

/// Attempts from the ledger rows each agent wrote.
pub fn attempts(events: &[&Event], gap_secs: i64) -> Vec<Attempt> {
    let mut rows: Vec<&&Event> = events.iter().collect();
    rows.sort_by_key(|e| (e.at, e.line));
    let mut open: BTreeMap<&str, Attempt> = BTreeMap::new();
    let mut done = Vec::new();
    for e in rows {
        let agent = e.agent.as_str();
        if let Some(a) = open.get(agent) {
            let silent = (e.at - a.end).num_seconds() >= gap_secs;
            let other = e.bead.as_deref().is_some_and(|b| b != a.bead);
            // A declared number outranks the silence heuristic: a resumed
            // session is the same attempt however long it was quiet.
            let split = match (a.declared, e.attempt) {
                (Some(was), Some(now)) => other || was != now,
                _ => other || silent,
            };
            if split {
                done.push(open.remove(agent).unwrap());
            }
        }
        match (open.get_mut(agent), e.bead.as_deref()) {
            (Some(a), _) => {
                a.end = e.at;
                a.declared = a.declared.or(e.attempt);
            }
            (None, Some(b)) => {
                open.insert(
                    agent,
                    Attempt {
                        agent: agent.to_string(),
                        bead: b.to_string(),
                        start: e.at,
                        end: e.at,
                        declared: e.attempt,
                    },
                );
            }
            (None, None) => {}
        }
    }
    done.extend(open.into_values());
    done.sort_by_key(|a| (a.start, a.agent.clone()));
    done
}

/// The attempt a commit belongs to, if the evidence names one.
fn attempt_of(c: &Commit, attempts: &[Attempt], gap_secs: i64) -> Option<usize> {
    let names_bead = |a: &Attempt| c.message.contains(a.bead.as_str());
    let in_time = |a: &Attempt| a.start <= c.at && (c.at - a.end).num_seconds() < gap_secs;
    let pick = |ok: &dyn Fn(&Attempt) -> bool| {
        attempts
            .iter()
            .enumerate()
            .filter(|(_, a)| ok(a) && a.start <= c.at)
            .max_by_key(|(_, a)| a.start)
            .map(|(i, _)| i)
    };
    match &c.agent {
        Some(agent) => {
            let mine = |a: &Attempt| &a.agent == agent;
            pick(&|a| mine(a) && names_bead(a)).or_else(|| pick(&|a| mine(a) && in_time(a)))
        }
        None => {
            let named: BTreeSet<&str> = attempts
                .iter()
                .filter(|a| names_bead(a))
                .map(|a| a.bead.as_str())
                .collect();
            (named.len() == 1).then(|| pick(&names_bead)).flatten()
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Overlap {
    pub path: String,
    pub attempts: Vec<String>,
    /// Two of these attempts' windows overlapped in time.
    pub concurrent: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Retouch {
    pub path: String,
    pub earlier: String,
    pub later: String,
    /// The later attempt's first commit on the path after the earlier one's last.
    pub at: DateTime<Utc>,
    pub sha: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct GitReport {
    /// `null` figures below mean git said nothing; this says why.
    pub note: Option<String>,
    pub shallow: bool,
    pub commits: Figure,
    /// Commits carrying a `Pact-Agent` trailer, over all commits.
    pub trailer_coverage: Figure,
    /// Commits joined to an attempt, over all commits.
    pub attempt_coverage: Figure,
    /// Files changed by two or more attempts.
    pub file_overlap: Figure,
    /// Of those, files whose attempts overlapped in time.
    pub concurrent_overlap: Figure,
    /// X9: files a later attempt changed after an earlier one, over files
    /// changed by attempts. A proxy: planned sequences re-touch too.
    pub retouch_rate: Figure,
    pub overlaps: Vec<Overlap>,
    pub retouch_candidates: Vec<Retouch>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AttemptRow {
    #[serde(flatten)]
    pub attempt: Attempt,
    /// `null` without git.
    pub commits: Option<usize>,
    /// Write-tool calls in the window; `null` without the agent's transcript.
    pub files_written: Option<usize>,
    /// Test or check commands run; `null` without the agent's transcript.
    pub test_runs: Option<usize>,
    /// The longest stretch with no write, test or commit; `null` without a
    /// transcript.
    pub longest_quiet_secs: Option<i64>,
    /// Tool calls made during that stretch.
    pub quiet_calls: Option<usize>,
}

pub struct Progress {
    pub git: GitReport,
    pub attempts: Vec<AttemptRow>,
    pub findings: Vec<Finding>,
}

/// A Bash command that runs tests or the project's checks.
fn is_test_run(name: &str, key: &str) -> bool {
    if name != "Bash" {
        return false;
    }
    let w: Vec<&str> = key.split_whitespace().collect();
    w.windows(2).any(|p| {
        matches!(
            (p[0], p[1]),
            ("cargo", "test" | "nextest")
                | ("go", "test")
                | ("npm" | "pnpm" | "yarn", "test")
                | ("mise", "run")
                | ("make", "test" | "check")
        )
    }) || w.iter().any(|t| matches!(*t, "pytest" | "jest" | "vitest"))
}

fn git_report(history: &Result<History, String>, attempts: &[Attempt], gap_secs: i64) -> GitReport {
    let h = match history {
        Ok(h) => h,
        Err(why) => {
            let none = |unit_ratio: bool| {
                let f = if unit_ratio {
                    Figure::ratio(None, Kind::Observed, &["git"])
                } else {
                    Figure::count(None, Kind::Observed, &["git"])
                };
                f.limited(format!("no git evidence: {why}"))
            };
            return GitReport {
                note: Some(why.clone()),
                shallow: false,
                commits: none(false),
                trailer_coverage: none(true),
                attempt_coverage: none(true),
                file_overlap: none(false),
                concurrent_overlap: none(false),
                retouch_rate: none(true),
                overlaps: Vec::new(),
                retouch_candidates: Vec::new(),
            };
        }
    };
    let n = h.commits.len();
    let ratio = |k: usize| (n > 0).then(|| k as f64 / n as f64);
    let shallow = |f: Figure| {
        f.limited_if(
            h.shallow,
            "a shallow clone: history before its boundary is missing",
        )
        .limited("uncommitted work is invisible; a squash merge loses per-agent trailers")
    };
    // path → attempt → that attempt's commits on it, in time order.
    let mut touched: BTreeMap<&str, BTreeMap<usize, Vec<&Commit>>> = BTreeMap::new();
    let mut joined = 0;
    let mut sorted: Vec<&Commit> = h.commits.iter().collect();
    sorted.sort_by_key(|c| c.at);
    for c in sorted {
        if let Some(i) = attempt_of(c, attempts, gap_secs) {
            joined += 1;
            for p in &c.files {
                touched.entry(p).or_default().entry(i).or_default().push(c);
            }
        }
    }
    let overlaps_in_time = |a: &Attempt, b: &Attempt| a.start <= b.end && b.start <= a.end;
    let mut overlaps = Vec::new();
    let mut retouch = Vec::new();
    for (path, by) in &touched {
        if by.len() < 2 {
            continue;
        }
        let ids: Vec<usize> = by.keys().copied().collect();
        let concurrent = ids.iter().enumerate().any(|(k, &i)| {
            ids[k + 1..]
                .iter()
                .any(|&j| overlaps_in_time(&attempts[i], &attempts[j]))
        });
        overlaps.push(Overlap {
            path: path.to_string(),
            attempts: ids.iter().map(|&i| attempts[i].name()).collect(),
            concurrent,
        });
        // The first time a different attempt commits on the path after another's last.
        let mut order: Vec<(usize, &Commit)> = by
            .iter()
            .flat_map(|(&i, cs)| cs.iter().map(move |c| (i, *c)))
            .collect();
        order.sort_by_key(|(_, c)| c.at);
        if let Some(w) = order.windows(2).find(|w| w[0].0 != w[1].0) {
            retouch.push(Retouch {
                path: path.to_string(),
                earlier: attempts[w[0].0].name(),
                later: attempts[w[1].0].name(),
                at: w[1].1.at,
                sha: w[1].1.sha.clone(),
            });
        }
    }
    let changed = touched.len();
    let concurrent = overlaps.iter().filter(|o| o.concurrent).count();
    let (n_over, n_re) = (overlaps.len(), retouch.len());
    overlaps.truncate(CAP);
    retouch.truncate(CAP);
    GitReport {
        note: None,
        shallow: h.shallow,
        commits: shallow(Figure::count(Some(n), Kind::Observed, &["git"])),
        trailer_coverage: shallow(Figure::ratio(
            ratio(h.commits.iter().filter(|c| c.agent.is_some()).count()),
            Kind::Observed,
            &["git"],
        )),
        attempt_coverage: shallow(
            Figure::ratio(ratio(joined), Kind::Estimated, &["git", "ledger"]).limited(
                "joined by trailer and time, or by a bead id in the message; never by hash",
            ),
        ),
        file_overlap: shallow(Figure::count(Some(n_over), Kind::Derived, &["git", "ledger"]))
            .limited("overlap is a fact, not a conflict and not rework"),
        concurrent_overlap: shallow(Figure::count(
            Some(concurrent),
            Kind::Derived,
            &["git", "ledger"],
        )),
        retouch_rate: shallow(
            Figure::ratio(
                (changed > 0).then(|| n_re as f64 / changed as f64),
                Kind::Proxy,
                &["git", "ledger"],
            )
            .covering(changed, changed, "files changed by attributed commits")
            .limited("candidates only: refactors and planned sequences re-touch too; never read as rework"),
        ),
        overlaps,
        retouch_candidates: retouch,
    }
}

pub fn progress(
    events: &[&Event],
    sessions: &[Session],
    history: &Result<History, String>,
    gap_secs: i64,
) -> Progress {
    let attempts = attempts(events, gap_secs);
    let git = git_report(history, &attempts, gap_secs);
    let commits: Vec<Option<usize>> = match history {
        Ok(h) => {
            let mut c = vec![Some(0); attempts.len()];
            for commit in &h.commits {
                if let Some(i) = attempt_of(commit, &attempts, gap_secs) {
                    c[i] = c[i].map(|n| n + 1);
                }
            }
            c
        }
        Err(_) => vec![None; attempts.len()],
    };
    let mut rows = Vec::new();
    let mut findings = Vec::new();
    for (i, a) in attempts.iter().enumerate() {
        let own: Vec<&Session> = sessions.iter().filter(|s| s.agent == a.agent).collect();
        let calls: Vec<_> = own
            .iter()
            .flat_map(|s| s.activity.calls.iter().map(move |c| (s, c)))
            .filter(|(_, c)| a.start <= c.ts && c.ts <= a.end)
            .collect();
        let mut row = AttemptRow {
            attempt: a.clone(),
            commits: commits[i],
            files_written: None,
            test_runs: None,
            longest_quiet_secs: None,
            quiet_calls: None,
        };
        // A transcript says "nothing written" only for a window it covers: one
        // that ended before the attempt began, or started after it, says
        // nothing about it, and its counts stay unknown.
        let covered = own.iter().any(|s| {
            let st = &s.activity.stamps;
            st.iter().any(|t| *t <= a.end) && st.iter().any(|t| *t >= a.start)
        });
        if covered {
            let writes = calls.iter().filter(|(_, c)| c.writes()).count();
            let tests = calls
                .iter()
                .filter(|(_, c)| is_test_run(&c.name, &c.key))
                .count();
            let mut marks: Vec<DateTime<Utc>> = calls
                .iter()
                .filter(|(_, c)| c.writes() || is_test_run(&c.name, &c.key))
                .map(|(_, c)| c.ts)
                .collect();
            if let Ok(h) = history {
                marks.extend(
                    h.commits
                        .iter()
                        .filter(|c| attempt_of(c, &attempts, gap_secs) == Some(i))
                        .map(|c| c.at),
                );
            }
            marks.push(a.start);
            marks.push(a.end);
            marks.sort();
            let (secs, from, to) = marks
                .windows(2)
                .map(|w| ((w[1] - w[0]).num_seconds(), w[0], w[1]))
                .max_by_key(|g| g.0)
                .unwrap_or((0, a.start, a.start));
            let inside: Vec<_> = calls
                .iter()
                .filter(|(_, c)| from < c.ts && c.ts < to)
                .collect();
            row.files_written = Some(writes);
            row.test_runs = Some(tests);
            row.longest_quiet_secs = Some(secs);
            row.quiet_calls = Some(inside.len());
            if secs >= STALL_MIN_SECS && inside.len() >= STALL_MIN_CALLS {
                let mut sources = vec!["transcript", "ledger"];
                if history.is_ok() {
                    sources.push("git");
                }
                findings.push(Finding {
                    category: Category::Orchestration,
                    kind: "stall",
                    agent: Some(a.agent.clone()),
                    counterpart: None,
                    paths: Vec::new(),
                    attribution: "transcript".into(),
                    start: from,
                    end: Some(to),
                    measured_secs: None,
                    estimated_secs: Some(secs),
                    count: inside.len(),
                    confidence: Confidence::Possible,
                    summary: format!(
                        "{} on {}: {} with {} tool calls and no file written, test run or commit",
                        a.agent,
                        a.bead,
                        super::human(secs),
                        inside.len()
                    ),
                    why: "the agent stayed busy without producing anything this report can see; exploration and reading are legitimate, which is why this is only possible".into(),
                    improvement: "an orchestrator checking for this signal during the run could have asked or reassigned sooner".into(),
                    cause: Cause::Unattributed,
                    evidence: inside
                        .iter()
                        .take(5)
                        .map(|(s, c)| Evidence {
                            source: "transcript",
                            file: Some(s.file.clone()),
                            line: Some(c.line),
                            detail: format!("{} {}", c.name, c.key),
                        })
                        .collect(),
                    evidence_kind: Some(Kind::Estimated),
                    sources,
                    figures: BTreeMap::new(),
                });
            }
        }
        rows.push(row);
    }
    Progress {
        git,
        attempts: rows,
        findings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::activity::{Activity, ToolCall};

    fn t(min: i64) -> DateTime<Utc> {
        "2026-12-10T10:00:00Z".parse::<DateTime<Utc>>().unwrap() + chrono::Duration::minutes(min)
    }

    fn row(line: usize, agent: &str, min: i64, bead: Option<&str>) -> Event {
        Event {
            line,
            agent: agent.into(),
            at: t(min),
            kind: Some("acquired".into()),
            path: Some("src/x.rs".into()),
            bead: bead.map(str::to_string),
            ..Default::default()
        }
    }

    fn call(min: i64, name: &str, key: &str) -> ToolCall {
        ToolCall {
            id: format!("{min}{name}"),
            name: name.into(),
            key: key.into(),
            path: None,
            ts: t(min),
            line: min as usize,
            result: None,
        }
    }

    fn session(agent: &str, calls: Vec<ToolCall>) -> Session {
        Session {
            agent: agent.into(),
            attribution: "test".into(),
            file: format!("{agent}.jsonl"),
            activity: Activity {
                // A real transcript stamps every line; these stand in for them.
                stamps: calls.iter().map(|c| c.ts).collect(),
                calls,
                ..Default::default()
            },
        }
    }

    fn commit(min: i64, agent: Option<&str>, msg: &str, files: &[&str]) -> Commit {
        Commit {
            sha: format!("c{min}"),
            at: t(min),
            agent: agent.map(str::to_string),
            message: msg.into(),
            files: files.iter().map(|f| f.to_string()).collect(),
        }
    }

    #[test]
    fn attempts_split_on_a_new_bead_and_on_silence() {
        let ev = [
            row(1, "a", 0, Some("p-1")),
            row(2, "a", 10, None),
            row(3, "a", 20, Some("p-2")),
            row(4, "a", 300, Some("p-2")),
        ];
        let refs: Vec<&Event> = ev.iter().collect();
        let a = attempts(&refs, 3600);
        let got: Vec<(&str, i64, i64)> = a
            .iter()
            .map(|a| {
                (
                    a.bead.as_str(),
                    (a.start - t(0)).num_minutes(),
                    (a.end - t(0)).num_minutes(),
                )
            })
            .collect();
        assert_eq!(got, [("p-1", 0, 10), ("p-2", 20, 20), ("p-2", 300, 300)]);
    }

    #[test]
    fn a_transcript_that_ends_before_an_attempt_leaves_its_signals_unknown() {
        let ev = [
            row(1, "late", 100, Some("p-1")),
            row(2, "late", 160, Some("p-1")),
        ];
        let refs: Vec<&Event> = ev.iter().collect();
        let s = [session("late", vec![call(10, "Edit", "src/a.rs")])];
        let p = progress(&refs, &s, &Err("no git".into()), 7200);
        let r = &p.attempts[0];
        assert_eq!(r.files_written, None, "not zero: no line covers it");
        assert_eq!(r.test_runs, None);
        assert_eq!(r.longest_quiet_secs, None);
    }

    #[test]
    fn a_busy_quiet_stretch_is_a_stall_and_a_long_edit_is_not() {
        let ev = [
            row(1, "busy", 0, Some("p-1")),
            row(2, "busy", 60, Some("p-1")),
            row(3, "edit", 0, Some("p-2")),
            row(4, "edit", 60, Some("p-2")),
        ];
        let refs: Vec<&Event> = ev.iter().collect();
        // busy: reads for 40 minutes, then writes. edit: writes every 3 minutes.
        let busy: Vec<ToolCall> = (1..=40)
            .map(|m| call(m, "Read", "src/a.rs"))
            .chain([call(41, "Edit", "src/a.rs"), call(59, "Edit", "src/a.rs")])
            .collect();
        let edit: Vec<ToolCall> = (1..=59)
            .map(|m| call(m, if m % 3 == 0 { "Edit" } else { "Read" }, "src/b.rs"))
            .collect();
        let s = [session("busy", busy), session("edit", edit)];
        let p = progress(&refs, &s, &Err("no git".into()), 7200);
        assert_eq!(p.findings.len(), 1, "{:#?}", p.findings);
        let f = &p.findings[0];
        assert_eq!((f.kind, f.agent.as_deref()), ("stall", Some("busy")));
        assert_eq!(f.estimated_secs, Some(41 * 60));
        let edit_row = p
            .attempts
            .iter()
            .find(|r| r.attempt.agent == "edit")
            .unwrap();
        assert!(edit_row.longest_quiet_secs.unwrap() < STALL_MIN_SECS);
        assert_eq!(edit_row.commits, None, "no git: unknown, not 0");
        assert!(p.git.retouch_rate.value.is_none());
        assert_eq!(p.git.note.as_deref(), Some("no git"));
    }

    #[test]
    fn a_long_single_build_is_not_a_stall() {
        let ev = [row(1, "b", 0, Some("p-1")), row(2, "b", 60, Some("p-1"))];
        let refs: Vec<&Event> = ev.iter().collect();
        let s = [session(
            "b",
            vec![
                call(1, "Bash", "cargo build --release"),
                call(55, "Edit", "x"),
            ],
        )];
        let p = progress(&refs, &s, &Err("no git".into()), 7200);
        assert!(p.findings.is_empty());
    }

    #[test]
    fn overlap_is_a_fact_and_retouch_a_candidate() {
        let ev = [
            row(1, "a", 0, Some("p-1")),
            row(2, "a", 30, Some("p-1")),
            row(3, "b", 20, Some("p-2")),
            row(4, "b", 90, Some("p-2")),
            row(5, "c", 100, Some("p-3")),
            row(6, "c", 120, Some("p-3")),
        ];
        let refs: Vec<&Event> = ev.iter().collect();
        let h = History {
            commits: vec![
                commit(10, Some("a"), "p-1: first", &["src/x.rs", "src/a.rs"]),
                commit(50, Some("b"), "p-2: second", &["src/x.rs"]),
                commit(110, None, "p-3: no trailer", &["src/a.rs"]),
                commit(115, None, "mystery", &["src/z.rs"]),
            ],
            shallow: false,
        };
        let p = progress(&refs, &[], &Ok(h), 7200);
        let g = &p.git;
        assert_eq!(g.commits.value, Some(4.into()));
        assert_eq!(
            g.trailer_coverage.value.as_ref().unwrap().as_f64(),
            Some(0.5)
        );
        assert_eq!(
            g.attempt_coverage.value.as_ref().unwrap().as_f64(),
            Some(0.75)
        );
        assert_eq!(g.file_overlap.value, Some(2.into()));
        // a (0–30) and b (20–90) overlap in time on src/x.rs; a and c on src/a.rs do not.
        assert_eq!(g.concurrent_overlap.value, Some(1.into()));
        assert_eq!(g.retouch_candidates.len(), 2);
        assert_eq!(g.retouch_rate.kind, Kind::Proxy);
        // 2 re-touched of 2 changed files by attributed commits (z.rs is unattributed).
        assert_eq!(g.retouch_rate.value.as_ref().unwrap().as_f64(), Some(1.0));
        assert_eq!(p.attempts[0].commits, Some(1));
        assert!(
            p.attempts[0].files_written.is_none(),
            "no transcript: unknown"
        );
    }
}
