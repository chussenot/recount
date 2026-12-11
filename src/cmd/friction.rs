//! `recount friction --repo <p> [--since --until] [--agent] [--category] [--gap] [--timeline]`
//!
//! Where a pact execution lost time, as findings with evidence and a time
//! account that separates measured, estimated and unknown. The reasoning lives
//! in [`crate::friction`]; this module gathers its inputs, applies the filters
//! and prints.
//!
//! # Inputs, and what each one's absence means
//!
//! * `.pact/events.jsonl` — runs, holds, waits, displaced and expired leases.
//!   Without it there is no fleet to analyse, and the report says so.
//! * `.pact/messages.jsonl` — deliveries, pings. Absent: no message findings,
//!   and the coverage block says the store was not there.
//! * `.pact/read/*.json` — read receipts. Absent (the usual case: pact keeps
//!   them local): every read status is unknown, never "unread".
//! * Transcripts under the repo's session directories, attributed exactly as
//!   `sessions` attributes them. Absent: the transcript half of the report is
//!   empty, and the per-agent time account says `unknown` rather than zero.
//!
//! # Output
//!
//! Same house style as the other commands: the digest on stdout, or with
//! `--json` the document on stdout and the digest on stderr. Always exit 0 when
//! the analysis ran — friction is a report, not a verdict.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use anyhow::Result;
use chrono::{DateTime, SecondsFormat, Utc};
use serde::Serialize;

use crate::activity;
use crate::beads_log;
use crate::cli::FrictionArgs;
use crate::cmd::sessions;
use crate::cmd::EXIT_OK;
use crate::connector;
use crate::friction::figure::{Figure, Kind};
use crate::friction::{self, ledger, transcript, Category, Cause, Finding, Run};
use crate::model::{Tier, TimeWindow};
use crate::pact_events::{self, Event};
use crate::pact_messages::{self, Message, Receipts};
use crate::pact_plan;
use crate::worktree;

const SCHEMA: u32 = 1;
/// Findings printed in the digest; `--json` carries all of them.
const DIGEST_FINDINGS: usize = 10;

#[derive(Debug, Serialize)]
pub struct Report {
    command: &'static str,
    schema: u32,
    repo: PathBuf,
    window: TimeWindow,
    gap_secs: i64,
    sources: Sources,
    runs: Vec<Run>,
    /// Beads, waves and the plan's critical path; `null` when no row names a
    /// bead and no plan was read.
    plan: Option<friction::plan::PlanReport>,
    /// `pact context set` values over time, and those in force at the end.
    context: Vec<friction::ContextSpan>,
    context_in_force: BTreeMap<String, String>,
    /// The `policy.*` thresholds declared for the run, each with its evidence.
    policy: friction::policy::PolicyReport,
    agents: Vec<AgentRow>,
    /// How many beads have an observed close, and where the rest come from.
    closure: Closure,
    /// Tokens per model and agent, from transcripts; `null` without any.
    tokens: Option<friction::tokens::TokenReport>,
    /// Git as optional evidence: overlap facts and re-touch candidates.
    git: friction::progress::GitReport,
    /// What the landed branches changed, pair by pair, from the merge commits.
    branches: friction::branches::BranchReport,
    /// One agent on one bead: commits, files written, test runs, quiet time.
    attempts: Vec<friction::progress::AttemptRow>,
    summary: Vec<CategorySummary>,
    findings: Vec<Finding>,
    recommendations: Vec<Recommendation>,
    /// What these inputs cannot answer, stated so a reader does not assume it.
    unknowable: Vec<&'static str>,
}

#[derive(Debug, Serialize)]
struct Sources {
    events_path: PathBuf,
    events: usize,
    events_in_window: usize,
    event_parse_failures: usize,
    /// Whether the ledger can be assumed to hold its whole history.
    retention: friction::figure::Retention,
    messages_path: PathBuf,
    messages_present: bool,
    messages_in_window: usize,
    read_receipts: bool,
    /// `present`, `absent`, or `unreadable: <reason>`.
    plan: String,
    transcripts: usize,
    transcripts_keyed: usize,
    transcripts_inferred: usize,
    transcripts_unattributed: usize,
}

/// One agent's account. `null` means the inputs cannot say, never zero.
#[derive(Debug, Serialize)]
struct AgentRow {
    agent: String,
    events: usize,
    first: Option<DateTime<Utc>>,
    last: Option<DateTime<Utc>>,
    /// Σ over runs of first→last ledger activity: observed bounds.
    span_secs: i64,
    lease_held_secs: i64,
    /// Measured lease waits (refused → acquired).
    lease_blocked_secs: i64,
    refusals: usize,
    mail_sent: usize,
    mail_received: usize,
    notices_received: usize,
    transcripts: usize,
    tool_secs: Option<i64>,
    waiting_tool_secs: Option<i64>,
    unattributed_secs: Option<i64>,
    tool_calls: Option<usize>,
    failed_tool_calls: Option<usize>,
    compactions: Option<usize>,
    /// The same time, once, as figures with kind, sources and limits: `tool`,
    /// `waiting_in_tool`, `unattributed`, and `turn_wall` (Claude Code's own
    /// `turn_duration`). Empty without a transcript.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    time: BTreeMap<&'static str, Figure>,
    findings: usize,
}

#[derive(Debug, Serialize)]
struct Closure {
    /// `present` when `.beads/interactions.jsonl` was read, else `absent`.
    tracker: &'static str,
    /// Beads with a `bead-closed` source out of the population it names.
    coverage: friction::figure::Figure,
    /// Closure source → beads, over the same population (`none`: no evidence).
    by_source: BTreeMap<&'static str, usize>,
    /// What would raise the coverage, when the tracker recorded no close.
    note: Option<&'static str>,
}

const BD_AUDIT_NOTE: &str = "bd records closes in .beads/interactions.jsonl only when BD_AUDIT_ENABLED=1 is set in the environment bd runs in (or `bd config set audit.enabled true`), before the work; enabling it afterwards recovers nothing";

