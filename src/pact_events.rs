//! A tolerant reader for `.pact/events.jsonl`.
//!
//! The dependency is one-way. recount reads pact's ledger; pact never learns
//! recount exists. That means no pact crate, no shared schema type, no version
//! negotiation — just JSON lines with the five fields the join needs, and
//! every other field ignored.
//!
//! # `chain_hash` is ignored, on purpose
//!
//! Each event carries a `chain_hash` linking it to its predecessor. recount
//! does not verify it. Verifying it would make recount a second pact: it would
//! need pact's hashing rules, would have to track them across pact versions,
//! and would start failing audits for ledger-integrity reasons that are pact's
//! job to report. recount's job is testimony, not custody. A tampered ledger
//! produces wrong testimony, and that is pact's alarm to raise.
//!
//! # The 0.11.0 attribution chain is five `Option`s, forever
//!
//! pact 0.11.0 began stamping `harness`, `model`, `harness_session`,
//! `harness_subagent` and `branch` on every event it writes: the chain that
//! turns "agent `pactevents` took a lease" into "this transcript, in this
//! session, on this branch". It is what lets the join stop guessing. Every one
//! of the five is `Option` here, and that is the load-bearing decision of this
//! module.
//!
//! Not because pact might omit them — because most of the ledger predates
//! them. This repo's own ledger is the case in point: its first rows were
//! written by pact 0.10.7 during recount's 0.0.1 birth and carry none of the
//! five, and no later pact version can go back and key them. If this reader
//! tightened the five to required fields, recount would lose the ability to
//! audit its own history — which is the entire tool. A reader that refuses the
//! pre-contract era is a reader that refuses the incident it was built for.
//!
//! The five are also independently optional, not one all-or-nothing block: a
//! 0.11.0 row written by a top-level agent carries `harness`, `model`,
//! `harness_session` and `branch` but no `harness_subagent`, because there is
//! no subagent transcript to name. Consumers must test the field they need,
//! never `harness.is_some()` as a proxy for the rest.
//!
//! One clause on `model`: it is DECLARED by whoever spawned the agent (the
//! `PACT_MODEL` environment variable), not observed by pact. It records an
//! intent, and a session transcript records what actually answered. Treating
//! it as ground truth is a bug; comparing the two is a feature, and lives
//! elsewhere.
//!
//! # Line addressing is 1-based
//!
//! `explain --event-line N` means "the Nth line of the file", the number `sed
//! -n Np` and every editor agree on. Unparseable lines still consume their
//! number: line 7 is line 7 whether or not it parsed, otherwise `--event-line`
//! would silently shift under a corrupt ledger. Bad lines are counted in
//! [`Events::parse_failures`] and skipped.
//!
//! # A missing ledger is empty, not an error
//!
//! `read` on a path that does not exist returns an empty [`Events`], because
//! "pact has never run here" is a normal input, not a failure: recount is run
//! from repos that have no `.pact/` at all, and the spec's calm-degradation
//! obligation would otherwise be re-implemented as a `NotFound` match in every
//! caller. Only a file that exists and cannot be read is an `Err`. A caller
//! that needs the distinction — `doctor`'s "events present?" — asks the
//! filesystem: `events_path(repo).exists()`. Everything else can treat "no
//! ledger" and "empty ledger" the same, which is what they are.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::model::parse_ts;

