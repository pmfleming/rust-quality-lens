# Dogfooding on Scratchpad (2026-12-18)

Notes from running this lens on Scratchpad (about 150,000 lines of Rust, 675
measured files, Rust 1.100, Nix dev shell) while reworking it against the
lens's limits. Each entry says what happened, what it cost, and what could
change. Status is one of: open, fixed (with the commit), worked around.

## Run times observed

All with an optimised `rqlens` (release build, 2 m 17 s to compile), 16 logical
CPUs, in a fresh Git worktree with an empty Cargo target directory.

| Run | Wall time | What happened |
| --- | ---: | --- |
| 1. `enforce`, cold | 8 m 30 s | Failed: inputs changed during measurement (entry 1). Nothing but practices published. |
| 2. `enforce`, nested lockfiles now present | 8 m 23 s | Published. `cargo test` 150 s, `cargo llvm-cov` (clean build) 321 s. |
| 3. `enforce`, inputs unchanged | 5 m 32 s | `cargo test` 155 s executed again (entry 2); `cargo llvm-cov --no-clean` 159 s; all static tools together under 5 s with a semantic-cache hit. |

For comparison, the lens of 2026-12-09 took 11 m 04 s for `enforce` on the
same project with a warm Cargo build.

On unchanged inputs the two test executions are 314 of 332 seconds. Static
measurement is no longer where the time goes.

## Findings

### 1. A fresh checkout always fails its first run (fixed)

Scratchpad has four path-dependency crates under `crates/` that are not
workspace members and whose `Cargo.lock` is git-ignored. A child command of
the lens creates those lockfiles during the run. `Cargo.lock` is a quality
input wherever it lies, so the run stops after 8 m 30 s with "quality inputs
changed during measurement ... added crates/egui_phosphor/Cargo.lock ...".
The second run works because the files now exist.

Cost: one whole cold run. Ideas: create missing lockfiles of discovered
packages during input preparation, before the snapshot; or treat a lockfile
that Cargo created during the run, for a package whose manifest is unchanged,
as part of the run rather than a changed input; at least say in the error
that the added files are lockfiles the run itself produced and that running
again will work.

Fixed: rust-analyzer's `cargo metadata` in each linked non-member path package
wrote the lockfile; configuration loading now writes missing ones first, and
the error names any added `Cargo.lock` as one the run probably wrote.

### 2. A passed test run is never reused under `nix develop --command` (fixed)

The reuse key includes every environment variable except `_`, `OLDPWD` and
`SHLVL`. `nix develop --command` gives every invocation a new temporary
directory and exports it as `TMPDIR`, `TMP`, `TEMP`, `TEMPDIR` and
`NIX_BUILD_TOP` (`/tmp/nix-shell.XXXXXX`), so the key never matches and the
suite (155 s here) runs again on unchanged inputs.

Worked around by pinning those five variables to one directory. Idea: leave
the temporary-directory variables out of the key (the lens already gives its
children their own temporary files), or key on them only when their value is
not a fresh per-shell directory.

Fixed: the reuse key leaves out `TMPDIR`, `TMP`, `TEMP`, `TEMPDIR` and
`NIX_BUILD_TOP`, the five variables that differ between two invocations.

### 3. Coverage silently loses every test executable under Cargo 1.100 (fixed)

Cargo 1.100 always uses the new build-directory layout
(`build/<package>/<hash>/out/`, no `deps/`). cargo-llvm-cov 0.8.5 looks for
test executables in `deps/`, finds only the binaries Cargo uplifts to the
profile directory, and reports from those alone. On Scratchpad that drops the
library's unit tests and all integration tests: 25.68% line coverage, 0% for
files with dozens of passing tests, and no `#[cfg(test)]` file in the report
at all. The lens publishes this as `coverage: complete`.

Cargo still accepts `__CARGO_TEMPORARY_BUILD_DIR_NEW_LAYOUT_OPT_OUT` to build
with the old layout. Ideas: set it for the `cargo llvm-cov` child when the
installed cargo-llvm-cov cannot read the new layout; and, whatever the tool
versions, check the report against the test run: when tests ran in a target
and no file of that target's test code appears in the report, publish the
coverage as partial with that reason instead of complete.

