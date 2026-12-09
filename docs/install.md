# Installing recount

There is no package in any registry. Each GitHub release carries prebuilt
binaries for three targets — see [Prebuilt binaries](#prebuilt-binaries),
which [mise](#through-mise) installs in one command — and everywhere else
recount builds from source. It is a single Rust binary with
no runtime state, no config file and no network access, so building it is the
whole installation.

## From source

```bash
git clone <this repo> && cd recount
cargo build            # ./target/debug/recount
cargo install --path . # ~/.cargo/bin/recount
```

`cargo build --release` if you are measuring anything: on the same corpus and
the same machine the bench's grep read 35.9 s in debug against 2.83 s in
release — 13x, a fact about the optimiser and not about recount. Release has
been faster since (~1.0-1.2 s); the ratio is the point. See [performance.md](performance.md).

Check what you got:

```bash
recount --version   # recount 0.3.0
recount doctor      # can a join even run here?
```

`recount doctor` is the right first command on a new machine. It always exits
0, so it is safe in a provisioning script, and it answers the only question
that matters before anything else: whether the connector roots exist, whether
there is a ledger, and whether the worktrees are alive. The machine-readable
verdict is `.join_readiness.ready` under `--json`. See
[cli.md](cli.md#recount-doctor).

## With mise

This section is about building from source; for the prebuilt binary, see
[Through mise](#through-mise). `mise install` brings in the Rust toolchain and [mbx](https://mr-boxington.jdx.dev),
the build cache every Cargo command run through mise goes through —
[development.md](development.md#the-build-cache) explains what that changes and
the one thing to know about it. `mise tasks` lists the tasks. The two that
matter for installing:

| task | what it does |
|---|---|
| `mise run build` | `cargo build` |
| `mise run install` | `cargo install --path . --force`, then refreshes shell completions |

`mise run install` regenerates the completion scripts after installing, into
whichever of these directories **already exists** — it creates none, so it is a
no-op on a machine without them:

| shell | directory | file |
|---|---|---|
| zsh | `${ZDOTDIR:-$HOME}/.zsh/completions` | `_recount` |
| bash | `$HOME/.local/share/bash-completion/completions` | `recount` |
| fish | `$HOME/.config/fish/completions` | `recount.fish` |

The refresh is part of install rather than a separate step because a shell
caches the completion file. Completions are generated from the same clap
command tree the parser uses, so they cannot name a command that does not
exist — but an install that skipped the refresh would leave yesterday's
commands completing until somebody regenerated it by hand, and nobody does.

## Completions by hand

```bash
recount completion zsh > "${ZDOTDIR:-$HOME}"/.zsh/completions/_recount
recount completion bash > "$HOME"/.local/share/bash-completion/completions/recount
recount completion fish > "$HOME"/.config/fish/completions/recount.fish
```

`elvish` and `powershell` are also accepted. The script goes to stdout alone —
this is the one command that does not print a human digest beside its output,
because the output is a shell program and a digest would be sourced as code.
See [cli.md](cli.md#the---json-contract).

## What it depends on

The spec sets a dependency budget: **serde/serde_json, clap, chrono, anyhow**.
Anything beyond it needs a justifying comment in `Cargo.toml`, at the
dependency. Two exist today:

- `clap_complete` — generating five shells' completion scripts from the parser's
  own command tree. It is clap's companion crate, pulls in nothing beyond clap,
  and the alternative is several hundred lines of hand-written shell that goes
  stale on the next flag.
- `tempfile` — dev-dependency only, for the fixture trees the degradation tests
  build.

There are no cargo features. The spec refuses a TUI, a daemon, network,
embeddings and persistence, so there is nothing to gate, and there is exactly
one build.

### Which pact it reads

Any. There is no pact crate and no shared schema: recount reads
`.pact/events.jsonl` as JSON lines, takes the ten fields the join uses (`at`,
`agent`, `path`, `invoked_from`, `detail`, and the attribution chain pact 0.11.0
began stamping: `harness`, `model`, `harness_session`, `harness_subagent`,
`branch`) plus five more `friction` uses (`kind`, `holder`, `ttl_secs`, `bead`,
`worktree`), and ignores every other field. A `refused` row without `holder`
gets it from its note (`held by <agent> …`), because some ledgers, crucible's
among them, write it nowhere else. `friction` also reads `.pact/messages.jsonl`
(`id`, `at`, `from`, `to`, `subject`, `kind`, `about`, `in_reply_to`, `thread`,
`handoff_from`) and, where they exist, the read receipts in
`.pact/read/<agent>.json` and the wave plan in `.pact/plan.json` (`at`, `edges`,
`waves`, `gates`). A field pact adds later is ignored until
recount has a use for it; a field it stops writing degrades the answer it fed,
never the parse.

Checked 2026-12-09 against pact 0.17.0's own ledger: 971 rows written by pact
0.7.4 through 0.17.0, 0 unparseable. Of the fields pact added after 0.11.0,
`holder_*`, `content_hash` and `head` are read by nothing, and `bead` and
`worktree` by `friction` only. The join does not use pact's `bead`: pact parses
the bead id out of the lease note when it writes the row, which recount does
itself at read time. The two agree on 86 of the 96 rows that carry the field. On
8 of the other 10, pact recorded `follow-ups`, which is not a bead id, from two
notes about filing a study's follow-ups ("study follow-ups: …"). On the
remaining 2 it recorded `pact-ey0` from a setup note that mentions that bead
only in passing. recount's reading finds none on all 10, and the mention
tiebreaker keeps its own reading for that reason. `friction` takes pact's field as given, so `follow-ups` shows up
there as a bead ([friction.md](friction.md#limitations)).

`testify` reads `pact audit --json` by shape, not by check name, so a check pact
adds later is testified without a change here; a finding that names no agent and
moment is passed through rather than failed.

## Prebuilt binaries

Every version tag — bare `X.Y.Z`, no `v` prefix, the first being `0.1.0` —
publishes a tarball per target, `recount-<tag>-<triple>.tar.gz`, holding the
stripped binary, `README.md` and `CHANGELOG.md`, plus a `SHA256SUMS` file:

| Target | Runner it was built and smoke-tested on |
|---|---|
| `x86_64-unknown-linux-musl` | `ubuntu-latest` |
| `aarch64-unknown-linux-musl` | `ubuntu-24.04-arm` |
| `aarch64-apple-darwin` | `macos-latest` |

musl means static, so the Linux binaries run on any distribution regardless of
glibc version, and inside `FROM scratch` images.

Verify what you downloaded. The checksums file covers every tarball:

```bash
sha256sum -c SHA256SUMS
```

Releases also carry a build provenance attestation, so you can confirm which
workflow, commit and run produced a tarball rather than trusting the filename:

```bash
gh attestation verify recount-<tag>-<triple>.tar.gz --repo <owner>/recount
```

**Intel macOS and Windows have no binary.** Intel macOS because GitHub retired
the runner image and cross-compiling would ship a binary nobody executed;
Windows for the reason below. Both build from source.

### Through mise

mise's GitHub backend reads those releases directly, so on the three targets
above the binary is one command, with no Rust toolchain involved:

```bash
mise use -g github:chussenot/recount@latest   # or @0.3.0 to pin
recount --version
```

mise picks the tarball for the machine's target from the release's asset
names and finds the binary inside the tarball's top-level directory, so the
asset naming above is what this depends on: `recount-<tag>-<triple>.tar.gz`,
with the bare `X.Y.Z` tag. Changing either breaks every `mise use` already in
someone's config. To pin it for a repository rather than a machine, put the
same line in that repository's `mise.toml`:

```toml
[tools]
"github:chussenot/recount" = "0.3.0"
```

Pin a version rather than `latest` there: a pact audit read through recount
is only as stable as the recount that joined it. Where `api.github.com` is
out of reach, mise's GitHub backend cannot list versions. In a sandbox that
answers it only for some repositories, for instance, use mise's `http:`
backend on the release URL, with the checksum from `SHA256SUMS`:

```toml
[tools]
"http:recount" = { version = "0.2.0", url = "https://github.com/chussenot/recount/releases/download/0.2.0/recount-0.2.0-x86_64-unknown-linux-musl.tar.gz", checksum = "sha256:ffe7883c1ae928a0625d5d41135144a67f44ccf15c7a539db4e0e9280a889e60" }
```

`mise run install` ([With mise](#with-mise)) is something else: it builds
this checkout from source.

## What is not promised

- **No MSRV.** Neither CI nor the release pins a toolchain: CI uses whatever
  stable Rust the `ubuntu-latest` image ships, and the release installs
  whatever stable is current when it runs. Pinning one would be making a promise
  nobody made.
- **No Windows.** Not an omission. recount resolves
  `~/.claude/projects/<encoded-path>` from POSIX absolute paths, shells out to
  `git worktree list --porcelain` and compares the results as unix paths, and
  every test fixture builds a POSIX tree. A Windows binary would compile and
  then be wrong in ways no test here would catch.
- **The full test suite runs on Linux only.** The release builds each target on
  its own native runner and smoke-tests the binary it just produced — version,
  the presence in `--help` of every command [cli.md](cli.md#commands) documents
  (read from its `### recount <cmd>` headings; until after 0.2.0 it was a
  hardcoded list that missed `testify`), `doctor` in an empty directory, and
  completion generation — but `cargo test` itself runs in one CI job on
  `ubuntu-latest`.
  A macOS binary is therefore known to *run*, not known to *pass the suite*.

These are stated rather than quietly implied, because a reader who assumes
otherwise finds out at the wrong moment.

## See also

- [cli.md](cli.md) — every command, flag, exit code and JSON shape
- [development.md](development.md) — building, testing, and why each gate exists