/// One ledger entry, reduced to the fields the join uses.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Event {
    /// 1-based line number in `.pact/events.jsonl`.
    pub line: usize,
    /// When pact recorded it.
    pub at: DateTime<Utc>,
    /// The fleet identity that acted. The join's `--agent`.
    pub agent: String,
    /// The repo-relative path the event is about, when it is about one.
    pub path: Option<String>,
    /// The worktree name the agent acted from — the first link in the
    /// topological join chain `invoked_from -> worktree path -> session cwd`.
    pub invoked_from: Option<String>,
    /// Free text pact attached, shown in `explain`'s digest.
    pub detail: Option<String>,
    /// The coding-agent harness that ran the agent (`"claude-code"`). `None`
    /// before pact 0.11.0.
    pub harness: Option<String>,
    /// The model the spawner DECLARED via `PACT_MODEL` — an intent, not an
    /// observation. `None` before pact 0.11.0, or when nobody declared one.
    pub model: Option<String>,
    /// The harness session the agent ran in — with [`Self::harness`], the key
    /// that names a transcript file without going through cwd at all.
    pub harness_session: Option<String>,
    /// The subagent transcript inside that session. `None` even on 0.11.0 rows
    /// when a top-level agent wrote them: there is no subagent to name.
    pub harness_subagent: Option<String>,
    /// The git branch the agent acted on, as pact saw it.
    pub branch: Option<String>,
    /// What happened: `acquired`, `released`, `refused`, `expired`, … The
    /// join never reads it; `friction` does, to reconstruct holds and waits.
    /// `None` only on a row that does not say, which pact never writes.
    pub kind: Option<String>,
    /// `kind: "refused"` (and pact's other displacement rows): the agent that
    /// held the path at that moment.
    pub holder: Option<String>,
    /// The TTL in seconds of the lease an `acquired`/`renewed` row is about.
    /// `None` on rows written before pact recorded it.
    pub ttl_secs: Option<u64>,
    /// The bead pact parsed out of the lease note when it wrote the row
    /// (pact 0.12+). `friction` keys plan, wave and handoff analysis on it;
    /// the join keeps its own reading of the note (see `docs/install.md`).
    pub bead: Option<String>,
    /// The linked worktree the row was written from, as pact named it. Unlike
    /// `agent`, it still tells two worktrees apart when an orchestrator acts
    /// for its sub-agents under one identity.
    pub worktree: Option<String>,
    // pact 0.18.0 fields. Each is `None` (or empty) on a row that does not
    // carry it, which is every row an older pact wrote: absent, never zero.
    /// `kind: "merged"`: `verified`, `landed-on-red`, `unverified`,
    /// `reverted`, `revert-failed` or `already-up-to-date`.
    pub verdict: Option<String>,
    /// `kind: "merged"`: how long the `--verify` command ran.
    pub verify_secs: Option<f64>,
    /// `kind: "merged"`: each branch in the merge, with the bead pact resolved
    /// for it when it could.
    pub merged: Vec<MergedBranch>,
    /// `kind: "merged"`: the commits the merge wrote on the target.
    pub merge_commits: Vec<String>,
    /// `kind: "reclaimed"`: the holder whose live lease a sweep took back.
    pub displaced: Option<String>,
    /// `kind: "expired"`: who collected the lapsed lock, when pact says.
    pub collected_from: Option<String>,
    /// `kind: "refused"`: the holder's remaining TTL at the refusal.
    pub holder_remaining_secs: Option<i64>,
    /// `kind: "context"`: the key and value `pact context set` recorded.
    pub context_key: Option<String>,
    pub context_value: Option<String>,
    /// The commit the working tree was at when the row was written.
    pub head: Option<String>,
    /// The hash of the leased file's content at release.
    pub content_hash: Option<String>,
    /// The pact that wrote the row.
    pub pact_version: Option<String>,
    // pact Phase 2 fields (docs/audit.md, "Row identity…"). Absent on every
    // row an older pact wrote; recount then falls back to its inference.
    /// The row's durable id: survives a trim, where `line` does not.
    pub id: Option<String>,
    /// The `id` of the row that made this one happen, written only by the
    /// process that knew it (D13): `stolen` → `expired` on a takeover,
    /// `waited` → the `acquired` that ended it, and a few more. A recorded
    /// edge; recount prefers it to its own inference and never writes one.
    pub cause: Option<String>,
    /// The workflow and the try at the bead, as the spawner declared them.
    pub run: Option<String>,
    pub attempt: Option<u32>,
    /// `kind: "expired"`: when the lease ran out (`at` is the sweep).
    pub expired_at: Option<String>,
    /// `kind: "refused"`/`"waited"`: the bead the holder's note names.
    pub holder_bead: Option<String>,
    /// `kind: "merged"`: the program `--verify` ran.
    pub verify_command: Option<String>,
    /// `kind: "waited"`: how long one `--wait` took, and how it ended.
    pub wait_secs: Option<f64>,
    pub outcome: Option<String>,
    /// `kind: "read"`: the thread or message first opened.
    pub thread: Option<String>,
    pub message_id: Option<String>,
    /// `kind: "read"`: messages newly read; `kind: "left"`: leases released.
    pub count: Option<usize>,
    /// `kind: "left"`: unread mail as the agent left.
    pub unread: Option<usize>,
}

