# rust-quality-lens

`rust-quality-lens` (RQLens) produces versioned quality, correctness, and
architecture evidence for Rust projects. It writes JSON for CI systems and
other consumers; it does not provide a dashboard or collapse the evidence into
one universal quality score.

See the [documentation index](docs/README.md) for the quality model, measurement
design, validation protocol, and risk-model history.

## Requirements

- Rust 1.95 or newer
- Cargo with rustfmt, Clippy, and rustdoc for `verify`
- Git for history-based architecture and outcome evidence
- rust-analyzer for compiler-assisted dependency identity (optional in `auto`
  mode)

Coverage, auditing, mutation, fuzzing, sanitizers, and Miri require their
corresponding optional tools. Opt-in resource peak-RSS profiles require GNU time
on Linux; compatibility profiles may require installed rustup toolchains. Missing tools are reported explicitly and never
count as passing.

## What RQLens measures

RQLens keeps three kinds of evidence separate:

- **Verified gates:** rustfmt, compilation, Clippy, tests, doctests, rustdoc,
  and configured optional tools.
- **Static findings:** panic paths, safety contracts, escape hatches, API and
  type health, test quality, architecture rules, and project practices.
- **Heuristic signals:** complexity hotspots, duplication, locality, leverage,
  cohesion, change pressure, and architecture risk.

The opt-in [`balance-risk` signal](docs/balance-risk.md) counts configured manual
entry/exit sites, warns on baseline increases, and flags potentially unbalanced
paths while keeping unsupported control flow explicitly unknown.

It also records contextual performance, repository-outcome, and operational
telemetry evidence. See the [quality model](docs/quality-model.md) for the
interpretation and limits of each class.

## Install

From a source checkout:

```bash
cargo install --path . --locked
rqlens --version
```

The examples below use `rqlens`. In a source checkout, replace it with
`cargo run --locked --bin rqlens --`.

## Quick start

Scaffold `rqlens.toml`:

```bash
rqlens init
```

A minimal configuration is:

```toml
project_name = "my-rust-project"
project_root = "."
output_dir = "target/analysis"

[rust]
identity_resolution = "auto"

[verification]
workspace = true
all_targets = true
locked = true
```

`project_root` is relative to the configuration file. RQLens discovers local
Cargo package roots unless `source_roots` is set. If `--config` is omitted, it
searches the current directory and its parents for `rqlens.toml`.

Print the complete option set and defaults with:

```bash
rqlens config-schema
```

Unknown configuration fields are rejected. Declare non-Rust build/test inputs
(such as `include_str!` assets, schemas, or fixtures) explicitly when they affect
your results:

```toml
fingerprint_inputs = ["assets/schema.json", "tests/data"]
```

These are project-relative files or directories, not glob patterns. Missing
paths make evidence partial. Standard Rust/Cargo inputs, formatting/lint
configuration, and the repository-policy files checked by `verify` are included
automatically; Cargo's target directory and the analysis output are excluded
unless explicitly listed.

### Generated-symbol identity in trusted projects

Rust-analyzer build scripts and procedural macros are disabled by default during
identity resolution. To resolve generated protocol bindings, derive-generated
methods, or methods that exist only under a cfg a build script sets, explicitly
opt in:

```toml
fingerprint_inputs = ["protocols"] # XML and other non-Rust generator inputs

[rust]
identity_build_macros = "heavy" # or true; false (the default) never builds them
identity_timeout_seconds = 180
```

`true` builds them in every measurement. `"heavy"` builds them only in heavy
passes, `rqlens enforce` and `rqlens measure --heavy`, so the gate gets full
resolution while everyday `measure` and `verify` stay fast: on this repository
`measure static --no-reuse` with an empty semantic cache takes about 50 s with
them and 9 s without, and 1.6 s either way once the cache holds the
resolution. Without them, a method call or field access rust-analyzer finds
no definition for is a weaker gap: published in
`semantic_identity.unresolved_without_macros` with its site, but it does not
make locality, leverage, map, module-cohesion or architecture-rule evidence
partial, since building them may resolve it. With them it is a gap like an
unresolved path, which is a gap in every pass. Each pass replaces the evidence
of the other and never reuses it; `semantic_identity.macros_built` says which
one produced it.

