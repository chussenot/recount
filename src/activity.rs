//! What an agent DID in a Claude Code transcript, as structured events rather
//! than testimony: every tool call with its input key, when it was issued, when
//! its result came back and whether that result was an error; every context
//! compaction; every permission decision that was not an acceptance.
//!
//! The connector ([`crate::connector::claude_code`]) reads the same lines and
//! flattens them into turn text for the join and `grep`. This is the second
//! reading `friction` needs, and it is deliberately not a trait method: the
//! generic connector has no notion of a tool, so the seam would be a method one
//! of its two implementations cannot honour. It reuses the connector's
//! size-capped line reader and inherits its tolerance contract — one bad line
//! never fails a file, an unreadable file is an empty activity.
//!
//! # What a timestamp here does and does not measure
//!
//! A `tool_use` block and its `tool_result` sit on two different lines, each
//! stamped when Claude Code wrote it. The difference is the tool's wall time
//! as the harness saw it — a measurement. Nothing in the file says when the
//! model started or stopped generating, so no duration here is ever "thinking
//! time", and the gap between two calls is reported as unattributed, never as
//! idle or as work (docs/friction.md).

use std::collections::HashMap;
use std::fs;
use std::io::BufReader;
use std::path::Path;

use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::connector::claude_code::{read_capped, Read1};
use crate::model::parse_ts;

/// The tools whose effect is a change to a file.
const WRITE_TOOLS: &[&str] = &["Edit", "Write", "MultiEdit", "NotebookEdit"];
/// How much of an input or an error is kept: enough to recognise a repeat and
/// to quote as evidence, never the payload.
const KEEP: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolResult {
    pub ts: DateTime<Utc>,
    pub line: usize,
    pub error: bool,
    /// The first non-empty line of the result, truncated: the evidence.
    pub head: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    /// What makes two calls "the same call": a Bash command with its
    /// whitespace collapsed, a file tool's path, a search's pattern and path.
    pub key: String,
    /// The file a file tool acted on.
    pub path: Option<String>,
    pub ts: DateTime<Utc>,
    pub line: usize,
    /// `None` when the transcript ends before the result: a call in flight, a
    /// killed process, a truncated file. Its duration is unknown, not zero.
    pub result: Option<ToolResult>,
}

impl ToolCall {
    pub fn writes(&self) -> bool {
        WRITE_TOOLS.contains(&self.name.as_str())
    }

    pub fn failed(&self) -> bool {
        self.result.as_ref().is_some_and(|r| r.error)
    }

