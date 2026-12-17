# Rust Quality Model

RQLens separates evidence that has different authority and interpretation. It
does not combine the evidence into a universal quality score.

## Evidence classes

| Class | Purpose | Examples |
| --- | --- | --- |
| Verified gates | Execute an authoritative tool | rustfmt, Clippy, tests, rustdoc |
| Static findings | Identify source or repository evidence for review | panic paths, unsafe contracts, missing project files |
| Heuristic signals | Rank maintenance and architecture pressure | complexity, duplication, coupling, change pressure |
| Contextual evidence | Preserve observations outside the quality score | benchmarks, repository outcomes, operational telemetry |

A failed command is not a heuristic. An unsafe block is not automatically a
defect. A missing tool never counts as a pass.

Contextual evidence also remains distinct. Outcome labels show association, not
proof that a score predicted a defect. Operational observations retain their
status, source, window, and freshness. Benchmark changes remain specific to the
measured workload.

## Authoritative sources

The Rust Foundation supports the ecosystem but does not mandate one coding
standard for every project. RQLens baseline rules primarily follow:

- [Rust Style Guide](https://doc.rust-lang.org/style-guide/)
- [rustfmt](https://github.com/rust-lang/rustfmt)
- [Clippy](https://doc.rust-lang.org/clippy/)
- [Cargo Book](https://doc.rust-lang.org/cargo/)
- [Rust API Guidelines](https://rust-lang.github.io/api-guidelines/)
- [Rust Reference](https://doc.rust-lang.org/reference/)
- [Rustonomicon](https://doc.rust-lang.org/nomicon/)
- [Unsafe Code Guidelines](https://rust-lang.github.io/unsafe-code-guidelines/)
- [RustSec](https://rustsec.org/)

## Interpretation

### Verification

Verification, correctness runs, and coverage share the configured workspace,
targets, features, exclusions, and lockfile policy. `--all-features` is opt-in
because Cargo features can be mutually exclusive.

Optional tools report `skipped` unless enabled. Once enabled, an unavailable
tool makes confidence partial. Optional gates include RustSec, cargo-deny,
cargo-semver-checks, cargo-hack, cargo-mutants, repeated tests, fuzz targets,
sanitizers, and Miri.

### Static findings

- Unsafe findings look for reviewable `// SAFETY:` rationale and `# Safety`
  documentation. Text is evidence, not proof of soundness.
- Panic paths are warnings in production and advisory in tests. `unwrap`,
  `expect`, and `panic!` can be valid when an invariant is clear.
- API-health findings count syntax-level `pub` documentation. They can include
  items in private modules and do not replace rustdoc reachability checks.

Fuzzing, Miri, and sanitizers add behavioral reachability evidence. Their
reports identify the target or sanitizer that ran; they do not prove that all
unsafe code is sound.

### Testing value

Follow the [testing policy](testing-policy.md): assign important behavior a primary
owner, retain distinct-risk protections, and review low-value or overlapping tests
for removal. More tests or coverage is not inherently better. Higher-level tests
do not cover implementations replaced by doubles. Compatibility retirement needs
an explicit support decision. Existing risk formulas and coverage gates remain
unchanged; intentional coverage loss requires review, not silent suppression.

### Heuristic and contextual evidence

- Per-function measures (complexity, pressure, nesting, Halstead counts,
  lines, covered lines, test assertions) cover the function's own code. An
  item declared in its body, such as a helper function or an impl block, is
  measured on its own and adds nothing to the enclosing function; closures
  belong to the function that contains them
  ([complexity model v3](measurement-upgrades.md#complexity-model-v3)).
- A test checks when its own body asserts, or when it calls a function of
  the project's test code that checks, found by name in the same file and
  then in the files of the same target; `rust.test.no-assertion` reports a
  test with neither ([test-quality signals](testing-policy.md#test-quality-signals)).
  Name resolution is not type resolution: method calls and names several
  functions share credit nothing.
- A token clone is code repeated in shape and in the names that carry its
  meaning: fields, methods, path segments and `{ }` keys must agree, while
  local names, literals and comments may differ. Field lists, key lists and
  match arms of the same shape with different names are not clones
  ([duplication model 3](measurement-upgrades.md#token-clones-duplication-model-3)).
- Coverage is aggregate execution evidence from `cargo-llvm-cov`. It does not
  prove assertion quality or identify which test covered a line. Unsupported
  branch instrumentation is reported as unavailable, not as 100% coverage.
  Code counts as executed only in programs whose executables the report
  reads: the test executables and the workspace binaries under the coverage
  target directory's `debug` directory. rqlens builds its own helpers there
  when it runs inside a coverage run, so helper code that tests reach through
  `rqlens` counts ([helpers built inside a coverage
  run](evidence-pipeline.md#helpers-built-inside-a-coverage-run)).
- A module depends on another when it names an item the other defines,
  directly, through a name it imports (`flow::analyze` after `use super::flow`)
  or in the arguments of a macro such as `vec!`, or calls a method or reads a
  field the other defines; a reference to a module depends on that module. rust-analyzer resolves each name to the file that
  defines it; one it cannot resolve is a gap, not an absent dependency
  ([dependency edges](measurement-upgrades.md#dependency-edges-graph-model-2)),
  except a method call or field access it found no definition for while the
  project's build scripts and procedural macros were not built: building them
  (`rust.identity_build_macros`, in heavy passes such as `rqlens enforce`)
  may resolve it, so it is published with its site but leaves the evidence
  complete ([two classes of
  gap](evidence-pipeline.md#generated-semantic-identities)).
  The graph is that of the target rust-analyzer loads (the host or Cargo's
  build target, every feature, `cfg(test)`): a reference in code whose `cfg`
  condition the lens can show false for it is outside the measurement, not
  a gap, and the evidence says how many there were and under which
  conditions ([code the measured target does not
  compile](measurement-upgrades.md#code-the-measured-target-does-not-compile)).
  Locality, leverage, the map and architecture rules count these edges.
  Without rust-analyzer the syntax fallback approximates the graph from the
  paths alone, as partial evidence marked `syntax_fallback`: a path names
  the longest measured module prefix of what it denotes however it is
  written, so `super::Pair` depends on the parent and `crate::LIMIT` on the
  crate root, as in the resolved graph; it sees no method call or field
  access, and depends on a module that re-exports an item rather than on
  the one defining it ([relative paths in the syntax
  fallback](measurement-upgrades.md#relative-paths-in-the-syntax-fallback)).
- Architecture percentiles are triage bands from a limited corpus, not defect
  probabilities or ecosystem standards.
- Criterion records estimates and percentage deltas. Existing results parsed
  with `--no-run` are partial because they may be stale.
- Commit-message outcomes are always marked `review_required`. Validation uses
  reviewed labels by default and measures ranking association, not causation.
- Telemetry uses a vendor-neutral contract. `breached` can fail policy;
  `unknown` and stale windows reduce confidence instead of passing.

### Metric limits

Every project is held to the standard [metric limits](limits.md) on
complexity, size, duplication and locality. Test code is judged separately
from project code: limits are evaluated per class of code (project code,
inline tests, external tests) on a sliding scale. Project code blocks at the
standard; inline tests warn above it and block at 1.5 times the per-function
standards; external tests warn and block only on file size. Test-class
breaches are printed as warnings on every run, so test debt stays visible
without pushing projects to stop measuring their tests. A module a project
names as [shared on purpose](limits.md#shared-modules) counts as 100 in its
class's mean module locality if it has no dependencies of its own beyond its
allowance; its measured locality is unchanged, and the entry warns on every
run.

## Confidence and freshness

Project artifacts record the generator version, generation time, input
fingerprint, and structured `measurement_confidence`. Confidence lists required,
observed, missing, stale, and unsupported inputs.

`complete: false` does not indicate a defect. It means the evidence cannot
support a complete claim. `rqlens check --fail-on partial` rejects missing,
partial, and fingerprint-stale standard artifacts.

Baseline comparisons require compatible risk-model versions. Risk, line
coverage, and Criterion regressions use `--max-regression` in their respective
units.

## Policy and waivers

Configured `[policy.rules."<rule-id>"]` entries set finding limits after active
waivers and path or package exclusions. Exceeding an `error` limit fails policy;
`warning` and `advisory` remain non-blocking. Architecture thresholds,
operational failures, regressions, and incomplete confidence are enabled through
separate `--fail-on` modes.

Waivers are temporary accepted exceptions. Each waiver requires a stable rule
ID, reason, owner, and `YYYY-MM-DD` expiry. It may target an exact path or a
`/**` prefix. Active waivers remain visible in the policy report and are omitted
from SARIF; expired waivers stop suppressing findings. Waivers do not alter the
underlying artifact or turn a failed measurement into a pass.

## Rule stability

Rules use stable IDs such as `rust.official.clippy` and
`rust.safety.undocumented-unsafe`. Artifacts include each rule's meaning,
source, severity, command, scope, and evidence. Material rule changes require
tests and release notes.