/// One branch of a `merged` row.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergedBranch {
    pub branch: String,
    #[serde(default)]
    pub bead: Option<String>,
}

/// A whole ledger, plus what it cost to read.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Events {
    pub events: Vec<Event>,
    /// Lines that did not parse. Counted, never fatal.
    pub parse_failures: usize,
    /// Total lines seen, so an out-of-range `--event-line` can say how many
    /// there were.
    pub line_count: usize,
}

impl Events {
    /// The event on 1-based line `n`.
    ///
    /// Out of range, or a line that did not parse, is an error naming the line
    /// count — never a panic and never a silent neighbour.
    pub fn line(&self, n: usize) -> Result<&Event> {
        if n == 0 || n > self.line_count {
            bail!(
                "no event on line {n}: lines are 1-based and the ledger has {}",
                self.line_count
            );
        }
        // Events are pushed in file order, so the line numbers are sorted.
        self.events
            .binary_search_by_key(&n, |e| e.line)
            .map(|i| &self.events[i])
            .map_err(|_| anyhow!("line {n} of {} did not parse as an event", self.line_count))
    }

    /// The event whose recorded `id` is `id` (a unique prefix of 6+ characters
    /// also matches). Rows written before pact stamped ids have none and can
    /// only be reached by line.
    pub fn by_id(&self, id: &str) -> Result<&Event> {
        if id.len() < 6 {
            bail!("an event id prefix needs at least 6 characters, got {id:?}");
        }
        // pact writes ids in lowercase hex; a pasted uppercase one is the same id.
        let id = &id.to_ascii_lowercase();
        let hits: Vec<&Event> = self
            .events
            .iter()
            .filter(|e| e.id.as_deref().is_some_and(|x| x.starts_with(id)))
            .collect();
        match hits.as_slice() {
            [one] => Ok(one),
            [] => bail!(
                "no event with id {id}: {} of {} rows carry an id",
                self.events.iter().filter(|e| e.id.is_some()).count(),
                self.events.len()
            ),
            // A union merge can bring one row in twice: same id, same row.
            [first, rest @ ..] if rest.iter().all(|e| e.id == first.id) => Ok(first),
            _ => bail!("id {id} matches {} rows; give more of it", hits.len()),
        }
    }

    /// Every distinct agent the ledger records writing a SESSION-ONLY row — a
    /// `harness_session` with no `harness_subagent` — under `session`, sorted.
    ///
    /// The keyed tier needs this because a session-only row cannot prove a
    /// top-level agent wrote it: a subagent inherits its parent's session id,
    /// so one that never resolved its own transcript id writes a row shaped
    /// exactly like the parent's. One name here is consistent with the row
    /// being an identity; two or more mean the ledger has attributed one
    /// transcript to several agents, and [`crate::join`] answers such a row as
    /// a lead rather than an identity.
    pub fn session_only_agents(&self, session: &str) -> Vec<&str> {
        let agents: BTreeSet<&str> = self
            .events
            .iter()
            .filter(|e| e.harness_subagent.is_none())
            .filter(|e| e.harness_session.as_deref() == Some(session))
            .map(|e| e.agent.as_str())
            .collect();
        agents.into_iter().collect()
    }
}

