# Changelog

All notable changes to this project will be documented here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and releases follow semantic versioning.

## Unreleased

### Added

- Standard metric limits for every project: per-function hotspot score (70), cyclomatic (20) and cognitive (11) complexity and Halstead effort (100,000; warning above 50,000), per-file source lines (1,000; warning above 600, where locality rather than size decides whether to split), duplication (16.14%), syntax-tree clone groups (0) and mean module locality (97; warning for any module below 97). Projects override them in `[limits]` and are expected to tighten them; a limit looser than the standard, or than in the config's previous commit, prints a warning from `verify`, `check` and `enforce`. Strong limits fail `enforce` and the new `check --fail-on limits`; soft limits only warn. See `docs/limits.md`.

- Per-machine run history in `$XDG_STATE_HOME/rqlens/runs.db`: every invocation's command, project, revision, duration and outcome (successful `rqlens query` reads excepted), keyed so a project keeps one identity across clones and worktrees. `rqlens runs` lists recent runs, `rqlens runs report` reviews the lens's performance (failures, non-deterministic tools, recurring gaps, where time goes, repeated work) and its recommendations (fix rates per rule, oldest open findings, each project's metric trajectory, whether defect commits touched flagged files), `rqlens runs query` reads the history and its review views with SQL, and `rqlens runs prune` drops old per-step detail. Recording never fails a command or gates a project; `[runs] record = false` or `RQLENS_RUNS_DB=off` turns it off. Each publication records its completeness, gaps, duration, a digest of its rows and a digest of the measured source, which tells uncommitted states apart; committed ones add project metrics, per-file hotspot and coverage state, adoption status and `check` outcomes. Findings are followed across runs by their lens identity: when each opened, and when a run that measured its file fully stopped reporting it, with the likely reason (its file changed or was removed, the settings or the rqlens build changed, or none of these). Partial runs resolve findings in every file their gaps do not name, and settings ignore the checkout's location and evidence directory. Each finding keeps its production/test scope and whether policy counts it, so reviews separate advisory test-code findings from the backlog. Practice checks that could not run are kept as gaps, not findings. A run whose process ended without recording an outcome is marked `abandoned` once a later run or `rqlens runs` on the same host finds the process gone (Unix). Defect, revert and security commits from `rqlens outcomes` are kept with the Rust files they touched. Runs also time their internal phases (configuration, fingerprinting and every later fingerprint computation with its caller, source facts with helper output decoding and fact annotation, helper builds, semantic identity with its cache outcome split into rust-analyzer loading and definition queries, publishing each tool with its row count, evidence reads, evidence lock waits and commits, and the wait at exit for run history itself) and every child process they start, with when each started; `review_unaccounted`, shown by `rqlens runs report`, gives per command the time none of them covers.

- Opt-in `measure balance-risk` for explicitly configured manual entry/exit protocols: authored-site counts, warnings above a fixed baseline, and potential unbalanced control-flow locations. Unsupported paths remain unknown; JSON/SARIF share fresh advisory findings without changing existing scores or claiming compiler/lifetime proof.

- Optional versioned source-linked design-review records, a guide-linked rubric and read-only draft/inspection commands. Required-review policy and SARIF evaluate bindings and expiry live. Automated drafts remain pending human judgment; declared reviewer identities are not authenticated and reviews are not compiler or safety proofs.

- Optional versioned rustdoc-JSON public/nonhidden API enrichment: actual expanded documentation, reexports, compiler-identified trait observations and exact same-invocation public-dependency bindings. Owned captures prevent stale-output reuse; unsupported scope remains partial. Standard Cargo profile/build/target and rustdoc/bootstrap settings now participate in fingerprint v6. Native scores and policy units are unchanged.

- Supported opt-in API policy rules for authored production documentation, public Debug, selected must-use diagnostics and exception-aware Clippy wildcard imports. Explicit counting units, capability checks and shared JSON/policy/SARIF projection prevent missing or failed compilation from becoming negative evidence.

- Opt-in versioned `application-v1`, `library-v1`, and `google-v1` lint recommendations, inspectable with `rqlens lint-profiles`. Selected profiles add an executed, warning-denying Clippy check with exact guide mappings, backend availability/version evidence, target scope and authored exceptions; they do not claim whole-guide conformance.

- `rqlens enforce` produces fresh full evidence and applies strict policy gates in one command. `--practices-only` explicitly narrows production/CLI gating without bypassing configured rules. Report-only `verify` and opt-in `check` semantics are now explicit in CLI help and output.

- Opt-in `[testing_policy]` manifests for primary behavior ownership, distinct-risk support, reviewed consolidation and explicit compatibility retirement. `test-quality` now separates declarations, exact owner resolution, fresh execution and advisory value judgments; schemas and policy/SARIF retain evidence scope. Optional `rust.testing.required-owner` enforcement and fingerprint-bound imported fault experiments never automate deletion or change existing scores/coverage gates. `measure all` runs correctness before ownership review.

- Opt-in `profiles` command and versioned `quality_profiles.json`: executed MSRV/toolchain/target/feature compatibility rows, isolated cold/warm build timings and artifact sizes, command workload timing, Linux GNU-time peak RSS, fresh instrumented allocation/instruction counters and per-observation resource budgets. Skipped configurations retain their declared denominator; missing tools/results remain partial.

- Relationship-based structural cohesion for same-file inherent receiver methods: shared-field pairs, internal-call connectivity and responsibility clusters, with null scores for unsupported or inapplicable source patterns. Declaration diversity remains separate and calibrated scores are unchanged.

- Bounded recent/previous Git maintenance windows with pairwise co-change support/lift, change amplification, contributor concentration/entropy and prior-owner activity. Configurable bulk-commit/path exclusions and shallow-history confidence accompany the raw observations.

- Structured fresh cargo-mutants outcomes with explicit mutation-score denominators, and Cargo-qualified per-test repeated-run flakiness evidence. Missing or unsupported structured results make practices evidence partial.

- Separately opted-in compiler architecture rules: post-expansion typed/body references, explicit generated provenance, per-context graphs, exact cross-crate identity joins, and independently validated completeness. Unsupported or failed captures remain partial without syntax fallback; locality/leverage and body metrics remain source-based.
- Snapshot-scoped lexical type ownership handles forward block declarations, nested scopes and conservative shadowing without inventing architectural modules or alias/import owners.
- Opt-in pinned rustc HIR inventory and compiler-backed type-health: expanded macros/attributes/derives, effective target/features/cfg, compiler-resolved impl ownership, explicit invocation attribution, and per-context deduplication. Unsupported or failed builds remain partial; source-calibrated scores and other producers' completeness are not changed.
- Genuine, versioned Rust Halstead counts, volume, difficulty, and effort on function/file hotspots, with documented syntax-token rules, null recovery metrics, and independent numeric regression tests. Hotspot and architecture-risk scoring remain unchanged.
- Explicit trusted-project `rust.identity_build_macros` opt-in for compiler-assisted generated-symbol resolution, with cache invalidation and a live offline regression fixture.

- Rust 1.95 toolchain provenance and compatibility evidence, structured compiler diagnostics, and SARIF locations for compiler and Clippy findings.
- Rust 1.95 match-guard complexity, explicit `cfg_select!` confidence reporting, and unscored evidence for newer raw-memory and pointer-provenance APIs.
- Cross-process locks for measurement output, helper materialization, and semantic identity caches.
- Source and manifest fingerprints on project measurement and evidence artifacts, with stale-input enforcement in policy checks.
- Optional cargo-mutants and repeated-test behavioral gates for mutation strength and flakiness evidence.
- Configured cargo-fuzz target execution and compiler-sanitizer test gates alongside Miri.
- Criterion performance artifacts with baseline percentage regression enforcement.
- Repository outcome artifacts for inferred and reviewed defect, revert, and security labels.
- Vendor-neutral operational telemetry ingestion with freshness and breach policy enforcement.
- Multi-project outcome-ranking validation with precision, recall, percentile rank, and lift metrics.
- Official Rust practice verification with structured command evidence.
- Safety-contract and explicit panic-path findings.
- Automatic local Cargo package source discovery.
- Bundled helper materialization for packaged installations.
- Configurable verification scope and optional `cargo-audit`, `cargo-deny`, cargo-semver-checks, cargo-hack, and Miri gates.
- Selected-dependency MSRV compatibility evidence.
- Owned, reasoned, expiring policy waivers with path scoping and SARIF suppression.
- Stable per-rule finding limits with severity and path/package exclusions.
- Executable changed-line coverage in changed-code review output.
- Cargo-qualified configurable architecture rules with `*` and `**` module matching.
- Test-quality evidence for assertions, system-under-test calls, and ignored tests.
- Function-level CRAP evidence from cyclomatic complexity and fresh executable-line coverage.
- Optional compiler-derived reachable API inventory through cargo-public-api.
- Optional cargo-geiger unsafe inventory and configurable unused-dependency verification.
- Clone summaries with duplicated-line percentage and conservative declaration-only token filtering.
- Module responsibility-focus and Git change-entropy evidence.
- A versioned external evidence ingestion contract for focused tool adapters.
- Calibration distributions for standard complexity and change entropy, plus an explicit deferred risk-model-v5 candidate decision.
- Versioned cyclomatic and cognitive complexity facts on function hotspots, with module aggregates.
- `tree-sitter-rust` recovery of function spans and raw complexity for files that fail full `syn` parsing, with text-only evidence retained as the final fallback.

### Changed

- `measure` publishes as it goes instead of in one transaction at the end: each producer that executes the project or reads files outside the fingerprint (coverage, `correctness-run`, practices, practices-slow, semantic-api, source-expansion, rustdoc type inventories, balance-risk) is published on its own once it has been produced and the inputs still match the snapshot, and consecutive static producers are published together the same way. An input change found late therefore discards only the group in progress: the error names the changed files as before, and coverage, test runs and static producers published earlier stay, recorded with the inputs they were measured from, so the next `measure` on those inputs reuses them. `check`, `enforce` and `verify` judge every producer by its own recorded inputs, so a stopped run's mix of new and old evidence is reported stale and fails `--fail-on partial`. The evidence store's write lock is held per group rather than for the whole run. Run history shows the checks as `before publishing <tools>`. Evidence is unchanged (every table compared on a copy of this repository); `measure static` makes three checks instead of one (40 to 50 ms each here), `measure all` seven; a check per static producer would have cost 0.53 s of a 1.5 s `measure static`.

- `measure` (and the `measure all` of `enforce`) reuses a static producer's current evidence instead of producing it again: evidence that is complete, without gaps, from the same complete input fingerprint (sources, configuration, toolchain, helper, Git state), by the same rqlens executable, in the same analyzer surroundings (for producers that read semantic identity) and Git version and configuration (for module-cohesion and map), and from the same rows of the other producers' evidence it read. Reused producers are printed as `reused: measured <time> from the same inputs`, and run history records an `evidence-reused` phase instead of a publication. Source facts, Cargo targets and semantic identity are prepared only for the producers that do run, so a repeated `measure hotspots` on an unchanged tree extracts no facts. Partial evidence, coverage, `correctness-run`, practices, semantic-api, source-expansion, rustdoc type inventories and balance-risk are always measured. `--no-reuse` on `measure` and `enforce` measures every producer again; determinism comparisons use it. New `artifact_basis` and `evidence_read` tables record what each `measure` publication was produced from; an existing `lens.db` is recreated. On a copy of this repository a repeated `measure static` took 0.99 to 1.00 s instead of 1.36 to 1.38 s and a repeated `measure hotspots` 0.41 to 0.42 s instead of 0.76 to 0.79 s; projects whose evidence is partial (scratchpad, whose item macros make every producer partial) are unchanged.
- Commands whose producers read no source or correctness facts (practices, `verify`, semantic-api) no longer read every Cargo target identity from the metadata.
- `RQLENS_CACHE_DIR` names the directory rqlens keeps its caches in (helper builds and semantic identity entries) in place of `$XDG_CACHE_HOME/rqlens` or `~/.cache/rqlens`. The test suite and `scripts/check-package.sh` set it, so they no longer write into the user's cache; the tests share `tmp/rqlens-cache` in the Cargo target directory, so one helper build serves the whole suite.

- The semantic identity cache moved from each output directory's `lens.db` to `~/.cache/rqlens/semantic-identity` (`$XDG_CACHE_HOME` when set) and is keyed on what rust-analyzer's answers depend on: analyzer version and executable, toolchain and sysroot, `CARGO*` and `RUST*` environment, Cargo home and Cargo configuration, the analyzer settings and linked projects, the target directory and local package roots, the content of every Rust source, manifest, lockfile, toolchain and Cargo configuration file of the loaded workspaces (and declared `fingerprint_inputs` while `identity_build_macros` is on), and the measured files with their candidate references. Lens policy, limits, verification and other lens settings, the output directory and non-Rust documents no longer invalidate it, and paths inside the project are stored relative, so another output directory or another checkout of the same content hits: on a scratchpad copy a second output directory took 60 ms instead of a 17.3 s miss and a second checkout at another path 63 ms instead of 12.0 s cold. Each project keeps its 8 most recently used entries, so alternating between two trees hits both. Resolutions cut short by the deadline or ended by an error are no longer stored; entries are written atomically and checked on restore, and a cache that cannot be written no longer fails the measurement. `lens.db` drops its `identity_cache` and `resolved_reference` tables, so an existing one is recreated.

- Semantic identity sends rust-analyzer up to 64 definition requests at a time instead of one, matching responses by id and still answering requests the server sends meanwhile; results keep reference order, statuses and the one deadline (unsent references are still `timeout`, unanswered ones still time out). Definition queries took 48.2 s instead of 2.9 s on a copy of bar-daemon, 18.8 s instead of 0.9 s on nm-daemon and 5.7 s instead of 1.8 s on scratchpad, with identical resolved references; with a 25 s deadline bar-daemon left 1,422 references unresolved before and none now. Each definition file is read and each target path canonicalised once per run, the symbol is looked up only for local targets, and candidate references are selected through an index of module keys and library names instead of scanning every file per reference (a scratchpad cache hit 345 to 43 ms).

- Token-clone detection keeps each file's normalized tokens as one `|`-joined string, so a 50-token window is a slice of it rather than a new key and snippet; members stay line spans until their groups survive, their snippets are cut from the copy of the file read for its tokens instead of rereading it per merged window, function containment is a binary search, and a window is merged only into earlier groups over the same files. Syntax-tree clone members read each file once. Published clone rows are byte-for-byte unchanged (compared on copies of this repository, scratchpad and tursobench); `measure clones` took 1.0 s instead of 1.5 to 2.2 s on this repository, 2.0 s instead of 3.0 s on tursobench and 1.95 s instead of 3.4 s on scratchpad.

- `lens.db` tables no longer have an index on `tool`; a new `tool_table` lists the tables each tool has rows in, written in the same transaction as the rows, and publishing a tool deletes its earlier rows from those tables only, instead of running a `DELETE` on every table. Maintaining the indexes was about two thirds of the time spent inserting rows. Publishing took 0.30 s instead of 0.78 s for the 46,497 hotspot rows of scratchpad, 0.65 to 0.69 s instead of 1.46 to 1.48 s for its `measure static` and 0.15 s instead of 0.62 s for its 70,874 coverage rows; on this repository 0.09 s instead of 0.22 s for `measure hotspots`. Rows and row digests are unchanged; an existing `lens.db` is recreated.

- `enforce` runs `cargo test` once instead of twice: practices and `correctness-run` execute the identical command, and a tool whose request and complete input fingerprint match an observation made earlier in the same process uses it, between its own checks of the inputs (141 s per `enforce` in the one recorded run). Failed, timed-out and truncated observations are shared as they are; each tool reports them as before. Run history records the command once and an `observation-reused` phase.

- A bundled fact helper is no longer checked with `cargo build` by every process: a stamp beside the built executable records the helper's sources, manifest, lockfile, compiler and Cargo versions, Cargo configuration and build environment, and the executable itself, and Cargo is asked only when any of them differs or cannot be read (0.06 to 0.3 s per process; run history shows the check as `helper-stamp`). A configured `rust.helper_manifest` is still built by Cargo every time, since its inputs cannot all be known.

- Fewer fingerprints and probes per command, with unchanged evidence. API rule coverage, the semantic identity cache key, `verify` and `adoption` take the input fingerprint from their snapshot instead of computing it again (a `verify` computed 11 on this repository, now 5); a semantic identity miss checks the sources again before storing its result, so no entry is stored for sources that changed while they were analysed. Test-target discovery takes the workspace members from the configuration's Cargo metadata, and the MSRV practice and the semantic project check reuse it when it was read with their flags. Each checkpoint probes Git in three processes instead of four; the `rustc` and `cargo` version probes run once per process. A child process's exit now ends the wait at once on Linux (a pidfd) and after at most 1 to 10 ms elsewhere, instead of 10 ms, so short probes no longer cost 10 ms each; output limits, timeouts and process-group cleanup are unchanged.

- `rqlens measure` takes several tools (`rqlens measure locality leverage map`) and measures them in one run: one configuration load, input snapshot, source fact pass and evidence transaction, in the order `all` uses whatever order they are given in, each once. The new `static` preset is every tool of `all` except coverage and `correctness-run`, which execute the project's tests. `rqlens measure` and `rqlens measure <tool>` behave as before; `review_unaccounted` groups `measure` runs by all their tools as typed.

- "Quality inputs changed during measurement" now names what changed: the check that found it and the added, removed and modified input files (the first twenty, then a count of the rest), so a human edit can be told from the measured project writing into its own tree. Run history keeps the paths in `run_input_change`; `review_input_changes` and `rqlens runs report` show which paths keep changing. Fingerprint digests are unchanged. A long run also checks its inputs immediately before and after `cargo llvm-cov` (coverage) and the `cargo test` runs of `correctness-run` and `practices`, so a tree that is already changed stops the run before those children start instead of after all its work; the check before publishing is unchanged and nothing new is published.

- Faster source facts with unchanged evidence: Cargo target paths are canonicalised once per run instead of once per measured file, the development build is optimised (`[profile.dev]` opt-level 1, dependencies 3), and the `rust_facts` and `ast_hasher` helpers are built with `--release` (their cache now holds `release/` executables). On a 675-file project `measure hotspots` went from 47 s to 3.3 s. The helpers write compact JSON, and `rust_facts` leaves out its `lexical_scopes` records, which rqlens does not read, unless `RQLENS_LEXICAL_SCOPES=1` is set; on that project its output fell from 19.9 MB to 9.4 MB. Each helper splits its files across up to one process per core (at least 64 files each), and the sources and correctness files are parsed in one pass; `measure hotspots` there now takes 1.9 s. Run history records one `rust_facts` command per process.

- Evidence, contracts and policy name producers by their tool (`practices`, `api-health`, `hotspots`...) instead of the JSON file names they wrote before evidence moved to `lens.db`. The blocking-rule contract families carry a `tool` instead of an `artifact` file name, and map inputs are named by tool.

- Authored documentation model v2 includes public members, excludes hidden documentation trees, and preserves unknown generated/conditional documentation as null totals with observed counts. Native safety contracts now inspect Markdown sections and parsed adjacent comments, including public unsafe methods and multi-line rationales; strings and empty/metadata-only doc attributes are not documentation evidence.

- Semantic identity no longer labels unindexed project files or unmapped Cargo build output as external dependencies. Unknown ownership remains partial, including with trusted build scripts enabled. Artifacts distinguish authored inventory scope from collected-reference resolution and report unresolved counts by status; semantic cache v15 invalidates older classifications.

- Strict-gate checkpoints: complete authored-source/test attribution, maximum hotspot 69.66, cognitive 11, cyclomatic 19 and zero escape records. Integration tests propagate errors without blanket suppressions. Fixture templates preserve generated bytes while reducing duplication. Type/cohesion completeness and the 22,500-line size budget remain open; see `docs/strict-gates.md`.

- Self-review refactors share Cargo artifact decoding and confidence reporting, simplify schema construction, and split complex Halstead/cohesion/profile/test paths. Self-measurement now includes compiler-helper sources and all current integration-test files; retained comparisons use the same expanded scope on both revisions.

- Raised the workspace MSRV from Rust 1.88 to Rust 1.95, upgraded manifest/configuration parsing to TOML 1.1, and replaced the standard artifact envelope v2 with toolchain-aware v3.
- Bumped the standard raw complexity metric to version 2 to count match guards without changing calibrated hotspot or architecture-risk scoring.
- Split command orchestration and architecture-map scoring behind focused boundaries, tightened the self-metric baseline, and reduced maximum function hotspot score, cyclomatic/cognitive complexity, dependency pressure, duplication, and source size.
- Verified gates, correctness runs, and coverage now share workspace, target, feature, exclusion, and optional lockfile scope.
- Coverage rejects malformed exports and nested invocations instead of emitting misleading complete metrics.
- Correctness target discovery now uses Cargo metadata across local workspace packages.
- Artifacts record generation time and RQLens version; the CLI exposes `--version`.
- Configured project roots are canonicalized for stable paths and identities.
- Reused Criterion estimates from `performance --no-run` are marked partial because their execution time is unknown.
- The self-metric gate now enforces maximum hotspot score, cyclomatic and cognitive complexity, source size, and duplication, plus minimum map locality and leverage.
- Verified gates, static findings, and heuristic architecture signals are represented separately.
- Coverage collection and baseline-regression analysis are split into smaller, testable stages.
- Syntax complexity visitors share traversal logic, and run-context input requirements are centralized in measurement-tool metadata.
- Token clone windows are scoped to extracted function spans, keeping repeated data declarations out of executable-code duplication evidence; source and test AST clone extraction now share one helper pass.

### Fixed

- Measurement corrections found by measuring rqlens with itself:
  - Reliability evidence is no longer made partial by public-API documentation scope, which does not decide whether a file calls `unwrap` or leaves an unsafe block without a rationale. Only safety-rationale and unsafe-contract gaps limit it, so configured reliability rules are evaluated instead of reported incomplete.
  - A `use` path no longer adds a dependency on every module it passes through: `use crate::schema::{Row}` depends on the module defining `Row`, not also on a `schema` that re-exports it. This removed double-counted edges that inflated facade modules' inbound counts and their dependants' outbound counts in locality, leverage and the map.
  - `#[cfg]` on a free function, or inside one, whose body declares no types or impls no longer makes type-health partial.
  - A file mounted by several test crates (shared test support) is test code whichever mount compiles it, so its documentation scope is no longer unknown.
  - Structural cohesion reads the arguments of formatting, assertion and `anyhow` macros, and treats macros whose input never names `self` as not touching the receiver (`self` is hygienic), instead of marking every method with a macro incomplete.
  - Syntax-tree clone hashing includes pattern shapes. It ignored patterns, so every small `match` mapping variants to literals hashed alike and was reported as a clone of unrelated tables.

- Duplicate Cargo test names no longer let later results overwrite failed evidence; incomplete capture cannot certify a passed run. Compiler-helper probe and capture errors propagate as failures, including unavailable compiler paths, instead of panicking or comparing two failed canonicalizations as equal.

- Resolve nested relative module dependencies and repeated `super::` ascents within the Cargo target; invalidate semantic caches. Scan attributes once at every AST level, including previously missed crate-level lint suppressions.
- Change-entropy model 2 restricts the denominator to unique measured paths and rounds only the final sum; missing/malformed Git history remains null. Macro-only cohesion groups no longer certify complete empty evidence.
- Incomplete execution cannot produce healthy resource budgets or complete per-test flakiness evidence; enabled incomplete behavioral metrics prevent practices conformity.

- Generated definitions now prefer their measured local macro origin over an external generator; virtual definitions remain unresolved. Glob navigation uses the module token while preserving star escape evidence.
- Removed duplicate analyzer feature arguments that prevented Cargo build-script loading.

- Cargo custom-build and dependency build failures are classified as correctness compilation failures rather than failed test executions.
- Trivial six- and seven-node test wrappers no longer qualify as structural AST clones.
- Removed unused artifact contract types and centralized repeated command-success and producer identity scaffolding.
- Automatic source discovery includes custom Cargo target module trees outside `src/` while preserving target-relative module identities.
- Verification timeouts terminate Cargo's descendant process tree so inherited output pipes cannot keep RQLens blocked past the deadline.
- Correctness evidence rejects stale aggregate coverage and marks the resulting measurement partial.
- Unknown configuration fields are rejected instead of silently reverting misspelled options to defaults.
- Reviewed outcome ingestion rejects malformed labels instead of silently dropping records.
- Telemetry windows beyond a bounded future clock-skew tolerance are rejected.
- `measure all` coverage of the escape-hatch producer is guarded by a regression test.
- Bare `crate`, `self`, and `super` import prefixes no longer create false semantic dependency edges to the crate root or inflate cycle risk.
- Calibration project specifications now trim surrounding path whitespace before canonicalization.
