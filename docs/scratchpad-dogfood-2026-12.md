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

### 7. Per-test durations are not recorded (open)

`test_case.last_duration` is empty for every test (stable libtest does not
report times), so the lens cannot say which tests make a 155 s suite slow.
Idea: record the wall time of each test binary at least (Cargo prints one
"Running" line per binary), or use `--report-time` where the toolchain allows.

### 8. `else if` chains are scored as nesting in the hotspot metrics (fixed)

Branch pressure and nesting depth nested every `else if` one level deeper
than the one before, unlike cognitive complexity. `edit_change` in
`src/app/ui/dialogs/text_history/presentation.rs`, a flat eight-arm chain of
46 lines, measured nesting 7 and hotspot score 183.57, the second worst in
the project.

Fixed: an `else if` continues its chain at the first `if`'s depth (complexity
model v4); `edit_change` now measures nesting 2 and score 79.74.
