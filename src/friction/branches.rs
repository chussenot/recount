//! What the landed branches changed, read from git through the `merged` rows
//! (recount-e16.4, gate B1 of pact's gitoxide study).
//!
//! A `merged` row names its merge commit, and a merge commit keeps both
//! parents, so a branch's own work is recoverable after the branch is deleted:
//! its tip is the second parent, and it forked at the merge base of the two.
//! From that, per pair of branches: files both changed, line ranges both
//! changed, whether the two would merge from a common start, and whether they
//! are the same patch. Per branch: files outside what its bead declared.
//!
//! All of it is observation. A clean dry-run merge says nothing about whether
//! the two changes work together; only a verification run does. Uncommitted
//! work, branches that never landed and squash merges (one parent) are not
//! seen, and are counted in `coverage`, never as zero.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use serde::Serialize;

use super::figure::{Figure, Kind};

/// One branch a `merged` row says landed.
#[derive(Debug, Clone)]
pub struct Landed {
    pub branch: String,
    pub bead: Option<String>,
    pub merge_commit: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Pair {
    pub a: String,
    pub b: String,
    pub files: Vec<String>,
    pub hunks_overlap: bool,
    /// `null` when the two did not fork from one commit: no common start to
    /// merge from.
    pub dry_run_conflict: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
pub struct OutOfScope {
    pub bead: String,
    pub branch: String,
    pub files: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BranchReport {
    /// Why the figures below are `null`, when they are.
    pub note: Option<String>,
    /// Landed branches whose own change set git could still give.
    pub branches: Figure,
    pub pairs: Figure,
    /// Pairs that changed a common file.
    pub file_overlap_pairs: Figure,
    /// Of those, pairs that changed common lines of it.
    pub hunk_overlap_pairs: Figure,
    /// Of the file-overlapping pairs forked from one commit, those `git
    /// merge-tree` could not merge.
    pub dry_run_conflicts: Figure,
    /// Pairs with the same `git patch-id`: identical text, a proxy for
    /// duplicated work.
    pub identical_patches: Figure,
    /// Beads whose branch changed a file its manifest entry does not list;
    /// `null` without `--manifest`.
    pub out_of_scope_beads: Figure,
    pub overlaps: Vec<Pair>,
    pub out_of_scope: Vec<OutOfScope>,
}

struct Change {
    name: String,
    bead: Option<String>,
    start: String,
    tip: String,
    files: BTreeSet<String>,
    hunks: BTreeMap<String, Vec<(u64, u64)>>,
    patch_id: Option<String>,
}

fn git(repo: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Line ranges on the old side, per file, from a zero-context diff.
fn hunks(diff: &str) -> BTreeMap<String, Vec<(u64, u64)>> {
    let mut by: BTreeMap<String, Vec<(u64, u64)>> = BTreeMap::new();
    let mut file: Option<String> = None;
    for l in diff.lines() {
        if let Some(p) = l.strip_prefix("--- a/") {
            file = Some(p.to_string());
        } else if l == "--- /dev/null" {
            file = None;
        } else if let (Some(p), None) = (l.strip_prefix("+++ b/"), &file) {
            file = Some(p.to_string());
        } else if let (Some(rest), Some(f)) = (l.strip_prefix("@@ -"), &file) {
            let old = rest.split(' ').next().unwrap_or("");
            let (s, n) = old.split_once(',').unwrap_or((old, "1"));
            if let (Ok(s), Ok(n)) = (s.parse::<u64>(), n.parse::<u64>()) {
                // `n == 0` is an insertion after line `s`: it touches that point.
                by.entry(f.clone()).or_default().push((s, s + n.max(1) - 1));
            }
        }
    }
    by
}

fn patch_id(diff: &str) -> Option<String> {
    let mut child = Command::new("git")
        .args(["patch-id", "--stable"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    child.stdin.take()?.write_all(diff.as_bytes()).ok()?;
    let out = child.wait_with_output().ok()?;
    String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .next()
        .map(str::to_string)
}

fn change(repo: &Path, l: &Landed) -> Option<Change> {
    let m = &l.merge_commit;
    let tip = git(
        repo,
        &["rev-parse", "--verify", "--quiet", &format!("{m}^2")],
    )?;
    let tip = tip.trim().to_string();
    let start = git(repo, &["merge-base", &format!("{m}^1"), &tip])?
        .trim()
        .to_string();
    let names = git(repo, &["diff", "--name-only", "--no-renames", &start, &tip])?;
    let diff = git(
        repo,
        &[
            "diff",
            "-U0",
            "--no-color",
            "--no-ext-diff",
            "--no-renames",
            &start,
            &tip,
        ],
    )?;
    Some(Change {
        name: l.branch.clone(),
        bead: l.bead.clone(),
        files: names.lines().map(str::to_string).collect(),
        hunks: hunks(&diff),
        patch_id: patch_id(&diff),
        start,
        tip,
    })
}

/// Would `a` and `b` merge from `start`? Asked of `git merge-tree`, whose
/// result objects go to a scratch directory: the repository is not written.
fn conflicts(repo: &Path, scratch: &Path, start: &str, a: &str, b: &str) -> Option<bool> {
    let objects = git(
        repo,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "objects",
        ],
    )?;
    let code = Command::new("git")
        .arg("-C")
        .arg(repo)
        .env("GIT_OBJECT_DIRECTORY", scratch)
        .env("GIT_ALTERNATE_OBJECT_DIRECTORIES", objects.trim())
        .args(["merge-tree", "--write-tree", "--merge-base", start, a, b])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .ok()?
        .code()?;
    match code {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

const NOT_SEEN: &str = "committed work on branches a `merged` row names; uncommitted work, unlanded branches and squash merges are not seen";

pub fn report(
    repo: &Path,
    landed: &[Landed],
    declared: Option<&BTreeMap<String, Vec<String>>>,
) -> BranchReport {
    let changes: Vec<Change> = landed.iter().filter_map(|l| change(repo, l)).collect();
    let src: &[&'static str] = &["merged-row", "git"];
    let none = landed.is_empty() || changes.is_empty();
    let note = if landed.is_empty() {
        Some("no `merged` row with a merge commit in the window".to_string())
    } else if changes.is_empty() {
        Some(
            "git could not give any landed branch's parents (no repository, or squash merges)"
                .to_string(),
        )
    } else {
        None
    };

    let scratch = std::env::temp_dir().join(format!("recount-merge-tree-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&scratch);
    let (mut pairs, mut identical, mut same_start, mut hunk_pairs, mut conflict_pairs) =
        (0, 0, 0, 0, 0);
    let mut overlaps = Vec::new();
    for (i, a) in changes.iter().enumerate() {
        for b in &changes[i + 1..] {
            pairs += 1;
            if a.patch_id.is_some() && a.patch_id == b.patch_id {
                identical += 1;
            }
            let files: Vec<String> = a.files.intersection(&b.files).cloned().collect();
            if files.is_empty() {
                continue;
            }
            let hunks_overlap = files.iter().any(|f| {
                let (x, y) = (a.hunks.get(f), b.hunks.get(f));
                x.zip(y).is_some_and(|(x, y)| {
                    x.iter()
                        .any(|(s1, e1)| y.iter().any(|(s2, e2)| s1 <= e2 && s2 <= e1))
                })
            });
            let dry_run_conflict = (a.start == b.start)
                .then(|| conflicts(repo, &scratch, &a.start, &a.tip, &b.tip))
                .flatten();
            same_start += usize::from(dry_run_conflict.is_some());
            hunk_pairs += usize::from(hunks_overlap);
            conflict_pairs += usize::from(dry_run_conflict == Some(true));
            overlaps.push(Pair {
                a: a.name.clone(),
                b: b.name.clone(),
                files,
                hunks_overlap,
                dry_run_conflict,
            });
        }
    }
    let _ = std::fs::remove_dir_all(&scratch);

    let scoped: Vec<(&Change, &Vec<String>)> = changes
        .iter()
        .filter_map(|c| Some((c, declared?.get(c.bead.as_ref()?)?)))
        .collect();
    let out_of_scope: Vec<OutOfScope> = scoped
        .iter()
        .filter_map(|(c, files)| {
            let extra: Vec<String> = c
                .files
                .iter()
                .filter(|f| !files.contains(f))
                .cloned()
                .collect();
            (!extra.is_empty()).then(|| OutOfScope {
                bead: c.bead.clone().unwrap_or_default(),
                branch: c.name.clone(),
                files: extra,
            })
        })
        .collect();

    let n = |v: usize| (!none).then_some(v);
    let file_pairs = overlaps.len();
    BranchReport {
        note,
        branches: Figure::count(n(changes.len()), Kind::Observed, src)
            .covering(changes.len(), landed.len(), "branches named by `merged` rows")
            .limited(NOT_SEEN),
        pairs: Figure::count(n(pairs), Kind::Derived, src),
        file_overlap_pairs: Figure::count(n(file_pairs), Kind::Derived, src)
            .limited("a shared file is not a conflict: see hunk_overlap_pairs and dry_run_conflicts"),
        hunk_overlap_pairs: Figure::count(n(hunk_pairs), Kind::Derived, src)
            .limited("line ranges are each branch's own, measured from its fork point; renames are not followed"),
        dry_run_conflicts: Figure::count((!none).then_some(conflict_pairs), Kind::Derived, src)
            .covering(same_start, file_pairs, "file-overlapping pairs")
            .limited("only pairs forked from one commit are merged; a clean merge says nothing about the tests"),
        identical_patches: Figure::count(n(identical), Kind::Proxy, src)
            .limited("identical text only: work duplicated in different words is not found"),
        out_of_scope_beads: Figure::count(
            declared.filter(|_| !none).map(|_| out_of_scope.len()),
            Kind::Derived,
            &["manifest", "merged-row", "git"],
        )
        .covering(scoped.len(), changes.len(), "landed branches")
        .limited_if(declared.is_none(), "no --manifest given: declared scope is unknown")
        .limited("a declared file list is an estimate; generated files and tests fall outside it legitimately"),
        overlaps,
        out_of_scope,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(repo: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// Three branches from one commit: `a` and `b` edit different lines of
    /// `f.txt`, `c` edits `a`'s line differently and adds an undeclared file.
    #[test]
    fn overlap_is_told_apart_at_file_hunk_and_merge_level() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path();
        run(repo, &["init", "-q", "-b", "main"]);
        let lines = |edit: &dyn Fn(usize) -> String| {
            (1..=20).map(edit).collect::<Vec<_>>().join("\n") + "\n"
        };
        std::fs::write(repo.join("f.txt"), lines(&|i| format!("line {i}"))).unwrap();
        run(repo, &["add", "-A"]);
        run(repo, &["commit", "-q", "-m", "base"]);
        let mut landed = Vec::new();
        for (name, line, text, extra) in [
            ("a", 2, "A", None),
            ("b", 18, "B", None),
            ("c", 2, "C", Some("extra.txt")),
        ] {
            run(repo, &["checkout", "-q", "-b", name, "main~0"]);
            run(repo, &["reset", "-q", "--hard", "HEAD"]);
            std::fs::write(
                repo.join("f.txt"),
                lines(&|i| {
                    if i == line {
                        text.to_string()
                    } else {
                        format!("line {i}")
                    }
                }),
            )
            .unwrap();
            if let Some(e) = extra {
                std::fs::write(repo.join(e), "x\n").unwrap();
            }
            run(repo, &["add", "-A"]);
            run(repo, &["commit", "-q", "-m", name]);
        }
        // Every branch forks from the base commit: land each on its own side
        // line, so each merge commit has the base as first parent.
        let base = run(repo, &["rev-list", "--max-parents=0", "main"]);
        for name in ["a", "b", "c"] {
            run(repo, &["checkout", "-q", "--detach", &base]);
            run(repo, &["merge", "-q", "--no-ff", "-m", "m", name]);
            landed.push(Landed {
                branch: name.into(),
                bead: Some(format!("bead-{name}")),
                merge_commit: run(repo, &["rev-parse", "HEAD"]),
            });
        }
        let objects_before = run(repo, &["count-objects"]);

        let declared: BTreeMap<String, Vec<String>> = ["a", "b", "c"]
            .iter()
            .map(|n| (format!("bead-{n}"), vec!["f.txt".to_string()]))
            .collect();
        let r = report(repo, &landed, Some(&declared));
        let v = |f: &Figure| serde_json::to_value(f).unwrap()["value"].as_u64();
        assert_eq!(v(&r.branches), Some(3));
        assert_eq!(v(&r.pairs), Some(3));
        assert_eq!(v(&r.file_overlap_pairs), Some(3), "all three change f.txt");
        assert_eq!(
            v(&r.hunk_overlap_pairs),
            Some(1),
            "only a and c change line 2"
        );
        assert_eq!(v(&r.dry_run_conflicts), Some(1));
        let ac = r
            .overlaps
            .iter()
            .find(|p| p.a == "a" && p.b == "c")
            .unwrap();
        assert_eq!((ac.hunks_overlap, ac.dry_run_conflict), (true, Some(true)));
        assert_eq!(v(&r.out_of_scope_beads), Some(1));
        assert_eq!(r.out_of_scope[0].files, ["extra.txt"]);
        assert_eq!(
            run(repo, &["count-objects"]),
            objects_before,
            "the dry run wrote nothing to the repository"
        );

        // Without a manifest the scope is unknown, not zero.
        let r = report(repo, &landed, None);
        assert_eq!(v(&r.out_of_scope_beads), None);
        // Without any landed branch every figure is unknown.
        let r = report(repo, &[], None);
        assert_eq!(
            (v(&r.branches), v(&r.pairs), v(&r.dry_run_conflicts)),
            (None, None, None)
        );
        assert!(r.note.is_some());
    }
}
