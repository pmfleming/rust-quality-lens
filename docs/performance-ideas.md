# Performance ideas (2026-12-11)

rqlens is slow, most of all when it is run repeatedly on a project that has
barely changed. Three independent reviews looked for improvements along two
routes:

1. **Efficiency:** waste inside one run.
2. **Repeated work:** results recomputed although their inputs did not change.

This file combines their ideas. Each idea names the reviews that raised it:
**A** (Astra 6.2), **N** (Neon), **F** (Fable 5.2). All three finished; none
found a problem with `tursobench-cli`, which answered every query on
`runs.db`.

Evidence is the run history (438 runs, 14,216 s, 2026-11-26 to 2026-12-09,
16 projects) and the code at `bbbab9a`. "Measured" means a reviewer timed it on
a private copy; everything else is read from the history or the code and has
not been reproduced. Savings overlap, so they do not add up.

## Where the time goes

| Bucket | Seconds | Share |
|---|---:|---:|
| `cargo llvm-cov` (coverage) | 4,917 | 35% |
| `cargo test` for `correctness-run` | 2,934 | 21% |
| Practices children (`cargo test` 773, `cargo hack` 199, `cargo check` 94, clippy 39, doc 26, audit 16) | 1,170 | 8% |
| `semantic-identity` phase (56 misses 1,953 s, 34 hits 55 s) | 2,015 | 14% |
| `source-facts` phase (the `rust_facts` child is only 735 s of it) | 1,919 | 13.5% |
| Everything else (clones 227, config 139, hotspots 109, helper build 87, map 81, cohesion 64, fingerprint 40, commit 10) | 800 | 6% |

Two cross-cutting facts:

- **Discarded runs.** Nine runs (2,758 s, 19% of all time) ended with
  "quality inputs changed during measurement" and published nothing. Five were
  `measure all`, one in six of those recorded.
- **Repeated preparation.** 208 of 237 `measure` runs publish one tool, and 167
  of 225 repeat configuration, fingerprint and source facts on sources
  identical to an earlier run (1,277 s). `review_repeated_work` does not show
  this, because preparation happens before any tool starts.

Measured on a private copy of scratchpad (675 files), E1, E2 and E3 together
took `measure hotspots` from 48.7 s to 3.9 s and `measure map` from 48 to 51 s
in the history to 4.2 s, with no caching.

## Route 1: efficiency

### E1. Index Cargo target paths instead of canonicalising them per file (A4, N2, F1)

- **Where:** `src/facts/helpers.rs:29-63, 89-196, 353-408, 436-471`.
- **Evidence:** for every measured file, `target_metadata` and
  `documentation_target_scope` call `fs::canonicalize` on every Cargo target,
  including those of registry dependencies; `mark_documentation_scopes` does it
  again inside four fixed-point loops. `strace` counted 32.9 million `readlink`
  calls in one `measure hotspots` on scratchpad (F). Isolated, the two lookups
  fell from 3.5 to 3.8 s to 0.011 s for 178 files and 1,450 targets, with
  identical matches (A). About 1,100 s of the history.
- **Change:** canonicalise each target path and each fact path once; look up
  through maps from canonical path to ordered targets and from manifest
  directory to targets; run the documentation propagation over precomputed
  paths; index test-module membership by package and module-key prefix.
- **Correctness:** run-local. Keep both path forms (`path_key` lower-cases,
  `documentation_path` does not), target order, duplicate and tie rules, and
  the fallback for paths that cannot be canonicalised.
- **Saving:** measured 21 s per scratchpad run; 5 to 7 s on bar-daemon,
  dutch-flashcards and this repository. Effort: small.

### E2. Run an optimised rqlens (F5)

- **Evidence:** sibling scripts run `target/debug/rqlens`, so the Turso engine,
  JSON decoding and hashing all run unoptimised. With `[profile.dev]
  opt-level = 1` and `[profile.dev.package."*"] opt-level = 3`, `measure
  hotspots` on the scratchpad copy took 4.7 s against 23 to 27 s (full release:
  4.0 s).
