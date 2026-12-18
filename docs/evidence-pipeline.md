# Evidence pipeline

## Input preparation and snapshot

Configuration loading resolves the project's Cargo metadata once, respecting configured
features, `locked`, and semantic offline mode. Full metadata can initialize
`Cargo.lock` before a measurement begins; a no-dependencies fallback supports
incomplete/offline projects. Source-root discovery, target identity, test-target discovery and
benchmark target-directory lookup share this result. The MSRV practice and
semantic identity's check that Cargo can load the project reuse it only
when it was read with the flags they would pass (default features offline for
the MSRV check, `--all-features` for semantic identity); otherwise they run
their own `cargo metadata`.

Local path packages get their lockfile here too. A package inside the
project that the project depends on by path but that is no member of any
workspace the metadata describes (Scratchpad's `crates/egui_phosphor` and
three others, whose `Cargo.lock` is ignored by Git) is linked to
rust-analyzer as a Cargo project of its own, and the `cargo metadata` and
`cargo rustc --print cfg` rust-analyzer runs there write its `Cargo.lock`
during the run: a new input, so a fresh checkout's first run stopped with
`added crates/egui_phosphor/Cargo.lock`. Configuration loading now runs that
same `cargo metadata` (resolving, `--offline` in semantic offline mode,
never `--locked`) in each such package that has no `Cargo.lock` beside its
manifest, before any snapshot. It creates a missing lockfile and leaves an
existing one as it is; a package Cargo cannot resolve keeps none.

