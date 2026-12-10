//! Friction read from what agents did in their transcripts: failed and retried
//! tool calls, denials, re-reading, waiting inside a tool, and work that
//! overlapped another agent's.
//!
//! The line every detector here walks is the one between repetition that is
//! waste and repetition that is diligence. The rules, stated once:
//!
//! * A repeated command that **succeeds** is never flagged. Running the tests
//!   again after a change is verification, however often it happens.
//! * A repeated command that fails with **no write in between** is a retry
//!   that could not have produced a different answer — unless the world
//!   changed, which is why it is a STRONG INDICATION and not CONFIRMED.
//! * A build or test that fails with the **same error** across edits is a fix
//!   loop that did not converge on that error. Edits in between make it
//!   rework-shaped, not blind; it is reported with the attempts it took.
//! * A file read again is only interesting when nothing could have changed it
//!   in this session: no write to it in between.
//!
//! Which agent a transcript belongs to comes from `sessions`' attribution and
//! is carried on each finding as `attribution`: `keyed`, `inferred <score>`,
//! or `unattributed` (then the agent is the transcript's file name).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use chrono::{DateTime, Utc};

use super::{Category, Cause, Confidence, Evidence, Finding, EVIDENCE_CAP};
use crate::activity::{Activity, ToolCall};

/// One transcript, its activity and who it is attributed to.
pub struct Session {
    pub agent: String,
    pub attribution: String,
    pub file: String,
    pub activity: Activity,
}

/// What a transcript lets the report measure about time.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Timing {
    /// Stretches of activity, split at the run gap: a resumed session's
    /// week-long silence is in no span.
    pub span_secs: i64,
    /// Union of call→result intervals: time a tool was running.
    pub tool_secs: i64,
    /// The part of `tool_secs` spent in a tool whose job was to wait.
    pub waiting_tool_secs: i64,
    /// `span − tool`: model generation, human turns, harness overhead and
    /// idleness, which no line distinguishes.
    pub unattributed_secs: i64,
    pub calls: usize,
    pub failed_calls: usize,
    pub calls_without_result: usize,
    pub compactions: usize,
}

const WAIT_MIN_SECS: i64 = 30;
const REREAD_MIN: usize = 3;
const DISCOVERY_WINDOW_SECS: i64 = 15 * 60;
/// Files every agent is told to read; reading them is the protocol, not waste.
const SHARED_INSTRUCTIONS: &[&str] = &["AGENTS.md", "CLAUDE.md", "README.md"];
/// Commands whose repeated failure is a build or test loop.
const BUILD_WORDS: &[&str] = &[
    "cargo build",
    "cargo test",
    "cargo check",
    "cargo clippy",
    "mise run",
    "npm test",
    "npm run",
    "pnpm ",
    "yarn ",
    "pytest",
    "go test",
    "go build",
    "make",
];

fn is_wait(c: &ToolCall) -> bool {
    c.name == "Bash" && (c.key.contains(" --wait") || c.key.starts_with("sleep "))
}

fn is_build(c: &ToolCall) -> bool {
    c.name == "Bash" && BUILD_WORDS.iter().any(|w| c.key.contains(w))
}

fn call_evidence(s: &Session, c: &ToolCall, what: &str) -> Evidence {
    let head = c
        .result
        .as_ref()
        .map(|r| r.head.clone())
        .unwrap_or_default();
    Evidence {
        source: "transcript",
        file: Some(s.file.clone()),
        line: Some(c.result.as_ref().map_or(c.line, |r| r.line)),
        detail: if head.is_empty() {
            format!("{what} {} `{}`", c.name, c.key)
        } else {
            format!("{what} {} `{}`: {head}", c.name, c.key)
        },
    }
}

/// Time accounting for one transcript.
pub fn timing(a: &Activity, gap_secs: i64) -> Timing {
    let span = a.active_secs(gap_secs);
    let interval = |c: &ToolCall| c.result.as_ref().map(|r| (c.ts, r.ts));
    let tool = super::union_secs(a.calls.iter().filter_map(interval).collect());
    let waiting = super::union_secs(
        a.calls
            .iter()
            .filter(|c| is_wait(c))
            .filter_map(interval)
            .collect(),
    );
    Timing {
        span_secs: span,
        tool_secs: tool,
        waiting_tool_secs: waiting,
        unattributed_secs: (span - tool).max(0),
        calls: a.calls.len(),
        failed_calls: a.calls.iter().filter(|c| c.failed()).count(),
        calls_without_result: a.calls.iter().filter(|c| c.result.is_none()).count(),
        compactions: a.compactions.len(),
    }
}

