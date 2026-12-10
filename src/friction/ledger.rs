//! Friction read from pact's own records: the lease ledger, the message store
//! and, where a repository commits them, the read receipts.
//!
//! These are the strongest findings the report has, because pact wrote both
//! ends of every interval: a refusal and the acquisition that ended it, a send
//! and the receipt that recorded its read. What the ledger cannot say is what an
//! agent did in between — so a lease wait is a blocked interval, never "idle".
//!
//! `pact audit` already checks several of these patterns from a ledger alone
//! (`retry-storm`, `stale-holds`, `silent-contention`). This module measures the
//! same mechanics as durations and joins them to the rest of the report; it
//! does not replace the audit, and the report says where a check of pact's goes
//! further.

use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, Utc};

use super::{Category, Cause, Confidence, Evidence, Finding, EVIDENCE_CAP};
use crate::pact_events::Event;
use crate::pact_messages::{Message, ReadStatus, Receipts};

/// A refusal by pact that was later lifted: the waiter was refused `path`
/// at `start` and acquired it at `end`.
#[derive(Debug, Clone)]
pub struct Wait {
    pub waiter: String,
    pub holder: Option<String>,
    pub path: String,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub refusals: usize,
    /// The holder's remaining TTL when the first refusal was written (pact
    /// 0.18 `holder_remaining_secs`); `None` where the row does not say.
    pub holder_remaining_secs: Option<i64>,
    /// The `wait_secs` of the `waited` row pact wrote for this wait (Phase 2),
    /// when it did: the agent waited inside one `acquire --wait`, so its
    /// refusals were the command's own retries, not polling.
    pub recorded_secs: Option<f64>,
}

impl Wait {
    /// The recorded wait when pact wrote one, else the refusal-to-acquire span.
    pub fn secs(&self) -> i64 {
        self.recorded_secs
            .map_or((self.end - self.start).num_seconds(), |s| s.round() as i64)
    }
}

/// The `waited` row that closes the wait `acquired` ended. pact writes it just
/// after the acquire, in the same command, and since Phase 2 names that
/// acquire in its `cause`: the recorded edge wins. Without one, the `waited`
/// row of the same agent and path within five seconds is taken, as before.
fn recorded_wait<'a>(sorted: &[&'a Event], acquired: &Event) -> Option<&'a Event> {
    let waited = |w: &&Event| kind(w) == "waited" && w.outcome.as_deref() == Some("acquired");
    if let Some(id) = acquired.id.as_deref() {
        if let Some(w) = sorted
            .iter()
            .copied()
            .find(|w| waited(w) && w.cause.as_deref() == Some(id))
        {
            return Some(w);
        }
    }
    sorted.iter().copied().find(|w| {
        waited(w)
            // A row that names its acquire names another one.
            && w.cause.is_none()
            && w.agent == acquired.agent
            && w.path == acquired.path
            && w.at >= acquired.at
            && (w.at - acquired.at).num_seconds() <= 5
    })
}

/// Whether `stolen` took over a lease that had already lapsed rather than
/// overriding a live one. pact writes `cause` on a `stolen` row only for a
/// takeover (naming the `expired` row it wrote first, in the same command), and
/// never on a live `--steal`, so any `cause` decides it, even when the row it
/// names is outside the window or trimmed away. An older row says nothing, so
/// an `expired` row on the same path at most a second before it stands in: pact
/// writes one before every takeover and never before a `--steal`.
fn takeover(sorted: &[&Event], stolen: &Event) -> bool {
    stolen.cause.is_some()
        || sorted.iter().any(|x| {
            kind(x) == "expired"
                && x.path == stolen.path
                && x.line < stolen.line
                && x.at <= stolen.at
                && (stolen.at - x.at).num_milliseconds() <= 1000
        })
}

/// How many refusals in one wait make polling rather than waiting.
const STORM: usize = 3;
/// A read slower than this is reported. Below it, a message reached a working
/// agent at about the speed an agent checks its inbox.
const SLOW_READ_SECS: i64 = 10 * 60;

fn kind(e: &Event) -> &str {
    e.kind.as_deref().unwrap_or("")
}

