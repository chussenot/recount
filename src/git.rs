//! Git history as optional evidence (study decision D18): `git log
//! --no-merges --name-only` with the `Pact-Agent` trailer, bounded to a time
//! window. Nothing here is required: no git, no repository or a failing log is
//! an `Err` with the reason, and the caller reports `null` with that note.
//!
//! What git cannot say, and so this never claims: uncommitted work is
//! invisible; an amend or rebase rewrites hashes, so commits are matched on
//! trailer, path and time, never on a hash from the ledger; a squash merge loses
//! per-agent trailers; a commit without a trailer is unattributed, not guessed.

use std::path::Path;
use std::process::Command;

use chrono::{DateTime, Utc};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit {
    pub sha: String,
    /// Committer date: when this form of the commit was made (an amend moves it).
    pub at: DateTime<Utc>,
    /// The `Pact-Agent` trailer, if any.
    pub agent: Option<String>,
    pub message: String,
    pub files: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct History {
    pub commits: Vec<Commit>,
    /// A shallow clone: history before its boundary is not there.
    pub shallow: bool,
}

const REC: char = '\u{1e}';
const FLD: char = '\u{1f}';

/// Every non-merge commit on local branches in `[since, until]`.
pub fn log(
    repo: &Path,
    since: Option<DateTime<Utc>>,
    until: Option<DateTime<Utc>>,
) -> Result<History, String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(repo).args([
        "log",
        "--branches",
        "--no-merges",
        "--name-only",
        "--format=%x1e%H%x1f%cI%x1f%(trailers:key=Pact-Agent,valueonly,separator=%x2C)%x1f%B%x1f",
    ]);
    if let Some(t) = since {
        cmd.arg(format!("--since={}", t.to_rfc3339()));
    }
    if let Some(t) = until {
        cmd.arg(format!("--until={}", t.to_rfc3339()));
    }
    let out = cmd.output().map_err(|e| format!("git not runnable: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git log failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let shallow = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["rev-parse", "--is-shallow-repository"])
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "true");
    Ok(History {
        commits: parse(&String::from_utf8_lossy(&out.stdout)),
        shallow,
    })
}

fn parse(text: &str) -> Vec<Commit> {
    text.split(REC)
        .filter_map(|rec| {
            let f: Vec<&str> = rec.splitn(5, FLD).collect();
            let [sha, at, agent, message, files] = f[..] else {
                return None;
            };
            Some(Commit {
                sha: sha.trim().to_string(),
                at: DateTime::parse_from_rfc3339(at.trim())
                    .ok()?
                    .with_timezone(&Utc),
                agent: agent
                    .trim()
                    .split(',')
                    .map(str::trim)
                    .find(|a| !a.is_empty())
                    .map(str::to_string),
                message: message.trim().to_string(),
                files: files
                    .lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .map(str::to_string)
                    .collect(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(dir: &Path, args: &[&str]) {
        let ok = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .status()
            .unwrap()
            .success();
        assert!(ok, "git {args:?}");
    }

    #[test]
    fn trailers_files_and_an_amend_are_read_once_each() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        git(p, &["init", "-q", "-b", "main"]);
        std::fs::write(p.join("a.rs"), "1").unwrap();
        git(p, &["add", "."]);
        git(
            p,
            &[
                "commit",
                "-q",
                "-m",
                "fx-alp: a",
                "--trailer",
                "Pact-Agent=impl",
            ],
        );
        std::fs::write(p.join("b.rs"), "1").unwrap();
        git(p, &["add", "."]);
        git(p, &["commit", "-q", "-m", "no trailer"]);
        std::fs::write(p.join("b.rs"), "2").unwrap();
        git(p, &["add", "."]);
        git(
            p,
            &["commit", "-q", "--amend", "-m", "amended, still no trailer"],
        );
        let h = log(p, None, None).unwrap();
        assert_eq!(h.commits.len(), 2, "the amend replaced its commit");
        let first = h
            .commits
            .iter()
            .find(|c| c.message.starts_with("fx-alp"))
            .unwrap();
        assert_eq!(first.agent.as_deref(), Some("impl"));
        assert_eq!(first.files, ["a.rs"]);
        let other = h.commits.iter().find(|c| c.agent.is_none()).unwrap();
        assert_eq!(other.files, ["b.rs"]);
        assert!(!h.shallow);
    }

    #[test]
    fn no_repository_is_an_error_with_its_reason() {
        let d = tempfile::tempdir().unwrap();
        let e = log(d.path(), None, None).unwrap_err();
        assert!(e.contains("git log failed"), "{e}");
    }
}
