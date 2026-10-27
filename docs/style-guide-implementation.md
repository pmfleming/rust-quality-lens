# Style-guide implementation campaign

Baseline: `d28f3d9`. Review: [HTML report](style-guide-enforcement-review.html).

## Delivery contract

Implement the six recommendations in order. For each step: implement, run two
independent SOL 6.1/high workers (RQLens self-pilot and Scratchpad consumer pilot),
incorporate their findings, rerun relevant validation, and commit both repositories'
changes before advancing. Never weaken quality thresholds to obtain a pass.
Existing environmental or measurement limitations must remain explicit.

Workers use persistent Pi sessions with `openai-codex/gpt-6.1-sol` and
`--thinking high`. Scratchpad is `/home/laufan/Projects/scratchpad`.

## Steps and acceptance criteria

1. **Explicit enforcement workflow** — a combined command produces fresh evidence
   before applying policy; report-only `verify`/`check` semantics are explicit.
   Tests exercise passing and failing command/report outcomes.
2. **Native documentation/safety accuracy** — item-aware documentation counts,
   hidden/empty docs, methods/fields/variants, proper Safety sections and actual
   rationale comments; unsupported/generated scope remains explicit.
3. **Curated guide/lint profiles** — versioned, opt-in library/application/Google
   mappings with tool scope, enablement and limitations; effective lint selection
   is recorded and tested, without enabling blanket restriction lints.
4. **Supported API policy rules** — precise, scoped native documentation and
   selected API/import obligations with policy/SARIF agreement and negative cases.
5. **Semantic public API integration** — reachable rustdoc/compiler API evidence
   joined to documentation/traits/dependency provenance, explicit toolchain,
   Cargo feature/target scope, and abstention for unsupported input.
6. **Human design review** — versioned, source-linked review records for judgments
   automation cannot establish; stale/missing required decisions block without
   claiming a compiler proof. Documentation and pilots close the campaign.

## Progress

### Step 1 — explicit enforcement workflow

Implemented `enforce`: fresh practices plus all default measurements, then partial,
test, practice and blocking-reliability gates and configured rules. The explicit
`--practices-only` mode never bypasses configured rule/evidence requirements.
Report-only `verify` and opt-in `check` behavior is documented in help and README.

The lens worker added real isolated Cargo integration tests and improved lexical
helper API contracts from measured documentation findings; see
[worker evidence](style-step-1-lens.md). Coordinator extended its initially narrow
practice-only validation to full execution and Clippy failures. This found and
fixed a genuine integration error: `measure all` excludes practices. `enforce`
now explicitly executes both producers, and a regression test verifies it.
The original HTML report's baseline command was corrected for the same fact.

Validation: six enforcement integration tests pass; the workspace suite passes
(with existing ignored tool/environment fixtures unchanged), formatting, bundled
helper parity and workspace all-target Clippy pass. An initial concurrent workspace
run correctly rejected changing inputs in two testing-policy tests; stable-input
rerun passed all three. A real full fixture publishes all evidence and practices;
its strict gate correctly fails only partial Git/cohesion evidence, not missing
practices. No thresholds or production exclusions were relaxed.

Scratchpad worker evidence: `../scratchpad/docs/rqlens-style-step-1.md`. Its
configured host practices ran (18 passed, 9 skipped, one unavailable MSRV metadata
probe due to uncached non-host dependencies). Six focused application tests pass.
Four substantive Windows FFI rationales reduced native undocumented-unsafe
observations 4 → 1; the residual four-line-comment false positive becomes a step-2
regression requirement. No Windows execution claim is made.

The consumer also reported opaque freshness errors. In response, snapshot
rejection now names changed fingerprint components with before/after values;
the existing mutation test verifies the source-digest diagnostic. A coordinator
rerun using the final stable binary and the consumer's empty-output configuration
successfully published practices and policy, exiting 1 for incomplete/missing
required evidence rather than aborting publication. Concurrent binary/helper
mutation remains a reason to freeze the tested tool; no fail-closed checks were
removed. The consumer gate is intentionally not advertised as green.

**Step 1 completed**; the step commit includes both worker reports and the
original review. Scratchpad receives a separate documentation/safety commit.

### Step 2 — native documentation and safety accuracy

Implemented documentation model v2: literal/nonempty/hidden documentation,
public members and exported macros, proper Markdown Safety sections, real comment
association, hidden file ancestry, and explicit generated/unsupported uncertainty.
Nullable totals remain distinct from observed counts and semantic reachability.
See [native contract](native-documentation.md) and
[self-pilot evidence](style-step-2-lens.md).

Coordinator probes caught long-fence spoofing, uncertainty leaking into unrelated
metrics, and missing exported macro obligations. Review also separated the new
documentation denominator from the legacy structural-risk/clone input, preventing
an unversioned calibration change. Missing v2 helper counters now abstain.
The self-pilot improved observed helper documentation (10/6 → 10/10 and 14/8 →
14/14), reduced duplicated report uncertainty, and refactored new parsing hotspots.

Scratchpad's unchanged four-line Windows rationale is accepted. Its independent
probe then exposed valid documented unsafe expressions nested in call arguments.
That defect was fixed in the containing-expression association, retaining all
negative assertions. The unchanged probe passes; fresh consumer safety findings
fall from two allocator false positives to zero (987 → 985 total reliability
records). Its Linux watcher documentation improves from 10/0 to 10/10 observed
items, with two watcher tests, a new doctest and six application tests passing.
Consumer evidence: `../scratchpad/docs/rqlens-style-step-2.md`.

Final lens validation: **215 tests passed**, nine pre-existing environment tests
ignored; all-target Clippy, formatting and bundle parity pass. Packaging/rustdoc
checks passed before the final comment-association correction; packaging contents
were unchanged. Two frozen-tool consumer runs confirm the correction. Neither
project claims complete generated API coverage, Windows runtime validation, or a
full strict-gate pass. Existing source/hotspot ceilings remain failing and unchanged.

**Step 2 completed** with separate commits in both repositories.