- **Change:** add that stanza to `Cargo.toml`. It needs no change in the
  sibling projects, and the checkout's helper inherits it.
- **Cost:** the first build recompiles dependencies optimised (3.5 minutes
  once). Effort: trivial.

### E3. Build the helpers optimised (A10, N4, F2)

- **Where:** `src/facts/helpers.rs:289-323`; the generated manifest in
  `src/util.rs`.
- **Evidence:** helpers are built without `--release`. Measured: `rust_facts`
  8.3 s to 1.9 s and `ast_hasher` 2.4 s to 0.43 s on 675 files (F); 2.18 s to
  0.51 s on 178 files (A); output byte-identical in both.
- **Change:** build and select an optimised profile, also in the generated
  manifest used by installs. E2 already covers checkout use.
- **Saving:** about 565 to 600 s of the 735 s of helper time. Effort: small.

### E4. Leaner helper transport and one pass per run (A3, A15, N3, N4, F14, F19)

- **Parse once (N3, F19):** when test, bench or example files exist outside
  `source_roots`, every source file is parsed a second time for correctness
  facts (`src/facts.rs:413-420`): 37 runs, about 115 to 123 s of child time
  plus a second round of post-processing. Run the helper once on the union and
  apply the per-set post-processing to each set.
- **Parallel chunks (F14, N4):** the helper is one serial process. Eight
  concurrent processes over a split file list took 1.87 s to 0.29 s (measured,
  identical output after concatenation in order).
- **Compact output (A15, F14):** `to_string_pretty` writes 3.67 MB where
  compact JSON writes 2.49 MB (measured). 30% of the output is
  `lexical_scopes`, which nothing in `src/` reads (F).
- **Skip the freshness build (A15, F14):** every process runs `cargo build`
  to learn the helper is current: 326 phases, 87 s. Use a stamp that records
  `helper_digest` and the compiler, and fall back to Cargo on any mismatch.
- **In-process helper (N4, F14e):** link the helper as a library for the
  bundled case. Larger; it changes what `helper_digest` means. Deferred.

### E5. Detect changed inputs early and say which files changed (A9, N11, F3)

- **Where:** `src/commands/project/measure.rs:16-22`,
  `src/measurement/snapshot.rs:23-33`, `src/util.rs:276-306`.
- **Evidence:** the nine discarded runs above. The error reports only a digest
  and a file count. Two scratchpad failures showed four files appearing during
  the run inside dedicated measurement worktrees, which points at the measured
  project's own tests writing into the tree. One `measure leverage` failed
  after 126 s only because `git.head` moved (N).
- **Change, in steps:**
  1. Keep a per-file digest map in the snapshot and report added, removed and
     modified paths.
  2. Re-check immediately before `cargo llvm-cov` and before `cargo test`, and
     after each, so a tree that is already dirty does not start a run whose
     result cannot be published.
  3. Publish each tool as it passes its own check instead of holding one
     transaction for the whole run (F). See decision D3.
- **Correctness:** steps 1 and 2 publish nothing new; they only fail sooner.
  The final check stays. A change that is later reverted now aborts earlier
  (A).
- **Saving:** unknown, because the time of the edits was not recorded; up to
  2,024 s of test and coverage children ran in runs that rolled back (A).
  Effort: small for steps 1 and 2.

### E6. Several tools in one `measure`, and a static preset (N9, F9)

- **Where:** `src/cli.rs:135-141`, `src/tool.rs:45-65`,
  `src/commands/project/measure.rs`.
- **Evidence:** scratchpad on 2026-12-09 ran five single-tool processes in
  249 s; one process would pay preparation once, about 95 s (F).
- **Change:** `rqlens measure locality leverage map`, sorted into the order
  `all` uses; `measure static` for every tool except coverage and the test run.
- **Correctness:** same snapshot, producers and transaction as `measure all`.
  Effort: small.

### E7. One fingerprint, one probe set and one metadata call per checkpoint (A7, A13, N10, F11)