fn base(s: &Session, category: Category, kind: &'static str, start: DateTime<Utc>) -> Finding {
    Finding {
        evidence_kind: None,
        sources: Vec::new(),
        figures: BTreeMap::new(),
        category,
        kind,
        agent: Some(s.agent.clone()),
        counterpart: None,
        paths: Vec::new(),
        attribution: s.attribution.clone(),
        start,
        end: None,
        measured_secs: None,
        estimated_secs: None,
        count: 1,
        confidence: Confidence::Confirmed,
        summary: String::new(),
        why: String::new(),
        improvement: String::new(),
        cause: Cause::Unattributed,
        evidence: Vec::new(),
    }
}

/// Every per-transcript finding for one session.
pub fn session(s: &Session) -> Vec<Finding> {
    let mut out = Vec::new();
    let calls = &s.activity.calls;

    // Failed calls, per transcript.
    let failed: Vec<&ToolCall> = calls.iter().filter(|c| c.failed()).collect();
    if let Some(first) = failed.first() {
        let mut by_tool: BTreeMap<&str, usize> = BTreeMap::new();
        for c in &failed {
            *by_tool.entry(c.name.as_str()).or_default() += 1;
        }
        let tools: Vec<String> = by_tool.iter().map(|(t, n)| format!("{t} {n}")).collect();
        let mut f = base(s, Category::Tool, "tool-failures", first.ts);
        f.end = failed.last().and_then(|c| c.result.as_ref().map(|r| r.ts));
        f.count = failed.len();
        f.summary = format!(
            "{} of {} tool calls returned an error ({})",
            failed.len(),
            calls.len(),
            tools.join(", ")
        );
        f.why = "each is a turn whose result could not be used; a few are normal exploration, \
                 a pattern is not — see the retry and build findings for which these were"
            .into();
        f.improvement = "failures that name a missing tool, path or permission are \
                         environment problems an onboarding check could catch before the \
                         agent starts"
            .into();
        f.evidence = failed
            .iter()
            .take(EVIDENCE_CAP)
            .map(|c| call_evidence(s, c, "failed"))
            .collect();
        out.push(f);
    }

    // Blind retries and build loops.
    let mut groups: HashMap<(&str, &str), Vec<usize>> = HashMap::new();
    let mut loops: HashMap<&str, Vec<(usize, bool)>> = HashMap::new();
    let emit_retry = |out: &mut Vec<Finding>, idx: &[usize]| {
        if idx.len() < 2 {
            return;
        }
        let (first, last) = (&calls[idx[0]], &calls[idx[idx.len() - 1]]);
        let end = last.result.as_ref().map_or(last.ts, |r| r.ts);
        let mut f = base(s, Category::Tool, "blind-retry", first.ts);
        f.end = Some(end);
        f.measured_secs = Some((end - first.ts).num_seconds());
        f.count = idx.len();
        f.confidence = Confidence::Strong;
        f.cause = Cause::AgentBehavior;
        f.summary = format!(
            "{} `{}` failed {} times in a row with no file written in between",
            first.name,
            first.key,
            idx.len()
        );
        f.why = "nothing the agent controlled changed between attempts, so the same call was \
                 likely to fail the same way — unless the failure was transient (a lock, the \
                 network), which the transcript cannot rule out"
            .into();
        f.improvement = "read the error before re-running; for contention errors use the \
                         blocking form (`pact lease acquire --wait`) instead of a retry loop"
            .into();
        f.evidence = idx
            .iter()
            .take(EVIDENCE_CAP)
            .map(|i| call_evidence(s, &calls[*i], "failed"))
            .collect();
        out.push(f);
    };
    let mut wrote_since: HashMap<&str, bool> = HashMap::new();
    for (i, c) in calls.iter().enumerate() {
        if c.writes() {
            for (_, g) in groups.drain() {
                emit_retry(&mut out, &g);
            }
            for v in wrote_since.values_mut() {
                *v = true;
            }
            continue;
        }
        let key = (c.name.as_str(), c.key.as_str());
        if c.failed() {
            groups.entry(key).or_default().push(i);
        } else if let Some(g) = groups.remove(&key) {
            emit_retry(&mut out, &g);
        }
        if is_build(c) && c.result.is_some() {
            let edited = wrote_since.insert(c.key.as_str(), false).unwrap_or(false);
            loops.entry(c.key.as_str()).or_default().push((i, edited));
        }
    }
    for (_, g) in groups.drain() {
        emit_retry(&mut out, &g);
    }
    for (_, runs) in loops {
        // Maximal stretches of failures with the same first error line, where
        // at least one attempt followed an edit (else it is a blind retry).
        let mut stretch: Vec<usize> = Vec::new();
        let flush = |out: &mut Vec<Finding>, stretch: &mut Vec<usize>, edited: bool| {
            if stretch.len() >= 2 && edited {
                let first = &calls[stretch[0]];
                let last = &calls[stretch[stretch.len() - 1]];
                let end = last.result.as_ref().map_or(last.ts, |r| r.ts);
                let head = first
                    .result
                    .as_ref()
                    .map(|r| r.head.clone())
                    .unwrap_or_default();
                let mut f = base(s, Category::Rework, "repeated-build-failure", first.ts);
                f.end = Some(end);
                f.measured_secs = Some((end - first.ts).num_seconds());
                f.count = stretch.len();
                f.confidence = Confidence::Strong;
                f.summary = format!(
                    "`{}` failed {} times with the same first error, with edits in between: {head}",
                    first.key,
                    stretch.len()
                );
                f.why = "the edits between attempts did not change the error the build \
                         reported first, so the attempts did not converge on it"
                    .into();
                f.improvement = "when the same error survives two fixes, the next step is \
                                 diagnosis, not a third fix; an error that names the \
                                 environment belongs in onboarding"
                    .into();
                f.evidence = stretch
                    .iter()
                    .take(EVIDENCE_CAP)
                    .map(|i| call_evidence(s, &calls[*i], "failed"))
                    .collect();
                out.push(f);
            }
            stretch.clear();
        };
        let mut edited = false;
        for (i, after_edit) in runs {
            let c = &calls[i];
            let same = stretch.last().is_some_and(|&p| {
                calls[p].result.as_ref().map(|r| &r.head) == c.result.as_ref().map(|r| &r.head)
            });
            if c.failed() && (stretch.is_empty() || same) {
                edited |= after_edit && !stretch.is_empty();
                stretch.push(i);
            } else {
                flush(&mut out, &mut stretch, edited);
                edited = false;
                if c.failed() {
                    stretch.push(i);
                }
            }
        }
        flush(&mut out, &mut stretch, edited);
    }

    // Permission denials.
    if let Some(first) = s.activity.denials.first() {
        let mut f = base(s, Category::Tool, "permission-denied", first.ts);
        f.count = s.activity.denials.len();
        f.cause = Cause::Environment;
        f.summary = format!(
            "{} tool use(s) were refused by the harness's permission decision",
            f.count
        );
        f.why = "a refused call is a step the agent planned and could not take; it then has to \
                 find another way or stop"
            .into();
        f.improvement = "pre-approve the commands the fleet's protocol requires (pact, the \
                         build) in the environment's permission settings"
            .into();
        f.evidence = s
            .activity
            .denials
            .iter()
            .take(EVIDENCE_CAP)
            .map(|d| Evidence {
                source: "transcript",
                file: Some(s.file.clone()),
                line: Some(d.line),
                detail: format!("permissionDecision: {}", d.decision),
            })
            .collect();
        out.push(f);
    }

    // Waiting inside a tool.
    for c in calls.iter().filter(|c| is_wait(c)) {
        let Some(secs) = c.duration_secs().filter(|d| *d >= WAIT_MIN_SECS) else {
            continue;
        };
        let mut f = base(s, Category::Waiting, "waited-in-tool", c.ts);
        f.end = c.result.as_ref().map(|r| r.ts);
        f.measured_secs = Some(secs);
        f.summary = format!("`{}` blocked for {}", c.key, super::human(secs));
        f.why = "a call and its result are both stamped, so this wait is measured; it is the \
                 efficient way to wait, and its length is the cost of whatever it waited on"
            .into();
        f.improvement = "look at what held the resource: a recurring long wait on one path is \
                         a decomposition problem, not an agent one"
            .into();
        f.evidence = vec![call_evidence(s, c, "waited")];
        out.push(f);
    }

    // Calls with no result: the transcript ends, or the process died, mid-call.
    let open: Vec<&ToolCall> = calls.iter().filter(|c| c.result.is_none()).collect();
    if let Some(first) = open.first() {
        let mut f = base(s, Category::Tool, "call-without-result", first.ts);
        f.count = open.len();
        f.confidence = Confidence::Unknown;
        f.summary = format!("{} tool call(s) have no recorded result", open.len());
        f.why = "a call issued and never answered is a transcript cut short, a process killed \
                 while the tool ran, or a session still in progress; which one is not recorded, \
                 and neither is how long the call took"
            .into();
        f.improvement = "if these sit at the end of finished agents' transcripts, check whether \
                         those agents were stopped mid-command (a timeout, a crash) rather than \
                         finishing"
            .into();
        f.evidence = open
            .iter()
            .take(EVIDENCE_CAP)
            .map(|c| call_evidence(s, c, "no result for"))
            .collect();
        out.push(f);
    }

    rereads(s, &mut out);
    out
}

