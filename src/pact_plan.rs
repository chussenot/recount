//! A tolerant reader for `.pact/plan.json`, the wave plan `pact plan lint`
//! checks.
//!
//! The shape is pact's, read by name, never a shared crate:
//!
//! ```json
//! {"at": "…", "edges": {"<bead>": ["<dependency>", …]},
//!  "waves": {"<bead>": 3}, "gates": ["<bead>", …]}
//! ```
//!
//! `edges` maps a bead to the beads it depends on, `waves` gives each bead its
//! wave, `gates` lists the review beads that close a wave. Every key is
//! optional: a plan that has only waves still gives wave spans, and one that
//! has only edges still gives a dependency path. A missing file is `None`; an
//! unreadable or malformed one is `None` too, with the reason, because a plan
//! is context for `friction`, never a precondition.
//!
//! The plan is what was intended when it was written (`at`). pact 0.18 also
//! records beads added later with `pact plan add` in `additions` (`bead`,
//! `from`, `depends_on`, `at`): each is planned work from its own `at`, and its
//! `depends_on` are merged into `edges` here, so every reader sees one graph.
//! Beads created any other way are absent by construction, and `friction`
//! reports them as unplanned rather than treating their absence as an error.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::Deserialize;

use crate::model::parse_ts;

pub fn plan_path(repo: &Path) -> PathBuf {
    repo.join(".pact").join("plan.json")
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    /// When the plan was written. `None` if the file does not say.
    pub at: Option<DateTime<Utc>>,
    /// bead → the beads it depends on.
    pub edges: BTreeMap<String, Vec<String>>,
    /// bead → wave number.
    pub waves: BTreeMap<String, u32>,
    /// The gate (review) beads.
    pub gates: BTreeSet<String>,
    /// Beads `pact plan add` recorded after the plan was written.
    pub additions: Vec<Addition>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Addition {
    pub bead: String,
    /// The bead (usually a gate) that filed it.
    #[serde(default)]
    pub from: Option<String>,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default, deserialize_with = "ts")]
    pub at: Option<DateTime<Utc>>,
}

fn ts<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<DateTime<Utc>>, D::Error> {
    let s: Option<String> = Option::deserialize(d)?;
    Ok(s.as_deref().and_then(|s| parse_ts(s).ok()))
}

impl Plan {
    /// Every bead the plan names, in any of its three maps.
    pub fn beads(&self) -> BTreeSet<&str> {
        let mut out: BTreeSet<&str> = self.waves.keys().map(String::as_str).collect();
        for (b, deps) in &self.edges {
            out.insert(b);
            out.extend(deps.iter().map(String::as_str));
        }
        out.extend(self.gates.iter().map(String::as_str));
        out.extend(self.additions.iter().map(|a| a.bead.as_str()));
        out
    }

    pub fn deps(&self, bead: &str) -> &[String] {
        self.edges.get(bead).map(Vec::as_slice).unwrap_or(&[])
    }
}

/// What reading the plan came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Read {
    Absent,
    Unreadable(String),
    Present(Plan),
}

#[derive(Deserialize)]
struct Raw {
    #[serde(default)]
    at: Option<String>,
    #[serde(default)]
    edges: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    waves: BTreeMap<String, u32>,
    #[serde(default)]
    gates: Vec<String>,
    #[serde(default)]
    additions: Vec<Addition>,
}

pub fn read(path: &Path) -> Read {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Read::Absent,
        Err(e) => return Read::Unreadable(e.to_string()),
    };
    parse(&text)
}

pub fn parse(text: &str) -> Read {
    let raw: Raw = match serde_json::from_str(text) {
        Ok(r) => r,
        Err(e) => return Read::Unreadable(e.to_string()),
    };
    let mut edges = raw.edges;
    for a in &raw.additions {
        let deps = edges.entry(a.bead.clone()).or_default();
        for d in &a.depends_on {
            if !deps.contains(d) {
                deps.push(d.clone());
            }
        }
    }
    Read::Present(Plan {
        at: raw.at.as_deref().and_then(|s| parse_ts(s).ok()),
        edges,
        additions: raw.additions,
        waves: raw.waves,
        gates: raw.gates.into_iter().collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_pacts_shape_and_tolerates_missing_keys() {
        let Read::Present(p) = parse(
            r#"{"at":"2026-12-08T08:07:44Z","edges":{"b":["a"]},"waves":{"a":1,"b":2},"gates":["g"],"extra":1}"#,
        ) else {
            panic!("plan did not parse")
        };
        assert_eq!(p.deps("b"), ["a".to_string()]);
        assert_eq!(p.waves["b"], 2);
        assert!(p.gates.contains("g"));
        assert_eq!(p.beads().len(), 3);
        assert!(p.at.is_some());
        assert!(matches!(parse(r#"{"waves":{"a":1}}"#), Read::Present(_)));
        assert!(matches!(parse("not json"), Read::Unreadable(_)));
    }

    #[test]
    fn an_addition_is_planned_with_its_own_edges() {
        let Read::Present(p) = parse(
            r#"{"edges":{"g":["a"]},"additions":[{"bead":"n","from":"g","depends_on":["a"],"at":"2026-12-10T00:22:08Z"}]}"#,
        ) else {
            panic!("plan did not parse")
        };
        assert!(p.beads().contains("n"));
        assert_eq!(p.deps("n"), ["a".to_string()]);
        assert_eq!(p.additions[0].from.as_deref(), Some("g"));
        assert!(p.additions[0].at.is_some());
    }

    #[test]
    fn a_missing_file_is_absent_not_an_error() {
        assert_eq!(read(Path::new("/nonexistent/plan.json")), Read::Absent);
    }
}
