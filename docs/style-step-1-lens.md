# Step 1: independent RQLens self-pilot

Baseline checkout: `d28f3d9`, with the coordinator's uncommitted enforcement
implementation. Read `README.md`, `CONTRIBUTING.md`, `rqlens.toml`, the campaign
ledger and the existing HTML review. No commits made by this worker.

## Workflow validation

Added `tests/style_enforcement.rs`: four integration tests invoke the real RQLens
binary against dependency-free Cargo packages in fresh `tempfile::TempDir`s.
Each fixture has a private Cargo target directory, offline Cargo execution and a
30-second per-practice command timeout. No fixture invokes `measure all`, the
repository tests, or recursive self-enforcement.

Observed command/report outcomes (asserted by the tests):

| Scenario | Command status | Published evidence |
| --- | --- | --- |
| Clean source, invalid old report sentinels | `enforce --practices-only`: 0 | Six official checks pass; new practices and passing policy reports replace sentinels; only `practice-failure` CLI gate enabled |
| Unformatted source | `verify`: 0 | rustfmt fails; stderr explicitly says evidence only and recommends `rqlens enforce` |
| Existing failed practices, no selected gates/rules | `check`: 0 | Passing policy report, demonstrating report/policy selection rather than assumed enforcement |
| Unformatted source | `enforce --practices-only`: 1 | Failed policy and rustfmt practice failure remain available |
| Same source after formatting repair | `enforce --practices-only`: 0 | Fresh passing rustfmt and policy evidence |
| Compiling fixture with failing test | `enforce --practices-only`: 1 | Official tests fail, Clippy passes, practice/policy reports both published |
| Error-level unwrap rule without reliability evidence | `enforce --practices-only`: 1 | Configured rule is `incomplete`; official practice gate has no failures |
| Same rule with fresh violating reliability evidence | `enforce --practices-only`: 1 | Configured rule is `exceeded`, despite passing official practices |
| Source repaired but old reliability evidence retained | `enforce --practices-only`: 1 | Configured rule remains `incomplete`, not a stale-evidence pass |
| Repaired source remeasured for reliability | `enforce --practices-only`: 0 | Configured rule and overall policy pass |

No CLI/project defect found in the exercised scope. The unrestricted `enforce`
route was inspected: it produces `MeasureTool::All` before applying partial,
test-failure, practice-failure and reliability-finding policies. It was **not**
executed end-to-end by this worker, to avoid a concurrent expensive all-producer
run. These tests establish the practices-only workflow, not full-project quality
or conformance to an entire style guide.

## Lens evidence and self-quality improvement

Before changes, focused self-measurements all exited 0 with complete authored
syntax confidence:

- `measure hotspots`: 1,489 rows. It flags complexity candidates, for example
  `review::diff::parse_header` (cyclomatic 19, cognitive 8, risk 61.38). No
  correctness defect in that parser was established; no speculative refactor made.
- `measure reliability`: 16 findings, all test-scope advisory explicit panic
  paths; no observed production finding warranted a panic-path change.
- `measure api-health`: seven rows. `rust_helpers/src/lexical.rs` had two
  syntactically public types, neither documented (0%); this was a specific,
  actionable API-maintenance gap.

Improved `rust_helpers/src/lexical.rs`, synchronizing its required production
bundle `src/bundled_helpers/lexical.rs.txt`. Added substantive contracts for
`ScopeRecord`, `Scopes`, and all six public methods: snapshot-local identities,
serialization versus traversal stack, balanced entry/exit, immediate-item scope,
generic shadowing, module/glob barriers, and the distinction between unresolved,
blocked and absent ownership. The docs explicitly deny compiler/path-resolution
or external-reachability guarantees. No behavior, thresholds or exclusions changed.

Final focused measurements all exited 0 with complete syntax confidence:

| Evidence | Before | After |
| --- | --- | --- |
| Lexical public/doc-count/missing | 2 / 0 / 2 | 2 / 2 / 0 |
| Lexical syntactic documentation percentage | 0% | 100% |
| Reliability findings | 16 test advisories | 16 test advisories |
| API-health rows | 7 | 7 |
| Hotspot rows | 1,489 | 1,498 |

