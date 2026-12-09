#!/usr/bin/env bash
# Set the crate's version in Cargo.toml and Cargo.lock: cog.toml's pre_bump_hook.
#
# `cog bump` writes CHANGELOG.md, commits and tags, but it does not know a Rust
# manifest exists. 0.1.0 and 0.2.0 were bumped by hand, and the release
# workflow's `integrity` job refuses a tag whose Cargo.toml or Cargo.lock
# disagrees with it — a binary whose --version lies is worse than no release.
# This puts both files at the version cog is about to tag, before it commits,
# so the bump commit is complete by construction rather than by memory.
#
# Usage: scripts/set-version.sh <x.y.z>
set -euo pipefail
cd "$(dirname "$0")/.."

v=${1:?usage: scripts/set-version.sh <x.y.z>}
[[ $v =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]] || { echo "set-version: not a version: $v" >&2; exit 2; }

# The FIRST `version = "…"` line is [package]'s; dependency tables never use that
# bare form here, but anchoring on the first match keeps it so if one ever does.
perl -0pi -e 's/^version = "[^"]*"/version = "'"$v"'"/m' Cargo.toml
# --workspace rewrites recount's own entry in the lockfile and touches no
# dependency; --offline because a version bump must not resolve anything.
cargo update --workspace --offline --quiet

grep -q "^version = \"$v\"" Cargo.toml || { echo "set-version: Cargo.toml was not updated" >&2; exit 1; }
grep -A1 '^name = "recount"$' Cargo.lock | grep -q "^version = \"$v\"" ||
  { echo "set-version: Cargo.lock was not updated" >&2; exit 1; }
echo "set-version: Cargo.toml and Cargo.lock at $v"