fn closure(
    plan: Option<&friction::plan::PlanReport>,
    tracker_present: bool,
    closes: usize,
) -> Closure {
    let beads: Vec<&friction::plan::BeadRow> =
        plan.map(|p| p.beads.iter().collect()).unwrap_or_default();
    let planned = beads.iter().any(|b| b.planned);
    let pop: Vec<&&friction::plan::BeadRow> =
        beads.iter().filter(|b| b.planned || !planned).collect();
    let mut by_source: BTreeMap<&'static str, usize> =
        ["bead-closed", "handoff", "last-release", "none"]
            .into_iter()
            .map(|k| (k, 0))
            .collect();
    for b in &pop {
        *by_source
            .entry(b.closed_from.unwrap_or("none"))
            .or_default() += 1;
    }
    let observed = by_source["bead-closed"];
    let population = if planned {
        "beads in the plan snapshot"
    } else {
        "beads named in the ledger (no plan snapshot)"
    };
    let mut sources = vec!["bead-closed"];
    if planned {
        sources.push("plan.json");
    } else {
        sources.push("ledger");
    }
    let coverage = friction::figure::Figure::ratio(
        (!pop.is_empty()).then(|| observed as f64 / pop.len() as f64),
        friction::figure::Kind::Derived,
        &sources,
    )
    .covering(observed, pop.len(), population)
    .limited_if(
        observed < pop.len(),
        "a bead without a tracker close is dated by its handoff or last release, both estimates, or not at all",
    );
    Closure {
        tracker: if tracker_present { "present" } else { "absent" },
        coverage,
        by_source,
        note: (closes == 0).then_some(BD_AUDIT_NOTE),
    }
}

#[derive(Debug, Serialize)]
struct CategorySummary {
    category: Category,
    findings: usize,
    occurrences: usize,
    measured_secs: i64,
    estimated_secs: i64,
    /// Findings whose duration is unknown: not counted as zero above.
    duration_unknown: usize,
}

#[derive(Debug, Serialize)]
struct Recommendation {
    kind: &'static str,
    category: Category,
    cause: Cause,
    findings: usize,
    occurrences: usize,
    agents: Vec<String>,
    suggestion: String,
    /// Positions in this report's `findings` array of the findings behind it.
    evidence: Vec<usize>,
    /// Runs in the window that show this kind, out of all its runs: the base
    /// rate the level rests on.
    runs_with: usize,
    runs: usize,
    /// `L0`, an observation, or `L1`, the same kind in three runs or more.
    /// recount states no higher level here: L2 needs a prediction a person
    /// writes, and L4 a comparison (`recount experiment`).
    level: &'static str,
    /// The `policy.*` key a trial of this recommendation would set, with the
    /// value in force; `null` when no policy key applies to this kind. A
    /// hypothesis to try, never a default.
    policy: Option<PolicyTrial>,
}

#[derive(Debug, Serialize)]
struct PolicyTrial {
    key: &'static str,
    /// The value in force in the window; `null` when the key was never set.
    in_force: Option<String>,
    /// `set` when nothing is in force, else `lower`.
    change: &'static str,
}

/// The policy key a finding kind bears on, where one does.
fn policy_key(kind: &str) -> Option<&'static str> {
    match kind {
        "lease-wait" | "retry-storm" => Some("policy.concurrency-cap"),
        "ready-to-first-activity" => Some("policy.dispatch-max"),
        "merge-lag" => Some("policy.merge-lag-max"),
        _ => None,
    }
}

const UNKNOWABLE: &[&str] = &[
    "model reasoning time: no line records when generation starts or stops",
    "idle time: a gap between transcript lines is unattributed, not idle",
    "task dependencies: the ledger records lease waits, not which bead needed which",
    "read status without receipts: pact keeps .pact/read/ local by default",
    "what an agent did while a lease was refused to it",
    "whether a retried command failed for a transient reason (a lock, the network)",
];

/// Replaces the `task dependencies` line when `.pact/plan.json` was read.
const PLANNED_DEPS: &str =
    "task dependencies outside .pact/plan.json and the handoff threads: a dependency nobody wrote down is invisible";

pub fn run(args: &FrictionArgs, json: bool) -> Result<u8> {
    if let Some([a, b]) = args.compare.as_deref() {
        let c = friction::compare::compare(a, b)?;
        if json {
            println!("{}", serde_json::to_string_pretty(&c)?);
            let _ = friction::compare::digest(&c, &mut io::stderr().lock());
        } else {
            friction::compare::digest(&c, &mut io::stdout().lock())?;
        }
        return Ok(EXIT_OK);
    }
    let arg_repo = args
        .repo
        .clone()
        .expect("clap requires --repo without --compare");
    let mut worktrees = worktree::worktrees(&arg_repo)?;
    let mut dirs: Vec<PathBuf> = worktree::session_dirs(&arg_repo)?
        .into_iter()
        .filter(|d| d.is_dir())
        .collect();
    let repo = worktrees
        .first()
        .map_or_else(|| arg_repo.clone(), |w| w.path.clone());
    // A finished fleet has removed its worktrees; the ledger still names
    // each agent's session and checkout, which finds their transcripts.
    let ledger = pact_events::read(&pact_events::events_path(&repo)).unwrap_or_default();
    let removed = worktree::removed_from_ledger(
        &worktrees,
        ledger
            .events
            .iter()
            .filter_map(|e| Some((e.harness_session.as_deref()?, e.worktree.as_deref()?))),
    );
    for w in removed {
        if !dirs.contains(&w.session_dir) {
            dirs.push(w.session_dir.clone());
        }
        worktrees.push(w);
    }
    let window = args.window.window();
    let found = sessions::collect(&connector::registry(), &repo, &worktrees, &dirs, &window);
    let report = analyse(args, &repo, &found.sessions);
    emit(
        &report,
        json,
        args.timeline,
        &mut io::stdout().lock(),
        &mut io::stderr().lock(),
    )?;
    Ok(EXIT_OK)
}

