//! Handoffs as edges: who handed what to which bead, and what its receiver did
//! with it.
//!
//! `plan::analyse` records a handoff on the bead that SENT it (`handed_off`,
//! `handoff_fields`), which is what closure needs. Study Experiment D compares
//! structured and free-text handoffs, and its unit is the edge: a handoff sent
//! on `bead:<id>`, whether that bead's receiver read it, and how long after it
//! the receiver was first seen working. This module states those, from rows
//! pact records (the message, the `read` row, the receiver's first lease row),
//! and infers nothing it cannot point at.
//!
//! The receiver is the agent of the receiving bead's first ledger row. Another
//! agent reading the thread — an orchestrator relaying it into a spawn prompt —
//! is listed apart, because it is not the receiver reading it.

use chrono::{DateTime, Utc};
use serde::Serialize;

use super::plan::BeadRow;
use crate::pact_events::Event;
use crate::pact_messages::Message;

#[derive(Debug, Clone, Serialize)]
pub struct Handoff {
    /// The message's id in `.pact/messages.jsonl`, and its line.
    pub message: String,
    pub line: usize,
    pub at: DateTime<Utc>,
    /// The bead it hands findings on from (`handoff_from`), and who sent it.
    pub from_bead: String,
    pub from_agent: String,
    /// The bead whose thread it was posted in.
    pub to_bead: String,
    /// `structured` when it carries any of pact's four fields, else
    /// `free-text`. Presence only: recount never grades the text.
    pub form: &'static str,
    pub fields: Vec<&'static str>,
    /// The agent of the receiving bead's first ledger row; `null` when that
    /// bead has no row in the window (not started, or started elsewhere).
    pub receiver: Option<String>,
    /// The receiver's first recorded `read` of it: a `read` row naming the
    /// message, or naming the thread at or after it was sent. `null` means no
    /// such row was written — by a pact before 0.19, or by a read pact does not
    /// record (an MCP read, an inbox listing) — never "not read".
    pub read_at: Option<DateTime<Utc>>,
    pub sent_to_read_secs: Option<i64>,
    /// Other agents that recorded reading it, in order.
    pub also_read_by: Vec<String>,
    /// The receiving bead's first observed activity (its first ledger row).
    pub receiver_start: Option<DateTime<Utc>>,
    /// receiver_start − at, when the receiver started after it was sent.
    /// Observed activity, not useful work and not a dispatch delay: nothing
    /// records when the receiver was spawned or what it did first.
    pub sent_to_first_activity_secs: Option<i64>,
    /// The receiver's first row came before the handoff was sent, so the
    /// interval above does not exist: it started without it.
    pub started_before: bool,
}

/// Every `handoff` posted on the `bead:<id>` thread of a bead in the report,
/// in the order sent.
pub fn edges(messages: &[&Message], events: &[&Event], beads: &[BeadRow]) -> Vec<Handoff> {
    let mut out = Vec::new();
    for m in messages.iter().filter(|m| m.kind == "handoff") {
        let (Some(from), Some(to)) = (m.handoff_from.as_deref(), m.thread_bead()) else {
            continue;
        };
        let Some(row) = beads.iter().find(|b| b.bead == to) else {
            continue;
        };
        let receiver = row.agents.first().cloned();
        let thread = format!("bead:{to}");
        let reads: Vec<&&Event> = events
            .iter()
            .filter(|e| e.kind.as_deref() == Some("read") && e.at >= m.at)
            .filter(|e| {
                e.message_id.as_deref() == Some(m.id.as_str())
                    || e.thread.as_deref() == Some(thread.as_str())
            })
            .collect();
        let read_at = reads
            .iter()
            .filter(|e| Some(&e.agent) == receiver.as_ref())
            .map(|e| e.at)
            .min();
        let mut also_read_by: Vec<String> = Vec::new();
        for e in &reads {
            if Some(&e.agent) != receiver.as_ref() && !also_read_by.contains(&e.agent) {
                also_read_by.push(e.agent.clone());
            }
        }
        let after =
            |t: Option<DateTime<Utc>>| t.filter(|t| *t >= m.at).map(|t| (t - m.at).num_seconds());
        out.push(Handoff {
            message: m.id.clone(),
            line: m.line,
            at: m.at,
            from_bead: from.to_string(),
            from_agent: m.from.clone(),
            to_bead: to.to_string(),
            form: if m.handoff_fields.is_empty() {
                "free-text"
            } else {
                "structured"
            },
            fields: m.handoff_fields.clone(),
            receiver,
            read_at,
            sent_to_read_secs: after(read_at),
            also_read_by,
            receiver_start: row.start,
            sent_to_first_activity_secs: after(row.start),
            started_before: row.start.is_some_and(|s| s < m.at),
        });
    }
    out.sort_by_key(|h| (h.at, h.line));
    out
}