A command that only labels or enables evidence (a probe such as
`rust-analyzer --version`, `rustc --print cfg`, `git rev-parse`,
`cargo --version`, `cargo llvm-cov --version`, `time --version`, or the
configuration's `cargo metadata`) has the same bound as the command whose
result it labels or enables: `identity_timeout_seconds` for the analyzer's
version and the target cfg set of semantic identity,
`verification.timeout_seconds` for Git history, coverage and resource
profiles, and the default command bound of 10 minutes otherwise. A late
answer on a busy machine is still the answer; only a probe that never
answers is stopped. Waits that decide no evidence keep short bounds:
opening the evidence store or run history, and the language server's
shutdown after its answers are in.

`InputSnapshot` captures toolchain provenance and the quality-input fingerprint
before extraction. `RunContext` owns that snapshot, the source/test inventories,
extracted facts, and a lazily initialized module graph. It is prepared for the
tools a run produces: Cargo target identities and source or correctness facts
only when one of them reads facts, semantic identity only when one reads it. Producers and their
artifact consumers use this same fingerprint rather than independently
fingerprinting after expensive commands.

Local path dependencies (including sibling repositories) are fingerprinted by
content without being added to the measured source scope. Their nearest workspace
manifest, lockfile and toolchain/Cargo configuration are included for inherited
settings. An unresolved local dependency graph makes the fingerprint partial.

V5 fingerprints also cover the configured helper sources, manifests, lockfiles,
and local workspace/dependency inputs. Helper metadata is resolved before the
snapshot, including initial lockfile preparation; missing helper metadata cannot
produce complete evidence. A separate `helper_digest` lets campaign comparisons
reject helper changes independently of intentional measured-source changes.
Helper executables use locked, optimised (`--release`) builds in per-manifest
cache targets (under `helpers/builds` in rqlens's cache directory:
`$RQLENS_CACHE_DIR` when set, else `$XDG_CACHE_HOME/rqlens`, else
`~/.cache/rqlens`), not ordinary project Cargo output. This prevents same-named executables from another checkout
from being selected merely because a shared output path exists. A
bundled helper (the checkout's `rust_helpers` or the copy generated for
installs) is built by Cargo only when a stamp beside its executable does not
match: the stamp records every file of the helper package, its workspace
manifest, lockfile and toolchain files, the `rustc` and `cargo` versions, the
Cargo configuration files and build environment (except `PATH`) where it is
built from, and the executable's size and modification time. Any mismatch,
unreadable file or missing version falls back to `cargo build`, which writes a
new stamp only if the inputs did not change while it ran. A configured
`rust.helper_manifest` may read inputs rqlens cannot list, so it always asks
Cargo. Campaign tool
builds likewise use a dedicated target, and captures freeze the main executable.
Each helper runs as up to one process per core, with at least 64 files per
process, and their outputs are joined in file order. The helpers write compact
JSON. `rust_facts` leaves out the per-file `lexical_scopes` records, which
rqlens does not read; a direct caller that wants them sets
`RQLENS_LEXICAL_SCOPES=1`.

Automatic fingerprint inputs include Rust sources, Cargo manifests and lockfiles,
Cargo configuration, Rust toolchain files, rustfmt/Clippy configuration, and the
license/security/contribution/changelog files inspected by verification.
`fingerprint_inputs` adds explicit project-relative files or directories of any
file type, including assets consumed by `include_str!`, build scripts, or tests.
It does not accept glob patterns. Missing or unreadable inputs make the
fingerprint incomplete. Cargo's configured target directory and the analysis
output are excluded from automatic scanning.

A pre/post check detects changes in input contents, existence, observability,
configuration, Git state, or toolchain evidence. It is not a filesystem lock or
sandbox: run CI against a stable checkout, and do not list generated analysis
output as an input. A change that occurs and is completely reverted between
checkpoints cannot be detected by these checkpoints.

The snapshot also keeps each source and helper input file's own content
digest, so a failed check names what changed: the checkpoint that found it,
the changed fingerprint components, and the added, removed and modified paths
(the first twenty, then a count of the rest). When an added file is a
`Cargo.lock`, the error adds that it is most likely a lockfile Cargo wrote
during this run for a package that had none (one resolved only later, such
as another project or a path package offline without its dependencies) and
that running again will find it in place. Run history keeps the same
paths in `run_input_change`. A change to Git state, the toolchain or the
configuration alone names no files. The fingerprint digests and what they
cover are unchanged.

A long run also checks its inputs immediately before and after each
expensive child process whose result it would publish: `cargo llvm-cov` for
`coverage`, `cargo test` for `correctness-run`, and the `cargo test` of
`practices`. A change made earlier stops the run before the child starts, and
a file the child itself writes into the tree stops it as soon as the child
ends, with the same diagnostics. These checks only fail sooner: they publish
nothing, and the mandatory check before publication is unchanged. A change
that is later reverted now stops the run where the final check alone would
have passed.

The `cargo test` of `practices` and that of `correctness-run` are the same
command. One process runs it once: a tool whose request is identical
(arguments, environment, working directory, timeout and output bounds) and
whose snapshot has the same complete fingerprint as the run that executed it
uses that observation, its output, status and duration, whether it passed,
failed, timed out or was truncated. Each tool still checks its inputs before
and after its use, and the observation is offered only once the check after
the execution passed, so the inputs are proved unchanged from the execution
until every use. `enforce`, which measures practices and then `all`, and
`measure correctness-run practices` start the test command once. Each tool
reports the observation in its own way; run history records the command once
and an `observation-reused` phase for the tool that reused it.

When a run produces both coverage and `correctness-run` and no plain test
run is available, `correctness-run` takes its per-test statuses from the
`cargo llvm-cov` run of coverage instead of starting `cargo test`: that run
executes the same test selection (`cargo llvm-cov` passes the same scope,
feature and harness arguments to `cargo test`), and its standard output
carries the same libtest lines. Only a coverage run that passed, completed
with untruncated output, produced an export coverage could read and was
bracketed by passing input checks is used; a failed, timed-out, incomplete
or unreadable coverage run is never a source of statuses, and
`correctness-run` runs the plain suite instead. It also runs the plain suite
when practices is part of the same run (practices runs the plain suite
anyway and shares it), and with `--no-coverage-tests` on `measure` and
`enforce`. Every test observation is published with how it was made:
`test_run` and the practices test check in `practice_check` record
`observation` (`executed` by the tool, `shared` with an earlier tool of
the run, or `reused` from an earlier command, below), `observed_at` and
`observed_run` (when the execution started and its run in run history), and
`measure` ends the line of `correctness-run`
and practices with the same, such as `tests: plain build, executed`. An
observation from the coverage run is labelled: `test_run.test_build` and
every observed `test_case.test_build` say `instrumented` (otherwise
`plain`), `test_run.observation` says `shared`, and the output says
`tests: instrumented build of this run's coverage run, doc-tests not
observed`. The instrumented build takes `cfg(coverage)`
branches and runs slower, so a test that behaves differently there is
reported as it behaved there. Doc-tests are not part of the coverage run:
`test_run.doc_tests_observed` is false (it is true only for a plain
`cargo test` without `--all-targets`, the only run that executes them), no
test case is ever published for a doc-test, and practices keeps checking
them with its own `cargo test --doc`. Run history records an
`observation-from-coverage` phase and no `cargo test` command.

### Reusing a passed test run

A later command on unchanged inputs uses a passed `cargo test` observation
an earlier command made instead of executing the suite again: `verify` after
`verify` or `enforce`, the practices of `enforce` after `verify`, a
`correctness-run` with `--no-coverage-tests` after `verify`. Only a plain
run is ever stored, and only when it passed and completed (exit status 0,
no timeout, no truncated output, no capture failure), when its inputs were
checked unchanged before and after it ran (the checks above, then the
check before its tool was published, in whose transaction it is stored),
when the project's files were identical before and after it ran, and when
the slow tier has not found a flaky test (below). Every new execution
replaces the stored observation, by itself when it qualifies and by
nothing otherwise, so a later failure always ends an earlier pass.

An observation is reused only under the same key, the digest of:

- the request: program, argument vector, working directory, the environment
  rqlens adds, timeout and output bounds;
- the source digest of the fingerprint (Rust sources, manifests, lockfiles,
  toolchain and Cargo configuration files, local path dependencies and
  declared `fingerprint_inputs`), without Git state: committing unchanged
  content does not invalidate it;
- every file Git lists in the project, tracked or untracked but not ignored,
  by path and content, outside the evidence directory and Cargo's target
  directory: test fixtures and `include_str!` assets the source digest does
  not cover. Outside a Git work tree, or when a listed file cannot be read,
  there is no key and nothing is reused;
- the toolchain (`rustc -vV`, `cargo --version`);
- the fingerprint's configuration digest, which covers the lens settings,
  the build environment Cargo reads (`RUSTFLAGS`, `CARGO_*` build and profile
  variables, wrappers, `PATH`, `HOME`, `CARGO_HOME`, `RUSTUP_*`) and the Cargo
  and Clippy configuration files of the project's ancestors and Cargo home;
- every environment variable of the process except `_`, `OLDPWD` and
  `SHLVL`, which a shell changes between commands, and the temporary
  directory variables `TMPDIR`, `TMP`, `TEMP`, `TEMPDIR` and
  `NIX_BUILD_TOP`: a test may read any other. `nix develop --command`
  exports a new `/tmp/nix-shell.XXXXXX` as all five on every invocation, so
  with them no observation was ever reused there; where a test keeps its
  scratch files does not decide its result, and what an earlier run left in
  that directory is no input a reproducible test reads;
- the evidence store told to child processes, the operating system and the
  architecture.

Git `HEAD` and history are not part of the key, by decision D2: a test that
reads them is not re-run when only they change. Tests that read files
outside the project other than those named above, the network, the clock or
other processes are not covered either; the reused observation is what the
suite did on these inputs then, not a guarantee of what it would do now.

The stored observation keeps its original time and run: `test_run` and the
practices test check record `observation = 'reused'` with that
`observed_at` and `observed_run`, the output reads `tests: plain build,
reused: observed <time> in run <id>, not executed now`, and run history
records an `observation-stored` phase and no `cargo test` command. It is
kept in `lens.db` under the pseudo-tool `test-observation` (table
`test_observation`, at most one row; standard output up to 16 MiB, with
the tails of both streams), so it shares the evidence's lifetime and output
directory. `--no-reuse` on `measure`, `verify` and `enforce` executes the
suite again (and stores the new observation).

The slow tier is not affected: `verification.flaky_test_runs` above 1 makes
`verify --slow` run every test executable that many times itself, never
from a stored observation. While the latest slow-tier evidence counts a
flaky test (`rust.tests.flaky-repeat`, `summary.flaky_test_count` above 0),
no observation is stored or reused, since a single pass of a suite known to
be flaky stands for nothing.

### Tests without a status

`correctness` and `correctness-run` publish every test the measured
sources declare; a test the observed run did not report says why it has no
status, in `test_case.last_status` and `test_case.status_reason`:

- `not_applicable`: the test is in code the target Cargo builds for here
  does not compile, judged as for [semantic identity](#generated-semantic-identities)
  (`rustc --print cfg`, the packages' features, `cfg(test)` set): its own
  `#[cfg(windows)]` on Linux, or a file only such code declares, such as a
  `#[cfg(all(test, windows))] mod tests;` or a crate under `#![cfg(windows)]`.
  The reason is `not compiled for this host: cfg(<condition>)`. No test
  command on this host can run it, so it is neither a failure nor unknown;
  `test_run.not_applicable` and `test_layer.not_applicable` count it. A
  condition the lens cannot evaluate is not false, and its tests stay
  `unknown`.
- `not_covered`: the test is in a package the configured test command does
  not select: with `verification.workspace` every member of the project's
  workspace but `verification.exclude`, otherwise the workspace's default
  members. A path dependency that is no member of the workspace, or a
  separate package under the source roots (Scratchpad's `crates/egui_phosphor`,
  `crates/linux_file_watch` and `xtask`), is such a package. The reason is
  `package not covered by \`cargo test …\``. `test_run.not_covered` counts
  them, and a run that executed tests (`correctness-run`) is partial with
  the missing input `N tests were not executed: cargo test … does not select
  their packages, <package> (<count>), …; add the packages to the workspace
  or leave them out of the source roots`.
- `unknown`: any other test without a status, including every test when
  nothing was executed (`correctness`).

A test the run reported keeps its observed status whatever its condition or
package. `test_run.unknown` no longer counts `not_applicable` or
`not_covered` tests, so they do not make `--fail-on test-failure` fail as
unknown. A `not_covered` test is not counted as a failure either, since
nothing failed: it is a gap in what was executed, so it is reported as
partial evidence. Like any partial evidence it keeps `--fail-on partial`
from passing, and `--fail-on test-failure`, which requires complete
`correctness-run` evidence, reports it as an input failure naming that gap
rather than as failed tests. The map's correctness risk still counts both
as unknown tests (its scoring is unchanged).

### Keeping the coverage build

`cargo llvm-cov` removes the workspace's instrumented build before each run,
so every coverage run compiled the workspace and its test executables again.
Coverage now keeps the build of its previous run when that is safe: it runs
`cargo llvm-cov clean --profraw-only`, which removes the profiles of earlier
runs, then `cargo llvm-cov --no-clean`, so Cargo rebuilds only what changed
and the export reads only this run's profiles. (`--no-clean` alone would
merge old profiles into the counts.) What a kept build could still carry is
a test executable of a target that no longer exists, or one built for other
settings, which the export would read. So the build is kept only when a
stamp beside it (`rqlens-coverage-build.json` in cargo-llvm-cov's target
directory) records:

- the same key: the content of every manifest and lockfile the input
  snapshot read, the toolchain (`rustc -vV`, `cargo --version`), the
  cargo-llvm-cov version, the scope, feature and harness arguments, the
  fingerprint's configuration digest (lens settings, Cargo's build
  environment and configuration files), the `LLVM*` and `CARGO_LLVM_COV*`
  environment, the build-directory layout opt-out (below) as the commands
  see it, and every workspace package's targets and features;
- that the run which wrote it completed: the stamp is marked incomplete
  before every run and complete only after a passed one;
- the files that run left in the build's `debug` and `release` profile
  directories (name, size, modification time), equal to those there now, so
  a build another program made in the same directory is never kept.

Anything else, a stamp that cannot be read or written, an unknown part of
the key, a failed profile clean, and `--no-reuse` clean the build as before.
The coverage evidence says which happened in
`observed_inputs.instrumented_build` (`kept` or `rebuilt`).

### Coverage that missed the tests

cargo-llvm-cov builds its report from the executables it finds in its build
directory, not from those Cargo ran. Cargo 1.100 always builds with its new
build-directory layout (test executables in
`build/<package>/<hash>/out/`, no `deps/`), and cargo-llvm-cov 0.8.5, which
searches `deps/`, then reports from the binaries Cargo copies to the profile
directory alone: every unit and integration test is left out, code they
exercise reads as never run, and no `#[cfg(test)]` code is in the report.
(On Scratchpad: 25.68% line coverage, published as complete.)

Coverage therefore runs its `cargo llvm-cov` commands (the profile clean and
the run that builds, tests and reports) with
`__CARGO_TEMPORARY_BUILD_DIR_NEW_LAYOUT_OPT_OUT=1`, Cargo's switch back to
the layout with `deps/`; Cargo reads only the value `1`. It is set whatever
the versions: Cargo without the new layout ignores it, and a cargo-llvm-cov
that reads the new layout still reads the old one, which older Cargo builds.
A value the environment already sets is left as it is. The evidence records
the value in `observed_inputs.build_layout_opt_out` and the layout the build
directory has after the run in `observed_inputs.build_layout` (`deps`, or
`build-dir` when it has no `deps/`).

Whatever the versions, coverage is published as complete only when its report
can have covered the tests that ran. The export lists every function of
every executable it read, also those of files it leaves out of its file
table (such as `tests/`), and a test executable contains its tests. So when
the run's libtest output shows a test that ran, the project has test code
(inline tests: `#[test]` functions, `#[cfg(test)]` items, files only test
builds compile; or an integration test target), and the export lists no
function starting in that code, coverage is partial with the unsupported
gap `cargo llvm-cov's report lists no function of the project's test code
although tests ran: it did not read the test executables ... (build
directory layout: <layout>)`. Its rows are still published; the tests' own
statuses from the same run are unaffected. A report that read only some
test executables is not detected.

Before this was built, both methods were compared on copies of this
repository, dutch-flashcards and tursobench (`docs/performance-ideas.md`,
stage 8): an unchanged second run, a run after a source edit, after a test
target was renamed and after one was removed (with a source edit). The rows
coverage publishes were identical wherever the project's own coverage is
deterministic; tursobench's covered counts differ between any two runs of
the same method, and there the exports had the same structure (files,
counts, regions and functions) except after the removed target, whose stale
executable the kept build still exported: the case the target set in the key
excludes.

Each checkpoint, the initial capture) and every re-check, computes the
fingerprint once and re-reads every input file's content; size and
modification time are never trusted. Consumers inside a run take the
fingerprint from the snapshot instead of computing it again: API rule
coverage during publication, the semantic identity cache key (a miss computes
the source digest again before storing its result, so no entry is stored
for sources that changed while they were analysed), and `verify` and
`adoption`, which judge current evidence against their snapshot and are
proved current by the check before publishing adoption. The Git state takes
three processes per checkpoint; the `rustc` and `cargo` version probes run
once per process and directory, so a toolchain replaced while rqlens runs
without a change to a toolchain file goes unnoticed until the next command.

