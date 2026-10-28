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

### Step 3 — curated versioned lint profiles

Added opt-in `application-v1`, `library-v1`, and `google-v1` profiles and
`rqlens lint-profiles` inspection from one embedded registry. Exact guide IDs/URLs,
lint defaults, role exceptions, backend versions/availability, command scope,
configuration fingerprints and authored overrides accompany the extra executed
Clippy check. Baseline commands are unchanged; unavailable tools/lints never pass.
See [profile contract](lint-profiles.md) and [self-pilot](style-step-3-lens.md).

Five independent coordinator contracts cover actual gating, library/application
scope, explicit exceptions, invalid selection and Cargo-home freshness. They
prompted inclusion of global Cargo configuration in freshness; final review also
separated tested stable releases from nightly prereleases while accepting build
metadata. All mapped official guide fragments resolve in the reviewed snapshots.
New parsing/test hotspots were refactored without removing assertions.

The self-pilot added a meaningful result-use contract to `stable_hash` and the
actual Errors contract to `read_paths_file`: selected library diagnostics fall
**19 → 17**, not a green profile. Scratchpad's independent **16-case consumer
probe passes**; two result-use contracts in process metrics reduce Google-profile
findings **25 → 23**. Two focused unit tests, two doctests, baseline Clippy and
formatting pass there. Remaining findings, native uncertainty and self ceilings
are retained; no budgets or exclusions were relaxed.

Final coordinator validation: **232 workspace tests pass**, with nine existing
ignored environment tests; all-target Clippy, formatting, bundle parity and
package file-list checks pass. The final prerelease-metadata regression is
additional to the workers' captured stable-tool pilots. Consumer report:
`../scratchpad/docs/rqlens-style-step-3.md`.

**Step 3 completed** with separate commits in both repositories.

### Step 4 — supported API policy rules

Registered five scoped stable rules: authored production documentation, public
Debug, two selected must-use obligations and Clippy wildcard imports. Shared
JSON/policy/SARIF projection preserves explicit units: native documentation counts
violating **files**, while compiled rules count exact projected diagnostics.
Disabled, stale, unsupported or failed compilation never establishes a clean
negative; positive lower bounds remain visible. See [API contracts](api-policy.md)
and [self-pilot evidence](style-step-4-lens.md).

Independent tests exposed and fixed two false cleans: partial manifest fallback
misclassified a custom Cargo root, and a hidden/test mount concealed the same
file's production mount. Uncertain ownership now abstains, including descendants.
Native rules require trustworthy target attribution; typed capability, scope,
count/projection and backend checks reject malformed or unsupported evidence.
A harmless duplicate source-root entry was removed; effective inventory and all
budgets/exclusions remain unchanged.

The self-pilot added useful `Debug` to public `ScopeRecord`, with a compiler-bound
regression: Debug diagnostics **5 → 4**, total library-profile diagnostics
**17 → 16**. Remaining failures and native uncertainty are retained. Scratchpad's
separately built candidate and final frozen tool both pass its **25-case**
consumer probe. Substantive crate/module/reexport docs improve `src/lib.rs` from
zero to **3/3 documented items plus crate docs**; its root gate remains incomplete.
Two focused tests, two doctests, strict rustdoc and formatting pass there.
Consumer report: `../scratchpad/docs/rqlens-style-step-4.md`.

Final lens validation: **253 workspace tests pass**, with nine existing ignored
fixtures; all-target Clippy, rustdoc, formatting, bundle parity and package listing
pass. All six independent coordinator API contracts pass unchanged after fixes.
Source/hotspot ceilings still fail and were not weakened. This is scoped
maintenance evidence, not style-guide certification or Windows runtime proof.

**Step 4 completed** with separate commits in both repositories.

### Step 5 — optional semantic API enrichment

Added explicit `rustdoc-json-v1` enrichment for rustdoc 1.95.0/JSON57: compiled
public/nonhidden exports, expanded docs, reexports, attached trait observations,
source spans and exact same-invocation Cargo dependency bindings. Native counts
and Step 4 rule units are unchanged; legacy signature listings stay separate.
Private capture directories prevent stale output reuse. Disabled/unsupported
inventories are not zero; unresolved joins remain explicit. Shared fingerprint v6
also captures standard Cargo profile/build/target and rustdoc/bootstrap inputs.
See [semantic API contract](semantic-api.md) and [self-pilot](style-step-5-lens.md).

Experiments explicitly inherited bootstrap on the installed compiler; production
never enables it. Scope is selected `cfg(doc)` libraries, not all runtime/platform
configurations or a trait solver. Consumer feedback improved host-filtered Cargo
metadata, external-reexport provenance and retained raw compiler evidence.
Independent actual-compiler contracts cover expansion/reexports/trait identity,
failed-capture non-reuse and rejection of a previously clean result after changing
Cargo debug assertions.

The coordinator found an additional omission: a dependency exposed only through
a public trait implementation was absent from the dependency list despite an
exact captured origin. R2 includes labeled attached implementation headers,
bounds and member signatures without collecting doc links/private bodies. A fifth
independent CLI regression and a worker regression protect that correction.

