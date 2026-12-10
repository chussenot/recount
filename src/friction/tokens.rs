//! Token accounting from transcripts, under the rules docs/format-notes.md §12
//! established: one count per model request (`message.id`), never per line;
//! `<synthetic>` lines are not requests; a subagent's transcript is its own and
//! its parent's usage does not include it, so each transcript is summed apart
//! and nothing is added twice. A request id seen in two transcripts is counted
//! once and reported. Every total is a figure whose coverage says how many of
//! the window's transcripts carried usage at all.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use super::figure::{Figure, Kind};
use super::transcript::Session;
use crate::activity::Tokens;

#[derive(Debug, Clone, Default, Serialize)]
pub struct Totals {
    pub requests: usize,
    #[serde(flatten)]
    pub tokens: Tokens,
}

impl Totals {
    fn add(&mut self, t: &Tokens) {
        self.requests += 1;
        self.tokens.add(t);
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct TokenReport {
    /// Σ `output_tokens` over distinct requests.
    pub output_tokens: Figure,
    /// Σ `input_tokens + cache_read + cache_creation`: everything sent.
    pub input_tokens: Figure,
    pub requests: Figure,
    pub by_model: BTreeMap<String, Totals>,
    /// Per agent, as the transcripts were attributed. A subagent is its own
    /// agent; its parent's totals never include it.
    pub by_agent: BTreeMap<String, Totals>,
    /// Ids whose lines disagreed on usage (first line kept), capped at 20.
    pub conflicts: Vec<String>,
    /// Ids found in more than one transcript, counted once.
    pub cross_transcript_duplicates: usize,
    /// Lines with usage and no id: not counted.
    pub usage_without_id: usize,
    /// `<synthetic>` lines: records Claude Code wrote itself, not requests.
    pub synthetic: usize,
}

/// `None` when the window holds no transcript at all.
pub fn account(sessions: &[Session]) -> Option<TokenReport> {
    if sessions.is_empty() {
        return None;
    }
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    let (mut by_model, mut by_agent) = (BTreeMap::new(), BTreeMap::new());
    let mut total = Tokens::default();
    let (mut requests, mut dups, mut without_id, mut synthetic, mut incomplete) = (0, 0, 0, 0, 0);
    let mut conflicts = Vec::new();
    let mut carrying = 0;
    for s in sessions {
        let a = &s.activity;
        if !a.requests.is_empty() {
            carrying += 1;
        }
        without_id += a.usage_without_id;
        synthetic += a.synthetic;
        incomplete += a.usage_incomplete;
        conflicts.extend(a.usage_conflicts.iter().cloned());
        for r in &a.requests {
            if !seen.insert(r.id.as_str()) {
                dups += 1;
                continue;
            }
            requests += 1;
            total.add(&r.tokens);
            by_model
                .entry(r.model.clone())
                .or_insert_with(Totals::default)
                .add(&r.tokens);
            by_agent
                .entry(s.agent.clone())
                .or_insert_with(Totals::default)
                .add(&r.tokens);
        }
    }
    conflicts.truncate(20);
    let n = sessions.len();
    let any = requests > 0;
    let cover = |f: Figure| {
        f.covering(carrying, n, "transcripts in the window")
            .limited_if(
                carrying < n,
                "a transcript without usage lines contributes nothing, and is counted as such",
            )
            .limited_if(
                !conflicts.is_empty(),
                "some request ids disagreed between lines; the first line's counts were kept",
            )
            .limited_if(
                without_id > 0,
                "lines that carried usage but no request id are left out: they cannot be deduplicated",
            )
            .limited_if(
                dups > 0,
                "request ids found in more than one transcript are counted once, under the transcript read first",
            )
            .limited_if(
                incomplete > 0,
                "some requests' usage lacked an input or output count, which adds nothing to the total",
            )
            .limited(
                "one request per message id, first line kept: a rule checked on Claude Code 2.1.319 to 2.1.341 transcripts (docs/format-notes.md §12) and applied unchecked to any other version",
            )
            .limited("tokens of agents with no transcript on this machine are not here")
    };
    Some(TokenReport {
        output_tokens: cover(Figure::count(
            any.then_some(total.output as usize),
            Kind::Derived,
            &["transcript"],
        )),
        input_tokens: cover(Figure::count(
            any.then_some((total.input + total.cache_read + total.cache_creation) as usize),
            Kind::Derived,
            &["transcript"],
        )),
        requests: cover(Figure::count(
            any.then_some(requests),
            // A count after deduplication, not a number any line states.
            Kind::Derived,
            &["transcript"],
        )),
        by_model,
        by_agent,
        conflicts,
        cross_transcript_duplicates: dups,
        usage_without_id: without_id,
        synthetic,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::activity;

    fn session(agent: &str, file: &str) -> Session {
        Session {
            agent: agent.into(),
            attribution: "test".into(),
            file: file.into(),
            activity: activity::read(
                &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("tests/fixtures4/usage")
                    .join(file),
            ),
        }
    }

    #[test]
    fn parent_and_subagent_are_summed_apart_and_each_request_once() {
        let s = [
            session("parent", "session.jsonl"),
            session("child", "agent-afixture000000001.jsonl"),
        ];
        let r = account(&s).unwrap();
        let parent = &r.by_agent["parent"];
        assert_eq!(
            parent.requests, 2,
            "three lines of msg_fixture_a count once"
        );
        assert_eq!(parent.tokens.output, 340 + 51);
        assert!(r.by_agent["child"].requests >= 1);
        assert_eq!(
            r.requests.value,
            Some((parent.requests + r.by_agent["child"].requests).into())
        );
        assert_eq!(r.synthetic, 1);
        assert_eq!(r.cross_transcript_duplicates, 0);
    }

    #[test]
    fn the_same_transcript_twice_counts_nothing_twice() {
        let s = [session("a", "session.jsonl"), session("b", "session.jsonl")];
        let r = account(&s).unwrap();
        assert_eq!(r.requests.value, Some(2.into()));
        assert_eq!(r.cross_transcript_duplicates, 2);
    }

    #[test]
    fn no_transcript_is_no_report() {
        assert!(account(&[]).is_none());
    }
}