/// Lease waits, retry storms and waits never resolved, from `refused` rows.
pub fn waits(events: &[&Event]) -> (Vec<Wait>, Vec<Finding>) {
    let mut sorted: Vec<&Event> = events.to_vec();
    sorted.sort_by_key(|e| (e.at, e.line));
    // (waiter, path) → the refusals so far.
    let mut pending: BTreeMap<(String, String), Vec<&Event>> = BTreeMap::new();
    let mut waits = Vec::new();
    let mut findings = Vec::new();
    for e in &sorted {
        let Some(path) = e.path.clone() else { continue };
        let key = (e.agent.clone(), path.clone());
        match kind(e) {
            "refused" => pending.entry(key).or_default().push(e),
            "acquired" | "stolen" => {
                let Some(refusals) = pending.remove(&key) else {
                    continue;
                };
                let first = refusals[0];
                let recorded = recorded_wait(&sorted, e);
                // Refusals from before the `--wait` began were the agent's own
                // retries. Then the recorded row covers only the tail: the wait
                // is measured from the first refusal, and those retries can
                // still be a storm.
                let began = recorded.and_then(|r| {
                    r.wait_secs
                        .map(|s| r.at - chrono::Duration::milliseconds((s * 1000.0) as i64))
                });
                let polled: Vec<&Event> = refusals
                    .iter()
                    .copied()
                    .filter(|r| began.is_none_or(|b| (b - r.at).num_seconds() >= 1))
                    .collect();
                let recorded = recorded.filter(|_| polled.is_empty());
                let w = Wait {
                    waiter: e.agent.clone(),
                    holder: first.holder.clone(),
                    path: path.clone(),
                    start: first.at,
                    end: e.at,
                    refusals: refusals.len(),
                    holder_remaining_secs: first.holder_remaining_secs,
                    recorded_secs: recorded.and_then(|r| r.wait_secs),
                };
                // Waiting on a lease it held itself, from another worktree:
                // `self-refusal` (friction::plan) is the finding, not a wait
                // on a peer that "needed this path at once".
                if w.holder.as_deref() != Some(w.waiter.as_str()) {
                    findings.push(wait_finding(
                        &w,
                        &refusals,
                        e,
                        recorded,
                        takeover(&sorted, e),
                    ));
                }
                // Retries inside one `--wait` are the command's, not polling.
                if polled.len() >= STORM {
                    findings.push(storm_finding(&w, &polled));
                }
                waits.push(w);
            }
            _ => {}
        }
    }
    for ((waiter, path), refusals) in pending {
        let first = refusals[0];
        // Refused a path it held itself, from another worktree: that is
        // `self-refusal` (friction::plan), not a wait on anybody.
        if first.holder.as_deref() == Some(waiter.as_str()) {
            continue;
        }
        let last = refusals[refusals.len() - 1];
        let mut evidence: Vec<Evidence> = refusals
            .iter()
            .take(EVIDENCE_CAP)
            .map(|r| Evidence::ledger(r, format!("refused {path}{}", held_by(r))))
            .collect();
        evidence.dedup();
        findings.push(Finding {
            evidence_kind: None,
            sources: Vec::new(),
            category: Category::Waiting,
            kind: "abandoned-wait",
            figures: [(
                "holder_remaining",
                holder_remaining(first.holder_remaining_secs),
            )]
            .into(),
            agent: Some(waiter.clone()),
            attribution: "ledger".into(),
            counterpart: first.holder.clone(),
            paths: vec![path.clone()],
            start: first.at,
            end: Some(last.at),
            measured_secs: None,
            estimated_secs: None,
            count: refusals.len(),
            confidence: Confidence::Possible,
            summary: format!(
                "{waiter} was refused {path} {} time(s){}{} and never acquired it in the window",
                refusals.len(),
                held_by(first),
                first
                    .holder_remaining_secs
                    .map_or(String::new(), |r| format!(
                        " with {} left on its lease",
                        super::human(r)
                    ))
            ),
            why: "the work that needed the path was either done without it, moved elsewhere, or \
                  abandoned; the ledger cannot say which"
                .into(),
            improvement: "read the agent's transcript around the last refusal; if the work was \
                          dropped, the task needed this path and was planned in parallel with \
                          its holder"
                .into(),
            cause: Cause::Unattributed,
            evidence,
        });
    }
    (waits, findings)
}

/// How long the holder had left when a refusal was written: stated by the
/// row (pact 0.18), `null` on rows that do not carry it.
fn holder_remaining(secs: Option<i64>) -> super::figure::Figure {
    super::figure::Figure::seconds(
        secs.map(|s| s as f64),
        super::figure::Kind::Observed,
        &["ledger"],
    )
    .limited_if(
        secs.is_none(),
        "this refusal row does not record the holder's remaining time (pact before 0.18)",
    )
}

/// When an expired claim actually ran out: the `expired_at` pact recorded
/// (Phase 2), else the last acquire-or-renew plus its TTL, never after the sweep
/// that noticed it. `None` when neither is known.
fn ran_out(claim: Option<&Event>, expired: &Event) -> Option<DateTime<Utc>> {
    let end = expired
        .expired_at
        .as_deref()
        .and_then(|t| crate::model::parse_ts(t).ok())
        .or_else(|| {
            let c = claim?;
            Some(c.at + chrono::Duration::seconds(i64::try_from(c.ttl_secs?).ok()?))
        })?;
    Some(end.min(expired.at))
}

fn held_by(e: &Event) -> String {
    e.holder
        .as_deref()
        .map_or(String::new(), |h| format!(" while {h} held it"))
}

fn wait_finding(
    w: &Wait,
    refusals: &[&Event],
    acquired: &Event,
    recorded: Option<&Event>,
    took_over: bool,
) -> Finding {
    let mut evidence: Vec<Evidence> = refusals
        .iter()
        .take(EVIDENCE_CAP - 1 - usize::from(recorded.is_some()))
        .map(|r| Evidence::ledger(r, format!("refused {}{}", w.path, held_by(r))))
        .collect();
    evidence.push(Evidence::ledger(
        acquired,
        format!("{} {}", kind(acquired), w.path),
    ));
    if let Some(r) = recorded {
        evidence.push(Evidence::ledger(
            r,
            format!("waited {}s in one --wait", r.wait_secs.unwrap_or_default()),
        ));
    }
    Finding {
        evidence_kind: None,
        sources: Vec::new(),
        category: Category::Waiting,
        kind: "lease-wait",
        figures: [(
            "holder_remaining",
            holder_remaining(w.holder_remaining_secs),
        )]
        .into(),
        agent: Some(w.waiter.clone()),
        attribution: "ledger".into(),
        counterpart: w.holder.clone(),
        paths: vec![w.path.clone()],
        start: w.start,
        end: Some(w.end),
        measured_secs: Some(w.secs()),
        estimated_secs: None,
        count: 1,
        confidence: Confidence::Confirmed,
        summary: format!(
            "{} could not take {} for {} (refused {}×{}{}), then {}",
            w.waiter,
            w.path,
            super::human(w.secs()),
            w.refusals,
            w.holder
                .as_deref()
                .map_or(String::new(), |h| format!(", held by {h}")),
            w.holder_remaining_secs.map_or(String::new(), |r| format!(
                " with {} left on its lease",
                super::human(r)
            )),
            if took_over {
                "took it over"
            } else if kind(acquired) == "stolen" {
                "stole it"
            } else {
                "acquired it"
            }
        ),
        why: if recorded.is_some() {
            "pact recorded this wait as one `waited` row, so its length is the command's own \
             measurement and the refusals before it were the command's retries; the agent spent \
             the wait inside the call"
                .into()
        } else {
            "both ends are ledger rows, so the blocked interval is measured; whether the agent \
             did other work meanwhile is not recorded, so this is time the path was unavailable \
             to it, not time it sat idle"
                .into()
        },
        improvement: "two agents needed this path at once: sequence that work in different waves, \
                      or split the file; when a wait is unavoidable, `pact lease acquire --wait` \
                      blocks in one call instead of repeated refusals"
            .into(),
        cause: Cause::Decomposition,
        evidence,
    }
}