/// Repeated reads of an unchanged file, split at compaction boundaries.
fn rereads(s: &Session, out: &mut Vec<Finding>) {
    let calls = &s.activity.calls;
    let boundaries: Vec<DateTime<Utc>> = s.activity.compactions.iter().map(|c| c.ts).collect();
    let segment = |t: DateTime<Utc>| boundaries.iter().filter(|b| **b <= t).count();
    // path → reads since its last write: (segment, call index)
    let mut reads: BTreeMap<&str, Vec<(usize, usize)>> = BTreeMap::new();
    let mut after_compaction: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    let mut repeated: Vec<Vec<usize>> = Vec::new();
    let close = |v: Vec<(usize, usize)>, repeated: &mut Vec<Vec<usize>>| {
        if v.len() >= REREAD_MIN {
            repeated.push(v.into_iter().map(|(_, i)| i).collect());
        }
    };
    for (i, c) in calls.iter().enumerate() {
        let Some(path) = c.path.as_deref() else {
            continue;
        };
        if c.writes() {
            if let Some(v) = reads.remove(path) {
                close(v, &mut repeated);
            }
            continue;
        }
        if c.name != "Read" {
            continue;
        }
        let seg = segment(c.ts);
        let v = reads.entry(path).or_default();
        if seg > 0 && v.iter().any(|(s0, _)| *s0 < seg) && !v.iter().any(|(s0, _)| *s0 == seg) {
            after_compaction.entry(seg).or_default().push(i);
        }
        v.push((seg, i));
    }
    for (_, v) in std::mem::take(&mut reads) {
        close(v, &mut repeated);
    }
    for idx in repeated {
        let c = &calls[idx[0]];
        let path = c.path.clone().unwrap_or_default();
        if SHARED_INSTRUCTIONS.iter().any(|n| path.ends_with(n)) {
            continue;
        }
        let mut f = base(s, Category::Context, "repeated-read", c.ts);
        f.paths = vec![path.clone()];
        f.end = Some(calls[idx[idx.len() - 1]].ts);
        f.count = idx.len();
        f.confidence = Confidence::Possible;
        f.summary = format!(
            "{path} was read {} times with no write to it in between by this agent",
            idx.len()
        );
        f.why = "the content had not changed as far as this session knew; a re-read is \
                 retrieval of something it already had — or a check on another agent's edit, \
                 which the transcript alone cannot tell apart"
            .into();
        f.improvement = "if the same files recur across agents, record what they establish \
                         (an interface, a decision) in a handoff the next agent reads once"
            .into();
        f.evidence = idx
            .iter()
            .take(EVIDENCE_CAP)
            .map(|i| call_evidence(s, &calls[*i], "read"))
            .collect();
        out.push(f);
    }
    for (seg, idx) in after_compaction {
        let boundary = &s.activity.compactions[seg - 1];
        let mut f = base(s, Category::Context, "reread-after-compaction", boundary.ts);
        f.end = Some(calls[idx[idx.len() - 1]].ts);
        f.count = idx.len();
        f.confidence = Confidence::Strong;
        f.cause = Cause::Runtime;
        f.summary = format!(
            "after a context compaction{}, {} file(s) read before it were read again",
            boundary
                .pre_tokens
                .map_or(String::new(), |t| format!(" ({t} tokens summarised)")),
            idx.len()
        );
        f.why = "the compaction is recorded and the files are unchanged since their first \
                 read; re-reading them is the session rebuilding what the summary dropped"
            .into();
        f.improvement = "keep the decisions an agent will need after compaction in a file it \
                         owns (a handoff, a notes file) so recovery is one read, not a \
                         rediscovery"
            .into();
        f.evidence = std::iter::once(Evidence {
            source: "transcript",
            file: Some(s.file.clone()),
            line: Some(boundary.line),
            detail: "compact_boundary".into(),
        })
        .chain(
            idx.iter()
                .take(EVIDENCE_CAP - 1)
                .map(|i| call_evidence(s, &calls[*i], "re-read")),
        )
        .collect();
        out.push(f);
    }
}