The hotspot inventory increase is not a quality-score improvement: the coordinator
added this new integration test file to the existing source inventory during this
run (137 to 138 source files). This worker did not edit `rqlens.toml` or
`Cargo.toml`. Baseline fingerprint digest was `51549a4e2a60c2a3`, config digest
`83b0959a63b07c13`; final focused artifacts share digest `dcfe9262054f9e1c`, config
digest `ed4ba02f43d55bd8`. These are working-tree snapshots, not immutable commit
artifacts. The item-specific documentation comparison keeps the same two-type
denominator. Current API measurement omits inherent methods; their added docs are
valuable but are not part of this reported numeric improvement. Confidence here
means extraction completeness within authored syntax, not reachable-API coverage.

## Commands and actual validation

All commands ran in `/home/laufan/Projects/rust-quality-lens`.

| Command | Actual result |
| --- | --- |
| `cargo build --locked --bin rqlens` | 0 |
| `cargo test --locked --test style_enforcement -- --test-threads=2` | 0; initial four tests pass |
| `cargo test --locked --test style_enforcement --test lexical_ownership` | 0; final four enforcement + two lexical regression tests pass, none ignored |
| `bash scripts/check-bundled-helpers.sh` | 0; all bundled sources match |
| `cargo fmt --all -- --check` | 0 |
| `RUSTDOCFLAGS='-D warnings' cargo doc --locked -p rust-quality-lens-helpers --no-deps` | 0; documentation links validated |
| `cargo clippy --locked --test style_enforcement -p rust-quality-lens-helpers -p rust-quality-lens -- -D warnings` | 0 |
| `cargo clippy --locked -p rust-quality-lens --test style_enforcement -- -D warnings` | 0 after final stale-evidence test additions |
| `git diff --check` | 0 |
| `timeout 120 target/debug/rqlens measure hotspots` | Baseline 0; first post-edit attempt 1 due to concurrent input change, publication correctly refused; retry and final run 0 |
| `timeout 120 target/debug/rqlens measure reliability` | Baseline, post-edit and final runs 0 |
| `timeout 120 target/debug/rqlens measure api-health` | Baseline, post-edit and final runs 0 |

Transient command logs are `/tmp/rqlens-step1-{build,tests,focused-tests,final-tests,helper-doc,clippy,final-clippy}.log`
and `/tmp/rqlens-step1-{hotspots,reliability,api-health,after-hotspots,after-hotspots-retry,final-hotspots,final-reliability,final-api-health}.log`.
The durable outcomes are recorded above; temp logs are not required repository
inputs. One exploratory inspection used the wrong reliability filename; the
producer's real artifact is `reliability_findings.json`, and the results above
were read from that artifact.

## Handoff and limits

Worker-owned changes: the new enforcement integration test, lexical helper docs
and matching bundle, and this report. Coordinator-owned CLI/project files and the
pre-existing untracked HTML review were not edited or removed.

No thresholds weakened, findings suppressed, or tests ignored. The real fixtures
require installed rustfmt, Clippy and rustdoc; missing tools must fail rather than
be silently skipped. Full workspace validation, the complete all-producer strict
gate, coverage, and consumer-pilot outcomes remain the coordinator's separate
acceptance evidence. No claim is made here that the repository passes every gate.

## Coordinator follow-up

The worker's full-path inspection was insufficient: `MeasureTool::All` excludes
practices. A full execution probe exposed this and the coordinator fixed `enforce`
to run practices explicitly before all measurements. Added full-path artifact
and enabled-gate assertions plus an actual Clippy-failure fixture: all six final
integration tests pass. Full workspace rerun also passes. The full toy-project
probe now fails only expected incomplete Git/cohesion evidence, with fresh
practice evidence present. See the campaign ledger for consumer-driven freshness
diagnostic improvements and their passing mutation regression test.