fn storm_finding(w: &Wait, refusals: &[&Event]) -> Finding {
    Finding {
        evidence_kind: None,
        sources: Vec::new(),
        figures: BTreeMap::new(),
        category: Category::Coordination,
        kind: "retry-storm",
        agent: Some(w.waiter.clone()),
        attribution: "ledger".into(),
        counterpart: w.holder.clone(),
        paths: vec![w.path.clone()],
        start: w.start,
        end: Some(w.end),
        measured_secs: None,
        estimated_secs: None,
        count: w.refusals,
        confidence: Confidence::Confirmed,
        summary: format!(
            "{} asked for {} {} times in {} before getting it",
            w.waiter,
            w.path,
            w.refusals,
            super::human(w.secs())
        ),
        why: "each refusal is a turn spent asking; repeated asks against a live holder are \
              polling (`pact audit --check retry-storm` counts the same rows)"
            .into(),
        improvement: "pact's protocol already says to wait inside `pact lease acquire --wait`; a \
                      storm means the agent did not — make the refusal message lead with the \
                      exact `--wait` command for that path"
            .into(),
        cause: Cause::AgentBehavior,
        evidence: refusals
            .iter()
            .take(EVIDENCE_CAP)
            .map(|r| Evidence::ledger(r, format!("refused {}", w.path)))
            .collect(),
    }
}