- **Evidence:** 926 `cargo metadata` calls (141 s); 3,753 `git`, `rustc` and
  `cargo` probes (51 s); one scratchpad `verify` computed 11 full input
  fingerprints. `findings::api::unavailability` recomputes the fingerprint
  inside publication, four times for practices (N). `semantic::fingerprint`
  walks all sources again. The child wait loop sleeps 10 ms, so every probe is
  recorded as 10 ms (A, F).
- **Change:** pass the snapshot into the callers that recompute it; reuse
  `config.cargo_metadata` in test discovery, the semantic project check and
  the MSRV check; probe the toolchain once per process and Git once per
  checkpoint; wake on child exit rather than polling.
- **Correctness:** memoisation only between two checkpoints. The certifying
  re-check still re-reads every file; size and modification time are never
  trusted for it (`docs/evidence-pipeline.md`).
- **Saving:** 0.5 to 4 s per command, about 180 s recorded. Effort: small to
  medium.

### E8. Evidence writes and reads (A14, N7, F7)

- **Where:** `src/store.rs:86-93, 371-412`, `src/store/columns.rs:45-98`,
  `src/runs/capture.rs:175-248`, `src/limits.rs:580-589`.
- **Evidence:** in-process tool time tracks row count: 150 to 290 microseconds
  per row; hotspots on scratchpad writes 43,000 rows in 7 s. `clear` issues a
  `DELETE` on every table for every tool. `check` on scratchpad takes 4.2 s, of
  which phases and commands explain 1.0 s.
- **Change:** multi-row inserts; clear only the tables a tool writes; drop the
  per-table `tool` index where one tool owns the table; encode rows without a
  `serde_json` map per row; push limit checks in `check` into SQL; store
  coverage lines per file as intervals.
- **Note:** E2 removes much of this; measure again before the larger parts.
  Effort: medium.

### E9. Token-clone detection (A6, N8, F13)

- **Where:** `src/producers/clones/token.rs:73-185`,
  `src/producers/clones.rs:205-279`.
- **Evidence:** every 50-token window allocates a joined key and a snippet;
  merging rereads the file from disk per merged window; coalescing scans all
  groups. Clones is the slowest static tool: 227 s over 70 publications,
  12.4 s on scratchpad with 2.5 s in the helper; still 8.4 s optimised (F).
- **Change:** intern tokens, keep windows as spans, build snippets only for
  surviving groups from one cached copy of each file, index groups.
- **Correctness:** group membership, order, snippets and `CloneGroup.hash`
  must stay identical; compare on real projects. Effort: medium.

### E10. Semantic identity inner loop (A5, A8, N6, F6)

- **Where:** `src/semantic.rs:253-339, 503-547`,
  `src/semantic/definitions.rs:66-98`, `src/semantic/project.rs:15-31`,
  `src/semantic/lsp.rs:201-217`.
- **Evidence:** on scratchpad a miss is 8.4 to 9.7 s of rust-analyzer loading
  and 8,243 strictly serial definition requests in 5.6 s (measured, F). A hit
  still costs 2 s there. `identifier_at` reads the target file per reference;
  candidates are found by scanning all facts per reference; a third `cargo
  metadata` runs only to see whether metadata works.
- **Change:** send requests in bounded windows and match responses by id;
  cache target files and canonical paths per run; index candidates.
- **Caveat:** the 60 to 170 s misses on the daemons were not reproduced, and
  several hit the 60 s deadline. Record the load and query split first (E12).
  Effort: small for the caches, medium for pipelining.

### E11. Smaller items

- **History and graph (A16, N13):** `parse_git_history` scans all modules per
  numstat line; three `git log` calls per `measure all`; cycle search per
  module; `dependency_identity_backends` scans all edges per module.
- **Second parse in cohesion (N13):** `cohesion/structural.rs` parses every
  file again with `syn`.
- **Practices (N12, F18):** `cargo check` then `cargo clippy` over the same
  targets (94 s recorded); `fmt` and `audit` wait behind the test run.