/// The analysis over already-discovered sessions: testable without `$HOME`.
pub(crate) fn analyse(
    args: &FrictionArgs,
    repo: &Path,
    found: &[sessions::SessionEntry],
) -> Report {
    let window = args.window.window();
    let events_path = pact_events::events_path(repo);
    let ledger_all = pact_events::read(&events_path).unwrap_or_default();
    let in_window: Vec<&Event> = ledger_all
        .events
        .iter()
        .filter(|e| window.contains(e.at))
        .collect();
    let messages_path = pact_messages::messages_path(repo);
    let store = pact_messages::read(&messages_path);
    let msgs: Vec<&Message> = store
        .messages
        .iter()
        .filter(|m| window.contains(m.at))
        .collect();
    let mut receipts = Receipts::read(repo);
    // Read receipts are per machine and rarely committed; the ledger's `read`
    // rows travel with it.
    receipts.add_ledger_reads(&ledger_all.events, &store.messages);
    let plan_read = pact_plan::read(&pact_plan::plan_path(repo));
    let (plan, plan_source) = match &plan_read {
        pact_plan::Read::Present(p) => (Some(p), "present".to_string()),
        pact_plan::Read::Absent => (None, "absent".to_string()),
        pact_plan::Read::Unreadable(why) => (None, format!("unreadable: {why}")),
    };
    let plan_present = plan.is_some();

    // Transcripts, with the attribution `sessions` gave them.
    let mut sessions_out: Vec<transcript::Session> = Vec::new();
    let (mut keyed, mut inferred, mut unattributed) = (0, 0, 0);
    for s in found.iter().filter(|s| s.connector == "claude_code") {
        let mut a = activity::read(&s.path);
        a.calls.retain(|c| window.contains(c.ts));
        a.requests.retain(|r| window.contains(r.ts));
        a.turns.retain(|(t, _)| window.contains(*t));
        // The active span is measured on the same window as tool time, or
        // `unattributed` absorbs everything the transcript did outside it.
        a.stamps.retain(|t| window.contains(*t));
        a.compactions.retain(|c| window.contains(c.ts));
        let id = &s.fleet_identity;
        let (agent, attribution) = match (&id.agent, id.tier) {
            (Some(name), Tier::Keyed) => {
                keyed += 1;
                (name.clone(), "keyed".to_string())
            }
            (Some(name), Tier::Topological(c)) => {
                inferred += 1;
                (name.clone(), format!("inferred {:.2}", c.value()))
            }
            (None, _) => {
                unattributed += 1;
                (file_stem(&s.path), "unattributed".to_string())
            }
        };
        sessions_out.push(transcript::Session {
            agent,
            attribution,
            file: s.path.display().to_string(),
            activity: a,
        });
    }

    // Last observed activity per agent over the WHOLE record — ledger, and
    // transcripts the ledger itself named — so a window edge never invents an
    // exit.
    let mut last_seen: BTreeMap<String, DateTime<Utc>> = BTreeMap::new();
    let mut see = |agent: &str, t: DateTime<Utc>| {
        let e = last_seen.entry(agent.to_string()).or_insert(t);
        *e = (*e).max(t);
    };
    for e in &ledger_all.events {
        see(&e.agent, e.at);
    }
    for s in sessions_out.iter().filter(|s| s.attribution == "keyed") {
        if let Some(t) = s.activity.last_ts {
            see(&s.agent, t);
        }
    }

    let (waits, mut findings) = ledger::waits(&in_window);
    let (held, hold_findings) = ledger::holds(&in_window);
    findings.extend(hold_findings);
    // The last time each agent said it was done (pact Phase 2 `left` rows).
    let mut left: BTreeMap<String, DateTime<Utc>> = BTreeMap::new();
    for e in ledger_all
        .events
        .iter()
        .filter(|e| e.kind.as_deref() == Some("left"))
    {
        let l = left.entry(e.agent.clone()).or_insert(e.at);
        *l = (*l).max(e.at);
    }
    findings.extend(ledger::messages(&msgs, &receipts, &last_seen, &left));
    for s in &sessions_out {
        findings.extend(transcript::session(s));
    }
    findings.extend(transcript::across(&sessions_out));
    let tracker = beads_log::read(&beads_log::interactions_path(repo));
    let context = friction::context(&ledger_all.events);
    let window_end = in_window
        .iter()
        .map(|e| e.at)
        .max()
        .unwrap_or_else(Utc::now);
    let declared = friction::declared_pauses(&context, window_end);
    let mut plan_report = friction::plan::analyse(
        &in_window,
        &msgs,
        plan,
        args.gap.num_seconds(),
        &tracker.closed,
        &declared,
    );
    let closure = closure(plan_report.as_ref(), tracker.present, tracker.closed.len());
    if let Some(p) = plan_report.as_mut() {
        p.outcome_figures = friction::outcomes::outcome_figures(p, (&tracker).into());
        p.handoffs = friction::handoff::edges(&msgs, &in_window, &p.beads);
    }
    findings.extend(friction::plan::findings(plan_report.as_ref(), &in_window));
    let landed: Vec<friction::branches::Landed> = in_window
        .iter()
        .filter(|e| e.kind.as_deref() == Some("merged"))
        .flat_map(|e| e.merged.iter().zip(&e.merge_commits))
        .map(|(m, c)| friction::branches::Landed {
            branch: m.branch.clone(),
            bead: m.bead.clone(),
            merge_commit: c.clone(),
        })
        .collect();
    // An unreadable manifest leaves the scope unknown and says why.
    let (declared, manifest_error) = match args.manifest.as_deref().map(read_manifest) {
        Some(Ok(d)) => (Some(d), None),
        Some(Err(e)) => (None, Some(e.to_string())),
        None => (None, None),
    };
    let mut branches = friction::branches::report(repo, &landed, declared.as_ref());
    branches.note = manifest_error.or(branches.note);
    // Git is optional evidence (D18), bounded to the ledger rows analysed.
    let first = in_window.iter().map(|e| e.at).min();
    let history = match first {
        Some(from) => crate::git::log(repo, Some(from), Some(window_end)),
        None => Err("no ledger rows in the window to bound the history by".to_string()),
    };
    let progress =
        friction::progress::progress(&in_window, &sessions_out, &history, args.gap.num_seconds());
    findings.extend(progress.findings);
    let mut findings = friction::corroborate(findings);
    friction::label(&mut findings);
    let mut runs = friction::runs(&in_window, args.gap.num_seconds(), &waits);
    friction::path::adopt_plan_path(&mut runs, plan_report.as_ref(), &waits);

    let agents = agent_rows(
        &runs,
        &in_window,
        &msgs,
        &held,
        &waits,
        &sessions_out,
        &findings,
        args.gap.num_seconds(),
    );

    // Filters apply to what is reported, never to what was analysed: a wait
    // is measured from both agents' rows whichever one you asked about.
    findings.retain(|f| args.category.is_empty() || args.category.contains(&f.category));
    if let Some(a) = &args.agent {
        findings.retain(|f| f.agent.as_deref() == Some(a.as_str()));
    }
    friction::rank(&mut findings);
    let agents = match &args.agent {
        Some(a) => agents.into_iter().filter(|r| &r.agent == a).collect(),
        None => agents,
    };

    Report {
        command: "friction",
        schema: SCHEMA,
        repo: repo.to_path_buf(),
        window,
        gap_secs: args.gap.num_seconds(),
        sources: Sources {
            events_path,
            events: ledger_all.events.len(),
            events_in_window: in_window.len(),
            event_parse_failures: ledger_all.parse_failures,
            retention: friction::figure::retention(&ledger_all.events, ledger_all.line_count),
            messages_path,
            messages_present: store.present,
            messages_in_window: msgs.len(),
            read_receipts: !receipts.is_empty(),
            plan: plan_source,
            transcripts: sessions_out.len(),
            transcripts_keyed: keyed,
            transcripts_inferred: inferred,
            transcripts_unattributed: unattributed,
        },
        summary: summarise(&findings),
        recommendations: recommend(&findings, &runs, &friction::context_in_force(&context)),
        runs,
        plan: plan_report,
        context_in_force: friction::context_in_force(&context),
        policy: friction::policy::report(&context, ledger_all.line_count),
        context,
        closure,
        tokens: friction::tokens::account(&sessions_out),
        git: progress.git,
        branches,
        attempts: progress.attempts,
        agents,
        findings,
        unknowable: UNKNOWABLE
            .iter()
            .map(
                |u| match (u.starts_with("task dependencies"), plan_present) {
                    (true, true) => PLANNED_DEPS,
                    _ => *u,
                },
            )
            .collect(),
    }
}