The original same-tool Lens pilot improved useful `HalsteadMetrics` type/field
docs: **43 → 53 documented nodes**, with 53 nodes unchanged. A separate final R2
capture confirms 53 documented nodes and six dependency origins (four exact Cargo,
two sysroot). Scratchpad's original same-tool pilot improves `ProcessSnapshot`
docs **120 → 129**, with 1,813 nodes unchanged; two unit tests, three doctests and
strict rustdoc pass. Its unchanged **13-case** real compiler/CLI probe passes both
original and R2 builds; final R2 root production succeeds but strict check remains
partial. Snapshots and original before/after evidence are not relabeled as R2.
Consumer report: `../scratchpad/docs/rqlens-style-step-5.md`.

Final R2 validation: **270 workspace tests pass**, nine existing ignored; Clippy,
rustdoc, formatting and bundle parity pass. All five independent coordinator
contracts pass. Existing source/hotspot ceilings remain failing and unchanged;
compiler observations are not whole-project acceptance or human approval.

**Step 5 completed** with commits in both repositories, including the R2 correction
and consumer integration after the initial core commit.

### Step 6 — source-linked human design review

Added a versioned, guide-linked seven-topic rubric, explicit source-bound JSON
records and read-only schema/rubric/fingerprint/prepare/inspect commands. Required
IDs and applicability live in configuration, not deletable manifest records.
`rust.design.required-review` uses the existing rule/findings/SARIF pipeline and
counts **unmet required obligations**, not files or inferred design defects.
Malformed/unsupported evidence abstains. Source file sets/content, requirements,
rubric and manifest metadata are bound separately; fingerprint v7 avoids manifest
self-reference. Checks and SARIF reevaluate current expiry live, never reuse old
accepted totals. Bounded regular-file reads reject FIFO and unsupported scopes.
See [record contract](design-review.md) and [self-pilot](style-step-6-lens.md).

Machine admission means only a current, sufficiently shaped **declared** human
record. It does not authenticate identity or establish design quality, usefulness,
applicability or soundness. All actual campaign records remain **AI/pending-human**;
accepted/not-applicable examples are synthetic fixtures only. Main's independent
real-CLI tests cover pending/AI decisions, deleted records, source additions,
JSON/SARIF agreement and actual wall-clock expiry with unchanged source/manifest.

The Lens pilot keeps **7 required / 0 qualified human / 7 pending** obligations.
It clarified the public hash function's UTF-8, FNV/result-format and security
limits with a known-vector doctest; behavior and observed 10/10 documentation
presence are unchanged. Source changes correctly made a draft stale; refreshing
its binding did not approve it. Tracked `reviews/style-step-6.*` retain those
explicit questions and the original source scope/budgets.

Scratchpad's unchanged **35-case** probe passes both separate candidate and final
snapshots. It added three real pending requirements (newtype, documentation and
Windows unsafe necessity) without relaxing any prior gate. Four path-key API
contracts now explain canonicalization fallback, lossy collisions, case handling
and nonpersistent identity; three focused tests pass. Same-candidate native
observations improve **0 → 4 documented items out of 23 observed**, still partial.
Two drafts become stale after editing, then return to pending after rebinding—not
accepted. Final JSON/SARIF agree on **3 required / 0 qualified human / 3 pending**;
checks remain red. Consumer report: `../scratchpad/docs/rqlens-style-step-6.md`.

Final validation: **286 workspace tests pass**, nine existing ignored; all-target
Clippy, rustdoc, formatting, bundle parity and package listing pass. Main's three
independent contracts pass against the final source. The consumer retained its
initial harness failure and corrected its expectation of SARIF's stale-artifact
refusal; no freshness guard was weakened. Existing source/hotspot ceilings remain
failing, as do genuine required human obligations.

**Step 6 completed** with separate commits in both repositories.

## Campaign completion

All six implementation recommendations are delivered and committed with paired
self/consumer evidence. The original HTML review remains a historical baseline,
not a current capability table. Completion means implementation and validation,
**not whole-guide compliance, passing every repository gate, Windows runtime
verification or completed human reviews**. Human decisions remain outstanding;
compiler/syntax observations and judgments must remain distinct.

### Subsequent interactive Lens review — 2026-10-28

The campaign results above describe the original delivery snapshot. A subsequent
interactive human review selected and implemented distinct Halstead metric
newtypes (unchanged numeric JSON/formulas), documented the ownership and
process-control choices, and accepted the bounded hash documentation contract.
Operator/custom-macro design was judged not applicable to the selected scopes.
The refreshed `reviews/style-step-6.json` records four accepted, two
not-applicable and one changes-requested decisions. The agreed balance-risk
signal remains unimplemented and therefore unmet. No thresholds or obligations
were removed. See [review follow-up](design-review.md#interactive-review-follow-up-2026-10-28)
for identity, source-binding and validity limits. Scratchpad's review records
were not changed by this follow-up.

The subsequent [balance-risk signal](balance-risk.md) implements the requested
manual-site/baseline and potential-path analysis as an opt-in advisory producer.
The six-site Lens pilot retains unknown coverage at opaque visitor boundaries;
zero reported potential locations is not a balance proof. The historical human
request remains unaccepted pending follow-up review of the delivered analyzer.