    /// Call to result, as both lines were stamped. `None` without a result,
    /// and for a result stamped before its call (§6.1's inversions).
    pub fn duration_secs(&self) -> Option<i64> {
        let r = self.result.as_ref()?;
        let d = (r.ts - self.ts).num_seconds();
        (d >= 0).then_some(d)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Compaction {
    pub ts: DateTime<Utc>,
    pub line: usize,
    /// `compactMetadata.preTokens`: how much context was summarised away.
    pub pre_tokens: Option<u64>,
    /// `compactMetadata.trigger`: `auto` or `manual` where recorded.
    pub trigger: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Denial {
    pub ts: DateTime<Utc>,
    pub line: usize,
    /// `permissionDecision.decision`, verbatim: anything but an acceptance.
    pub decision: String,
}

/// One model request's token counts, as `message.usage` states them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_creation: u64,
}

impl Tokens {
    fn of(u: &Value) -> Self {
        let n = |k: &str| u.get(k).and_then(Value::as_u64).unwrap_or(0);
        Tokens {
            input: n("input_tokens"),
            output: n("output_tokens"),
            cache_read: n("cache_read_input_tokens"),
            cache_creation: n("cache_creation_input_tokens"),
        }
    }

    pub fn add(&mut self, o: &Tokens) {
        self.input += o.input;
        self.output += o.output;
        self.cache_read += o.cache_read;
        self.cache_creation += o.cache_creation;
    }
}

/// One model request (`message.id`). Claude Code writes a response's content
/// blocks on several lines that repeat the same `usage` (docs/format-notes.md
/// §12), so a request is counted once, from its first line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub id: String,
    pub model: String,
    pub ts: DateTime<Utc>,
    pub line: usize,
    pub tokens: Tokens,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Activity {
    /// Model requests with `usage`, one per `message.id`, `<synthetic>` lines
    /// (records Claude Code wrote itself, with zero usage) left out.
    pub requests: Vec<Request>,
    /// Ids whose lines disagree on `usage`: never seen in the corpus, reported
    /// rather than resolved. The first line's counts are the ones kept.
    pub usage_conflicts: Vec<String>,
    /// Lines with `usage` and no `message.id`: cannot be deduplicated, so not
    /// counted, and counted here.
    pub usage_without_id: usize,
    /// `<synthetic>` assistant lines seen.
    pub synthetic: usize,
    /// Counted requests whose `usage` lacks `input_tokens` or `output_tokens`:
    /// the missing count reads as 0 in the totals, so the figure says so.
    pub usage_incomplete: usize,
    /// `turn_duration` lines: when each was written, and its `durationMs`, the
    /// wall time of one user turn (docs/format-notes.md §12).
    pub turns: Vec<(DateTime<Utc>, u64)>,
    pub calls: Vec<ToolCall>,
    pub compactions: Vec<Compaction>,
    pub denials: Vec<Denial>,
    /// Lines that did not parse, as the connector counts them.
    pub failures: usize,
    /// Every stamped line's time, min and max: the observable span.
    pub first_ts: Option<DateTime<Utc>>,
    pub last_ts: Option<DateTime<Utc>>,
    /// Every stamped line's time, in file order: what an active stretch is
    /// measured from. A session resumed after a week is two stretches, not one.
    pub stamps: Vec<DateTime<Utc>>,
}

impl Activity {
    /// Seconds covered by stretches of activity whose consecutive stamped lines
    /// are less than `gap_secs` apart. A longer silence ends a stretch: it is
    /// not part of any span, measured or unattributed.
    pub fn active_secs(&self, gap_secs: i64) -> i64 {
        let mut t = self.stamps.clone();
        t.sort();
        t.windows(2)
            .map(|w| (w[1] - w[0]).num_seconds())
            .filter(|d| *d < gap_secs)
            .sum()
    }
}

/// One pass over one Claude Code transcript.
pub fn read(path: &Path) -> Activity {
    let mut out = Activity::default();
    let Ok(file) = fs::File::open(path) else {
        return out;
    };
    let mut reader = BufReader::new(file);
    let mut raw = Vec::new();
    let mut number = 0usize;
    let mut open: HashMap<String, usize> = HashMap::new();
    let mut by_id: HashMap<String, usize> = HashMap::new();

    loop {
        match read_capped(&mut reader, &mut raw) {
            Read1::End => break,
            Read1::Oversized => {
                number += 1;
                continue;
            }
            Read1::Line => number += 1,
        }
        let text = String::from_utf8_lossy(&raw);
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(text) else {
            out.failures += 1;
            continue;
        };
        let Some(ts) = obj
            .get("timestamp")
            .and_then(Value::as_str)
            .and_then(|t| parse_ts(t).ok())
        else {
            continue;
        };
        out.stamps.push(ts);
        out.first_ts = Some(out.first_ts.map_or(ts, |f| f.min(ts)));
        out.last_ts = Some(out.last_ts.map_or(ts, |l| l.max(ts)));

        if let Some(decision) = obj
            .get("permissionDecision")
            .and_then(|d| d.get("decision"))
            .and_then(Value::as_str)
            .filter(|d| !matches!(*d, "accept" | "allow" | "approve"))
        {
            out.denials.push(Denial {
                ts,
                line: number,
                decision: decision.to_string(),
            });
        }

        match obj.get("type").and_then(Value::as_str) {
            Some("system")
                if obj.get("subtype").and_then(Value::as_str) == Some("compact_boundary") =>
            {
                let meta = obj.get("compactMetadata");
                out.compactions.push(Compaction {
                    ts,
                    line: number,
                    pre_tokens: meta
                        .and_then(|m| m.get("preTokens"))
                        .and_then(Value::as_u64),
                    trigger: meta
                        .and_then(|m| m.get("trigger"))
                        .and_then(Value::as_str)
                        .map(str::to_string),
                });
            }
            Some("system")
                if obj.get("subtype").and_then(Value::as_str) == Some("turn_duration") =>
            {
                if let Some(ms) = obj.get("durationMs").and_then(Value::as_u64) {
                    out.turns.push((ts, ms));
                }
            }
            Some("assistant") | Some("user") => {
                let msg = obj.get("message");
                if let Some(u) = msg.and_then(|m| m.get("usage")) {
                    let model = msg
                        .and_then(|m| m.get("model"))
                        .and_then(Value::as_str)
                        .unwrap_or("unknown");
                    let tokens = Tokens::of(u);
                    let incomplete =
                        u.get("input_tokens").is_none() || u.get("output_tokens").is_none();
                    match msg.and_then(|m| m.get("id")).and_then(Value::as_str) {
                        _ if model == "<synthetic>" => out.synthetic += 1,
                        None => out.usage_without_id += 1,
                        Some(id) => match by_id.get(id) {
                            Some(&i) => {
                                if out.requests[i].tokens != tokens
                                    && !out.usage_conflicts.iter().any(|c| c == id)
                                {
                                    out.usage_conflicts.push(id.to_string());
                                }
                            }
                            None => {
                                out.usage_incomplete += usize::from(incomplete);
                                by_id.insert(id.to_string(), out.requests.len());
                                out.requests.push(Request {
                                    id: id.to_string(),
                                    model: model.to_string(),
                                    ts,
                                    line: number,
                                    tokens,
                                });
                            }
                        },
                    }
                }
                let Some(Value::Array(blocks)) = obj.get("message").and_then(|m| m.get("content"))
                else {
                    continue;
                };
                for block in blocks {
                    match block.get("type").and_then(Value::as_str) {
                        Some("tool_use") => {
                            let Some(id) = block.get("id").and_then(Value::as_str) else {
                                continue;
                            };
                            let name = block
                                .get("name")
                                .and_then(Value::as_str)
                                .unwrap_or("?")
                                .to_string();
                            let (key, path) = key_of(&name, block.get("input"));
                            open.insert(id.to_string(), out.calls.len());
                            out.calls.push(ToolCall {
                                id: id.to_string(),
                                name,
                                key,
                                path,
                                ts,
                                line: number,
                                result: None,
                            });
                        }
                        Some("tool_result") => {
                            let Some(i) = block
                                .get("tool_use_id")
                                .and_then(Value::as_str)
                                .and_then(|id| open.remove(id))
                            else {
                                continue;
                            };
                            out.calls[i].result = Some(ToolResult {
                                ts,
                                line: number,
                                error: block.get("is_error").and_then(Value::as_bool) == Some(true),
                                head: head_of(block.get("content")),
                            });
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// The identity of a call, by tool: what a human would call "the same command".
fn key_of(name: &str, input: Option<&Value>) -> (String, Option<String>) {
    let field = |k: &str| input.and_then(|i| i.get(k)).and_then(Value::as_str);
    let path = field("file_path")
        .or_else(|| field("notebook_path"))
        .map(str::to_string);
    let key = match name {
        "Bash" => field("command").map(collapse),
        "Grep" | "Glob" => field("pattern").map(|p| match field("path") {
            Some(dir) => format!("{p} in {dir}"),
            None => p.to_string(),
        }),
        "WebFetch" => field("url").map(str::to_string),
        _ => path.clone(),
    }
    .unwrap_or_else(|| {
        input
            .map(|i| serde_json::to_string(i).unwrap_or_default())
            .unwrap_or_default()
    });
    (clip(&key), path)
}

fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn clip(s: &str) -> String {
    match s.char_indices().nth(KEEP) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_string(),
    }
}

/// The first non-empty line of a result's content, which is a string or an
/// array of blocks (format-notes §2.3).
fn head_of(content: Option<&Value>) -> String {
    let text = match content {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(blocks)) => blocks
            .iter()
            .filter_map(|b| b.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    };
    clip(
        text.lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or(""),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(lines: &[&str]) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.jsonl");
        fs::write(&path, lines.join("\n")).unwrap();
        (dir, path)
    }

    #[test]
    fn calls_pair_with_their_results_and_keep_the_evidence() {
        let (_d, path) = write(&[
            r#"{"type":"assistant","timestamp":"2026-08-19T07:00:00Z","message":{"content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"cargo   test\n --quiet"}}]}}"#,
            r#"{"type":"user","timestamp":"2026-08-19T07:00:42Z","message":{"content":[{"type":"tool_result","tool_use_id":"t1","is_error":true,"content":"\nerror[E0308]: mismatched types\nmore"}]}}"#,
            r#"{"type":"assistant","timestamp":"2026-08-19T07:01:00Z","message":{"content":[{"type":"tool_use","id":"t2","name":"Edit","input":{"file_path":"src/a.rs","old_string":"x"}}]}}"#,
            "not json",
            r#"{"type":"system","subtype":"compact_boundary","timestamp":"2026-08-19T07:02:00Z","compactMetadata":{"preTokens":150000,"trigger":"auto"}}"#,
            r#"{"type":"user","timestamp":"2026-08-19T07:03:00Z","permissionDecision":{"decision":"deny"},"message":{"content":"x"}}"#,
        ]);
        let a = read(&path);
        assert_eq!(a.calls.len(), 2);
        let bash = &a.calls[0];
        assert_eq!(bash.key, "cargo test --quiet", "whitespace collapsed");
        assert!(bash.failed());
        assert_eq!(bash.duration_secs(), Some(42));
        assert_eq!(
            bash.result.as_ref().unwrap().head,
            "error[E0308]: mismatched types"
        );
        let edit = &a.calls[1];
        assert!(edit.writes());
        assert_eq!(edit.path.as_deref(), Some("src/a.rs"));
        assert_eq!(edit.result, None, "no result yet: unknown, not zero");
        assert_eq!(edit.duration_secs(), None);
        assert_eq!(a.failures, 1);
        assert_eq!(a.compactions.len(), 1);
        assert_eq!(a.compactions[0].pre_tokens, Some(150_000));
        assert_eq!(a.denials.len(), 1);
        assert_eq!(a.denials[0].decision, "deny");
        assert_eq!(
            (a.last_ts.unwrap() - a.first_ts.unwrap()).num_seconds(),
            180
        );
        assert_eq!(a.active_secs(7200), 180);
        // Gaps of 42 s, 18 s, 60 s, 60 s: only the first two are under 50 s.
        assert_eq!(a.active_secs(50), 60);
    }

    #[test]
    fn an_unreadable_file_is_empty_activity() {
        assert_eq!(read(Path::new("/nonexistent/x.jsonl")), Activity::default());
    }

    #[test]
    fn a_request_split_over_lines_counts_once_and_synthetic_lines_not_at_all() {
        let a = read(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures4/usage/session.jsonl"),
        );
        assert_eq!(
            a.requests.len(),
            2,
            "msg_fixture_a on three lines is one request"
        );
        assert_eq!(a.requests[0].tokens.output, 340);
        assert_eq!(
            a.requests[1].tokens.output, 51,
            "no iterations: still a request"
        );
        assert_eq!(a.synthetic, 1);
        assert!(a.usage_conflicts.is_empty());
        assert_eq!(a.usage_without_id, 0);
        assert_eq!(a.turns.len(), 1);
        assert_eq!(a.turns[0].1, 31014);
    }

    #[test]
    fn a_conflict_is_reported_and_the_first_line_kept() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("t.jsonl");
        let line = |out: u64| {
            format!(
                r#"{{"type":"assistant","timestamp":"2026-12-10T10:00:00Z","message":{{"id":"m1","model":"x","usage":{{"output_tokens":{out}}}}}}}"#
            )
        };
        std::fs::write(&p, format!("{}\n{}\n", line(5), line(9))).unwrap();
        let a = read(&p);
        assert_eq!(a.requests.len(), 1);
        assert_eq!(a.requests[0].tokens.output, 5);
        assert_eq!(a.usage_conflicts, ["m1"]);
    }
}