/// Per-agent lease-held seconds, plus expired and displaced holds as findings.
pub fn holds(events: &[&Event]) -> (BTreeMap<String, i64>, Vec<Finding>) {
    let mut sorted: Vec<&Event> = events.to_vec();
    sorted.sort_by_key(|e| (e.at, e.line));
    // path → (holder, acquired row)
    let mut open: HashMap<String, (String, &Event)> = HashMap::new();
    let mut intervals: BTreeMap<String, Vec<super::Interval>> = BTreeMap::new();
    let mut findings = Vec::new();
    // (holder, expiry instant) → (path, its acquire row, the expiry row): one
    // agent leaving with several claims is one finding, not one per path.
    // (path, the acquire row, the latest acquire-or-renew row, the expiry row)
    type Expiry<'a> = (String, Option<&'a Event>, Option<&'a Event>, &'a Event);
    // path → the latest row that (re)started its TTL clock.
    let mut last_claim: HashMap<String, &Event> = HashMap::new();
    let mut expiries: BTreeMap<(String, DateTime<Utc>), Vec<Expiry<'_>>> = BTreeMap::new();
    // Each agent's latest row that it wrote itself (an expiry is written by the
    // sweeper on the holder's behalf, so it does not count as activity).
    let mut last_active: HashMap<&str, Vec<DateTime<Utc>>> = HashMap::new();
    for e in sorted.iter().filter(|e| kind(e) != "expired") {
        last_active.entry(e.agent.as_str()).or_default().push(e.at);
    }
    let mut close = |open: &mut HashMap<String, (String, &Event)>, path: &str, at| {
        if let Some((holder, from)) = open.remove(path) {
            intervals.entry(holder).or_default().push((from.at, at));
        }
    };
    for e in &sorted {
        let Some(path) = e.path.as_deref() else {
            continue;
        };
        match kind(e) {
            "acquired" => {
                close(&mut open, path, e.at);
                open.insert(path.to_string(), (e.agent.clone(), e));
                last_claim.insert(path.to_string(), e);
            }
            "renewed" => {
                last_claim.insert(path.to_string(), e);
            }
            "released" => close(&mut open, path, e.at),
            "expired" => {
                let from = open.get(path).map(|(_, f)| *f);
                let claim = last_claim.remove(path);
                // The hold ended when its TTL ran out, not when a sweep noticed.
                let end = ran_out(claim, e).unwrap_or(e.at);
                close(&mut open, path, end);
                expiries.entry((e.agent.clone(), e.at)).or_default().push((
                    path.to_string(),
                    from,
                    claim,
                    *e,
                ));
            }
            "reclaimed" => {
                let victim = e
                    .displaced
                    .clone()
                    .or_else(|| open.get(path).map(|(h, _)| h.clone()));
                close(&mut open, path, e.at);
                last_claim.remove(path);
                findings.push(Finding {
                    evidence_kind: None,
                    sources: Vec::new(),
                    figures: BTreeMap::new(),
                    category: Category::Coordination,
                    kind: "reclaimed-hold",
                    agent: victim.clone(),
                    attribution: "ledger".into(),
                    counterpart: Some(e.agent.clone()),
                    paths: vec![path.to_string()],
                    start: e.at,
                    end: None,
                    measured_secs: None,
                    estimated_secs: None,
                    count: 1,
                    confidence: Confidence::Confirmed,
                    summary: format!(
                        "{} reclaimed {path}{} with `pact lease sweep`: a recovery, not a steal",
                        e.agent,
                        victim
                            .as_deref()
                            .map_or(String::new(), |v| format!(" from {v}"))
                    ),
                    why:
                        "the holder was gone or stopped, on pact's evidence or the caller's word; \
                          its claim would otherwise have blocked the path until its TTL ran out"
                            .into(),
                    improvement:
                        "release before exit (`pact lease release --all`) so nobody has to \
                                  sweep"
                            .into(),
                    cause: Cause::AgentBehavior,
                    evidence: vec![Evidence::ledger(
                        e,
                        e.detail.clone().unwrap_or_else(|| "reclaimed".into()),
                    )],
                });
            }
            "stolen" | "force-released" => {
                let victim = open.get(path).map(|(h, _)| h.clone());
                close(&mut open, path, e.at);
                if kind(e) == "stolen" {
                    open.insert(path.to_string(), (e.agent.clone(), e));
                    // Taking over a lapsed lease displaces nobody: its expiry
                    // is already a finding of its own.
                    if takeover(&sorted, e) {
                        last_claim.insert(path.to_string(), e);
                        continue;
                    }
                }
                findings.push(Finding {
                    evidence_kind: None,
                    sources: Vec::new(),
                    figures: BTreeMap::new(),
                    category: Category::Coordination,
                    kind: "displaced-hold",
                    agent: Some(e.agent.clone()),
                    attribution: "ledger".into(),
                    counterpart: victim.clone(),
                    paths: vec![path.to_string()],
                    start: e.at,
                    end: None,
                    measured_secs: None,
                    estimated_secs: None,
                    count: 1,
                    confidence: Confidence::Confirmed,
                    summary: format!(
                        "{} {} {path}{}",
                        e.agent,
                        if kind(e) == "stolen" {
                            "stole"
                        } else {
                            "force-released"
                        },
                        victim
                            .as_deref()
                            .map_or(String::new(), |v| format!(" from {v}"))
                    ),
                    why: "a live claim was overridden; if its holder was still working, two \
                          agents now believe they own the path"
                        .into(),
                    improvement: "prefer `pact lease sweep --suspect`, which reclaims on pact's \
                                  evidence that the holder is gone, over a steal"
                        .into(),
                    cause: Cause::AgentBehavior,
                    evidence: vec![Evidence::ledger(
                        e,
                        e.detail.clone().unwrap_or_else(|| kind(e).to_string()),
                    )],
                });
            }
            _ => {}
        }
    }
    // pact sweeps one holder's claims a few milliseconds apart: fold expiries
    // of the same holder within a minute into one departure.
    let mut departures: Vec<(String, DateTime<Utc>, Vec<Expiry<'_>>)> = Vec::new();
    for ((holder, at), claims) in expiries {
        match departures.last_mut() {
            Some((h, t, v)) if *h == holder && (at - *t).num_seconds() <= 60 => {
                *t = at;
                v.extend(claims);
            }
            _ => departures.push((holder, at, claims)),
        }
    }
    for (holder, at, claims) in departures {
        // An `expired` row is written when someone sweeps, which can be hours
        // after the TTL ran out; the claim only blocked anyone until the last
        // acquire-or-renew plus its TTL. Without a recorded TTL, the row's own
        // time is the only end there is.
        let claim_end = claims
            .iter()
            .map(|(_, _, claim, exp)| ran_out(*claim, exp).unwrap_or(exp.at))
            .max()
            .unwrap_or(at);
        // Dead time: from the holder's last own row to the claim's end. An
        // estimate, because that row is a lower bound on when it stopped.
        let last = last_active
            .get(holder.as_str())
            .and_then(|v| v.iter().filter(|t| **t <= claim_end).max().copied());
        let paths: Vec<&str> = claims.iter().map(|(p, _, _, _)| p.as_str()).collect();
        let blocked: Vec<&&Event> = sorted
            .iter()
            .filter(|r| {
                kind(r) == "refused"
                    && r.holder.as_deref() == Some(holder.as_str())
                    && r.path.as_deref().is_some_and(|p| paths.contains(&p))
                    && last.is_none_or(|l| r.at >= l)
                    && r.at <= claim_end
            })
            .collect();
        let mut evidence: Vec<Evidence> = Vec::new();
        for (p, from, _, exp) in claims.iter().take(EVIDENCE_CAP - 1) {
            if let Some(f) = from {
                evidence.push(Evidence::ledger(f, format!("acquired {p}")));
            }
            evidence.push(Evidence::ledger(exp, format!("expired {p}")));
        }
        for r in blocked.iter().take(2) {
            evidence.push(Evidence::ledger(
                r,
                format!(
                    "{} refused {} by the dead claim",
                    r.agent,
                    r.path.as_deref().unwrap_or("")
                ),
            ));
        }
        evidence.truncate(EVIDENCE_CAP);
        findings.push(Finding {
            evidence_kind: None,
            sources: Vec::new(),
            category: Category::Coordination,
            kind: "expired-hold",
            figures: {
                let ttl_known = claims
                    .iter()
                    .all(|(_, _, c, x)| ran_out(*c, x).is_some());
                let noticed = claims.iter().map(|(_, _, _, x)| x.at).max().unwrap_or(at);
                let opened = claims.iter().filter_map(|(_, f, _, _)| f.map(|f| f.at)).min();
                let kind = if ttl_known {
                    super::figure::Kind::Derived
                } else {
                    super::figure::Kind::Estimated
                };
                let gap = |d: chrono::Duration| d.num_milliseconds() as f64 / 1000.0;
                [
                    (
                        "hold",
                        super::figure::Figure::seconds(opened.map(|o| gap(claim_end - o)), kind, &["ledger"])
                            .limited_if(!ttl_known, "no TTL recorded: the hold is taken to end at the sweep that noticed it, which can be much later"),
                    ),
                    (
                        "noticed_after",
                        super::figure::Figure::seconds(
                            ttl_known.then(|| gap(noticed - claim_end)),
                            super::figure::Kind::Derived,
                            &["ledger"],
                        ),
                    ),
                ]
                .into()
            },
            agent: Some(holder.clone()),
            attribution: "ledger".into(),
            counterpart: None,
            paths: paths.iter().map(|p| p.to_string()).collect(),
            start: last.unwrap_or(claim_end),
            end: Some(claim_end),
            measured_secs: None,
            estimated_secs: last.map(|l| (claim_end - l).num_seconds().max(0)),
            count: claims.len(),
            confidence: Confidence::Confirmed,
            summary: format!(
                "{holder}'s lease(s) on {} expired instead of being released{}{}",
                paths.join(", "),
                last.map_or(String::new(), |l| format!(
                    "; the live claim outlived its holder's last own ledger row by {}",
                    super::human((claim_end - l).num_seconds().max(0))
                )),
                if blocked.is_empty() {
                    String::new()
                } else {
                    format!(
                        "; {} refusal(s) of other agents hit the dead claim",
                        blocked.len()
                    )
                }
            ),
            why: "the expiry is recorded; until it, the path looked taken to everyone else. The \
                  dead time is estimated from the holder's last row, a lower bound on when it \
                  stopped"
                .into(),
            improvement: "release before exit (`pact lease release --all`); pact could also \
                          shorten a holder's remaining TTL once it goes SUSPECT"
                .into(),
            cause: Cause::AgentBehavior,
            evidence,
        });
    }
    let held = intervals
        .into_iter()
        .map(|(a, v)| (a, super::union_secs(v)))
        .collect();
    (held, findings)
}