- **Adoption (A11):** the unsafe scan parses every file after the answer is
  already true.
- **Run history (N17):** the recorder opens `runs.db`, checks 31 schema
  objects in a write transaction and writes a row for every `query`, then
  deletes it on success; phases and commands each commit separately.
- **Helper internals (N16):** function bodies are traversed three times and
  re-tokenised for Halstead.
- **Overlap (A17, F15):** start coverage while static tools run. Less valuable
  once E1 to E3 shrink preparation.

### E12. Record the phases that are invisible today (A8, F16)

- **Evidence:** the three largest in-process costs could not be attributed
  from `runs.db`: the canonicalisation storm, row insertion and most of
  `check`.
- **Change:** phases for fact decoding, fact annotation, the correctness pass,
  each fingerprint re-check, semantic loading and semantic queries, publication
  per tool, evidence reads and history writes; a view of unaccounted time per
  command. Effort: small.

## Route 2: avoid repeated work

### R1. One test execution per gate (A1, A2, N1, F4)

- **Evidence:** 61% of all time is three executions of the test suite. The one
  recorded `enforce` ran the identical `cargo test` command twice (151.5 s and
  140.6 s).
- **Change, in steps:**
  1. Share one `cargo test` observation between practices and
     `correctness-run` inside one process. Same command, same mode.
  2. Take per-test statuses from the `cargo llvm-cov` run. On a fixture its
     stdout carried the same libtest lines as `cargo test` (F); doc-tests are
     not part of it. Decision D1.
  3. Reuse a stored observation across commands when inputs are unchanged, for
     example `verify` after `measure all`. Decision D2.
- **Key (step 3):** source digest without Git HEAD, toolchain, exact argument
  vector, the environment that affects the build, OS and architecture. Reuse
  only passed, complete observations from a run that certified its inputs;
  keep the original time and run id; a flag forces execution.
- **Saving:** step 1: 141 s per `enforce`. Step 2: up to 2,881 to 2,934 s
  recorded, about 148 s per scratchpad `measure all`. Step 3: up to 773 s
  recorded.

### R2. Per-file fact cache (A3, N5, F8)

- **Change:** a machine-wide content-addressed cache of raw helper records per
  file; send only misses to the helper; redo the cross-file joins every run.
  The same for `ast_hasher`.
- **Key:** helper identity (sources, lockfile, compiler, or the executable's
  hash); the file's bytes; the path string and matching source root; the
  crate-root flag; and the outcome of every `exists()` probe the helper made
  for `mod` declarations, re-checked on a hit. The last part is what keeps a
  newly added module file correct. Never cache a read failure. Hash the bytes
  that were parsed, not a later read.
- **Saving:** most of the 1,277 s of repeated preparation today; a few hundred
  milliseconds to 2 s per run once E1 to E4 are in. Effort: medium.

### R3. Semantic identity cache (A8, N6, F6)

- **Evidence:** one entry per output directory, replaced on every miss, keyed
  on the whole serialised configuration and every quality input. It hits only
  for the next tool on the same tree and configuration: 62% misses. Two
  configurations that differ only in lens settings missed twice on one
  revision (60 s and 65 s).
- **Change:** key on what rust-analyzer reads; store entries by key under the
  user cache directory with project-relative paths; keep several per project.
- **Key:** analyzer version, sysroot, the analyzer settings rqlens sends,
  lockfile, manifests, Cargo configuration, toolchain files, the content of
  every Rust file in the loaded workspaces and local path dependencies, file
  identities and the candidate list; build-script inputs when macros are
  built. Do not cache timed-out results. An incomplete fingerprint means no
  caching, as today.
- **Larger options:** reuse after an edit through per-file surface digests
  (F), or a resident rust-analyzer per project (N, F17). Both wait for E12's
  numbers.

### R4. Skip tools whose evidence is current, and prepare lazily (A12, N14, F12)

- **Change:** before producing a tool, compare its published fingerprint with
  the snapshot; skip it when complete and equal, and when every tool it reads
  was skipped or republished with identical rows. Build source facts and
  semantic identity only when a tool that needs them is actually produced.