Fixed: coverage runs `cargo llvm-cov` with the opt-out set to `1`, and
publishes a report that lists no test function after tests ran as partial
(`docs/evidence-pipeline.md`, "Coverage that missed the tests").

### 4. Static tools are never reused on a project with item macros (partly fixed)

Reuse needs complete evidence. Scratchpad's 63 "unexpanded item macro" gaps
(`profile_bin_entry!`, `thread_local!` and others) make 14 of 17 tools
partial, so none is ever reused. The cost is small today (under 5 s with a
semantic-cache hit), but the same 63 gaps are stored and printed once per
tool. Ideas: reuse partial evidence when the gaps are a function of the same
inputs; report a gap shared by many tools once.

Partly fixed: `thread_local!`, `compile_error!`, `criterion_group!` and
`criterion_main!` (about 20 of the 63) are no longer gaps; a project's own
item macros such as `profile_bin_entry!` still are, so reusing or
deduplicating partial evidence remains open.

### 5. `enforce` runs the suite twice by design (open)

`enforce` executes the plain `cargo test` for practices and the instrumented
run for coverage: 155 s + 159 s here. Idea: let the practices test check take
its result from the instrumented run as `correctness-run` already does in
`measure all`, when coverage is part of the same command, and keep the plain
run for `verify`.

### 6. `enforce` prints the whole policy report to standard output (open)

92,917 lines, 4.2 MB, of which 82,000 lines are reliability findings outside
the policy's scope. Useful to a program, unreadable at a terminal, and it
buries the 19 status lines printed before it. Idea: write the report to the
output directory and print the status lines, the failed policies and the
path; keep `--json` (or `check`) for consumers that want it on standard output.

### 7. Per-test durations are not recorded (fixed per test binary)

`test_case.last_duration` is empty for every test (stable libtest does not
report times), so the lens cannot say which tests make a 155 s suite slow.
Idea: record the wall time of each test binary at least (Cargo prints one
"Running" line per binary), or use `--report-time` where the toolchain allows.

Fixed per test binary: run history's `run_test_binary` keeps each binary's
wall time from libtest's `finished in` line, for the plain run and the
instrumented run, paired with Cargo's `Running` header (target, source
file), and `rqlens runs report` lists the slowest under "Slowest test
binaries". On a fixture whose unit test sleeps 300 ms the library's binary
reads 300 ms and its integration test 0 ms. Per-test times stay empty:
`--report-time` is unstable, and none are invented. Not measured on
Scratchpad here, which would mean running its suite.

### 8. `else if` chains are scored as nesting in the hotspot metrics (fixed)

Branch pressure and nesting depth nested every `else if` one level deeper
than the one before, unlike cognitive complexity. `edit_change` in
`src/app/ui/dialogs/text_history/presentation.rs`, a flat eight-arm chain of
46 lines, measured nesting 7 and hotspot score 183.57, the second worst in
the project.

Fixed: an `else if` continues its chain at the first `if`'s depth (complexity
model v4); `edit_change` now measures nesting 2 and score 79.74.

### 9. Unresolved dependency references are not named (fixed)

A heavy pass on Scratchpad leaves 9 dependency references rust-analyzer
did not resolve, so locality, leverage, architecture rules and the map are
partial with "semantic identity is incomplete: 9 dependency references were
not resolved", and nothing says which nine. The weaker class
(`unresolved_without_macros`) already listed its sites.

Fixed: `semantic_identity.unresolved_gap_count` and
`semantic_identity.unresolved_gap_sites` (the first 200, `path:line:column
name (status)`) in `artifact_input`, kept through the semantic cache, and
the gap text says where they are. Scratchpad's nine are method calls in the
`#[cfg(test)]` module of `crates/linux_file_watch/src/lib.rs` (lines 275 to
332: `.path()` seven times and `.clone()` twice) on values from
`tempfile::tempdir()`, a dev-dependency of that package.