/// Words that open a progress report rather than a request.
const STATUS_OPENERS: &[&str] = &[
    "starting",
    "started",
    "start:",
    "done",
    "finished",
    "status",
    "progress",
    "wip",
    "heartbeat",
    "update:",
    "working on",
    "still working",
];

fn is_status(m: &Message) -> bool {
    let s = m.subject.trim().to_lowercase();
    // The subject alone decides. Mail to `human` is not a ping by address:
    // recount's own fleet used it to announce contract changes.
    !m.is_notice() && STATUS_OPENERS.iter().any(|w| s.starts_with(w))
}

fn msg_evidence(m: &Message, detail: String) -> Evidence {
    Evidence {
        source: "messages",
        file: None,
        line: Some(m.line),
        detail,
    }
}

/// Message friction: deliveries to recipients who had stopped acting, unread
/// and slow-read mail where receipts exist, and status pings.
///
/// `last_seen` is each agent's last observed activity anywhere — ledger or an
/// attributed transcript — over the whole record, not just the window, so a
/// window edge never manufactures an "exited" recipient.
///
/// `left` is each agent's last `left` row (pact Phase 2): the agent said it was
/// done. A delivery after it no longer rests on the absence of activity alone.
pub fn messages(
    msgs: &[&Message],
    receipts: &Receipts,
    last_seen: &BTreeMap<String, DateTime<Utc>>,
    left: &BTreeMap<String, DateTime<Utc>>,
) -> Vec<Finding> {
    let mut out = Vec::new();

    // Deliveries after the recipient's last activity, grouped: notices by the
    // path they are about, mail by recipient.
    let mut gone: BTreeMap<(bool, String), Vec<(&Message, &str)>> = BTreeMap::new();
    let mut notices_by_path: BTreeMap<String, usize> = BTreeMap::new();
    for m in msgs {
        if m.is_notice() {
            for p in &m.about {
                *notices_by_path.entry(p.clone()).or_default() += m.to.len();
            }
        }
        for to in &m.to {
            let Some(last) = last_seen.get(to) else {
                continue;
            };
            if *last < m.at {
                let group = if m.is_notice() {
                    m.about.first().cloned().unwrap_or_default()
                } else {
                    to.clone()
                };
                gone.entry((m.is_notice(), group))
                    .or_default()
                    .push((m, to));
            }
        }
    }
    for ((notice, group), hits) in gone {
        let unread = hits
            .iter()
            .filter(|(m, to)| receipts.status(to, &m.id) == ReadStatus::NotRead)
            .count();
        let first = hits[0].0;
        let last = hits[hits.len() - 1].0;
        let recipients: std::collections::BTreeSet<&str> = hits.iter().map(|(_, t)| *t).collect();
        let (summary, why, improvement, cause, agent) = if notice {
            (
                format!(
                    "pact delivered {} watch notice(s) about {group} to {} subscriber(s) after \
                     their last recorded activity (of {} notice deliveries about it)",
                    hits.len(),
                    recipients.len(),
                    notices_by_path.get(&group).copied().unwrap_or(hits.len())
                ),
                "a watch outlives the agent that set it, so every later release of the path \
                 writes a notice nobody is left to read"
                    .to_string(),
                "expire a subscriber's watches when it releases --all or goes SUSPECT, or let a \
                 watch name a lifetime; notices to a gone subscriber are pure write volume"
                    .to_string(),
                Cause::PactMechanism,
                None,
            )
        } else {
            (
                format!(
                    "{} message(s) addressed by name to {group} arrived after its last recorded \
                     activity",
                    hits.len()
                ),
                "mail to an agent that has finished is a dead letter unless someone else picks \
                 up its work and reads its inbox"
                    .to_string(),
                "address the file, not the name (`pact msg send --to-owner-of <path>`): the \
                 message then reaches whoever leases the path next"
                    .to_string(),
                Cause::AgentBehavior,
                Some(group.clone()),
            )
        };
        let mut evidence: Vec<Evidence> = hits
            .iter()
            .take(EVIDENCE_CAP)
            .map(|(m, to)| {
                msg_evidence(
                    m,
                    format!(
                        "{} → {to}: {} (last activity {})",
                        m.from,
                        m.subject,
                        last_seen[*to].format("%Y-%m-%dT%H:%M:%SZ")
                    ),
                )
            })
            .collect();
        // Every recipient had said it was done before the delivery.
        let after_left = hits
            .iter()
            .all(|(m, to)| left.get(*to).is_some_and(|l| *l <= m.at));
        if after_left {
            evidence.push(Evidence {
                source: "ledger",
                file: None,
                line: None,
                detail: "each recipient had written a `left` row before the delivery".into(),
            });
        }
        if unread > 0 {
            evidence.push(Evidence {
                source: "receipts",
                file: None,
                line: None,
                detail: format!("{unread} of these are absent from the recipient's read receipt"),
            });
        }
        out.push(Finding {
            evidence_kind: None,
            sources: Vec::new(),
            figures: BTreeMap::new(),
            category: Category::Coordination,
            kind: if notice {
                "notice-after-exit"
            } else {
                "mail-after-exit"
            },
            agent,
            attribution: "ledger".into(),
            counterpart: None,
            paths: if notice {
                vec![group.clone()]
            } else {
                Vec::new()
            },
            start: first.at,
            end: Some(last.at),
            measured_secs: None,
            estimated_secs: None,
            count: hits.len(),
            // The absence of later activity is recorded; that it means "exited"
            // is the inference. A receipt that lacks the message removes it.
            confidence: if unread == hits.len() || after_left {
                Confidence::Confirmed
            } else {
                Confidence::Strong
            },
            summary,
            why,
            improvement,
            cause,
            evidence,
        });
    }

    // Receipts: unread mail and slow reads, only where a receipt file exists.
    for m in msgs.iter().filter(|m| !m.is_notice()) {
        for to in &m.to {
            match receipts.status(to, &m.id) {
                ReadStatus::Read(at) if (at - m.at).num_seconds() >= SLOW_READ_SECS => {
                    let secs = (at - m.at).num_seconds();
                    let blocker = m.subject.to_lowercase().contains("blocker");
                    out.push(Finding {
                        evidence_kind: None,
                        sources: Vec::new(),
                        figures: BTreeMap::new(),
                        category: Category::Waiting,
                        kind: "slow-read",
                        agent: Some(to.clone()),
                        attribution: "ledger".into(),
                        counterpart: Some(m.from.clone()),
                        paths: Vec::new(),
                        start: m.at,
                        end: Some(at),
                        measured_secs: Some(secs),
                        estimated_secs: None,
                        count: 1,
                        confidence: Confidence::Confirmed,
                        summary: format!(
                            "{to} read {}'s message \"{}\" {} after it was sent",
                            m.from,
                            m.subject,
                            super::human(secs)
                        ),
                        why: if blocker {
                            "a BLOCKER that waits this long is the sender's work waiting too"
                        } else {
                            "the send and the receipt are both recorded; whether the sender was \
                             waiting on the answer is not"
                        }
                        .into(),
                        improvement: "a message that needs an answer should say so in its \
                                      subject, and pact could surface unread mail in the \
                                      recipient's next `lease acquire` output, where agents \
                                      already look"
                            .into(),
                        cause: Cause::Unattributed,
                        evidence: vec![
                            msg_evidence(m, format!("{} → {to}: {}", m.from, m.subject)),
                            Evidence {
                                source: "receipts",
                                file: None,
                                line: None,
                                detail: format!(
                                    "{to} read it at {}",
                                    at.format("%Y-%m-%dT%H:%M:%SZ")
                                ),
                            },
                        ],
                    });
                }
                ReadStatus::NotRead if last_seen.get(to).is_none_or(|l| *l >= m.at) => {
                    // A reply proves the message arrived, receipt or not. Later
                    // mail from the recipient to the sender suggests it.
                    let later = msgs.iter().find(|r| {
                        r.from == *to
                            && r.at > m.at
                            && (r.in_reply_to.as_deref() == Some(m.id.as_str())
                                || r.to.contains(&m.from))
                    });
                    if later.is_some_and(|r| r.in_reply_to.as_deref() == Some(m.id.as_str())) {
                        continue;
                    }
                    let mut evidence =
                        vec![msg_evidence(m, format!("{} → {to}: {}", m.from, m.subject))];
                    if let Some(r) = later {
                        evidence.push(msg_evidence(
                            r,
                            format!("but {to} wrote to {} afterwards: {}", m.from, r.subject),
                        ));
                    }
                    out.push(Finding {
                        evidence_kind: None,
                        sources: Vec::new(),
                        figures: BTreeMap::new(),
                        category: Category::Coordination,
                        kind: "unread-mail",
                        agent: Some(to.clone()),
                        attribution: "ledger".into(),
                        counterpart: Some(m.from.clone()),
                        paths: Vec::new(),
                        start: m.at,
                        end: None,
                        measured_secs: None,
                        estimated_secs: None,
                        count: 1,
                        confidence: if later.is_some() {
                            Confidence::Possible
                        } else {
                            Confidence::Confirmed
                        },
                        summary: format!(
                            "{to}'s read receipt does not list {}'s message \"{}\"{}",
                            m.from,
                            m.subject,
                            if later.is_some() {
                                ", though it wrote to the sender later"
                            } else {
                                ""
                            }
                        ),
                        why: "the recipient's receipt exists and does not list it, and no reply \
                              names it; whatever it asked for was not acknowledged"
                            .into(),
                        improvement: "the sender's `pact msg sent` shows this as undelivered; \
                                      an orchestrator checking it before a barrier would have \
                                      caught it"
                            .into(),
                        cause: Cause::AgentBehavior,
                        evidence,
                    });
                }
                _ => {}
            }
        }
    }

    // Status pings, per sender.
    let mut pings: BTreeMap<&str, Vec<&Message>> = BTreeMap::new();
    for m in msgs.iter().filter(|m| is_status(m)) {
        pings.entry(m.from.as_str()).or_default().push(m);
    }
    for (from, ms) in pings {
        out.push(Finding {
            evidence_kind: None,
            sources: Vec::new(),
            figures: BTreeMap::new(),
            category: Category::Coordination,
            kind: "status-ping",
            agent: Some(from.to_string()),
            attribution: "ledger".into(),
            counterpart: None,
            paths: Vec::new(),
            start: ms[0].at,
            end: Some(ms[ms.len() - 1].at),
            measured_secs: None,
            estimated_secs: None,
            count: ms.len(),
            confidence: Confidence::Possible,
            summary: format!(
                "{from} sent {} message(s) that read as progress reports",
                ms.len()
            ),
            why: "pact's lease note and log already announce what an agent is doing; a status \
                  message duplicates that record and buries the messages that need an answer — \
                  but a subject is only a subject, so this is for a human to confirm"
                .into(),
            improvement: "keep messages for what needs something back (pact's protocol says \
                          so); a recurring sender of pings is a prompt to tighten"
                .into(),
            cause: Cause::AgentBehavior,
            evidence: ms
                .iter()
                .take(EVIDENCE_CAP)
                .map(|m| {
                    msg_evidence(
                        m,
                        format!("{} → {}: {}", m.from, m.to.join(", "), m.subject),
                    )
                })
                .collect(),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::tests::ev;
    use super::*;
    use crate::model::parse_ts;

    fn refused(line: usize, at: &str, agent: &str, path: &str, holder: &str) -> Event {
        Event {
            holder: Some(holder.into()),
            ..ev(line, at, agent, "refused", Some(path))
        }
    }

    fn with(e: Event, id: Option<&str>, cause: Option<&str>) -> Event {
        Event {
            id: id.map(Into::into),
            cause: cause.map(Into::into),
            ..e
        }
    }

    #[test]
    fn a_takeover_of_a_lapsed_lease_displaces_nobody_and_a_live_steal_does() {
        let displaced = |events: &[Event]| {
            let refs: Vec<&Event> = events.iter().collect();
            let (_, f) = holds(&refs);
            f.iter().filter(|f| f.kind == "displaced-hold").count()
        };
        let acquired = ev(1, "2026-12-10T09:00:00Z", "a", "acquired", Some("x"));
        let expired = ev(2, "2026-12-10T10:00:00Z", "a", "expired", Some("x"));
        let stolen = ev(3, "2026-12-10T10:00:00Z", "b", "stolen", Some("x"));
        // Recorded: `cause` names the expiry.
        let recorded = [
            acquired.clone(),
            with(expired.clone(), Some("e1"), None),
            with(stolen.clone(), Some("s1"), Some("e1")),
        ];
        assert_eq!(displaced(&recorded), 0);
        // An older pact: the expiry written just before is the evidence.
        assert_eq!(
            displaced(&[acquired.clone(), expired.clone(), stolen.clone()]),
            0
        );
        // A `--steal` of a live claim: no expiry before it.
        assert_eq!(displaced(&[acquired.clone(), stolen.clone()]), 1);
        // The expiry it names was trimmed or is outside the window: the
        // recorded cause still says takeover.
        assert_eq!(
            displaced(&[acquired, with(stolen, Some("s1"), Some("gone"))]),
            0
        );
    }

    #[test]
    fn hand_polling_before_a_wait_is_still_a_storm_and_still_counted() {
        let events = [
            ev(1, "2026-12-10T09:00:00Z", "b", "acquired", Some("x")),
            refused(2, "2026-12-10T09:01:00Z", "a", "x", "b"),
            refused(3, "2026-12-10T09:02:00Z", "a", "x", "b"),
            refused(4, "2026-12-10T09:03:00Z", "a", "x", "b"),
            // Then one `--wait` of 7s, with one retry of its own.
            refused(5, "2026-12-10T09:10:00Z", "a", "x", "b"),
            ev(6, "2026-12-10T09:10:06Z", "b", "released", Some("x")),
            with(
                ev(7, "2026-12-10T09:10:07Z", "a", "acquired", Some("x")),
                Some("acq"),
                None,
            ),
            with(
                Event {
                    wait_secs: Some(7.0),
                    outcome: Some("acquired".into()),
                    ..ev(8, "2026-12-10T09:10:07Z", "a", "waited", Some("x"))
                },
                None,
                Some("acq"),
            ),
        ];
        let refs: Vec<&Event> = events.iter().collect();
        let (w, f) = waits(&refs);
        assert_eq!(w[0].secs(), 9 * 60 + 7, "from the first hand refusal");
        assert_eq!(f.iter().filter(|f| f.kind == "retry-storm").count(), 1);
    }

    #[test]
    fn a_waited_row_is_tied_to_its_acquire_by_cause_before_by_time() {
        let waited = |line, at: &str, secs: f64, cause: Option<&str>| {
            with(
                Event {
                    wait_secs: Some(secs),
                    outcome: Some("acquired".into()),
                    ..ev(line, at, "a", "waited", Some("x"))
                },
                None,
                cause,
            )
        };
        let events = [
            ev(1, "2026-12-10T09:00:00Z", "b", "acquired", Some("x")),
            refused(2, "2026-12-10T09:00:01Z", "a", "x", "b"),
            ev(3, "2026-12-10T09:01:00Z", "b", "released", Some("x")),
            with(
                ev(4, "2026-12-10T09:01:00Z", "a", "acquired", Some("x")),
                Some("acq"),
                None,
            ),
            // Inside the 5s window, but it names another acquire.
            waited(5, "2026-12-10T09:01:01Z", 3.0, Some("other")),
            // Outside the window, and it names this one.
            waited(6, "2026-12-10T09:01:09Z", 68.5, Some("acq")),
        ];
        let refs: Vec<&Event> = events.iter().collect();
        let (w, _) = waits(&refs);
        assert_eq!(w[0].recorded_secs, Some(68.5));
    }

    #[test]
    fn a_refusal_then_an_acquire_is_a_measured_wait_and_three_are_a_storm() {
        let events = [
            ev(1, "2026-08-19T07:00:00Z", "b", "acquired", Some("x")),
            refused(2, "2026-08-19T07:01:00Z", "a", "x", "b"),
            refused(3, "2026-08-19T07:02:00Z", "a", "x", "b"),
            refused(4, "2026-08-19T07:03:00Z", "a", "x", "b"),
            ev(5, "2026-08-19T07:10:00Z", "b", "released", Some("x")),
            ev(6, "2026-08-19T07:10:05Z", "a", "acquired", Some("x")),
            refused(7, "2026-08-19T07:20:00Z", "c", "x", "a"),
        ];
        let refs: Vec<&Event> = events.iter().collect();
        let (waits, findings) = waits(&refs);
        assert_eq!(waits.len(), 1);
        assert_eq!(waits[0].secs(), 9 * 60 + 5);
        assert_eq!(waits[0].holder.as_deref(), Some("b"));
        let kinds: Vec<&str> = findings.iter().map(|f| f.kind).collect();
        assert_eq!(kinds, ["lease-wait", "retry-storm", "abandoned-wait"]);
        assert_eq!(findings[0].confidence, Confidence::Confirmed);
        assert_eq!(findings[0].measured_secs, Some(545));
        assert_eq!(findings[2].confidence, Confidence::Possible);
        assert_eq!(findings[2].measured_secs, None, "unknown, not zero");
    }

    #[test]
    fn holds_sum_per_agent_and_an_expiry_is_a_finding() {
        let events = [
            ev(1, "2026-08-19T07:00:00Z", "a", "acquired", Some("x")),
            ev(2, "2026-08-19T07:10:00Z", "a", "released", Some("x")),
            ev(3, "2026-08-19T07:20:00Z", "a", "acquired", Some("y")),
            ev(4, "2026-08-19T08:05:00Z", "a", "expired", Some("y")),
        ];
        let refs: Vec<&Event> = events.iter().collect();
        let (held, findings) = holds(&refs);
        assert_eq!(held["a"], 600 + 45 * 60);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].kind, "expired-hold");
        // Hold length is not the cost; the claim's life after the holder's last
        // own row is, and it is an estimate.
        assert_eq!(findings[0].measured_secs, None);
        assert_eq!(findings[0].estimated_secs, Some(45 * 60));
    }

    fn msg(line: usize, at: &str, from: &str, to: &str, subject: &str, kind: &str) -> Message {
        Message {
            line,
            id: format!("m{line}"),
            at: parse_ts(at).unwrap(),
            from: from.into(),
            to: vec![to.into()],
            subject: subject.into(),
            kind: kind.into(),
            about: if kind == "watch-notice" {
                vec!["src/x.rs".into()]
            } else {
                Vec::new()
            },
            in_reply_to: None,
            thread: None,
            handoff_from: None,
            handoff_fields: Vec::new(),
        }
    }

    #[test]
    fn deliveries_after_exit_status_pings_and_unknown_receipts() {
        let t = |s: &str| parse_ts(s).unwrap();
        let last_seen: BTreeMap<String, DateTime<Utc>> = [
            ("gone".to_string(), t("2026-08-19T07:00:00Z")),
            ("busy".to_string(), t("2026-08-19T09:00:00Z")),
        ]
        .into();
        let ms = [
            msg(
                1,
                "2026-08-19T07:30:00Z",
                "a",
                "gone",
                "interface changed",
                "mail",
            ),
            msg(
                2,
                "2026-08-19T07:31:00Z",
                "pact",
                "gone",
                "x changed",
                "watch-notice",
            ),
            msg(
                3,
                "2026-08-19T07:32:00Z",
                "a",
                "busy",
                "starting on x",
                "mail",
            ),
            msg(
                4,
                "2026-08-19T07:33:00Z",
                "a",
                "human",
                "done with y",
                "mail",
            ),
        ];
        let refs: Vec<&Message> = ms.iter().collect();
        let f = messages(&refs, &Receipts::default(), &last_seen, &BTreeMap::new());
        let kinds: Vec<&str> = f.iter().map(|f| f.kind).collect();
        assert_eq!(
            kinds,
            ["mail-after-exit", "notice-after-exit", "status-ping"]
        );
        // No receipts: "exited" is an inference, never CONFIRMED.
        assert_eq!(f[0].confidence, Confidence::Strong);
        assert_eq!(f[1].cause, Cause::PactMechanism);
        assert_eq!(f[2].count, 2);
        assert_eq!(f[2].confidence, Confidence::Possible);
    }

    fn fixture(rel: &str) -> crate::pact_events::Events {
        crate::pact_events::read(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures4")
                .join(rel),
        )
        .unwrap()
    }

    #[test]
    fn each_hold_ending_of_a_0_18_ledger_is_its_own_outcome() {
        let ev = fixture("pact-0.18/events.jsonl");
        let refs: Vec<&Event> = ev.events.iter().collect();
        let (held, f) = holds(&refs);
        let one = |k: &str| {
            let v: Vec<&Finding> = f.iter().filter(|f| f.kind == k).collect();
            assert_eq!(v.len(), 1, "{k}: {v:#?}");
            v[0]
        };
        let r = one("reclaimed-hold");
        assert_eq!(r.agent.as_deref(), Some("s1"));
        assert_eq!(r.counterpart.as_deref(), Some("orchestrator"));
        assert!(
            f.iter().all(|f| f.kind != "displaced-hold"),
            "a reclaim is not a steal"
        );
        // The reclaimed hold is closed: s1 held for milliseconds, not to the end.
        assert_eq!(held["s1"], 0);
        let x = one("expired-hold");
        let hold = &x.figures["hold"];
        assert_eq!(
            hold.value.as_ref().and_then(|v| v.as_f64()),
            Some(1.0),
            "the TTL, not the sweep"
        );
        assert_eq!(hold.kind, crate::friction::figure::Kind::Derived);
        let noticed = x.figures["noticed_after"]
            .value
            .as_ref()
            .unwrap()
            .as_f64()
            .unwrap();
        assert!((31.0..33.0).contains(&noticed), "{noticed}");
        assert_eq!(held["x1"], 1);
        let (_, w) = waits(&refs);
        let a = w.iter().find(|f| f.kind == "abandoned-wait").unwrap();
        assert_eq!(
            a.figures["holder_remaining"]
                .value
                .as_ref()
                .unwrap()
                .as_f64(),
            Some(2700.0)
        );
    }

    #[test]
    fn a_pre_0_11_expiry_and_refusal_say_what_they_do_not_know() {
        let ev = fixture("synthetic-0.10/events.jsonl");
        let refs: Vec<&Event> = ev.events.iter().collect();
        let (_, f) = holds(&refs);
        let x = f.iter().find(|f| f.kind == "expired-hold").unwrap();
        assert_eq!(
            x.figures["hold"].kind,
            crate::friction::figure::Kind::Estimated
        );
        assert!(x.figures["noticed_after"].value.is_none());
        let (_, w) = waits(&refs);
        let a = w.iter().find(|f| f.kind == "abandoned-wait").unwrap();
        assert!(
            a.figures["holder_remaining"].value.is_none(),
            "null, not zero"
        );
    }
}