- **Key:** the existing input fingerprint. Tools that do not read Git history
  can ignore HEAD. Never treat partial evidence as current. A flag forces
  recomputation.
- **Saving:** exact repeats of tools are only about 17 s of tool time; the
  value is skipping preparation, and cheap reruns after a late failure.
  Effort: medium; a full dependency model is large (A).

### R5. Stop rebuilding the instrumented workspace (F10, A18)

- **Evidence:** `cargo llvm-cov` cleans workspace artifacts before each run.
  On a fixture, the second run on an unchanged crate compiled it again (F).
  Coverage takes 70 to 110 s longer than the plain test run on the same tree.
- **Change:** `cargo llvm-cov clean --profraw-only`, then `--no-clean`. On the
  fixture this compiled nothing and exported identical data. Plain
  `--no-clean` is unsound: old profiles are merged.
- **Risk:** stale test executables after a target is removed or renamed. Force
  a full clean when manifests, lockfile, toolchain, features or the target set
  change, and prove equality on real projects first. Decision D4.
- **Saving:** perhaps 1,500 to 2,000 s recorded; unconfirmed.

### R6. Smaller caches

- **Git history (A16, N13):** parsed commits keyed by HEAD, shallow state and
  replacements; uncommitted edits do not change `git log`.
- **Cargo metadata (A13, N10):** across processes, keyed by manifests,
  lockfile, Cargo configuration and toolchain. Process-local reuse (E7) first.
- **Practice checks (N12):** `audit` and `deny` depend on the lockfile, not on
  source edits; `cargo hack` (28 s average) on source and manifests.
- **Test packages (N15):** per-package test and coverage reuse in workspaces,
  and `cargo-nextest`. Large.

## Where the reviews differ

- **Tests from the coverage run.** N and F propose it as the largest single
  saving. A treats instrumented results as a different kind of evidence: the
  build takes other `cfg` branches, and `contracts/determinism.md` makes a new
  execution a new observation. All agree it must be labelled.
- **Per-tool publication.** F proposes committing each tool after its own
  check. A keeps the single transaction as a guarantee to preserve. N wants
  the write lock held only while writing.
- **In-process helper.** N ranks it high; A and F reach most of the gain with
  an optimised, parallel external helper and keep the helper's identity as it
  is.
- **Size of the estimates.** N's figures are extrapolations; A's are
  deliberately conservative; A and F measured E1, E2, E3 and parts of E4.

## Decisions for the owner

All four were decided by the owner on 2026-12-15.

- **D1.** May `correctness-run` take its per-test statuses from the
  instrumented coverage run, labelled as such, with doc-tests left to
  practices? **Approved**, on condition that the evidence is labelled as
  coming from the instrumented coverage run, doc-tests stay with practices,
  and a flag forces the plain `cargo test` run.
- **D2.** May a passed test observation be reused by a later command on
  unchanged inputs, shown with its original time, with a flag to force a new
  run? **Approved**, on condition that it is shown with its original time
  and run, and a flag forces a new run.
- **D3.** May `measure all` publish tools one by one, so a late change
  discards only the tool in progress? **Approved.**
- **D4.** May coverage keep its build between runs, after an equality check on
  real projects? **Approved conditionally**: only after identical coverage
  data is shown on real projects with both methods; if that check fails or
  cannot be made convincingly, it is not built and the evidence is recorded.

## Order of work

Each stage is one commit or a few, with the full checks in `CONTRIBUTING.md`.