They were a lens defect. `crates/linux_file_watch` is a path dependency of
the root package, whose manifest has no `[workspace]`, so it is no member,
and the lens links it to rust-analyzer as a project of its own. The root
workspace's crate graph contains it too, without dev-dependencies (Cargo
resolves those only for members), and rust-analyzer answers for a file
from the first loaded crate that contains it: the root's, since the
projects were linked in path order. Fixed: such packages' projects are
linked first. All nine now resolve (to `tempfile`, so no edge changes);
external definitions go from 12,362 to 12,371, and a heavy `measure static`
of the base commit publishes locality, leverage and architecture rules
complete (43 s with a semantic-cache miss).

### 10. The safety-comment check cannot read the Windows watcher (fixed)

`reliability` is partial with one gap:
`crates/windows_file_watch/src/lib.rs: Rust comment tokenizer unavailable or
syntax unsupported; safety rationale association is unknown`. The file is
ordinary Windows FFI with `SAFETY:` comments on its `unsafe` blocks. The
comment parser, `tree-sitter-rust` 0.23.2, rejects the whole file because
of one construct, the Rust 2024 `unsafe extern "system" { ... }` block.

Fixed: the helpers use `tree-sitter-rust` 0.24.2, which parses it.
Reliability on the base commit is complete, with the same 2,414 findings
(no rationale was missing). `safe fn` inside an extern block is still
unsupported by that grammar.

### 11. Tests that cannot run here fail the test-failure policy (fixed)

27 of Scratchpad's tests have status `unknown` (2 `Application` inline, 25
`Unclassified` inline), and `enforce`'s `test-failure` policy fails on any
unknown status although nothing failed: the tests of
`crates/windows_file_watch` and `crates/windows_file_identity` and two
`#[cfg(windows)]` tests of the main package, which Linux does not compile,
and those of `crates/egui_phosphor`, `crates/linux_file_watch` (path
dependencies outside the workspace) and `xtask` (a separate package), which
`cargo test --workspace` does not run.

Fixed, per cause. The first 9 are `not_applicable` with the condition
(`cfg(all(test, windows))`, `cfg(all(windows, test))`, `cfg(all(test,
target_os = "windows"))`) and count as neither failed nor unknown. The
other 18 are `not_covered` with `package not covered by \`cargo test
--workspace --all-features --locked\``: a real gap in what was executed, so
an executed `correctness-run` is partial with a gap naming `egui-phosphor
(2), linux_file_watch (2), xtask (14)`. They are not counted as failures,
but partial evidence still keeps `--fail-on partial` and `--fail-on
test-failure` from passing; Scratchpad passes once it adds the three
packages to its workspace or leaves them out of its source roots.

### 12. The evidence store's log grew to 1 GB and measurements hung (fixed)

About 100 measurements in eight hours, most of them `measure hotspots` and
`measure static` by agents checking their work, left `target/analysis/` with
a 29 MB `lens.db`, a 1.08 GB `lens.db-wal` and a 5 MB `lens.db-tshm`. From
then on every measurement of changed content ran at full CPU without
finishing; run history shows ten `measure hotspots` killed between 06:55
and 07:31 UTC, the database last written by the last run that finished
(06:51) and the log by the last killed one.

Cause: Turso 0.8.3 empties its log only when a connection is closed, which
the `turso` crate's `Connection` never does, and a process's first commit
appends to the log an earlier process left. A command that commits more than
once starts the log over within its own run, so `measure static` kept it at
about 32 MB; a command that commits once does not, and each `measure
hotspots` made it 36 MB longer (reproduced on a copy of Scratchpad: 69, 106,
142, 178, 215, 251 MB after six runs). The kept log holds 262,468 pages,
more than the 262,144 (64 blocks of 4,096) Turso's shared index of the log
can list. Once the index is full, a transaction that has to add pages to the
log (spilling or committing) is told the database is locked; a copy of the
store reported it at row 142,361 of a 200,000-row insert after a 5-second
busy timeout, and `lens.db` waits an hour for its lock, so `measure hotspots`
spun inside the insertion of its 48,000 rows (killed after 3 minutes at
full CPU; every gdb sample was in that insertion). Opening the store and
reading through the 1 GB log took 0.24 s; neither was the problem.

