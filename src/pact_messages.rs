//! A tolerant reader for pact's message store, `.pact/messages.jsonl`, and the
//! read receipts beside it in `.pact/read/<agent>.json`.
//!
//! Same contract as [`crate::pact_events`]: one-way, no pact crate, the fields
//! recount uses and every other one ignored, one bad line never fails the file.
//!
//! # Read receipts are evidence when present and silence when absent
//!
//! pact keeps read state per machine in `.pact/read/<agent>.json` — a map from
//! message id to the moment it was read — and its protocol says that directory
//! stays local. Some repositories commit it anyway (recount's own does); most do
//! not. So [`Receipts::status`] has three answers, not two: read at a time,
//! not read, and **unknown**. A recipient with no receipt file is unknown, never
//! "unread": counting the absence of a file as the absence of a read is exactly
//! the confident wrong answer this tool exists to avoid.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::Deserialize;

use crate::model::parse_ts;

/// One message, reduced to what the friction analysis reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    /// 1-based line in `.pact/messages.jsonl`.
    pub line: usize,
    pub id: String,
    pub at: DateTime<Utc>,
    pub from: String,
    pub to: Vec<String>,
    pub subject: String,
    /// `mail`, written by an agent; `watch-notice`, written by pact on a
    /// release to every subscriber of the path. Other values are kept verbatim.
    pub kind: String,
    /// The paths a message is about (`--to-owner-of`, watch notices).
    pub about: Vec<String>,
    pub in_reply_to: Option<String>,
    /// The thread it was posted in. pact threads handoffs as `bead:<id>`.
    pub thread: Option<String>,
    /// On a `handoff`: the bead it hands findings on from. A handoff is not a
    /// close: it is optional and may come before, after or without `bd close`.
    pub handoff_from: Option<String>,
    /// On a `handoff`: which of pact's optional structured fields it carries,
    /// in [`HANDOFF_FIELDS`] order. Presence only: recount never grades the
    /// text, so an empty list is a free-text handoff, not a poor one.
    pub handoff_fields: Vec<&'static str>,
}

/// pact's optional structured handoff fields (`--state`, `--evidence`,
/// `--remaining`, `--accept`), as `handoff_<name>` on the message row.
pub const HANDOFF_FIELDS: [&str; 4] = ["state", "evidence", "remaining", "acceptance"];

impl Message {
    /// The bead a `bead:<id>` thread is about, if it is one.
    pub fn thread_bead(&self) -> Option<&str> {
        self.thread.as_deref()?.strip_prefix("bead:")
    }

    /// Written by pact on an agent's behalf, not by the agent.
    pub fn is_notice(&self) -> bool {
        self.kind == "watch-notice"
    }
}

#[derive(Deserialize)]
struct Row {
    id: String,
    at: String,
    from: String,
    #[serde(default)]
    to: Vec<String>,
    #[serde(default)]
    subject: String,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    about: Vec<String>,
    #[serde(default)]
    in_reply_to: Option<String>,
    #[serde(default)]
    thread: Option<String>,
    #[serde(default)]
    handoff_from: Option<String>,
    #[serde(default)]
    handoff_state: Option<String>,
    #[serde(default)]
    handoff_evidence: Option<String>,
    #[serde(default)]
    handoff_remaining: Option<String>,
    #[serde(default)]
    handoff_acceptance: Option<String>,
}

/// The store, plus how many lines it could not read.
#[derive(Debug, Clone, Default)]
pub struct Messages {
    pub messages: Vec<Message>,
    pub parse_failures: usize,
    /// Whether `.pact/messages.jsonl` exists at all. A repository with no
    /// store sent no message through pact — or used a pact too old to have one.
    pub present: bool,
}

pub fn messages_path(repo: &Path) -> PathBuf {
    repo.join(".pact").join("messages.jsonl")
}

/// Every message, in file order. A missing store is an empty one; an
/// unreadable line is counted, never fatal.
pub fn read(path: &Path) -> Messages {
    let Ok(text) = fs::read(path) else {
        return Messages::default();
    };
    let text = String::from_utf8_lossy(&text);
    let mut out = Messages {
        present: true,
        ..Messages::default()
    };
    for (i, raw) in text.lines().enumerate() {
        if raw.trim().is_empty() {
            continue;
        }
        let parsed = serde_json::from_str::<Row>(raw)
            .ok()
            .and_then(|r| Some((parse_ts(&r.at).ok()?, r)));
        match parsed {
            Some((at, r)) => out.messages.push(Message {
                line: i + 1,
                id: r.id,
                at,
                from: r.from,
                to: r.to,
                subject: r.subject,
                kind: r.kind.unwrap_or_else(|| "mail".to_string()),
                about: r.about,
                in_reply_to: r.in_reply_to,
                thread: r.thread,
                handoff_fields: HANDOFF_FIELDS
                    .into_iter()
                    .zip([
                        &r.handoff_state,
                        &r.handoff_evidence,
                        &r.handoff_remaining,
                        &r.handoff_acceptance,
                    ])
                    .filter(|(_, v)| v.as_deref().is_some_and(|v| !v.trim().is_empty()))
                    .map(|(k, _)| k)
                    .collect(),
                handoff_from: r.handoff_from,
            }),
            None => out.parse_failures += 1,
        }
    }
    out
}