fn file_stem(p: &Path) -> String {
    p.file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("?")
        .to_string()
}

/// One agent's transcript time, stated once. Nothing here is model time: no
/// line says when generation started or stopped (src/activity.rs).
fn time_figures(
    own: &[&transcript::Session],
    timings: &[transcript::Timing],
) -> BTreeMap<&'static str, Figure> {
    let mut m = BTreeMap::new();
    if timings.is_empty() {
        return m;
    }
    let n = timings.len();
    let sum = |f: fn(&transcript::Timing) -> i64| Some(timings.iter().map(f).sum::<i64>() as f64);
    let missing: usize = timings.iter().map(|t| t.calls_without_result).sum();
    m.insert(
        "tool",
        Figure::derived_seconds(sum(|t| t.tool_secs), &["transcript"])
            .covering(n, n, "transcripts")
            .limited("union of call→result intervals as the harness stamped them")
            .limited_if(
                missing > 0,
                format!("{missing} calls without a result are not in it"),
            ),
    );
    m.insert(
        "waiting_in_tool",
        Figure::derived_seconds(sum(|t| t.waiting_tool_secs), &["transcript"])
            .covering(n, n, "transcripts")
            .limited(
                "the part of tool time spent in a tool whose job is to wait (sleep, wait loops)",
            ),
    );
    m.insert(
        "unattributed",
        Figure::seconds(sum(|t| t.unattributed_secs), Kind::Estimated, &["transcript"])
            .covering(n, n, "transcripts")
            .limited("active span minus tool time: generation, human turns, harness overhead and idleness, which no line tells apart"),
    );
    let with_turns = own.iter().filter(|s| !s.activity.turns.is_empty()).count();
    let wall: u64 = own
        .iter()
        .flat_map(|s| s.activity.turns.iter().map(|(_, ms)| ms))
        .sum();
    m.insert(
        "turn_wall",
        Figure::seconds((with_turns > 0).then_some(wall as f64 / 1000.0), Kind::Derived, &["transcript"])
            .covering(with_turns, n, "transcripts with turn_duration lines")
            .limited("each turn_duration is a user turn's wall time from its prompt: tools, subagents and waiting included, not model time")
            .limited_if(with_turns < n, "subagent transcripts and older harness versions write no turn_duration"),
    );
    m
}

#[allow(clippy::too_many_arguments)]
fn agent_rows(
    runs: &[Run],
    events: &[&Event],
    msgs: &[&Message],
    held: &BTreeMap<String, i64>,
    waits: &[ledger::Wait],
    sessions: &[transcript::Session],
    findings: &[Finding],
    gap_secs: i64,
) -> Vec<AgentRow> {
    let mut names: BTreeSet<String> = events.iter().map(|e| e.agent.clone()).collect();
    names.extend(sessions.iter().map(|s| s.agent.clone()));
    names
        .into_iter()
        .map(|name| {
            let mine: Vec<&&Event> = events.iter().filter(|e| e.agent == name).collect();
            let spans: Vec<_> = runs.iter().filter_map(|r| r.agents.get(&name)).collect();
            let own: Vec<&transcript::Session> =
                sessions.iter().filter(|s| s.agent == name).collect();
            let timings: Vec<transcript::Timing> = own
                .iter()
                .map(|s| transcript::timing(&s.activity, gap_secs))
                .collect();
            let sum = |f: fn(&transcript::Timing) -> i64| -> Option<i64> {
                (!timings.is_empty()).then(|| timings.iter().map(f).sum())
            };
            let count = |f: fn(&transcript::Timing) -> usize| -> Option<usize> {
                (!timings.is_empty()).then(|| timings.iter().map(f).sum())
            };
            AgentRow {
                events: mine.len(),
                first: mine.iter().map(|e| e.at).min(),
                last: mine.iter().map(|e| e.at).max(),
                span_secs: spans.iter().map(|s| (s.last - s.first).num_seconds()).sum(),
                lease_held_secs: held.get(&name).copied().unwrap_or(0),
                lease_blocked_secs: waits
                    .iter()
                    .filter(|w| w.waiter == name)
                    .map(|w| w.secs())
                    .sum(),
                refusals: mine
                    .iter()
                    .filter(|e| e.kind.as_deref() == Some("refused"))
                    .count(),
                mail_sent: msgs
                    .iter()
                    .filter(|m| !m.is_notice() && m.from == name)
                    .count(),
                mail_received: msgs
                    .iter()
                    .filter(|m| !m.is_notice() && m.to.contains(&name))
                    .count(),
                notices_received: msgs
                    .iter()
                    .filter(|m| m.is_notice() && m.to.contains(&name))
                    .count(),
                transcripts: own.len(),
                tool_secs: sum(|t| t.tool_secs),
                waiting_tool_secs: sum(|t| t.waiting_tool_secs),
                unattributed_secs: sum(|t| t.unattributed_secs),
                tool_calls: count(|t| t.calls),
                failed_tool_calls: count(|t| t.failed_calls),
                compactions: count(|t| t.compactions),
                time: time_figures(&own, &timings),
                findings: findings
                    .iter()
                    .filter(|f| f.agent.as_deref() == Some(name.as_str()))
                    .count(),
                agent: name,
            }
        })
        .collect()
}