1. **Measured, no change in results:** E1, E2, E3, and from E4 the single
   helper pass, compact output and parallel chunks. Done; timings are second
   runs on a scratchpad copy (675 files), evidence identical throughout:
   - E1 `7821b0e`: `measure hotspots` 47.1 to 17.2 s, `measure clones` 53.2
     to 22.7 s.
   - E2 `d554986`: hotspots 17.2 to 3.6 s, clones 22.7 to 5.4 s; the test
     suite is unchanged (201 to 202 s).
   - E3 `bd8abb9` (`--release`): `rust_facts` 7.2 s unoptimised (installs)
     to 1.5 s; hotspots 3.6 to 3.3 s in a checkout.
   - E4 single pass `83192b4`, `c087087`: with tests outside `source_roots`,
     one `rust_facts` run instead of two; clones 6.6 to 5.0 s,
     `test-quality` 4.5 to 2.8 s.
   - E4 compact output `c7511a5`: `rust_facts` output 19.9 to 9.4 MB;
     `lexical_scopes` is sent only with `RQLENS_LEXICAL_SCOPES=1`.
   - E4 parallel chunks `a2ad0c1`: hotspots 3.3 to 1.9 s, clones 5.0 to
     3.35 s.
2. **Visibility and early failure:** E12, E5 steps 1 and 2. Done; evidence
   identical throughout:
   - E12 `6308681`, `0827679`: new phases (helper decoding, fact annotation,
     every fingerprint recomputation with its caller, semantic loading and
     queries, publishing with row counts, evidence reads, the history write)
     and `review_unaccounted`; unaccounted time is now 36 to 78 ms per
     `measure` run and 162 ms of `check` (0.66 s) on this repository.
   - E5 step 1 `1c409b6`: the input-change error and `run_input_change` name
     the added, removed and modified files; 5 ms more per fingerprint.
   - E5 step 2 `82d7404`: checks before and after `cargo llvm-cov` and the two
     `cargo test` runs; 90 ms each, 0.18 s per guarded run of 224 to 369 s.
3. **Less repeated start-up:** E6, E7, and the freshness stamp from E4. Done;
   evidence identical throughout; timings on this repository and a scratchpad
   copy (877 files, private cache), warm:
   - E6 `1fb0a16`: `measure hotspots clones locality leverage map` 1.76 s
     against 4.40 s for the five tools one process each (5.62 s before
     stage 3); scratchpad 5.08 s against 11.37 s (12.21 s before).
   - E7 `eae7d49`: child processes per `measure hotspots` 18 to 14, `check`
     9 to 8, `verify` 86 to 36; fingerprints per `verify` 11 to 5, each
     88 to 46 ms (checks 89 to 21 ms) as short probes no longer wait 10 ms.
   - Stamp `4c51720`, `051bdc0`: no `cargo build` for a current bundled
     helper (61 to 81 ms per process here); `measure hotspots` 13 children.
4. **One ordinary test run:** R1 step 1. Done: `132ea0b` runs `cargo test`
   once per process for practices and `correctness-run`, between checks for
   each use; a test shows `enforce` starts it once (141 s per recorded
   `enforce`).
5. **Semantic identity:** E10 caches and pipelining, R3 key and store.
   Done; resolved references identical to the old build's on copies of
   this repository, scratchpad, bar-daemon and nm-daemon:
   - E10 `56e7b1b`: definition queries bar-daemon 48.2 to 2.9 s, nm-daemon
     18.8 to 0.9 s, scratchpad 5.7 to 1.8 s (loading unchanged, 4.5 to
     9.8 s warm); with a 25 s deadline bar-daemon left 1,422 references
     unresolved, now none; a scratchpad hit 345 to 43 ms.
   - R3 `4b5d417`: entries in the user cache keyed on analyzer inputs; a
     second output directory or checkout hits (60 to 63 ms against a 12 to
     17 s miss on scratchpad), lens-only configuration changes hit, a hit
     costs 35 to 63 ms.