Fixed: the store truncates the log with `PRAGMA wal_checkpoint(TRUNCATE)`
after every commit and on open, without waiting on another process that
still reads from it, warns when the log is still above 256 MiB, and fails
with how to reset the store when Turso can no longer index it
(`docs/evidence-pipeline.md`, "The store's write-ahead log"). The log is
0 bytes after each of six `measure hotspots` and three `measure static`
runs. With the new build a copy of the kept store opened, folded its
1,031 MiB log in 3.0 s and measured hotspots in 18 s (the old build did not
finish in 3 minutes); later runs on it took as long as the old build's on
the same store. Run times are unchanged: interleaving six runs of each build
on its own copy of that store, `measure hotspots` took 1.66 to 1.98 s with
the fix and 1.68 to 1.92 s without (run history's duration; the truncation
itself 5 to 7 ms), and `measure static` 20.6 to 21.3 s against 19.5 to
22.1 s wall time in two series of three and five runs.

Run history (`~/.local/state/rqlens/runs.db`) has the same cause but not the
growth: every command commits several times, so Turso starts its log over
within each run. On this machine, with 594 runs recorded, `runs.db-wal` was
1.5 MB and later 3.6 MB beside a 55 MB database, and a copy that recorded 64
more runs stayed between 24 KB and 3.9 MB. Opening it now truncates a log
longer than 64 MiB, which would mean something else kept it growing.

## After the fixes (2026-12-18, second session)

`rqlens measure static` on two fresh checkouts of Scratchpad (the base commit
and the commit after the first rework stage), each with no Cargo target
directory:

| Checkout | Wall time | Notes |
| --- | ---: | --- |
| Base commit | 18 s | First run of a fresh checkout now publishes (entry 1). The semantic-identity cache was hit although this checkout had never been measured: the key is the content, not the path. |
| After stage 1 | 20 s | Semantic-identity miss, 14 s of the 20. |

With the `else if` fix alone, project functions over the hotspot limit on
the base commit went from 111 to 101. With the standard-library macros
known, and after Scratchpad replaced its own item macros with plain code,
hotspots, clones, escape hatches and test quality are complete; locality,
leverage and the map remain partial for one reason: 24 dependency references
rust-analyzer did not resolve.

## Full gate after the fixes (2026-12-18, third session)

`rqlens enforce` on Scratchpad after its test suite was made faster (157 s to
30 s; one test lock serialised 223 tests) and with the fixes above:

| Run | Wall time | What happened |
| --- | ---: | --- |
| `enforce`, coverage build rebuilt | 6 m 20 s | Tests executed once plain (30 s); the instrumented build was rebuilt in the old layout. Line coverage 85.88% (the 25.68% of the first runs was entry 3). |
| `enforce` again, inputs unchanged | 64 s | The plain test run was reused, as were the complete static tools; the time left is the instrumented test execution. Before the fixes the same repeat took 5 m 32 s. |

Two more observations from this session:

- **The instrumented build is large and kept.** For Scratchpad it is 39 GB
  (22 binaries that each link the whole library), beside a 56 GB debug
  build. Keeping it between runs is what makes the repeat cheap, but on a
  nearly full disk it had to be deleted after every milestone. The lens
  could say how large the kept build is, and offer to drop it.
- **Editing the lens checkout fails measurements of other projects.** An
  `rqlens` built from a checkout builds its helpers from that checkout and
  digests the checkout's sources; while one agent edited `src/` and
  `tests/` here, another agent's `measure static` on Scratchpad was
  refused twice with "quality inputs changed during measurement" naming
  a lens test file. An installed binary (bundled helpers) does not have
  this coupling; a development build could snapshot its helper sources
  once per run instead.

## Proposals that change what is measured or judged (for the owner)

From three independent reviews of Scratchpad's evidence (two of them replayed
the module graph through `dependency_counts` and reproduced every row) and
from the coordinator. None is implemented.

### Locality and leverage

1. **Mean locality 97 is out of reach for an application this size.** On
   Scratchpad's real graph, a strict tree in which every subsystem is seen
   through one file scores 90.6; `domain`, `services`, `ui` and `app_state`
   as one file each would score 95.4; users alone cap the mean at 95.82.
   Sensitivity of the baseline mean (83.9) to the dependency allowance: 8
   gives 87.8, 10 gives 89.8, 12 gives 91.4.