/// `<repo>/.pact/events.jsonl`. Existence is not checked: a repo pact has
/// never run in is a normal input, and `doctor` reports the absence.
pub fn events_path(repo: &Path) -> PathBuf {
    repo.join(".pact").join("events.jsonl")
}

/// Read a ledger. A missing file is an empty [`Events`], not an error — the
/// spec's calm degradation applies to "events but NO sessions" and to no
/// events at all.
pub fn read(path: &Path) -> Result<Events> {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Events::default()),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    // Lossy, not strict: a ledger truncated mid-codepoint must cost one line,
    // not the whole file. `str::lines` then handles CRLF and the trailing
    // newline, so `line_count` is exactly what `wc -l` and `sed -n Np` see.
    let text = String::from_utf8_lossy(&bytes);
    let mut out = Events::default();
    for (i, raw) in text.lines().enumerate() {
        // Every physical line consumes a number, parsed or not, so
        // `--event-line N` keeps pointing at the same row of the file.
        let line = i + 1;
        out.line_count = line;
        match parse_line(raw, line) {
            Ok(event) => out.events.push(event),
            Err(_) => out.parse_failures += 1,
        }
    }
    Ok(out)
}

/// The subset of the ledger row recount reads. Every other field pact writes
/// — `scope`, `protocol_hash`, `chain_hash`, and whatever the version after
/// 0.18.0 adds — is dropped here by
/// serde's default of ignoring unknown fields. That default IS the tolerance
/// contract: a new pact field must never turn into a parse failure.
#[derive(Deserialize)]
struct Row {
    at: String,
    agent: String,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    invoked_from: Option<String>,
    #[serde(default)]
    detail: Option<String>,
    // The 0.11.0 attribution chain. `default` is what makes a pre-0.11.0
    // ledger — including this repo's own first rows — still a ledger.
    #[serde(default)]
    harness: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    harness_session: Option<String>,
    #[serde(default)]
    harness_subagent: Option<String>,
    #[serde(default)]
    branch: Option<String>,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    holder: Option<String>,
    #[serde(default)]
    ttl_secs: Option<u64>,
    #[serde(default)]
    bead: Option<String>,
    #[serde(default)]
    worktree: Option<String>,
    #[serde(default)]
    verdict: Option<String>,
    #[serde(default)]
    verify_secs: Option<f64>,
    #[serde(default)]
    merged: Vec<MergedBranch>,
    #[serde(default)]
    merge_commits: Vec<String>,
    #[serde(default)]
    displaced: Option<String>,
    #[serde(default)]
    collected_from: Option<String>,
    #[serde(default)]
    holder_remaining_secs: Option<i64>,
    #[serde(default)]
    context_key: Option<String>,
    #[serde(default)]
    context_value: Option<String>,
    #[serde(default)]
    head: Option<String>,
    #[serde(default)]
    content_hash: Option<String>,
    #[serde(default)]
    pact_version: Option<String>,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    cause: Option<String>,
    #[serde(default)]
    run: Option<String>,
    #[serde(default)]
    attempt: Option<u32>,
    #[serde(default)]
    expired_at: Option<String>,
    #[serde(default)]
    holder_bead: Option<String>,
    #[serde(default)]
    verify_command: Option<String>,
    #[serde(default)]
    wait_secs: Option<f64>,
    #[serde(default)]
    outcome: Option<String>,
    #[serde(default)]
    thread: Option<String>,
    #[serde(default)]
    message_id: Option<String>,
    #[serde(default)]
    count: Option<usize>,
    #[serde(default)]
    unread: Option<usize>,
}