fn summarise(findings: &[Finding]) -> Vec<CategorySummary> {
    let mut by: BTreeMap<Category, CategorySummary> = BTreeMap::new();
    for f in findings {
        let s = by.entry(f.category).or_insert(CategorySummary {
            category: f.category,
            findings: 0,
            occurrences: 0,
            measured_secs: 0,
            estimated_secs: 0,
            duration_unknown: 0,
        });
        s.findings += 1;
        s.occurrences += f.count;
        match (f.measured_secs, f.estimated_secs) {
            (Some(m), _) => s.measured_secs += m,
            (None, Some(e)) => s.estimated_secs += e,
            (None, None) => s.duration_unknown += 1,
        }
    }
    by.into_values().collect()
}

/// `id` -> `files`, from a plan manifest's JSON lines.
fn read_manifest(path: &Path) -> Result<BTreeMap<String, Vec<String>>> {
    #[derive(serde::Deserialize)]
    struct Line {
        id: String,
        #[serde(default)]
        files: Vec<String>,
    }
    let text = std::fs::read_to_string(path)
        .map_err(|e| anyhow::anyhow!("could not read the manifest {}: {e}", path.display()))?;
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let l: Line = serde_json::from_str(l)
                .map_err(|e| anyhow::anyhow!("manifest {}: {e}", path.display()))?;
            Ok((l.id, l.files))
        })
        .collect()
}

fn recommend(
    findings: &[Finding],
    runs: &[friction::Run],
    in_force: &BTreeMap<String, String>,
) -> Vec<Recommendation> {
    let mut by: BTreeMap<&'static str, Recommendation> = BTreeMap::new();
    let mut seen_in: BTreeMap<&'static str, std::collections::BTreeSet<usize>> = BTreeMap::new();
    for (i, f) in findings.iter().enumerate() {
        if let Some(run) = runs.iter().find(|r| r.start <= f.start && f.start <= r.end) {
            seen_in.entry(f.kind).or_default().insert(run.index);
        }
        let r = by.entry(f.kind).or_insert(Recommendation {
            evidence: Vec::new(),
            runs_with: 0,
            runs: runs.len(),
            level: "L0",
            policy: policy_key(f.kind).map(|key| PolicyTrial {
                key,
                in_force: in_force.get(key).cloned(),
                change: if in_force.contains_key(key) {
                    "lower"
                } else {
                    "set"
                },
            }),
            kind: f.kind,
            category: f.category,
            cause: f.cause,
            findings: 0,
            occurrences: 0,
            agents: Vec::new(),
            suggestion: f.improvement.clone(),
        });
        r.findings += 1;
        r.occurrences += f.count;
        r.evidence.push(i);
        if let Some(a) = &f.agent {
            if !r.agents.contains(a) {
                r.agents.push(a.clone());
            }
        }
    }
    for r in by.values_mut() {
        r.runs_with = seen_in.get(r.kind).map_or(0, |s| s.len());
        if r.runs_with >= 3 {
            r.level = "L1";
        }
    }
    let mut v: Vec<Recommendation> = by.into_values().collect();
    v.sort_by(|a, b| b.occurrences.cmp(&a.occurrences).then(a.kind.cmp(b.kind)));
    v
}