/// The digest's line: counts only, by form. Which form "worked better" is not
/// a question one run can answer (study Experiment D), so nothing here
/// compares them.
pub fn digest(edges: &[Handoff]) -> Option<String> {
    if edges.is_empty() {
        return None;
    }
    let n = edges.len();
    let structured = edges.iter().filter(|h| h.form == "structured").count();
    let read = edges.iter().filter(|h| h.read_at.is_some()).count();
    let after = edges
        .iter()
        .filter(|h| h.sent_to_first_activity_secs.is_some())
        .count();
    Some(format!(
        "handoffs: {n} ({structured} structured, {} free text) · read by the receiver {read} of {n} (no read row is unknown, not unread) · receiver first active after it {after} of {n}",
        n - structured
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::parse_ts;

    fn msg(fields: &[&'static str]) -> Message {
        Message {
            line: 1,
            id: "m1".into(),
            at: parse_ts("2026-12-10T17:05:45Z").unwrap(),
            from: "w-a".into(),
            to: Vec::new(),
            subject: String::new(),
            kind: "handoff".into(),
            about: Vec::new(),
            in_reply_to: None,
            thread: Some("bead:p-b".into()),
            handoff_from: Some("p-a".into()),
            handoff_fields: fields.to_vec(),
        }
    }

    fn read(line: usize, at: &str, agent: &str) -> Event {
        Event {
            line,
            at: parse_ts(at).unwrap(),
            agent: agent.into(),
            kind: Some("read".into()),
            thread: Some("bead:p-b".into()),
            ..Default::default()
        }
    }

    fn receiver(start: &str, agents: &[&str]) -> BeadRow {
        let mut row = BeadRow::default();
        row.bead = "p-b".into();
        row.start = Some(parse_ts(start).unwrap());
        row.agents = agents.iter().map(|a| a.to_string()).collect();
        row
    }

    /// Fleet run 2026-12-10-p2fleet, pact-r69 → pact-59j: the orchestrator
    /// read the thread first; the worker it spawned read it two seconds before
    /// its first lease. Only the worker's read is the receiver's.
    #[test]
    fn the_receivers_read_is_its_own_and_an_orchestrators_is_listed_apart() {
        let events = [
            read(10, "2026-12-10T17:05:52Z", "orch"),
            read(11, "2026-12-10T17:07:23Z", "w-b"),
        ];
        let refs: Vec<&Event> = events.iter().collect();
        let beads = [receiver("2026-12-10T17:07:25Z", &["w-b", "orch"])];
        let m = msg(&["state", "evidence", "remaining", "acceptance"]);
        let h = edges(&[&m], &refs, &beads);
        assert_eq!(h.len(), 1);
        let h = &h[0];
        assert_eq!(h.form, "structured");
        assert_eq!(h.receiver.as_deref(), Some("w-b"));
        assert_eq!(h.sent_to_read_secs, Some(98));
        assert_eq!(h.also_read_by, ["orch"]);
        assert_eq!(h.sent_to_first_activity_secs, Some(100));
        assert!(!h.started_before);
    }

    #[test]
    fn no_read_row_is_unknown_and_a_start_before_the_handoff_has_no_interval() {
        let beads = [receiver("2026-12-10T17:05:00Z", &["w-b"])];
        let m = msg(&[]);
        let h = edges(&[&m], &[], &beads);
        let h = &h[0];
        assert_eq!(h.form, "free-text");
        assert_eq!(h.read_at, None, "no row: unknown, never 'unread'");
        assert_eq!(h.sent_to_read_secs, None);
        assert!(h.started_before);
        assert_eq!(h.sent_to_first_activity_secs, None, "never negative");
    }

    #[test]
    fn a_read_before_the_handoff_was_sent_does_not_count() {
        let events = [read(10, "2026-12-10T17:05:00Z", "w-b")];
        let refs: Vec<&Event> = events.iter().collect();
        let beads = [receiver("2026-12-10T17:06:00Z", &["w-b"])];
        let m = msg(&[]);
        let h = &edges(&[&m], &refs, &beads)[0];
        assert_eq!(h.read_at, None);
    }
}