fn parse_line(raw: &str, line: usize) -> Result<Event> {
    let row: Row = serde_json::from_str(raw)?;
    let holder = row.holder.or_else(|| match row.kind.as_deref() {
        Some("refused") => holder_from_detail(row.detail.as_deref()?),
        _ => None,
    });
    Ok(Event {
        line,
        at: parse_ts(&row.at)?,
        agent: row.agent,
        path: row.path,
        invoked_from: row.invoked_from,
        detail: row.detail,
        harness: row.harness,
        model: row.model,
        harness_session: row.harness_session,
        harness_subagent: row.harness_subagent,
        branch: row.branch,
        kind: row.kind,
        holder,
        ttl_secs: row.ttl_secs,
        bead: row.bead,
        worktree: row.worktree,
        verdict: row.verdict,
        verify_secs: row.verify_secs,
        merged: row.merged,
        merge_commits: row.merge_commits,
        displaced: row.displaced,
        collected_from: row.collected_from,
        holder_remaining_secs: row.holder_remaining_secs,
        context_key: row.context_key,
        context_value: row.context_value,
        head: row.head,
        content_hash: row.content_hash,
        pact_version: row.pact_version,
        id: row.id,
        cause: row.cause,
        run: row.run,
        attempt: row.attempt,
        expired_at: row.expired_at,
        holder_bead: row.holder_bead,
        verify_command: row.verify_command,
        wait_secs: row.wait_secs,
        outcome: row.outcome,
        thread: row.thread,
        message_id: row.message_id,
        count: row.count,
        unread: row.unread,
    })
}