### Helpers built inside a coverage run

rqlens runs its helpers (`rust_facts`, `ast_hasher`) as programs it builds
itself with `cargo build --release`. When rqlens runs inside a
`cargo llvm-cov` run, as it does when this repository's tests start it, that
nested build inherits cargo-llvm-cov's compiler wrapper, so a helper of the
measured workspace is built instrumented and writes its profile where the
run collects profiles. cargo-llvm-cov's report, however, reads only the
executables under its target directory's `debug` directory (searched
recursively for the names of the workspace's targets, except `build`,
`incremental` and `.fingerprint`), and the helper was built in rqlens's
cache: it ran, its counts were collected, and its own code was reported as
never executed by it (here `rust_facts/main.rs` at 22% of lines, from the
helper's unit tests alone). Cargo also does not rebuild when only the
compiler wrapper changes, so an instrumented helper left in the cache served
later ordinary runs, which then wrote `default_*.profraw` files into the
measured project.

The rule: inside a cargo-llvm-cov run (`CARGO_LLVM_COV` or cargo-llvm-cov's
compiler wrapper `__CARGO_LLVM_COV_RUSTC_WRAPPER` is set), rqlens builds its
helpers in that run's target directory, the directory `LLVM_PROFILE_FILE`
names, under `rqlens-helpers/<manifest digest>`, never in its cache, and
links each helper it runs into `debug/rqlens-helpers/<manifest digest>/`
there, where the report reads it. Without an absolute `LLVM_PROFILE_FILE`
the build goes to `coverage-builds/` in the cache, which ordinary runs never
use. Nothing else differs inside a coverage run: the same helpers run with
the same arguments, built by the same command behind the same stamp.
`rqlens measure coverage` empties `debug/rqlens-helpers` before each run, so
the report reads only the helpers that ran in it, as they were when they
ran; their build stays and is rebuilt only when its stamp's inputs change.
The coverage build's stamp lists the files the report may read the way the
report searches for them, linked helpers included.

cargo-llvm-cov searches `debug` unless it is given `--release` or a
profile, which `rqlens measure coverage` never passes. A project whose own
tests build its binaries with a nested Cargo run elsewhere still has them
reported as not executed; cargo-llvm-cov's README ("Get coverage of external
tests") describes where such builds must go.

## Publication

Evidence lives in `lens.db` (`src/store.rs`). Publishing a tool replaces all
of its rows in one transaction; readers see either the previous rows or the
new ones. Every tool's artifact row records the input fingerprint it was
produced from.

`measure` publishes its tools group by group, in the order of the run. Each
tool that executes the project or reads files outside the fingerprint
(coverage, correctness-run, practices, practices-slow, semantic-api,
source-expansion, type-health with the rustdoc inventory, balance-risk) is a
group of its own; consecutive static tools form one group. A group's
transaction starts when its first tool does: for each tool it decides whether
the evidence is current (below) and produces the tool, reading earlier tools'
rows as they stand in the store; then it checks that the inputs still match
the snapshot, and only then commits the group's rows. Every published tool is
thereby produced between two passing checks: the capture or the previous
group's check before it, its group's check after it. A changed input fails
the check with the error naming the changed files; the group in progress and
every later one are not published, while the groups published before it stay
as they are. They are correct for the fingerprint they record, which is the
snapshot's, not the changed tree's. A producer error likewise stops the run and
discards its group. Coverage and test runs are thus never lost to a change
found after they were published, and a change during static tools discards
at most the static tools since the last executing one, seconds of work. One
check per static tool was measured at 14 checks and 0.53 s more for
`measure static` on this repository (1.5 s), which is why static tools share
one. The store's write lock is held while one group is produced and
published, not for the whole run, so another process may publish between two
groups; what a tool reads is read inside its own group's transaction.

A run stopped part way leaves some tools new and some as an earlier run left
them. Nothing takes that for one current measurement: `check`, `enforce` and
`verify` judge each tool's evidence on its own, by the fingerprint it records
against the current inputs. A tool left from earlier inputs is stale (or
missing), whether the tree keeps the change or returns to what the new tools
saw, so `--fail-on partial` fails; only a tool whose recorded inputs equal
the current ones counts as current, as for any single-tool `measure`. The
next `measure` on unchanged inputs reuses the static tools the stopped run
published and produces the rest.

Other publications (`adoption`, review, calibration, imported evidence) keep
one transaction for everything they publish and check the inputs once before
committing. The transaction is not a filesystem lock: a change that occurs and
is completely reverted between two checks cannot be detected.

### The store's write-ahead log

A commit writes the changed pages to `lens.db-wal`, Turso's write-ahead log,
before they reach `lens.db`. Turso 0.8.3 copies them into the database on its
own after a commit that leaves more than 1,000 pages in the log, but it
empties the log only when a connection is closed, which the `turso` crate
never does, and a process's first commit appends to whatever log an earlier
process left. Before this was handled, every command that committed only
once (`measure hotspots`, or a run stopped after its first group) left the
log longer by about all it published: about 36 MB per `measure hotspots` on
Scratchpad, 1.08 GB after a day of such runs beside a 29 MB database. Turso's
shared index of the log (`lens.db-tshm`) holds 262,144 pages (64 blocks of
4,096), 1.08 GB with 4 KiB pages; once it is full, a transaction that has to
add pages to the log is told the database is locked, and the store waits up
to an hour for a lock (another process's measurement can hold it that long),
retrying at full CPU. Measurements hung.

So the store empties the log itself (`src/store/log.rs`). After every commit
it runs `PRAGMA wal_checkpoint(TRUNCATE)`, which copies the remaining pages
into the database and truncates the log to zero bytes; between commits the
log holds at most one transaction's pages, and after a run none. On open, a
log an earlier process left is truncated the same way, so a store with a long
log from an older build recovers on the next run without help: Scratchpad's
1.08 GB log took 3.0 s to fold, and `measure hotspots` then took 18 s
instead of hanging. A truncation never waits: while another process reads an
older snapshot or writes, it does nothing, and the log is truncated after a
later commit or on a later open. When the log is still larger than 256 MiB
after such an attempt, rqlens prints a warning naming its size and how to
reset the store; when it holds more pages than Turso can index, opening the
store fails with that message instead of hanging. Resetting means deleting
`lens.db` with its `-wal` and `-tshm` files: it holds only current evidence,
which the next `measure` produces again. Run history records each truncation
as an `evidence-checkpoint` phase (`docs/run-history.md`).

On Scratchpad a truncation after a commit takes 5 to 7 ms, within the
run-to-run variation of `measure hotspots` (1.7 to 2.0 s).

## Reusing current evidence

`measure` (and the `measure all` of `enforce`) does not produce a tool again
when its published evidence is current. Producing it again would publish the
same rows (`contracts/determinism.md`), so the rows, their `measured_at` and
the rest of the store stay as they are, and the tool is reported as
`<tool>: complete, reused: measured <time> from the same inputs`. Evidence is
current when all of these hold:

- the tool is a static re-analysis: hotspots, clones, escape-hatches,
  reliability, architecture-rules, api-health, type-health with the syntax
  inventory, function-risk, test-quality, correctness, locality, leverage,
  module-cohesion and map. Tools that execute the project or observe other
  programs (coverage, correctness-run, practices, practices-slow, semantic-api,
  source-expansion, type-health with the rustdoc inventory) and balance-risk,
  which reads the files its configuration names, are always produced;
- its artifact is complete, without a `missing`, `stale` or `unsupported` gap,
  and records the snapshot's complete input fingerprint, which covers the
  sources, configuration, toolchain, helper and Git state;
- it was produced by the same rqlens executable (its size and modification
  time, as run history's `rqlens_build`);
- for tools that read semantic identity, the same analyzer surroundings as
  the semantic identity cache key: analyzer version and executable, sysroot,
  `CARGO*` and `RUST*` environment, Cargo home and Cargo configuration
  outside the project, analyzer settings (among them whether the pass builds
  build scripts and procedural macros, so light and heavy evidence are never
  reused for each other) and target directory; for module-cohesion and map,
  which read Git history, the same Git version, effective Git configuration
  and `GIT_*` environment;
- every other tool's evidence it read still has the rows it read: the
  digest of those rows, recorded when it was published, equals the digest of
  the rows now, whether that tool was reused, published again in this run or
  not part of it. A tool that reads its own earlier evidence, or evidence
  without a recorded digest, is never reused.

`artifact_basis` (one row per tool: rows digest, build, surroundings digest,
whether it may be reused) and `evidence_read` (the other tools' evidence it
read, with their digests) record this with every publication of `measure`,
also with `--no-reuse`. They are not part of the tool's row digest.
Publications made outside `measure`, such as `adoption`, carry no basis, so
tools reading them are measured again.

Preparation follows the decision: the run first finds the tools it must
produce (those not current, and those reading evidence an earlier tool of the
run produces), then builds source facts, correctness facts, Cargo targets and
semantic identity only for them. A run whose static tools are all current
extracts no facts at all. Each tool's decision is made again inside its group's
transaction, so no other process publishes between deciding and publishing
that tool, and the group's check before publishing still compares the inputs
with the snapshot. A tool found current when the run started but no longer at its turn
(another process replaced evidence it reads in between) was not prepared for:
the run stops with an error asking to measure again, keeping the tools
published before it.

`--no-reuse` produces every tool again. Determinism comparisons, which
compare two productions, use it.

## Generated semantic identities

`rust.identity_build_macros` decides when rust-analyzer builds the measured
project's build scripts and procedural macros, which runs their code: `false`
(the default) never, `true` in every pass, `"heavy"` in heavy passes only. It
is a trusted-project opt-in, not safe for arbitrary untrusted source; nothing
turns it on unless the configuration says so. `rqlens enforce` is a heavy
pass, and `rqlens measure --heavy` measures as one; `measure`, `verify` and
the other commands are light. With `false`, `--heavy` and `enforce` build
nothing. The semantic cache key includes whether this pass builds them and,
while it does, the content of declared `fingerprint_inputs` such as protocol
XML. Feature selection is supplied once (`cargo.features = "all"`), not
duplicated in Cargo extra arguments where it would prevent build-script
loading.

Unresolved references come in two classes. An unresolved path, and any
reference the analyzer did not answer (a timeout, an error, an unmapped
generated or unindexed definition), is a gap: identity-reading evidence
(locality, leverage, map, module cohesion, architecture rules) is partial.
A method call or field access the analyzer found no definition for while
build scripts and procedural macros were not built is a weaker class,
status `unresolved_without_macros`: its receiver's type may come from code
only they make visible (a cfg a build script sets, as for proc-macro2's span
positions, or a derive, as for clap's `Cli::parse`), so building them may
resolve it. It counts in `semantic_identity.unresolved_count` and
`unresolved_by_status`, its sites are listed in
`semantic_identity.unresolved_without_macros` (`path:line:column name`, the
column from 1 in the UTF-16 units the analyzer was asked in, with
`unresolved_without_macros_count` and a note saying what building them may
do), but it does not make the evidence partial, and architecture rules do not
count it as an edge they cannot judge. When they were built, nothing more
could have been done: such a reference keeps the status `unresolved` and is a
gap. `semantic_identity.macros_built` says which pass produced the evidence.
`identity_resolution = "required"` rejects what makes evidence partial, so
it accepts a light pass whose only unresolved references are of the weaker
class.

The references that make the evidence partial are published with their
sites too. When rust-analyzer ran, `semantic_identity.unresolved_gap_count`
counts them exactly and `semantic_identity.unresolved_gap_sites` lists the
first 200, in file and reference order, as `path:line:column name
(status)` (the column as for the weaker class; the status says why:
`unresolved`, `timeout`, `error: …`, `unindexed_project_definition`,
`unmapped_generated_definition`, …), and the gap reads `semantic identity
is incomplete: N dependency references were not resolved (their sites are
in artifact_input semantic_identity.unresolved_gap_sites)`, or `the first
200 sites are` when there are more. Both are computed from the reference
results after resolution, so a resolution restored from the semantic cache
lists the same sites as the run that stored it. Without rust-analyzer every
reference is unresolved and none is listed.

rust-analyzer is given the Cargo project of every measured file: the
workspace of a package a loaded metadata lists as a member, else the
package's own manifest. It answers for a file from the first loaded crate
that contains it, so the order matters when two projects contain the same
file. A local package that a loaded workspace has only as a path
dependency, no member (Scratchpad's `crates/linux_file_watch`, whose root
manifest has no `[workspace]`), is in that workspace's crate graph too, but
without its dev-dependencies, which Cargo resolves only for members; its
tests' references through them (`tempfile::tempdir().path()`) went
unresolved there although its own project resolves them. Such packages'
projects are therefore linked first, then the others in path order.

The evidence store holds one result per tool. Light and heavy evidence of the
same inputs have the same input fingerprint (the pass is not configuration
the fingerprint covers), but the analyzer settings in their reuse basis
differ, so a pass never reuses the other's evidence: a light `measure` after
`enforce` measures the identity-reading tools again without macros and
replaces the heavy evidence, and `enforce` after a light `measure` measures
them again with macros. The other static tools do not read identity and are
reused across passes. `rqlens check` judges whatever the last pass published:
after a light pass, weaker unresolved references leave the evidence
complete; after a heavy one, any unresolved reference makes it partial, and
`enforce`'s `partial` gate fails on it.

## Semantic identity cache

A resolution is stored under a key of what rust-analyzer's answers, and
rqlens's reading of them, depend on, and nothing else:

- the cache format (version 24) and rqlens version;
- the analyzer's version and canonical executable, the toolchain snapshot
  (`rustc` and `cargo` versions, host, LLVM), the sysroot, and every
  environment variable whose name starts with `CARGO` or `RUST`;
- the Cargo home, and Cargo configuration files above the project and in the
  Cargo home;
- the settings sent to the analyzer (build scripts and procedural macros,
  `features = "all"`, all targets, offline arguments) and the linked Cargo
  projects in the order they are linked;
- the Cargo target directory and the local package roots, which decide
  between `unindexed_project_definition`, `unmapped_generated_definition` and
  external;
- the content digest, as the input snapshot read it, of every Rust source,
  `Cargo.toml`, `Cargo.lock`, `rust-toolchain(.toml)` and `.cargo/config(.toml)`
  under the project, its source roots and every local package of the loaded
  workspaces, and of the declared `fingerprint_inputs` while
  `identity_build_macros` is on;
- each measured file's path, module and target identity, and its candidate
  references with their positions, in order.

Candidates leave out references in code the measured target does not compile
([code the measured target does not
compile](measurement-upgrades.md#code-the-measured-target-does-not-compile)),
which `rustc --print cfg`, the packages' features and Cargo's build target
decide; what decides those (toolchain, `CARGO*` and `RUST*` environment,
Cargo configuration, manifests) is part of the key. Which references were
left out is computed again on every run, hit or miss.

Lens policy, limits, architecture rules, history, profiles, adoption,
verification settings, the output directory and non-Rust documents are not
part of it. Paths inside the project are written relative to it, so another
output directory or another checkout of the same content at another path has
the same key. When the sources were not all read, or the analyzer version or
sysroot is unknown, nothing is cached.

Entries are files in `semantic-identity` in rqlens's cache directory
(`$RQLENS_CACHE_DIR` when set, else `$XDG_CACHE_HOME/rqlens`, else
`~/.cache/rqlens`), named by the project's package names
and the key. Each holds the summary and every candidate's result; definition
paths inside the project are stored relative and rebased on restore, while
paths outside it stay absolute. Those under the Cargo home, the sysroot and
its library sources, `RUST_SRC_PATH`, an immutable package store, the target
directory or a local package outside the project are covered by the key; any
other binds the entry to its checkout. An entry is written to a temporary
file and renamed, and restored only when its format, a second digest of the
key and the digest of its contents all match; anything else is a miss. A
process holds a lock on the key while it resolves, so a second process with
the same inputs waits and then hits. A restore marks the entry used; each
project keeps its 8 most recently used entries, so alternating between a
baseline and a branch hits both.

A resolution is not stored when any reference timed out or failed with an
error, when rust-analyzer was unavailable, or when the sources changed while
they were analysed. Writing is best effort: a failure is reported on stderr
and the measurement continues. The hit or miss is execution telemetry
(`contracts/determinism.md`), never evidence.

Positions are counted in UTF-16 code units, the protocol's default and the only
encoding rqlens offers when it initializes rust-analyzer; a server that chose
another would be reported unavailable. The facts helper records each
reference's column in those units, so a reference after a character outside
the Basic Multilingual Plane on its line (an emoji, two units) is asked where
it is.

Definition requests are pipelined: up to 64 wait for their responses at once,
responses are matched by id, requests the server sends in between are answered,
and results are recorded in reference order. One absolute deadline covers loading
and queries: a reference not yet sent when it passes is `timeout`, one still
waiting fails as timed out, and every other reference keeps its own result.

Definition responses retain all locations. A measured local origin takes priority
over an external generator; the referenced symbol is associated with its local
module rather than the generator's token. A file absent from the measured path
index is **not automatically external**. Definitions under the project or local
Cargo package roots remain `unindexed_project_definition`; unmapped definitions
under Cargo's target directory (including a relocated target directory) remain
`unmapped_generated_definition`. Build output can belong to a project or a
dependency: its directory name is not ownership evidence. Resolved navigation
paths are retained for diagnosis, but no local module edge is invented. An
indexed origin still takes precedence. Other external file definitions remain
external, while unsupported virtual URIs are explicit unresolved evidence. Glob
imports navigate at their module identifier, independently of the star location
retained for escape-hatch evidence.

Source confidence declares `inventory_scope =
"authored_syntax_before_cfg_and_macro_expansion"`. The nested `semantic_identity`
declares `resolution_scope =
"collected_dependency_references_only_not_inventory_completeness"` and reports
`unresolved_by_status` counts. These separate questions must not be conflated:
100% resolution can coexist with a partial source inventory, and successful
navigation without an inventoried owner does not count as resolved identity.
Unknown ownership propagates to the outer confidence and strict policy gates;
`identity_resolution = "required"` rejects it. Cold/warm cache results retain the
same scope and reason counts. Navigation alone does not expand macro bodies or
certify compiler-complete architecture. Separate lexical scope frames resolve
unambiguous block-local type owners without promoting imports, aliases or generic
shadowing into guessed joins.

The nested `semantic_identity` also says what is outside the measurement:
`inactive_reference_count` candidate references in code the measured target
does not compile, `inactive_conditions` (`condition: count; …`) and
`cfg_scope`, the target, features and `cfg(test)` they were judged for. They
are not asked of rust-analyzer, add no edge, even through the syntax fallback,
and do not count as unresolved: the evidence is complete for that one
target, and these rows say so. A `cfg` condition the lens cannot evaluate
leaves its references candidates.

Without rust-analyzer (`identity_resolution = "disabled"`, or `auto` with no
analyzer) the graph comes from the syntax fallback: `semantic_identity.backend`
is `syntax_fallback`, every candidate reference is unresolved
(`resolution_not_run`), the evidence is partial, and each edge it adds says
`syntax_fallback` in the map's `identity_backends`.
`semantic_identity.syntax_fallback_version` (2) identifies the rule that read
the paths, and appears only on such evidence: since version 2 a path from
`crate`, `self` or `super` names its longest measured module prefix, a parent
or the crate root included, counted from the inline module it is written in
and from where a `#[path]` file is mounted ([relative paths in the syntax
fallback](measurement-upgrades.md#relative-paths-in-the-syntax-fallback)).

## Typed boundaries

- `MeasurementConfidence` represents either complete or partial evidence. Its
  serde boundary preserves the existing two-boolean JSON contract but rejects
  contradictory or missing states.
- `ArtifactHeader` and `FingerprintHeader` validate common provenance fields.
- `BenchmarkRecord` preserves additional metadata while requiring a nonempty,
  unique identity and a positive finite estimate. Invalid Criterion files remain
  explicit partial-input errors, not silently discarded successes.
- `CoveragePayload` requires a valid numerical percentage for comparisons.
- `InputStatus` and `InputState` prevent policy code from comparing ad-hoc status
  strings or interpreting absent fields as valid empty evidence.

Standard artifact generation validates the contract before staging it. Baseline
readers require compatible, complete evidence, but do not require historical
fingerprints to match today's sources. Unmatched benchmark identities are
incomparable and fail regression policy. Operational evidence additionally
rechecks its observation deadline when policy consumes it.

## Regression tests

The workspace suite covers preserved-timestamp edits, member manifests,
non-Rust inputs, custom Cargo target directories, stale and malformed Criterion
estimates, isolated benchmark execution, telemetry deadline boundaries, quoted
Git filenames, context-free changed-line coverage, malformed baselines, shared
snapshot/cache behavior, and aborted-batch preservation.

Run:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
# Requires rust-analyzer, sysroot sources, and its proc-macro server:
cargo test --locked semantic::macro_tests -- --ignored
```

The live local build-script/proc-macro fixture tests trust opt-in, generated and
glob imports, and cache reuse without registry dependencies. Unit tests cover
location ordering, external/virtual definitions, XML edits with preserved mtimes,
and default-safe analyzer configuration. Linux CI also runs the live fixture.