2. **The allowance ignores size.** Mean dependencies by file size on
   Scratchpad: under 100 lines 3.3, under 200 6.8, under 400 10.7, 400 and
   over 15.4. A flat allowance of 5 rewards many tiny files while the
   file-size limits pull the other way. An allowance that grows with lines or
   functions would measure spread rather than size.
3. **Test files count as users of project modules.** 144 inline test files
   add about 1,570 inbound edges; `domain/buffer/state.rs` loses 64.5 points
   to 86 test files. With project users only the baseline is 85.5 instead of
   83.9. Conversely, a `#[cfg(test)] mod tests` inside a project file charges
   its test-only imports to the project file's own dependencies (14 such
   edges). Suggestion: leave test modules out of a project module's users,
   and test-only items out of its dependencies.
4. **Mean leverage rewards splitting a type across files.** Each file of a
   widely used type scores 100, so the mean falls when modules are deepened:
   about 3 points for folding types into their owners, 8.6 for one face per
   subsystem. Every test file and entry point scores 0 by construction (184
   of 675 modules). Suggestions: leave tests and entry points out of the mean;
   count a parent's use of a private child; or report "modules with no users"
   and the public surface instead of a mean.
5. **Ancestors depend on descendants for free at any depth**, which makes
   "move it up the tree" a universal fix; and an inline `mod x { ... }` is
   invisible while the same code in `x.rs` is a module.
6. **Shared-module entries have no cap.** 46 Scratchpad modules qualify today,
   worth 2.0 points on the judged mean by configuration alone.

### Complexity

7. **`?` counts as a branch in cyclomatic complexity and branch pressure.**
   `DocumentRow::read` (one `?` per column) scores cyclomatic 31 with
   cognitive 0 and nesting 0; 34 project functions with cognitive 8 or less
   exceed a strong limit mainly through `?` chains. Suggestions: do not count
   `?`, weight it lightly, or report it separately.
8. **Exhaustive `match` tables** (`ShortcutAction::definition`: cyclomatic 45,
   cognitive 1) trip the cyclomatic limit, and the alternative (an array
   indexed by discriminant) gives up the compiler's exhaustiveness check.
   Suggestion: treat guardless single-expression arms as one decision.
9. **Show the hotspot score's components** next to cognitive and effort, so an
   extraction can be judged before it is made.

### Clones

10. **Syntax-tree clones of small `match` functions are coincidences of
    shape.** Five of the 12 groups left in Scratchpad's project code are
    unrelated three-arm enum-to-label matches (`SearchScope::label`,
    `EditorFontPreset::label`, `placement_label`, ...). With a limit of 0
    they force changes with no value. Suggestion: a minimum size, or keep
    enum, literal and callee identity as duplication model 3 does for tokens.
    Also: all seven `test-ast` hashes recur as inline `ast` groups, and the
    50-token windows report many overlapping instances of one fixture.

### Evidence and reporting

11. **Test accounting.** 1,216 test locations: 1,174 passed, 15 skipped, 27
    unknown (file watcher and identity crates for another OS, the icon crate
    and `xtask`, which are packages outside the workspace). Report OS,
    package, target and skip reason with each.
12. **`type_health` reports one impl file for `WorkspaceTab`** although it has
    impl blocks in four; module cohesion has 455 missing rows.
13. **`Deref` with a slice-like target** (`str`, `[T]`, `Path`) is counted as
    an escape hatch alongside `unsafe`.