/// The holder named in a refusal's note, for ledgers whose refused rows carry
/// no `holder` field. pact writes both `held by <agent> [harness, model] on
/// branch …` and `lease on <path> is held by <agent> from worktree …`; the
/// agent is the token after `held by`, up to whitespace, `,` or `[`.
fn holder_from_detail(detail: &str) -> Option<String> {
    let (_, rest) = detail.split_once("held by ")?;
    let name: String = rest
        .chars()
        .take_while(|c| !c.is_whitespace() && *c != ',' && *c != '[')
        .collect();
    (!name.is_empty()).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_without_a_holder_field_names_it_from_the_note() {
        assert_eq!(
            holder_from_detail("held by peer-7 [claude-code, sonnet] on branch wt/x (44m51s left)")
                .as_deref(),
            Some("peer-7")
        );
        assert_eq!(
            holder_from_detail("lease on README.md is held by orch from worktree t45, and you are orch in worktree t37").as_deref(),
            Some("orch")
        );
        assert_eq!(holder_from_detail("refused"), None);
        let e = parse_line(
            r#"{"at":"2026-12-08T08:00:00Z","agent":"a","kind":"refused","path":"p","detail":"held by b on branch wt/b"}"#,
            1,
        )
        .unwrap();
        assert_eq!(e.holder.as_deref(), Some("b"));
        let e = parse_line(
            r#"{"at":"2026-12-08T08:00:00Z","agent":"a","kind":"refused","path":"p","holder":"c","detail":"held by b"}"#,
            1,
        )
        .unwrap();
        assert_eq!(
            e.holder.as_deref(),
            Some("c"),
            "the field wins over the note"
        );
    }

    fn fixture(rel: &str) -> Events {
        read(
            &Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures4")
                .join(rel),
        )
        .unwrap()
    }

    #[test]
    fn a_pact_0_18_ledger_keeps_every_field_the_analysis_reads() {
        let ev = fixture("pact-0.18/events.jsonl");
        assert_eq!(
            (ev.parse_failures, ev.line_count, ev.events.len()),
            (0, 29, 29)
        );
        assert!(ev
            .events
            .iter()
            .all(|e| e.pact_version.as_deref() == Some("0.18.0")));
        let m = ev.line(12).unwrap();
        assert_eq!(m.verdict.as_deref(), Some("verified"));
        assert_eq!(m.verify_secs, Some(0.001));
        assert_eq!(m.merged[0].branch, "wt/fx-alp");
        assert_eq!(m.merged[0].bead.as_deref(), Some("fx-alp"));
        assert_eq!(m.merge_commits.len(), 1);
        assert_eq!(
            ev.line(15).unwrap().merged[0].bead.as_deref(),
            Some("fx-eps")
        );
        assert_eq!(
            ev.line(20).unwrap().verify_secs,
            None,
            "unverified: absent, not zero"
        );
        assert!(ev.line(29).unwrap().merge_commits.is_empty(), "reverted");
        assert_eq!(ev.line(25).unwrap().displaced.as_deref(), Some("s1"));
        assert_eq!(ev.line(7).unwrap().holder_remaining_secs, Some(2700));
        let c = ev.line(26).unwrap();
        assert_eq!(
            (c.context_key.as_deref(), c.context_value.as_deref()),
            (Some("fleet-state"), Some("paused"))
        );
        let r = ev.line(5).unwrap();
        assert!(r.head.is_some() && r.content_hash.is_some());
        // pact 0.18 does not stamp who collected an expiry on this path.
        assert_eq!(ev.line(23).unwrap().collected_from, None);
    }

    #[test]
    fn a_pre_0_11_row_carries_none_of_the_0_18_fields() {
        let ev = fixture("synthetic-0.10/events.jsonl");
        assert_eq!(ev.parse_failures, 0);
        for e in &ev.events {
            assert_eq!(e.pact_version, None);
            assert_eq!(e.verdict, None);
            assert_eq!(e.holder_remaining_secs, None);
            assert_eq!(e.ttl_secs, None);
            assert!(e.merged.is_empty());
        }
        assert_eq!(ev.line(2).unwrap().holder.as_deref(), Some("old-a"));
    }

    /// This repo's own ledger. It grows while the fleet runs, so every
    /// assertion here is a property, never a count.
    fn real_ledger() -> Events {
        read(&events_path(Path::new(env!("CARGO_MANIFEST_DIR")))).unwrap()
    }

    #[test]
    fn reads_this_repos_own_ledger() {
        let ev = real_ledger();
        assert!(ev.line_count > 0, "this repo has a .pact/events.jsonl");
        assert_eq!(ev.parse_failures, 0, "pact writes lines recount can read");
        assert_eq!(ev.events.len(), ev.line_count);
        // Dense and 1-based: line i of the file is events[i - 1].
        for (i, e) in ev.events.iter().enumerate() {
            assert_eq!(e.line, i + 1);
            assert!(!e.agent.is_empty());
        }
        // The rows pact 0.10.7 actually writes: `context` events carry a null
        // path and detail, lease events carry both, and every row names the
        // worktree it came from. All of them survive the unknown fields
        // (kind, scope, ttl_secs, head, pact_version, chain_hash, ...).
        assert!(ev.events.iter().any(|e| e.path.is_none()));
        assert!(ev
            .events
            .iter()
            .any(|e| e.path.is_some() && e.detail.is_some()));
        assert!(ev.events.iter().all(|e| e.invoked_from.is_some()));
        // 1-based addressing, end to end.
        assert_eq!(ev.line(1).unwrap(), &ev.events[0]);
        assert_eq!(ev.line(ev.line_count).unwrap().line, ev.line_count);
        assert!(ev.line(0).is_err(), "there is no line zero");
        let err = ev.line(ev.line_count + 1).unwrap_err().to_string();
        assert!(
            err.contains(&ev.line_count.to_string()),
            "out of range must name the line count, got {err:?}"
        );
    }

    /// The live ledger holds both eras — 0.10.7 rows with no attribution and
    /// 0.11.0 rows with it — which is exactly the mixture the reader has to
    /// survive, and the reason the five fields are `Option`.
    #[test]
    fn the_real_ledger_carries_both_eras() {
        let ev = real_ledger();
        let (keyed, bare): (Vec<_>, Vec<_>) =
            ev.events.iter().partition(|e| e.harness_session.is_some());
        assert!(
            !bare.is_empty(),
            "recount's own 0.0.1 rows predate the attribution chain and stay un-keyed"
        );
        assert!(!keyed.is_empty(), "pact 0.11.0 rows carry the chain");
        assert!(
            bare.iter().all(|e| e.harness.is_none()
                && e.model.is_none()
                && e.harness_subagent.is_none()
                && e.branch.is_none()),
            "a pre-0.11.0 row carries none of the five, and still parses"
        );
        assert!(
            keyed
                .iter()
                .all(|e| e.harness.is_some() && e.branch.is_some()),
            "a 0.11.0 row names its harness and its branch"
        );
        // Independently optional, not one block: a top-level agent's row has
        // the session but no subagent transcript to point at.
        assert!(
            keyed.iter().any(|e| e.harness_subagent.is_none()),
            "harness_subagent is absent on rows written outside a subagent"
        );
    }

    #[test]
    fn the_attribution_chain_is_field_by_field_optional() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.jsonl");
        std::fs::write(
            &path,
            concat!(
                // Pre-0.11.0: not one of the five.
                r#"{"at":"2026-08-19T07:03:12.694912822+00:00","agent":"orchestrator","kind":"context","path":null,"detail":null,"chain_hash":"75bdc538","invoked_from":"main","pact_version":"0.10.7"}"#,
                "\n",
                // 0.11.0, top-level agent: session and branch, no subagent.
                r#"{"at":"2026-08-19T13:21:07Z","agent":"phase0","kind":"acquired","path":"docs/x.md","invoked_from":"main","branch":"master","model":"claude-opus-5","harness":"claude-code","harness_session":"cd7c75eb"}"#,
                "\n",
                // The whole chain.
                r#"{"at":"2026-08-19T13:22:00Z","agent":"pactevents","kind":"acquired","path":"src/pact_events.rs","invoked_from":"pactevents","branch":"wt/pactevents","model":"claude-opus-5","harness":"claude-code","harness_session":"cd7c75eb","harness_subagent":"a1ded78e"}"#,
                "\n",
            ),
        )
        .unwrap();

        let ev = read(&path).unwrap();
        assert_eq!(
            ev.parse_failures, 0,
            "a pre-0.11.0 ledger is still a ledger"
        );

        let old = ev.line(1).unwrap();
        assert_eq!(
            (
                &old.harness,
                &old.model,
                &old.harness_session,
                &old.harness_subagent,
                &old.branch
            ),
            (&None, &None, &None, &None, &None)
        );
        assert_eq!(old.agent, "orchestrator");

        let partial = ev.line(2).unwrap();
        assert_eq!(partial.harness.as_deref(), Some("claude-code"));
        assert_eq!(partial.harness_session.as_deref(), Some("cd7c75eb"));
        assert_eq!(partial.branch.as_deref(), Some("master"));
        assert_eq!(partial.harness_subagent, None, "no subagent to name");

        let full = ev.line(3).unwrap();
        assert_eq!(full.model.as_deref(), Some("claude-opus-5"));
        assert_eq!(full.harness_subagent.as_deref(), Some("a1ded78e"));
        assert_eq!(full.branch.as_deref(), Some("wt/pactevents"));
    }

    #[test]
    fn a_truncated_tail_costs_exactly_one_line() {
        let whole = std::fs::read(events_path(Path::new(env!("CARGO_MANIFEST_DIR")))).unwrap();
        let body = whole.strip_suffix(b"\n").unwrap_or(&whole);
        // Chop the last 20 bytes: the final row is now half a JSON object,
        // possibly half a UTF-8 codepoint too. Nothing before it is touched.
        let cut = &body[..body.len() - 20];
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.jsonl");
        std::fs::write(&path, cut).unwrap();

        let ev = read(&path).unwrap();
        let whole_ev = real_ledger();
        assert_eq!(ev.parse_failures, 1, "one bad tail, not a failed file");
        assert_eq!(ev.line_count, ev.events.len() + 1);
        assert_eq!(ev.events, whole_ev.events[..ev.events.len()]);
        assert!(ev
            .line(ev.line_count)
            .unwrap_err()
            .to_string()
            .contains("did not parse"));
    }

    #[test]
    fn bad_lines_still_consume_their_line_number() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.jsonl");
        std::fs::write(
            &path,
            concat!(
                r#"{"at":"2026-08-19T07:03:12.694912822+00:00","agent":"a","kind":"context","path":null,"detail":null,"chain_hash":"deadbeef","invoked_from":"main","unheard_of_field_from_pact_0_11":42}"#,
                "\n",
                "{ this is not json\n",
                "\n",
                r#"{"at":"nonsense","agent":"a","invoked_from":"main"}"#,
                "\n",
                r#"{"at":"2026-08-19T07:04:00Z","agent":"b","path":"src/x.rs","invoked_from":"wt","detail":"d"}"#,
                "\n",
            ),
        )
        .unwrap();

        let ev = read(&path).unwrap();
        assert_eq!(ev.line_count, 5);
        assert_eq!(ev.parse_failures, 3, "bad json, blank line, bad timestamp");
        assert_eq!(
            ev.events.iter().map(|e| e.line).collect::<Vec<_>>(),
            vec![1, 5],
            "line 5 stays line 5 even though 2, 3 and 4 are junk"
        );
        assert_eq!(ev.line(1).unwrap().agent, "a");
        assert_eq!(ev.line(1).unwrap().path, None);
        assert_eq!(ev.line(5).unwrap().detail.as_deref(), Some("d"));
        for junk in [2, 3, 4] {
            assert!(ev
                .line(junk)
                .unwrap_err()
                .to_string()
                .contains("did not parse"));
        }
        assert!(ev.line(6).unwrap_err().to_string().contains("5"));
    }

    #[test]
    fn a_missing_ledger_is_empty_not_an_error() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            read(&events_path(dir.path())).unwrap(),
            Events::default(),
            "a repo pact never ran in reads as an empty ledger"
        );
        assert_eq!(
            events_path(Path::new("/repo")),
            Path::new("/repo/.pact/events.jsonl")
        );
        // A directory where a file should be is still an error: that is a
        // broken .pact, not an absent one.
        assert!(read(dir.path()).is_err());
    }

    /// Who the ledger says wrote session-only rows under one session. Rows
    /// with a subagent id are not session-only and do not count, rows under
    /// another session do not count, and a repeated name counts once.
    #[test]
    fn session_only_agents_are_distinct_sorted_and_scoped_to_the_session() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.jsonl");
        let row = |agent: &str, session: &str, sub: Option<&str>| {
            let sub = sub.map_or(String::new(), |s| format!(r#","harness_subagent":"{s}""#));
            format!(
                r#"{{"at":"2026-08-19T07:13:57Z","agent":"{agent}","harness_session":"{session}"{sub}}}"#
            )
        };
        let lines = [
            row("orchestrator", "s1", None),
            row("precheck", "s1", None),
            row("orchestrator", "s1", None),
            row("join", "s1", Some("abc")),
            row("other", "s2", None),
            r#"{"at":"2026-08-19T07:13:57Z","agent":"old"}"#.to_string(),
        ];
        std::fs::write(&path, lines.join("\n")).unwrap();
        let ev = read(&path).unwrap();

        assert_eq!(ev.session_only_agents("s1"), ["orchestrator", "precheck"]);
        assert_eq!(ev.session_only_agents("s2"), ["other"]);
        assert!(ev.session_only_agents("absent").is_empty());
    }
}