**Only enable this for a trusted checkout and dependencies:** build scripts and
procedural macros execute their code. The setting participates in the semantic
cache fingerprint; declare generator inputs so their content changes invalidate
cached identities too. Macro definitions with a local invocation origin are
mapped to that measured module, even when the analyzer reports the external
generator first. Unmapped virtual definitions remain unresolved/partial rather
than being counted as external dependencies. Glob navigation targets the module,
while escape-hatch evidence still targets `*`.

### Measure a project

```bash
rqlens measure all --config rqlens.toml
```

`measure all` includes coverage and an executed correctness run, so it can be
expensive. Run focused producers when full evidence is unnecessary, or
`static`, every producer of `all` except coverage and `correctness-run`, which
execute the project's tests:

```bash
rqlens measure hotspots
rqlens measure locality leverage map
rqlens measure static
```

Several producers in one command share one input snapshot and one source
fact pass, so they cost less than one command each. They run in the order
`all` uses, whatever order they are given in, and each runs once. Producers
are published as the run goes, once they have been produced and the inputs
still match the snapshot: each one that executes the project (coverage,
`correctness-run`) on its own, consecutive static ones together. When an input
changes during the run, the error names the changed files, the producers in
progress are discarded and those published before stay, recorded with the
inputs they were measured from (`check` reports them stale while the inputs
differ from those).