14. **Vendored or generated sources** (Scratchpad's 3,066-line icon table)
    are judged as project code. A way to mark a path as generated (measured,
    reported, not gated) would avoid pushing projects to edit vendored files.
15. **Policy findings selected versus evaluated.** 98 of 114 selected
    `unwrap` rows are under paths `rqlens.toml` excludes for that rule, and
    eight of the remaining 16 are inside `#[cfg(test)]` methods of mixed
    files. The 34 public-docs findings are one per file, not per item.
16. **Gaps repeated per tool.** The same item-macro gaps are stored and
    printed once for each of 14 tools.
17. **The coverage completeness check is all or nothing**: a report that read
    only some of the test executables is not detected.

## End of the rework (2026-12-19)

Scratchpad after 179 commits directed by the lens, measured with the lens as
fixed above. Project code unless stated.

| Measure | Start | End | Limit |
| --- | ---: | ---: | ---: |
| Functions over the hotspot score | 101 | 3 | 0 |
| Functions over cyclomatic complexity | 13 | 1 | 0 |
| Functions over cognitive complexity | 60 | 2 | 0 |
| Highest cognitive complexity | 40 | 15 | 11 |
| Functions with effort over 100,000 | 40 | 0 | 0 |
| Sum of cognitive complexity | 8,317 | 7,919 | |
| Sum of Halstead effort | 48.8M | 44.5M | |
| Files over 1,000 lines | 1 | 0 | 0 |
| Syntax-tree clone groups | 19 | 6 | 0 |
| Duplicated lines | 1.77% | 1.30% | |
| Nonblank lines | 103,208 | 101,411 | |
| Mean module locality | 83.94 | 86.21 | 97 |
| Mean leverage (all classes) | 34.34 | 32.52 | |
| Public items | 2,235 | 359 | |
| Line coverage (lens total) | 85.88% | 88.06% | |
| Inline-test duplicated lines | 8.65% | 5.43% | |
| Inline-test function lines | 35,677 | 35,475 | |

The gate still fails on `limits` (locality, three functions, six clone
groups), `partial`, `adoption`, `configured-rules` and `test-failure`.

Run times at the end: `enforce` with a from-scratch instrumented build
6 m 09 s (the first run of the project took 8 m 30 s and failed);
`measure static` 20 s throughout; an instrumented test-and-coverage run with
the build kept, one to two minutes. The evidence store stayed small through
several hundred further measurements after entry 12's fix.

### What the later stages showed about the lens

- **Entry 5 and entry 6 are still open**: `enforce` runs the suite twice
  (plain, then instrumented) and prints a 3.3 MB policy report to standard
  output.
- **The effort and hotspot limits push lines up.** Bringing a function under
  the limits means extracting named steps, and each step costs a signature,
  a doc line and a call. The two stages that did this without a line budget
  added about 1,200 lines each for 39 and 12 functions; with a budget
  (growth at most a tenth of the lines reworked) later stages added 31, 69
  and 185. Nothing in the lens weighs that cost: total lines are reported,
  not judged, and the new helpers are each within every limit.
- **Two functions stayed over a limit because splitting them cost time**:
  `piece_tree/slice.rs::next_with` (the split made table column commands
  4% to 5% slower) and `support/lookup.rs::line_lookup_in_leaves`. A waiver
  that carries its evidence (the benchmark and the numbers) would record
  that as a decision rather than a failure.
- **Folding a type's files into its owner raised locality and lowered
  leverage** (83.94 to 86.28 and 34.34 to 32.24 in that stage), as proposal
  4 predicted. The two means cannot both be improved by the same move.
- **Dead code was much less than three reviews estimated** (120 lines
  against 1,000 to 3,000). What made it findable was not a lens measure but
  narrowing `pub` to `pub(crate)` (2,235 public items to 359), after which
  the compiler reports it. `public_surface` in the leverage evidence is the
  number that tracked this.
- **Coverage per file moves between identical runs.** About five lines in
  six files change with worker timing (an early return, a compare-exchange
  retry, a drained queue). A stage rule of "no file's coverage lower" needed
  each such line explained by hand.

### More proposals for the owner

18. **`test-failure` fails when no test failed.** With entry 11's fix the 18
    tests in packages outside the workspace are reported as `not_covered`,
    but they still fail the `test-failure` policy as well as `partial`. A
    reader of "quality policy failed: test-failure" looks for a failed test.
    Suggestion: report tests that were not selected under `partial` only.
19. **Report production coverage separately.** The lens total counts test
    files as covered lines (166,264 lines measured, 88.06%); production
    files alone are 79,050 lines at 87.51%. Both are true; the second is the
    one a coverage goal means.
20. **Name the lines whose coverage is unstable**, for example by keeping
    the last few runs' sets and reporting lines that differ with unchanged
    inputs, so a per-file floor can ignore them.
21. **Show the line cost of a limit.** Next to "functions beyond it", the
    net lines added since a named baseline for the same files would show
    when a limit is being met by spreading code rather than simplifying it.
22. **Waivers with evidence** for a function kept over a limit for measured
    performance reasons (see above).
