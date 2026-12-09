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
use crate::cli::FrictionArgs;
use crate::cmd::sessions;
use crate::cmd::EXIT_OK;
use crate::connector;
use crate::friction::{self, ledger, transcript, Category, Cause, Finding, Run};
use crate::model::{Tier, TimeWindow};
use crate::pact_events::{self, Event};
use crate::pact_messages::{self, Message, Receipts};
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
    agents: Vec<AgentRow>,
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
    messages_path: PathBuf,
    messages_present: bool,
    messages_in_window: usize,
    read_receipts: bool,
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
    findings: usize,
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
}

const UNKNOWABLE: &[&str] = &[
    "model reasoning time: no line records when generation starts or stops",
    "idle time: a gap between transcript lines is unattributed, not idle",
    "task dependencies: the ledger records lease waits, not which bead needed which",
    "read status without receipts: pact keeps .pact/read/ local by default",
    "what an agent did while a lease was refused to it",
    "whether a retried command failed for a transient reason (a lock, the network)",
];

pub fn run(args: &FrictionArgs, json: bool) -> Result<u8> {
    let worktrees = worktree::worktrees(&args.repo)?;
    let dirs: Vec<PathBuf> = worktree::session_dirs(&args.repo)?
        .into_iter()
        .filter(|d| d.is_dir())
        .collect();
    let repo = worktrees
        .first()
        .map_or_else(|| args.repo.clone(), |w| w.path.clone());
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
    let receipts = Receipts::read(repo);

    // Transcripts, with the attribution `sessions` gave them.
    let mut sessions_out: Vec<transcript::Session> = Vec::new();
    let (mut keyed, mut inferred, mut unattributed) = (0, 0, 0);
    for s in found.iter().filter(|s| s.connector == "claude_code") {
        let mut a = activity::read(&s.path);
        a.calls.retain(|c| window.contains(c.ts));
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
    findings.extend(ledger::messages(&msgs, &receipts, &last_seen));
    for s in &sessions_out {
        findings.extend(transcript::session(s));
    }
    findings.extend(transcript::across(&sessions_out));
    let mut findings = friction::corroborate(findings);
    let runs = friction::runs(&in_window, args.gap.num_seconds(), &waits);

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
            messages_path,
            messages_present: store.present,
            messages_in_window: msgs.len(),
            read_receipts: !receipts.is_empty(),
            transcripts: sessions_out.len(),
            transcripts_keyed: keyed,
            transcripts_inferred: inferred,
            transcripts_unattributed: unattributed,
        },
        summary: summarise(&findings),
        recommendations: recommend(&findings),
        runs,
        agents,
        findings,
        unknowable: UNKNOWABLE.to_vec(),
    }
}

fn file_stem(p: &Path) -> String {
    p.file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("?")
        .to_string()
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

fn recommend(findings: &[Finding]) -> Vec<Recommendation> {
    let mut by: BTreeMap<&'static str, Recommendation> = BTreeMap::new();
    for f in findings {
        let r = by.entry(f.kind).or_insert(Recommendation {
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
        if let Some(a) = &f.agent {
            if !r.agents.contains(a) {
                r.agents.push(a.clone());
            }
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
        writeln!(
            w,
            "         last to finish: {} · critical path {}: {}",
            run.completion_order.last().map_or("—", String::as_str),
            run.critical_path.status,
            run.critical_path.chain.join(" ← ")
        )?;
    }
    if !r.runs.is_empty() {
        writeln!(
            w,
            "  agent-time is the sum of each agent's first→last ledger activity: bounds, not continuous work"
        )?;
    }

    writeln!(w, "\nFRICTION SUMMARY")?;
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

    if !r.recommendations.is_empty() {
        writeln!(w, "\nRECOMMENDATIONS FOR PACT AND THE FLEET")?;
        for rec in &r.recommendations {
            writeln!(
                w,
                "  - {} ({} occurrence(s) in {} finding(s); cause: {}): {}",
                rec.kind,
                rec.occurrences,
                rec.findings,
                rec.cause.label(),
                rec.suggestion
            )?;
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