A static producer whose published evidence is current is not run again: when
its evidence is complete and was produced from the same inputs (the full input
fingerprint, including configuration, toolchain and Git `HEAD`), by the same
rqlens build and from the same evidence of other producers, `measure` leaves it
as it is and prints `hotspots: complete, reused: measured <time> from the same
inputs`; source facts and semantic identity are prepared only for the
producers that do run. Partial evidence, coverage, `correctness-run`,
practices and other producers that execute the project are always measured.
`--no-reuse` measures every producer again. See
[Evidence Pipeline](docs/evidence-pipeline.md#reusing-current-evidence).

When a run measures coverage and `correctness-run` together, as `measure all`
does, the tests are executed once: `correctness-run` takes its per-test
statuses from the passed `cargo llvm-cov` run of coverage and says so
(`correctness-run: complete; tests: instrumented build of this run's coverage
run, doc-tests not observed`; `test_build = 'instrumented'` in `test_run`
and `test_case`). A failed or unreadable coverage run, practices in the same
run, or `--no-coverage-tests` (on `measure` and `enforce`) make it run the
plain `cargo test` instead. Doc-tests stay with practices.

Coverage keeps its instrumented build between runs when the previous run
completed for the same manifests, lockfile, toolchain, arguments, build
environment and targets and nothing else wrote to the build since: it removes
only the old profiles (`cargo llvm-cov clean --profraw-only`) and runs
`cargo llvm-cov --no-clean`, so an unchanged or slightly changed project is not
compiled again. Otherwise, and with `--no-reuse`, it cleans as before. See
[Evidence Pipeline](docs/evidence-pipeline.md#keeping-the-coverage-build).
When rqlens itself runs inside a `cargo llvm-cov` run, it builds its helpers
in that run's target directory and links them where the report reads
executables, never in its cache
([details](docs/evidence-pipeline.md#helpers-built-inside-a-coverage-run)).

For trusted projects with environment-dependent ignored fixtures, opt in explicitly:

```toml
[verification]
include_ignored = true
```

This passes `--include-ignored` to executed libtest tests, correctness runs, coverage,
and repeated test runs (also sanitizer/Miri tests when enabled). It does not change
compile-only test discovery or doctests. The default remains `false`; supply fixture
prerequisites before enabling it. Failures remain failures, not skipped evidence.

Use `rqlens measure --help` for the full producer list. Coverage uses
`cargo-llvm-cov`; when unavailable, RQLens writes partial evidence with an
explicit missing-input reason.

### Verify and enforce policy

For a single CI command that produces fresh evidence and applies strict gates:

```bash
rqlens enforce
```

This runs practice verification and `measure all`, then rejects partial evidence, test failures, blocking
practice/reliability findings, configured rule violations, and
measurements beyond the strong [metric limits](docs/limits.md). It can be expensive
and requires the same optional measurement inputs as `measure all`.
Practices and `correctness-run` execute the same `cargo test` command; `enforce`
runs it once and both use that observation, with the inputs checked before
and after each use. Coverage still runs the tests instrumented. Its
`measure all` reuses current static evidence like `measure` does; `enforce
--no-reuse` measures every producer again.
A passed `cargo test` run is also reused by a later command on the same inputs:
`verify` after `verify` or `enforce`, or `enforce` after `verify`, does not
execute the suite again and says so (`tests: plain build, reused: observed
<time> in run <id>, not executed now`; `observation = 'reused'` with the
original `observed_at` and `observed_run` in `test_run` and `practice_check`).
The inputs are the source digest without Git `HEAD`, every file Git lists in
the project, the toolchain, the arguments, the environment, the operating
system and the architecture; failed or incomplete runs are never reused, nor
any while the slow tier counts a flaky test. `--no-reuse` on `verify`,
`measure` and `enforce` executes the tests again. See
[Evidence Pipeline](docs/evidence-pipeline.md#reusing-a-passed-test-run).
`rqlens enforce --practices-only` refreshes practices and enables only the practice
CLI gate; configured rules still apply and require current evidence from their
own producers. It is not a full-project quality pass.

The producer and evaluator can also be run separately:

```bash
rqlens verify
rqlens check \
  --fail-on practice-failure \
  --fail-on reliability-finding
```

`verify` records authoritative command results as `practices` evidence. It is
**report-only**: a failed child command does not make successful report publication
exit nonzero. A plain `check` has no default CLI gates; select `--fail-on` or
configure rule limits (production unwrap/expect findings are warnings by default).
`check` evaluates generated evidence without treating heuristic scores as
verified failures unless threshold policy is enabled.

Useful policy modes include:

```bash
rqlens check --fail-on partial --fail-on test-failure
rqlens check --fail-on limits
```

Every project inherits the rqlens standard metric limits: per-function
hotspot score, complexity and Halstead effort, per-file source lines,
duplication, syntax-tree clones and module locality. Override them in
`[limits]`; a limit looser than the standard, or than in the config's previous
commit, warns. Strong limits fail `enforce` and `check --fail-on limits`; soft
limits only warn. Test code is judged separately, on a sliding scale: project
code blocks at the standard, inline tests (`#[test]` functions and
`#[cfg(test)]` code) warn above it and block at 1.5 times the per-function
standards, and external tests (`tests/`, `benches/`, `examples/`) warn and
block only on file size. `[limits.inline_tests]` and `[limits.external_tests]`
set those classes' values. `[[limits.shared_modules]]` names modules shared on
purpose: one with no dependencies of its own beyond its allowance counts as
100 in its class's mean module locality, and every entry warns on every run.
See [Metric limits](docs/limits.md).

Stable per-rule limits prevent finding-count regressions:

```toml
[policy.rules."rust.reliability.expect"]
level = "error"
max = 3
exclude_paths = ["src/generated/**"]
exclude_packages = ["generated-bindings"]
```

Configured rules require supported, current, complete evaluation evidence. Missing,
skipped, stale or unsupported checks report `incomplete`, not a verified zero;
error-level incomplete rules block policy. `rqlens catalog` exposes the draft
blocking-rule contracts and their remaining coverage gaps. See
[`contracts/blocking-rule-coverage.md`](contracts/blocking-rule-coverage.md),
including current compiler-diagnostic and external-rule limitations.

Temporary exceptions must include ownership and an expiry:

```toml
[[policy.waivers]]
rule_id = "rust.project.license"
reason = "Repository owner license decision is pending"
owner = "project-maintainers"
expires = "2026-12-31"
```

Waivable findings accepted by active waivers remain visible in the policy report
`check` prints and in SARIF as accepted suppressions. Expired waivers no longer suppress findings.

### Enforce supported API obligations

Opt-in stable rules cover authored public documentation and explicitly executed
Debug, selected must-use and wildcard-import checks. Native documentation counts
**source files with missing obligations**; compiled rules count projected
diagnostics. Unsupported/missing scope stays incomplete, never a clean zero.
JSON, policy and SARIF share the findings and counting units. See the
[API policy contract and examples](docs/api-policy.md) before enabling rules.

### Select curated lint recommendations

```bash
rqlens lint-profiles
rqlens lint-profiles library-v1
```

Opt into `verification.lint_profile = "library-v1"`, `"application-v1"`, or
`"google-v1"`. A selected profile adds an executed Clippy check without replacing
the baseline check. Library-only obligations use library targets; application
internals are not universally required to satisfy them. Evidence records the
versioned registry, selected lints, actual backend, scope and authored exceptions.
These finite recommendations are **not whole-guide compliance**. See
[profiles, guide mappings and limitations](docs/lint-profiles.md).

### Inspect compiler-visible public API

Set `verification.public_api_backend = "rustdoc-json-v1"` and run
`rqlens measure semantic-api` for scoped rustdoc export, documentation, trait and
public-dependency evidence. The supported compiler/JSON format requires unstable
support; RQLens never silently enables it. Unknown joins remain partial, and
legacy cargo-public-api output remains signatures only. See the
[semantic API contract](docs/semantic-api.md) for scope, capture costs and trust
boundaries. This does not change native scores or API policy-rule units.

### Keep human design judgments explicit

Opt into `[design_review]` source-bound requirements and
`rust.design.required-review` to track human decisions about builders, newtypes,
ownership, operators, macros, unsafe necessity and useful documentation.
`rqlens design-review prepare` emits **pending-human AI drafts**, not approvals.
`check` and SARIF re-evaluate source binding and expiry live. Reviewer identities
are declarations, not authentication or safety proofs. See
[human design-review records](docs/design-review.md) for configuration and limits.

### Review testing value

Opt into behavior ownership and test-value review without changing coverage scores:

```toml
[testing_policy]
manifest = "rqlens-testing.toml"
```

Run `rqlens measure correctness-run` followed by `rqlens measure test-quality`
(or `measure all`). The report distinguishes declared primary owners, observed
execution, distinct-risk supporting tests and reviewed consolidation candidates.
It never deletes tests or counts mocks as coverage of replaced implementations.
Explicit required-owner gates and imported fault evidence are optional. See the
[testing policy and configuration](docs/testing-policy.md).

### Export SARIF

```bash
rqlens sarif
```

This writes `target/analysis/rqlens.sarif` by default for code-scanning tools.
Columns count Unicode code points from 1, as the run declares
(`columnKind: "unicodeCodePoints"`) and as rustc and Clippy report them;
imported findings must count theirs the same way.
Practice diagnostics share policy's projection, with contributing observations
and invocation evidence preserved. Projected diagnostic fingerprints use the new
`rqlens/exact-diagnostic-v1` namespace; original IDs remain in observations.
See [the projection contract](contracts/practice-projection.md) for identity,
waiver/exclusion, scope and remaining reporter limitations.
Source and imported findings likewise retain their original evidence and explicit
policy selection; see [source/imported projection](contracts/source-projection.md).
Import adapter names must use only ASCII letters, digits, `-` or `_`; invalid names
are rejected rather than silently sanitized into another report's filename.

## Other workflows

| Goal | Command |
| --- | --- |
| Review changed Rust files | `rqlens review --changed-since main` |
| Read an existing diff | `rqlens review --diff-file pr.diff` |
| Capture Criterion results | `rqlens performance` |
| Execute declared compatibility/resource profiles | `rqlens profiles --require-complete` |
| Collect repository outcomes | `rqlens outcomes` |
| Import reviewed outcome labels | `rqlens outcomes --labels reviewed-outcomes.json` |
| Ingest operational signals | `rqlens telemetry --input production-signals.json --max-age-hours 24` |
| Calibrate pinned projects | `rqlens calibrate --project app=/path/to/app` |
| Validate risk rankings | `rqlens validate --project app=/path/to/app/target/analysis` |
| Ingest external evidence | `rqlens ingest --adapter cargo-crap --input evidence.json` |
| Print task metadata | `rqlens catalog` |
| Print the evidence schema | `rqlens schema` |

`review` reports added/replaced lines and executable changed-line coverage when
fresh coverage exists. Unified diff context lines are excluded; Git-quoted UTF-8
filenames and renames are supported. Truncated or combined diffs are rejected
rather than silently producing incomplete review scopes. `performance` isolates each execution using Criterion's
`CRITERION_HOME` under Cargo's configured target directory (`rqlens-bench-runs/`).
Benchmarks that override that directory are reported as missing rather than
reusing old estimates. `performance --no-run` parses existing `target/criterion`
output (respecting Cargo's target-directory configuration) but marks it partial
because execution time cannot be established.

Outcome inference from commit messages is always marked `review_required`.
Validation uses reviewed labels by default and reports ranking associations,
not defect probabilities. Telemetry retains explicit status, source, window,
and freshness rather than turning missing or stale observations into a pass.
Observation age is checked with exact durations both at ingestion and whenever
operational policy consumes the evidence.

See [extended metrics](docs/extended-metrics.md) for structured mutation/flakiness,
maintenance history, structural cohesion, and opt-in compatibility/resource profiles.

Use `<command> --help` for input contracts and command-specific options.

## Run history

Every rqlens run is recorded in a per-machine Turso database,
`$XDG_STATE_HOME/rqlens/runs.db` (normally `~/.local/state/rqlens/runs.db`):
what ran, on which project and revision, how long each tool and internal step
took, what each publication found, and what became of every finding. It is a
reference record for reviewing the lens and the effectiveness of its
recommendations. Nothing reads it to pass or fail a project.

| Goal | Command |
| --- | --- |
| Recent runs | `rqlens runs` |
| Review performance and recommendations | `rqlens runs report [--project .]` |
| Query the history | `rqlens runs query "SELECT * FROM review_rules"` |
| Locate the database | `rqlens runs path` |
| Drop old per-step detail | `rqlens runs prune --older-than-days 90` |

When several configurations measure different parts of one project root, give
each a `[runs] panel = "<name>"`: a run then resolves only its own panel's
findings, and `rqlens runs report --project . --panel <name>` reads one panel.

Set `[runs] record = false` in a project's `rqlens.toml`, or
`RQLENS_RUNS_DB=off`, to record nothing; `RQLENS_RUNS_DB=<path>` uses another
file. TursoBench finds the database under `$XDG_STATE_HOME`. Open it
**read-write** there: a read-only TursoBench session blocks writers, so runs
made meanwhile are not recorded (rqlens warns instead of waiting). See
[run history](docs/run-history.md) for the tables, views and resolution reasons.

## Reading outputs

Measurements are published to `target/analysis/lens.db` by default. The
`artifact` table records each tool's provenance, measurement time, input
fingerprint, risk model, and completeness. Read required inputs and coverage
gaps in `artifact_gap`, and observed inputs in `artifact_input`;
`artifact_basis` and `evidence_read` record what a `measure` publication was
produced from beyond its fingerprint, so a later run can reuse it. Each evidence
table has a `tool` column that identifies its publisher; `tool_table` lists the
tables each tool has rows in.

```bash
rqlens schema
rqlens query "SELECT tool, complete, input_digest FROM artifact"
```

### Confidence and recovery

Confidence records required, observed, missing, stale, and unsupported inputs.
An empty complete result is therefore distinct from incomplete extraction.
`check --fail-on partial` rejects incomplete or fingerprint-stale standard
artifacts.

Each measurement run shares one pre-extraction fingerprint, toolchain snapshot,
source inventory, Cargo metadata result, and lazily constructed module graph.
Outputs are staged and input fingerprints are checked again before publication,
and immediately before and after each test or coverage run; if inputs changed,
the run fails without replacing previous artifacts and names the changed files. See
[Evidence Pipeline](docs/evidence-pipeline.md) for the contracts and limits.

RQLens normally extracts Rust facts with `syn`. If a readable file does not
parse, `tree-sitter-rust` recovers text metrics, function spans, and raw
complexity where possible. Recovered rows remain partial; calibrated hotspot
scores stay `null`, and missing architecture inputs do not become zero risk.

### Authored API documentation and safety contracts

API-health's documentation model v2 counts nonempty literal docs on supported
public items and members, excluding explicit `doc(hidden)` trees. It recognizes
crate-level Rust doc attributes rather than scanning text for `//!`. Unknown
conditional/generated documentation keeps totals and percentages null, with
observed counts and limitations retained. This remains an authored-syntax
inventory, not a reachable public-API or prose-quality certificate.

Native safety checks require a Markdown Safety section with content and actual
adjacent `SAFETY:` comments. Public unsafe methods are included; long contiguous
comment groups are supported, while strings cannot stand in for comments.
See [native documentation evidence](docs/native-documentation.md) for scope and
regression contracts. Neither marker detection nor passing Clippy proves soundness.

### Type-health abstention

Type/impl ownership is joined conservatively within Cargo package, target and
lexical module. Aliases, conditional compilation, unexpanded macros/attributes,
ambiguous owners and incomplete provenance make the inventory partial—even if
no type rows were extracted. Opaque expression macros can also generate
non-local implementations.

Unknown method/impl totals and structural scores are `null`, not zero.
`observed_method_count`, `observed_impl_block_count`, `observed_impl_file_count`
and `impl_files` retain syntactic observations, not compiled totals. Known zero
remains numeric when the syntax inventory is complete. Confidence propagates to
rows, envelopes, capabilities and policy; conservative abstention can therefore
fail the strict partial-evidence gate. See [Semantic abstention](contracts/semantic-abstention.md).

`rqlens measure source-expansion` provides opt-in item/impl macro expansion
observations. It is excluded from `measure all` and does **not** clear partial
flags or populate compiler-verified type counts. See
[Source expansion](docs/source-expansion.md) for implemented scope and remaining integration.

### Complexity and clones

`hotspots` evidence reports versioned cyclomatic and cognitive complexity.
Cyclomatic complexity counts Rust decisions, match arms and guards, `?`, and
short-circuit operators. Cognitive complexity also reflects nesting, `else`
branches, logical sequences, labeled jumps, and closures. These raw metrics do
not alter the calibrated hotspot score. Every per-function measure covers the
function's own code: a function, impl block or other item declared inside it
is measured on its own and adds nothing to the enclosing function. Branch
pressure and nesting depth, which do feed the hotspot score, treat an `else if`
as continuing its `if` chain: a flat chain of eight arms nests one level, not
eight.

Hotspots also report versioned **Halstead** operator/operand counts, volume,
difficulty, and effort for functions and whole files. `halstead_effort` is
derived from actual syntax-token counts, not LOC or cyclomatic complexity.
Missing syntax yields `null`, not zero. This metric does not change risk scores
or predict developer hours; see [Halstead measurement](docs/halstead.md) for
counting rules, aggregation, research references, and historical compatibility.

The `clones` evidence distinguishes four engines:

- `token`: token-window repeats within extracted function spans, with local
  names, literals and comments normalized but fields, methods, path segments
  and keys compared by name;
- `ast`: repeated function or method structure;
- `module-responsibility`: similar module responsibilities;
- `test-ast`: repeated non-trivial test bodies.

### Architecture identity

Architecture measurements use one bounded rust-analyzer session to resolve
internal dependency references. `[rust].identity_resolution` accepts:

- `auto`: semantic results with explicit syntax fallback;
- `required`: fail unless every candidate resolves;
- `disabled`: use Cargo and syntax identities only; references needing semantic
  resolution keep the evidence partial. An empty reference scope needs no backend.

Results are cached in `~/.cache/rqlens/semantic-identity` (rqlens keeps its
caches in `$RQLENS_CACHE_DIR` instead when it is set), keyed on what
rust-analyzer reads (its version, the toolchain, the analyzer settings, Rust
sources, manifests, lockfile and Cargo configuration), not on lens settings or
the output directory, so another output directory or checkout of the same
content reuses them; see
[the evidence pipeline](docs/evidence-pipeline.md#semantic-identity-cache).
Map, locality, leverage, clone, and review rows preserve Cargo-qualified
package, target, and module identities. Entrypoints remain visible but receive a
small orchestration allowance so tool wiring is not scored like domain code.

The current architecture model is documented in
[Risk Model v4](docs/risk-model-v4.md). Extractor and scoring changes are
summarized in [Measurement Design and Upgrades](docs/measurement-upgrades.md).

## Optional tools

Coverage requires `cargo-llvm-cov` and `llvm-tools-preview`. Optional gates use
`cargo-audit`, `cargo-deny`, `cargo-semver-checks`, `cargo-hack`,
`cargo-mutants`, cargo-fuzz, and nightly components for sanitizers or Miri.
rust-analyzer is optional in semantic `auto` mode and required in `required`
mode.

For CI, commit `Cargo.lock` where appropriate, set `locked = true`, and compile
with the declared MSRV in a dedicated job. Dependency MSRV evidence is not a
substitute for running that toolchain.

## Development

Run the repository checks documented in [Contributing](CONTRIBUTING.md). The
short form is:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo run --locked --bin rqlens -- verify
cargo run --locked --bin rqlens -- measure all
bash scripts/check-self-metrics.sh
```

RQLens only writes artifacts. Dashboard and local-runner integration belong to
consumer projects.

## Community, security, and license

Contributions are welcome; see [Contributing](CONTRIBUTING.md) and the
[Code of Conduct](CODE_OF_CONDUCT.md). Report vulnerabilities through the
private process in [Security](SECURITY.md).

Licensed under the [MIT License](LICENSE).