/// What a receipt says about one message for one recipient.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadStatus {
    Read(DateTime<Utc>),
    /// The recipient's receipt file exists and does not list the message.
    NotRead,
    /// No receipt file for that recipient: nothing is known either way.
    Unknown,
}

#[derive(Debug, Clone, Default)]
pub struct Receipts {
    /// Recipient → message id → when it was read. A recipient absent from the
    /// map has no receipt file.
    by_agent: BTreeMap<String, HashMap<String, DateTime<Utc>>>,
    /// (reader, message id) → first read, from the ledger's `read` rows (pact
    /// Phase 2). A row proves one read, and its absence proves nothing, so it
    /// can turn `Unknown` or a receipt file's silence into `Read`, and never
    /// anything into `NotRead`.
    ledger: HashMap<(String, String), DateTime<Utc>>,
}

#[derive(Deserialize)]
struct ReceiptFile {
    #[serde(default)]
    read: HashMap<String, String>,
}

impl Receipts {
    /// Every `.pact/read/<agent>.json` under `repo`. An unreadable file counts
    /// as absent — unknown — rather than as a recipient who read nothing.
    pub fn read(repo: &Path) -> Receipts {
        let mut out = Receipts::default();
        let Ok(dir) = fs::read_dir(repo.join(".pact").join("read")) else {
            return out;
        };
        for entry in dir.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let Some(agent) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let Some(file) = fs::read(&path)
                .ok()
                .and_then(|b| serde_json::from_slice::<ReceiptFile>(&b).ok())
            else {
                continue;
            };
            let read = file
                .read
                .into_iter()
                .filter_map(|(id, at)| Some((id, parse_ts(&at).ok()?)))
                .collect();
            out.by_agent.insert(agent.to_string(), read);
        }
        out
    }

    pub fn is_empty(&self) -> bool {
        self.by_agent.is_empty()
    }

    /// Fold in the ledger's `read` rows. A row from `msg read` names its
    /// message; one from `msg thread` names only the thread, and pact marked
    /// every message then in it read, so each of those sent at or before the
    /// row is credited.
    pub fn add_ledger_reads<'a>(
        &mut self,
        events: impl IntoIterator<Item = &'a crate::pact_events::Event>,
        messages: &[Message],
    ) {
        for e in events {
            if e.kind.as_deref() != Some("read") {
                continue;
            }
            let ids: Vec<&str> = match (&e.message_id, &e.thread) {
                (Some(id), _) => vec![id.as_str()],
                (None, Some(t)) => messages
                    .iter()
                    .filter(|m| m.thread.as_deref() == Some(t.as_str()) && m.at <= e.at)
                    .map(|m| m.id.as_str())
                    .collect(),
                (None, None) => Vec::new(),
            };
            for id in ids {
                let at = self
                    .ledger
                    .entry((e.agent.clone(), id.to_string()))
                    .or_insert(e.at);
                *at = (*at).min(e.at);
            }
        }
    }

    /// A receipt or a recorded `read` row proves a read, whichever is earlier.
    /// Only a receipt file that exists and lacks the message says "not read";
    /// no file and no row is unknown.
    pub fn status(&self, recipient: &str, message: &str) -> ReadStatus {
        let receipt = self.by_agent.get(recipient).map(|r| r.get(message));
        let row = self
            .ledger
            .get(&(recipient.to_string(), message.to_string()));
        match (receipt, row) {
            (Some(Some(a)), Some(b)) => ReadStatus::Read((*a).min(*b)),
            (Some(Some(a)), None) | (_, Some(a)) => ReadStatus::Read(*a),
            (Some(None), None) => ReadStatus::NotRead,
            (None, None) => ReadStatus::Unknown,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_store_reads_tolerantly_and_defaults_the_kind() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("messages.jsonl");
        fs::write(
            &path,
            concat!(
                r#"{"id":"m1","at":"2026-08-19T07:26:14Z","from":"a","to":["b"],"subject":"s","kind":"mail"}"#,
                "\n",
                "not json\n\n",
                r#"{"id":"m2","at":"2026-08-19T07:27:00Z","from":"pact","to":["c"],"subject":"x changed","kind":"watch-notice","about":["src/x.rs"],"unknown":1}"#,
                "\n",
                r#"{"id":"m3","at":"2026-08-19T07:28:00Z","from":"a","to":["b"]}"#,
                "\n",
            ),
        )
        .unwrap();
        let m = read(&path);
        assert!(m.present);
        assert_eq!(m.parse_failures, 1);
        assert_eq!(m.messages.len(), 3);
        assert!(m.messages[1].is_notice());
        assert_eq!(m.messages[1].about, ["src/x.rs"]);
        assert_eq!(
            m.messages[2].kind, "mail",
            "an old row with no kind is mail"
        );
        assert_eq!(m.messages[2].line, 5);
        assert!(!read(&dir.path().join("absent.jsonl")).present);
    }

    #[test]
    fn a_handoff_reports_which_structured_fields_it_carries() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("messages.jsonl");
        fs::write(
            &path,
            concat!(
                r#"{"id":"m1","at":"2026-12-10T09:00:00Z","from":"a","to":["b"],"kind":"handoff","thread":"bead:b","handoff_from":"a","handoff_state":"done","handoff_acceptance":"cargo test","handoff_remaining":"  "}"#,
                "\n",
                r#"{"id":"m2","at":"2026-12-10T09:01:00Z","from":"a","to":["b"],"kind":"handoff","thread":"bead:b","handoff_from":"a"}"#,
                "\n",
            ),
        )
        .unwrap();
        let m = read(&path).messages;
        // A blank field is not a field; order follows HANDOFF_FIELDS.
        assert_eq!(m[0].handoff_fields, ["state", "acceptance"]);
        assert!(m[1].handoff_fields.is_empty());
    }

    #[test]
    fn a_thread_read_credits_its_messages_and_a_recorded_read_beats_a_silent_receipt() {
        use crate::pact_events::Event;
        let ts = |s: &str| parse_ts(s).unwrap();
        let msg = |id: &str, at: &str, thread: &str| Message {
            line: 1,
            id: id.into(),
            at: ts(at),
            from: "a".into(),
            to: vec![],
            subject: String::new(),
            kind: "handoff".into(),
            about: vec![],
            in_reply_to: None,
            thread: Some(thread.into()),
            handoff_from: Some("a".into()),
            handoff_fields: vec![],
        };
        let messages = [
            msg("h1", "2026-12-10T09:00:00Z", "bead:b"),
            msg("h2", "2026-12-10T09:30:00Z", "bead:b"),
            msg("o1", "2026-12-10T09:00:00Z", "bead:c"),
        ];
        let read = Event {
            at: ts("2026-12-10T09:10:00Z"),
            agent: "b".into(),
            kind: Some("read".into()),
            thread: Some("bead:b".into()),
            count: Some(1),
            ..Event::default()
        };
        let dir = tempfile::tempdir().unwrap();
        let rd = dir.path().join(".pact").join("read");
        fs::create_dir_all(&rd).unwrap();
        // b's receipt file on this machine knows nothing of h1.
        fs::write(rd.join("b.json"), r#"{"read":{}}"#).unwrap();
        let mut r = Receipts::read(dir.path());
        r.add_ledger_reads([&read], &messages);
        assert_eq!(r.status("b", "h1"), ReadStatus::Read(read.at));
        assert_eq!(
            r.status("b", "h2"),
            ReadStatus::NotRead,
            "sent after the read"
        );
        assert_eq!(r.status("b", "o1"), ReadStatus::NotRead, "another thread");
        assert_eq!(r.status("z", "h1"), ReadStatus::Unknown);
    }

    #[test]
    fn a_missing_receipt_is_unknown_never_unread() {
        let dir = tempfile::tempdir().unwrap();
        let read_dir = dir.path().join(".pact").join("read");
        fs::create_dir_all(&read_dir).unwrap();
        fs::write(
            read_dir.join("b.json"),
            r#"{"read":{"m1":"2026-08-19T07:40:05Z"}}"#,
        )
        .unwrap();
        fs::write(read_dir.join("broken.json"), "{").unwrap();
        let r = Receipts::read(dir.path());
        assert!(matches!(r.status("b", "m1"), ReadStatus::Read(_)));
        assert_eq!(r.status("b", "m2"), ReadStatus::NotRead);
        assert_eq!(r.status("c", "m1"), ReadStatus::Unknown);
        assert_eq!(
            r.status("broken", "m1"),
            ReadStatus::Unknown,
            "an unreadable receipt says nothing"
        );
        assert!(Receipts::read(&dir.path().join("none")).is_empty());
    }
}