/// One file touch across the fleet: when, by whom, which session, which call.
type Touch<'a> = (DateTime<Utc>, &'a str, usize, usize);

/// Findings that need more than one transcript: concurrent discovery of the
/// same file, and interleaved edits by different agents.
pub fn across(sessions: &[Session]) -> Vec<Finding> {
    let mut out = Vec::new();
    // path → (time, agent, session index, call index)
    let mut reads: BTreeMap<&str, Vec<Touch<'_>>> = BTreeMap::new();
    let mut writes: BTreeMap<&str, Vec<Touch<'_>>> = BTreeMap::new();
    for (si, s) in sessions.iter().enumerate() {
        for (ci, c) in s.activity.calls.iter().enumerate() {
            let Some(p) = c.path.as_deref() else { continue };
            let entry = (c.ts, s.agent.as_str(), si, ci);
            if c.writes() {
                writes.entry(p).or_default().push(entry);
            } else if c.name == "Read" {
                reads.entry(p).or_default().push(entry);
            }
        }
    }
    for (path, mut v) in reads {
        if writes.contains_key(path) || SHARED_INSTRUCTIONS.iter().any(|n| path.ends_with(n)) {
            continue;
        }
        v.sort();
        let agents: BTreeSet<&str> = v.iter().map(|e| e.1).collect();
        if agents.len() < 2 {
            continue;
        }
        let close = v
            .windows(2)
            .any(|w| w[0].1 != w[1].1 && (w[1].0 - w[0].0).num_seconds() <= DISCOVERY_WINDOW_SECS);
        if !close {
            continue;
        }
        let s0 = &sessions[v[0].2];
        let mut f = base(s0, Category::Rework, "concurrent-discovery", v[0].0);
        f.paths = vec![path.to_string()];
        f.agent = None;
        f.attribution = "fleet".into();
        f.end = Some(v[v.len() - 1].0);
        f.count = agents.len();
        f.confidence = Confidence::Possible;
        f.summary = format!(
            "{path} was read by {} agents within {} of each other and written by none: {}",
            agents.len(),
            super::human(DISCOVERY_WINDOW_SECS),
            agents.iter().copied().collect::<Vec<_>>().join(", ")
        );
        f.why = "several agents investigating the same unchanged file at the same time may be \
                 rediscovering one thing in parallel — or each legitimately needs it"
            .into();
        f.improvement = "a file several agents must understand is an interface: one agent \
                         summarising it in a handoff, or `pact watch` on it, saves the rest the \
                         investigation"
            .into();
        f.evidence = v
            .iter()
            .take(EVIDENCE_CAP)
            .map(|(_, _, si, ci)| {
                call_evidence(&sessions[*si], &sessions[*si].activity.calls[*ci], "read")
            })
            .collect();
        out.push(f);
    }
    for (path, mut v) in writes {
        v.sort();
        // A, then B, then A again: A's later write may undo B's.
        let interleaved = v.windows(3).any(|w| w[0].1 == w[2].1 && w[0].1 != w[1].1);
        if !interleaved {
            continue;
        }
        let agents: BTreeSet<&str> = v.iter().map(|e| e.1).collect();
        let s0 = &sessions[v[0].2];
        let mut f = base(s0, Category::Rework, "interleaved-edits", v[0].0);
        f.paths = vec![path.to_string()];
        f.agent = None;
        f.attribution = "fleet".into();
        f.end = Some(v[v.len() - 1].0);
        f.count = v.len();
        f.confidence = Confidence::Possible;
        f.summary = format!(
            "{path} was edited {} times by {} agents in alternation ({})",
            v.len(),
            agents.len(),
            agents.iter().copied().collect::<Vec<_>>().join(", ")
        );
        f.why = "alternating edits can overwrite or undo each other; whether they did needs the \
                 diffs, which the transcripts only partly carry"
            .into();
        f.improvement = "lease the file for the whole change (`pact lease acquire`), so the \
                         second agent waits or renegotiates instead of interleaving"
            .into();
        f.evidence = v
            .iter()
            .take(EVIDENCE_CAP)
            .map(|(_, _, si, ci)| {
                call_evidence(&sessions[*si], &sessions[*si].activity.calls[*ci], "edited")
            })
            .collect();
        out.push(f);
    }
    out
}