6. **Evidence store and clones:** E8 (measured again first), E9. Done;
   timings warm on copies of this repository and scratchpad:
   - Leftovers: `fd9ac36` reads a shared command's child context once (the
     flaky test failed 6 in 40 runs, now 0); `31d9b7f` adds
     `RQLENS_CACHE_DIR`, so tests leave `~/.cache/rqlens` alone (suite
     3m02s before, 2m45s to 3m05s after).
   - E9 `2a637fe`: token windows as slices of one joined string per file;
     clone rows byte-identical on three projects; `measure clones` 3.4 to
     1.95 s on scratchpad, 3.0 to 2.0 s on tursobench, 1.5-2.2 to 1.0 s
     here.
   - E8 `d7699ca`: no `tool` indexes, clearing through `tool_table`;
     publishing scratchpad hotspots 0.78 to 0.30 s, its `measure static`
     1.47 to 0.67 s, here 0.22 to 0.09 s. Multi-row inserts, direct row
     encoding, limits in SQL, history capture and compact coverage measured
     below a run's variation and were left; `check` time is mostly config
     and adoption evaluation (455 ms on scratchpad), not evidence reads.
7. **Reuse across runs:** R2, then R4. R4 done, R2 measured and not built;
   evidence identical throughout; timings warm on copies:
   - R2 not built: helper processes and decoding are 0.29 s of a 1.9 s
     `measure static` here and 0.40 s of 4.6 s on scratchpad (8.7%); after
     a one-file edit, the only case left once R4 reuses unchanged evidence,
     they are 0.4 s of 19.5 s on scratchpad and 0.3 s of 6.3 s here, where
     the semantic identity miss takes 15.5 s and 5 s. Only a focused tool
     after an edit would gain (scratchpad `measure hotspots` 1.78 s, 0.32 s
     of it facts). Revisit with a per-file surface key for R3's misses.
   - Lazy preparation `d740a1d`: Cargo targets only for runs that extract
     facts; 20 to 50 ms less unaccounted time for `measure semantic-api`.
   - R4 `9afac3f`: current static evidence is reused (`--no-reuse` forces)
     and only produced tools are prepared; unchanged tree, this repository
     `measure static` 1.36-1.38 to 0.99-1.00 s, `measure hotspots`
     0.76-0.79 to 0.41-0.42 s; bar-daemon and scratchpad unchanged, as
     partial evidence (item macros, semantic gaps) is never reused; after a
     one-file edit nothing is reused, as before.
8. **After decisions D1 to D4:** R1 steps 2 and 3, E5 step 3, R5. Done;
   static evidence identical throughout (measure static, every table):
   - E5 step 3 `d66fa6a`: tools published in groups (each executing tool
     alone, consecutive static tools together); a change during the test run
     keeps coverage and the static tools before it, and a stopped run's mix
     is stale for `check` (tested). One check per static tool would have cost
     0.53 s of a 1.5 s `measure static`; groups cost two extra checks (40 to
     50 ms each).
   - R1 step 2 `c237e7a`: `correctness-run` takes its statuses from the
     passed coverage run (labelled `instrumented`; `--no-coverage-tests`);
     statuses identical test by test on a fixture (3) and this repository
     (272: 268 passed, 4 skipped); `measure all` runs the suite once, not
     twice (here its plain run took 251 s).
   - R1 step 3 `e92483e`: a passed plain run is stored and reused on the
     same inputs (original time and run shown; `--no-reuse`); a second
     `verify` on a copy of this repository 392 to 40 s (cargo test 244 s not
     executed).
   - R5 `d9469cc`: built after the proof: published coverage rows identical
     on this repository and dutch-flashcards for unchanged, edited, renamed
     and removed targets (allowing for the old method's own run-to-run
     variation); tursobench varies between any two runs, structure equal
     except a removed target's stale executable, excluded by the key. An
     unchanged coverage run 223 to 142 s here, 13.5 to 2.5 s on
     dutch-flashcards' core, 80 to 22 s on tursobench; after an edit 224 to
     184 s here.
   - Suite executions (instrumented or plain, doc-tests aside), first run and
     repeat on unchanged inputs, before and after: `measure all` 2 and 2,
     now 1 and 1 (coverage, its build kept on the repeat); `verify` 1 and 1,
     now 1 and 0; `enforce` 2 and 2, now 2 and 1.

Not planned: resident rust-analyzer, in-process helper, per-package test
reuse. Revisit them with the phase data from stage 2.