fn emit(
    r: &Report,
    json: bool,
    timeline: bool,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<()> {
    if json {
        let _ = writeln!(out, "{}", serde_json::to_string_pretty(r)?);
        let _ = digest(r, timeline, err);
    } else {
        let _ = digest(r, timeline, out);
    }
    Ok(())
}

fn stamp(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// Median and maximum of the values at or above `min`, with the bead the
/// maximum belongs to.
fn spread<'a>(
    vals: impl Iterator<Item = (&'a str, i64)>,
    min: i64,
) -> Option<(usize, i64, i64, &'a str)> {
    let mut v: Vec<(&str, i64)> = vals.filter(|(_, s)| *s >= min).collect();
    if v.is_empty() {
        return None;
    }
    v.sort_by_key(|(_, s)| *s);
    let (max_bead, max) = *v.last()?;
    Some((v.len(), v[v.len() / 2].1, max, max_bead))
}

fn plan_digest(p: &friction::plan::PlanReport, w: &mut dyn Write) -> io::Result<()> {
    use friction::plan::{MERGE_LAG_MIN_SECS, READY_MIN_SECS};
    let seen = p.beads.iter().filter(|b| b.start.is_some()).count();
    let planned = p.beads.iter().filter(|b| b.planned).count();
    let source = match (p.source, p.plan_at) {
        ("plan.json", Some(at)) => format!("plan.json written {}", stamp(at)),
        ("plan.json", None) => "plan.json".to_string(),
        _ => "no plan: beads from the ledger alone".to_string(),
    };
    writeln!(
        w,
        "\nWAVES AND BEADS ({source}; {planned} planned, {seen} with ledger rows, {} unplanned, {} merge(s))",
        p.unplanned.len(),
        p.merges
    )?;
    if !p.waves.is_empty() {
        writeln!(
            w,
            "  wave  beads  start                 span       gap to next  gates"
        )?;
        for wv in &p.waves {
            let gap = match wv.gap_after_secs {
                Some(g) if g < 0 => format!("overlap {}", friction::human(-g)),
                Some(g) => friction::human(g),
                None => "—".to_string(),
            };
            writeln!(
                w,
                "  {:>4}  {:>2}/{:<2}  {:<20}  {:>9}  {:>11}  {}",
                wv.wave,
                wv.seen,
                wv.planned,
                wv.start.map_or_else(|| "not started".to_string(), stamp),
                wv.span_secs
                    .map_or_else(|| "—".to_string(), friction::human),
                gap,
                wv.gates.join(" ")
            )?;
        }
    }
    let mut spans: Vec<(&str, i64)> = p
        .beads
        .iter()
        .filter_map(|b| Some((b.bead.as_str(), b.span_secs?)))
        .collect();
    spans.sort_by_key(|s| std::cmp::Reverse(s.1));
    if !spans.is_empty() {
        let top: Vec<String> = spans
            .iter()
            .take(5)
            .map(|(b, s)| format!("{b} {}", friction::human(*s)))
            .collect();
        writeln!(w, "  longest lease windows (first row → close; a lower bound on the work when leases are taken late): {}", top.join(" · "))?;
    }
    let o = &p.outcomes;
    writeln!(
        w,
        "  outcomes: {} verified-merged · {} merged-unverified · {} closed-unmerged · {} abandoned · {} open",
        o["verified-merged"],
        o["merged-unverified"],
        o["closed-unmerged"],
        o["abandoned"],
        o["open"]
    )?;
    if let Some(note) = friction::outcomes::estimated_note(&p.outcome_figures) {
        writeln!(w, "    {note}")?;
    }
    let n = |src: &str| {
        p.beads
            .iter()
            .filter(|b| b.closed_from == Some(src))
            .count()
    };
    writeln!(
        w,
        "  close times: {} from the tracker (bead-closed), {} estimated from a handoff, {} estimated from the last release, {} with no closure evidence",
        n("bead-closed"),
        n("handoff"),
        n("last-release"),
        p.beads.iter().filter(|b| b.closed_from.is_none()).count()
    )?;
    if let Some(line) = friction::handoff::digest(&p.handoffs) {
        writeln!(w, "  {line}")?;
    }
    let ready = spread(
        p.beads
            .iter()
            .filter_map(|b| Some((b.bead.as_str(), b.ready_to_first_activity_secs?))),
        READY_MIN_SECS,
    );
    if let Some((n, med, max, bead)) = ready {
        writeln!(
            w,
            "  ready to first observed activity ≥ {}: {n} bead(s), median {}, longest {} ({bead}) — not a dispatch delay; each bead's figure says derived or estimated",
            friction::human(READY_MIN_SECS),
            friction::human(med),
            friction::human(max)
        )?;
    }
    let lag = spread(
        p.beads
            .iter()
            .filter_map(|b| Some((b.bead.as_str(), b.merge_lag_secs?))),
        MERGE_LAG_MIN_SECS,
    );
    if let Some((n, med, max, bead)) = lag {
        writeln!(
            w,
            "  merge lag ≥ {}: {n} bead(s), median {}, longest {} ({bead}) — from the close; estimated where the close is",
            friction::human(MERGE_LAG_MIN_SECS),
            friction::human(med),
            friction::human(max)
        )?;
    }
    if p.critical_path.len() > 1 {
        let chain: Vec<&str> = p.critical_path.iter().map(|s| s.bead.as_str()).collect();
        let first = p.critical_path.last().and_then(|s| s.start);
        let last = p.critical_path.first().and_then(|s| s.available);
        let total = first
            .zip(last)
            .map(|(a, b)| {
                format!(
                    ", {} from first start to last available",
                    friction::human((b - a).num_seconds())
                )
            })
            .unwrap_or_default();
        writeln!(
            w,
            "  critical path (estimated, plan edges{total}): {}",
            chain.join(" ← ")
        )?;
    }
    Ok(())
}

fn digest(r: &Report, timeline: bool, w: &mut dyn Write) -> io::Result<()> {
    let s = &r.sources;
    writeln!(w, "recount friction — {}", r.repo.display())?;
    writeln!(
        w,
        "  sources  ledger {} of {} events in window · messages {} · read receipts {} · \
         transcripts {} ({} keyed, {} inferred, {} unattributed)",
        s.events_in_window,
        s.events,
        if s.messages_present {
            format!("{} in window", s.messages_in_window)
        } else {
            "absent".to_string()
        },
        if s.read_receipts {
            "present"
        } else {
            "absent: read status unknown"
        },
        s.transcripts,
        s.transcripts_keyed,
        s.transcripts_inferred,
        s.transcripts_unattributed
    )?;
    writeln!(
        w,
        "  ledger   {} · {} lines (pact keeps the last {} once past {}): {}",
        s.retention.state,
        s.retention.line_count,
        s.retention.keep_lines,
        s.retention.max_lines,
        s.retention.note
    )?;
    if !r.context_in_force.is_empty() {
        let kv: Vec<String> = r
            .context_in_force
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        writeln!(
            w,
            "  context  {} (in force at the end of the ledger)",
            kv.join(" · ")
        )?;
    }
    let set: Vec<String> = r
        .policy
        .in_force
        .iter()
        .filter_map(|p| p.recorded.as_ref().map(|v| format!("{}={v}", p.key)))
        .collect();
    writeln!(
        w,
        "  policy   {} (declared, not measured)",
        if set.is_empty() {
            "none declared: no policy.* context row".to_string()
        } else {
            set.join(" · ")
        }
    )?;
    if r.runs.is_empty() && r.sources.transcripts == 0 {
        writeln!(
            w,
            "\n  no ledger activity and no transcript in the window: nothing to analyse"
        )?;
        return Ok(());
    }

    if r.runs.is_empty() {
        // Transcripts alone still show tool and context friction; what is lost
        // without a ledger is the fleet: runs, waits, holds, messages.
        writeln!(
            w,
            "\nFLEET EXECUTION\n  no ledger activity in the window: runs, lease waits and messages \
             cannot be analysed; the findings below come from transcripts alone"
        )?;
    } else {
        writeln!(
            w,
            "\nFLEET EXECUTION ({} run(s), split at {} of ledger silence)",
            r.runs.len(),
            friction::human(r.gap_secs)
        )?;
    }
    for run in &r.runs {
        writeln!(
            w,
            "  run {}  {} → {}  wall-clock {} · {} agents · observed agent-time {} · peak {} concurrent",
            run.index,
            stamp(run.start),
            stamp(run.end),
            friction::human(run.wall_secs),
            run.agents.len(),
            friction::human(run.agent_span_secs),
            run.peak_concurrency
        )?;
        let cp = &run.critical_path;
        writeln!(
            w,
            "         last to finish: {} · critical path {}{}: {}",
            run.completion_order.last().map_or("—", String::as_str),
            cp.status,
            cp.basis.map_or(String::new(), |b| format!(" ({b})")),
            if cp.beads.is_empty() {
                cp.chain.join(" ← ")
            } else {
                cp.beads.join(" ← ")
            }
        )?;
        if let Some(a) = &cp.accounting {
            let f = |x: &friction::figure::Figure| {
                x.value
                    .as_ref()
                    .and_then(|n| n.as_f64())
                    .map_or("unknown".into(), |s| friction::human(s.round() as i64))
            };
            writeln!(
                w,
                "         on that path: {} · work {} · wait {} · unattributed {} · start delay {} · merge delay {} ({})",
                f(&a.duration),
                f(&a.work),
                f(&a.wait),
                f(&a.unattributed),
                f(&a.start_delay),
                f(&a.merge_delay),
                format!("{:?}", a.duration.kind).to_lowercase()
            )?;
        }
        let v = &run.verification;
        match &v.verdicts {
            Some(by) => {
                let counts: Vec<String> = by.iter().map(|(k, n)| format!("{n} {k}")).collect();
                let unverified: Vec<String> = v
                    .merges
                    .iter()
                    .filter(|m| m.verdict.as_deref() != Some("verified"))
                    .map(|m| format!("{} {}", m.branches.join(" "), m.verdict.as_deref().unwrap_or("unstated")))
                    .collect();
                writeln!(
                    w,
                    "         merges: {} (merged rows) · verify time {}{}",
                    counts.join(", "),
                    v.verify_secs_total
                        .value
                        .as_ref()
                        .map_or_else(|| "unknown".to_string(), |s| format!("{s}s")),
                    if unverified.is_empty() {
                        String::new()
                    } else {
                        format!(" · the merge verification command did not pass or did not run for: {}", unverified.join(", "))
                    }
                )?;
            }
            None if v.merged_rows.coverage.as_ref().is_some_and(|c| c.eligible > 0) => writeln!(
                w,
                "         merges: verification unknown — no merged rows, merges known from mutex notes only"
            )?,
            None => {}
        }
    }
    if !r.runs.is_empty() {
        writeln!(
            w,
            "  agent-time is the sum of each agent's first→last ledger activity: bounds, not continuous work"
        )?;
    }
    if let Some(p) = &r.plan {
        plan_digest(p, w)?;
    }

    writeln!(w, "\nFRICTION SUMMARY")?;
    let c = &r.closure;
    if let Some(cov) = &c.coverage.coverage {
        writeln!(
            w,
            "  closure       {} of {} {} closed in the tracker · {} handoff (estimated) · {} last release (estimated) · {} no evidence",
            cov.observed,
            cov.eligible,
            cov.population,
            c.by_source["handoff"],
            c.by_source["last-release"],
            c.by_source["none"]
        )?;
        if let Some(note) = c.note {
            writeln!(w, "                {note}")?;
        }
    }
    let g = &r.git;
    match (&g.note, &g.commits.value, &g.file_overlap.value) {
        (Some(why), _, _) => writeln!(w, "  git           unknown: {why}")?,
        (None, Some(n), Some(o)) => writeln!(
            w,
            "  git           {n} commits · {} with a Pact-Agent trailer · {o} files touched by 2+ attempts ({} concurrently) · {} re-touch candidates (not rework){}",
            g.trailer_coverage.value.as_ref().map_or("?".into(), |v| format!("{:.0}%", v.as_f64().unwrap_or(0.0) * 100.0)),
            g.concurrent_overlap.value.as_ref().map_or("?".into(), |v| v.to_string()),
            g.retouch_candidates.len(),
            if g.shallow { " · shallow clone" } else { "" }
        )?,
        _ => {}
    }
    if let Some(t) = &r.tokens {
        match (&t.requests.value, &t.output_tokens.value, &t.output_tokens.coverage) {
            (Some(n), Some(out), Some(cov)) => writeln!(
                w,
                "  tokens        {n} requests · {out} output · {} input (incl. cache) · from {} of {} transcripts; each request id once, subagents apart",
                t.input_tokens.value.as_ref().map_or("?".into(), |v| v.to_string()),
                cov.observed,
                cov.eligible
            )?,
            _ => writeln!(w, "  tokens        unknown: no transcript in the window carries usage")?,
        }
        if !t.conflicts.is_empty() {
            writeln!(
                w,
                "                {} request ids disagreed between lines; first line kept",
                t.conflicts.len()
            )?;
        }
    }
    if r.summary.is_empty() {
        writeln!(w, "  no friction findings")?;
    }
    for c in &r.summary {
        writeln!(
            w,
            "  {:<13} {:>3} finding(s), {:>4} occurrence(s) · measured {} · estimated {} · {} of unknown duration",
            c.category.label(),
            c.findings,
            c.occurrences,
            friction::human(c.measured_secs),
            friction::human(c.estimated_secs),
            c.duration_unknown
        )?;
    }

    if !r.findings.is_empty() {
        writeln!(w, "\nTOP FINDINGS")?;
    }
    let mut explained: BTreeSet<&str> = BTreeSet::new();
    for (i, f) in r.findings.iter().take(DIGEST_FINDINGS).enumerate() {
        let duration = match (f.measured_secs, f.estimated_secs) {
            (Some(m), _) => format!(" · measured {}", friction::human(m)),
            (None, Some(e)) => format!(" · estimated {}", friction::human(e)),
            _ => String::new(),
        };
        writeln!(
            w,
            "  {}. [{}] {} · {}{} · {}",
            i + 1,
            f.confidence.label(),
            f.category.label(),
            f.kind,
            duration,
            stamp(f.start)
        )?;
        writeln!(w, "     {}", f.summary)?;
        if f.attribution != "ledger" {
            writeln!(w, "     attribution: {}", f.attribution)?;
        }
        for e in f.evidence.iter().take(3) {
            let at = match (&e.file, e.line) {
                (Some(file), Some(l)) => format!("{}:{l}", short(file)),
                (None, Some(l)) => format!("{} line {l}", e.source),
                _ => e.source.to_string(),
            };
            writeln!(w, "       · {at}: {}", e.detail)?;
        }
        // The reasoning is per kind, so it is said once; the fix is in
        // RECOMMENDATIONS, grouped with every finding it applies to.
        if explained.insert(f.kind) {
            writeln!(w, "     why: {}", f.why)?;
        }
        writeln!(w, "     cause: {}", f.cause.label())?;
    }
    if r.findings.len() > DIGEST_FINDINGS {
        writeln!(
            w,
            "  … {} more; --json carries every finding with all its evidence",
            r.findings.len() - DIGEST_FINDINGS
        )?;
    }

    writeln!(
        w,
        "\nPER AGENT  (ledger: span = first→last row per run, held/blocked measured; transcripts: stretches split at --gap)"
    )?;
    let with_transcripts = r.sources.transcripts > 0;
    for a in &r.agents {
        if a.events == 0 {
            write!(w, "  {:<22} no ledger rows in the window", a.agent)?;
        } else {
            write!(
                w,
                "  {:<22} span {:>6} · held {:>6} · blocked {:>6} · refused {:>3} · mail out/in {}/{} · notices in {}",
                a.agent,
                friction::human(a.span_secs),
                friction::human(a.lease_held_secs),
                friction::human(a.lease_blocked_secs),
                a.refusals,
                a.mail_sent,
                a.mail_received,
                a.notices_received,
            )?;
        }
        if with_transcripts {
            match (a.tool_secs, a.unattributed_secs) {
                (Some(tool), Some(un)) => write!(
                    w,
                    "\n  {:<22} transcripts {} · tool time {} (waiting {}) · unattributed {} · calls {} ({} failed) · compactions {}",
                    "",
                    a.transcripts,
                    friction::human(tool),
                    friction::human(a.waiting_tool_secs.unwrap_or(0)),
                    friction::human(un),
                    a.tool_calls.unwrap_or(0),
                    a.failed_tool_calls.unwrap_or(0),
                    a.compactions.unwrap_or(0),
                )?,
                _ => write!(w, "\n  {:<22} no attributed transcript: time inside the span is unknown", "")?,
            }
        }
        writeln!(w)?;
    }

    let b = &r.branches;
    if let Some(n) = b.branches.value_usize() {
        let or_unknown = |f: &friction::figure::Figure| {
            f.value_usize()
                .map_or("unknown".to_string(), |v| v.to_string())
        };
        writeln!(
            w,
            "\nLANDED BRANCHES (from merge commits; observation only)"
        )?;
        writeln!(
            w,
            "  {n} branch(es), {} pair(s): {} share a file, {} share lines, {} would not merge; {} identical patch(es); out of declared scope: {}",
            or_unknown(&b.pairs),
            or_unknown(&b.file_overlap_pairs),
            or_unknown(&b.hunk_overlap_pairs),
            or_unknown(&b.dry_run_conflicts),
            or_unknown(&b.identical_patches),
            or_unknown(&b.out_of_scope_beads),
        )?;
    }

    if !r.recommendations.is_empty() {
        writeln!(w, "\nRECOMMENDATIONS FOR PACT AND THE FLEET")?;
        for rec in &r.recommendations {
            writeln!(
                w,
                "  - {} ({} occurrence(s) in {} finding(s); cause: {}; {}, in {} of {} run(s)): {}",
                rec.kind,
                rec.occurrences,
                rec.findings,
                rec.cause.label(),
                rec.level,
                rec.runs_with,
                rec.runs,
                rec.suggestion
            )?;
            if let Some(p) = &rec.policy {
                writeln!(
                    w,
                    "      a trial would {} {} (in force: {}); a hypothesis, not a default",
                    p.change,
                    p.key,
                    p.in_force.as_deref().unwrap_or("not set")
                )?;
            }
        }
    }

    if timeline {
        write_timeline(r, w)?;
    }

    writeln!(w, "\nNOT MEASURABLE FROM THESE INPUTS")?;
    for u in &r.unknowable {
        writeln!(w, "  - {u}")?;
    }
    Ok(())
}

fn short(path: &str) -> String {
    Path::new(path)
        .file_name()
        .and_then(|f| f.to_str())
        .unwrap_or(path)
        .to_string()
}

/// Per run: each agent's span, and every finding, in time order.
fn write_timeline(r: &Report, w: &mut dyn Write) -> io::Result<()> {
    writeln!(w, "\nTIMELINE")?;
    for run in &r.runs {
        writeln!(w, "  run {}", run.index)?;
        let mut rows: Vec<(DateTime<Utc>, String)> = Vec::new();
        for (agent, span) in &run.agents {
            rows.push((span.first, format!("{agent} first ledger activity")));
            rows.push((
                span.last,
                format!("{agent} last ledger activity ({} events)", span.events),
            ));
        }
        for f in r
            .findings
            .iter()
            .filter(|f| f.start >= run.start && f.start <= run.end)
        {
            rows.push((
                f.start,
                format!(
                    "{} {}{}",
                    f.kind,
                    f.agent
                        .as_deref()
                        .map_or(String::new(), |a| format!("[{a}] ")),
                    f.summary
                ),
            ));
        }
        rows.sort();
        for (t, line) in rows {
            writeln!(w, "    {}  {line}", stamp(t))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turn_wall_comes_from_turn_duration_and_says_what_it_covers() {
        let s = transcript::Session {
            agent: "a".into(),
            attribution: "test".into(),
            file: "session.jsonl".into(),
            activity: crate::activity::read(
                &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures4/usage/session.jsonl"),
            ),
        };
        let t = [transcript::timing(&s.activity, 1800)];
        let m = time_figures(&[&s], &t);
        let w = serde_json::to_value(&m["turn_wall"]).unwrap();
        assert_eq!(w["value"].as_f64(), Some(31.014));
        assert_eq!(w["kind"], "derived", "a sum of observed lines");
        assert_eq!(w["coverage"]["observed"], 1);
    }
}
