//! A tolerant reader for bd's `.beads/interactions.jsonl`: when each bead was
//! closed in the tracker.
//!
//! bd writes this export only while its audit trail is on (`BD_AUDIT_ENABLED=1`
//! in the environment bd runs in, or `bd config set audit.enabled true`), and
//! it is off by default, so an absent file is the normal case. The rule is the
//! one pact's `beads::closed_at` applies: a row whose `extra.field` is `status`
//! and `extra.new_value` is `closed`, keyed by `issue_id`, dated by
//! `created_at`, the last one winning. Anything else — another kind, another
//! field, a malformed line — is skipped, never an error.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::Deserialize;

use crate::model::parse_ts;

pub fn interactions_path(repo: &Path) -> PathBuf {
    repo.join(".beads").join("interactions.jsonl")
}

/// What the export said.
#[derive(Debug, Default)]
pub struct Closes {
    /// The file existed and was read.
    pub present: bool,
    /// bead → when it was last closed.
    pub closed: BTreeMap<String, DateTime<Utc>>,
    /// The latest `created_at` of any row read, a close or not: how far the
    /// export reaches. It cannot rule out a close for a bead that started
    /// after it, which is what a committed but no longer updated export is.
    pub last: Option<DateTime<Utc>>,
    /// Lines that did not parse.
    pub malformed: usize,
}

#[derive(Deserialize)]
struct Row {
    created_at: String,
    issue_id: String,
    #[serde(default)]
    extra: Option<Extra>,
}

#[derive(Deserialize)]
struct Extra {
    #[serde(default)]
    field: Option<String>,
    #[serde(default)]
    new_value: Option<serde_json::Value>,
}

pub fn read(path: &Path) -> Closes {
    let Ok(bytes) = std::fs::read(path) else {
        return Closes::default();
    };
    let mut out = Closes {
        present: true,
        ..Closes::default()
    };
    for line in String::from_utf8_lossy(&bytes).lines() {
        if line.trim().is_empty() {
            continue;
        }
        let Ok(row) = serde_json::from_str::<Row>(line) else {
            out.malformed += 1;
            continue;
        };
        if let Ok(at) = parse_ts(&row.created_at) {
            out.last = out.last.max(Some(at));
        }
        let Some(x) = row.extra else { continue };
        if x.field.as_deref() != Some("status")
            || x.new_value.as_ref().and_then(|v| v.as_str()) != Some("closed")
        {
            continue;
        }
        let Ok(at) = parse_ts(&row.created_at) else {
            out.malformed += 1;
            continue;
        };
        // Last one wins, as pact reads it: a reopened and re-closed bead was
        // closed when it was closed for the last time.
        out.closed.insert(row.issue_id, at);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_closes_skips_everything_else_and_tolerates_bad_lines() {
        let c = read(
            &Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures4/pact-0.18/beads/interactions.jsonl"),
        );
        assert!(c.present);
        assert_eq!(c.malformed, 1);
        assert_eq!(c.closed.keys().collect::<Vec<_>>(), ["fx-alp", "fx-gam"]);
        assert!(
            c.last >= c.closed.values().max().copied(),
            "the export reaches at least to its last close"
        );
    }

    #[test]
    fn the_last_close_wins_and_a_missing_file_is_no_data() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("i.jsonl");
        std::fs::write(
            &p,
            concat!(
                r#"{"created_at":"2026-01-01T00:00:00Z","issue_id":"x-abc","extra":{"field":"status","new_value":"closed"}}"#, "\n",
                r#"{"created_at":"2026-01-02T00:00:00Z","issue_id":"x-abc","extra":{"field":"status","new_value":"open"}}"#, "\n",
                r#"{"created_at":"2026-01-03T00:00:00Z","issue_id":"x-abc","extra":{"field":"status","new_value":"closed"}}"#, "\n",
            ),
        )
        .unwrap();
        let c = read(&p);
        assert_eq!(c.closed["x-abc"].to_rfc3339(), "2026-01-03T00:00:00+00:00");
        let none = read(&dir.path().join("absent"));
        assert!(!none.present && none.closed.is_empty());
    }
}
