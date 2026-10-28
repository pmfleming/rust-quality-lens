# Style campaign step 4: stable API policies — Lens pilot

## Implemented scope

This step adds five stable IDs through the existing findings, configured-rule,
JSON and SARIF paths; it does not add a second enforcement engine:

| Rule | Evidence and counting unit |
| --- | --- |
| `rust.api.public-docs` | One finding per violating **source file**, with missing authored item/member and crate-documentation counts as details. No fabricated item line. |
| `rust.api.public-debug` | Executed library-profile `missing_debug_implementations` diagnostics. |
| `rust.api.must-use-self` | Executed `clippy::return_self_not_must_use` diagnostics. |
| `rust.api.must-use-candidate` | Executed heuristic `clippy::must_use_candidate` diagnostics. |
| `rust.imports.wildcard` | Executed `clippy::wildcard_imports` subset, including Clippy's actual exceptions; not universal Google-guide coverage. |

Compiler-backed units are exact projected compiler diagnostics, not inferred
source items. Aliases preserve original IDs, codes, diagnostics, observations,
Cargo package/target information, actual invocation and profile evidence.
`rust.official.clippy-profile` is also registered as an executed practice check.

Native documentation uses separate model-v2 production counters, never the
calibrated structural API denominator. Explicit hidden and syntactically
necessary test ancestry, and Cargo test/bench/example targets, are outside this
production obligation. Actual Cargo crate roots include custom filenames. Full
Cargo metadata attribution is required; partial manifest fallback cannot prove
root completeness. Cargo root roles are retained, and a library/example shared
root keeps its production obligation. Aliased module/Cargo mounts conservatively
abstain rather than letting one excluded mount hide another production context.

Unknown/nonliteral/generated production scope abstains. This remains authored,
configured-source coverage, not rustdoc/compiler-expanded public-API inventory,
external reachability, trait quality, or all-feature/all-platform certification.
Step 5 semantic inventory and step 6 exception governance are not implemented.

## Capability and reporting contract

`api_health.json.api_policy_coverage` records model/contract identity, source
inventory and per-file scope/completeness; native findings live in actual
`records[i].findings[j]` locations. Executed profile checks publish
`api_rule_capabilities`. Missing, incompatible, stale, disabled or unsupported
capabilities cannot establish a clean zero. Arbitrary compiler IDs do not inherit
negative coverage from these finite mappings.

A compiler negative additionally requires supported version/inventory evidence,
exact selected command/scope, actual execution, and successful nontruncated
completion on the registry-tested stable backend. Other versions may execute a
profile and retain recognized positives without certifying these negatives.
Failed compilation retains positives, but evaluations remain `incomplete`, with
`observed: null` and a separate `observed_findings` count. Waivers/exclusions do
not repair missing execution evidence. Policy `api_findings` and SARIF use the
same selected findings and counting units; both expose rule coverage. Generic
partial/practice gates remain independent and unchanged.

Local `allow`/`expect` observations and reasons remain visible. Effective per-item
levels and the approval/quality of those exceptions are not claimed known.

## Real CLI and regression validation

The final stable run passed **253 tests, 0 failed, 9 existing ignored**:

```sh
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
RUSTDOCFLAGS='-D warnings' cargo doc --workspace --no-deps --locked
cargo fmt --all -- --check
bash scripts/check-bundled-helpers.sh
git diff --check
cargo build --locked --bin rqlens
```

All commands above exited 0. Logs are `/tmp/rqlens-step4-workspace-final.log`,
`/tmp/rqlens-step4-clippy-final.log`, `/tmp/rqlens-step4-doc-final.log` and
`/tmp/rqlens-step4-build.log`. Twelve worker CLI tests, six independent coordinator
CLI tests and three helper tests are included. Configured source/test inventory
includes the new test files; no ignored test, budget relaxation or suppression was
added. Package file listing succeeded; package compilation smoke was not repeated
because packaging did not change.

Cases include native file-count positives and repaired negatives, members,
hidden/test ancestry, custom/shared Cargo roots, unavailable metadata, aliased
mounts, unknown ancestry after excluding a parent, stale/missing capabilities,
manual Debug, selected must-use rules, actual Clippy super/test/enum/prelude/public
reexport exceptions, unsupported profiles/backends/versions, failed compilation,
package exclusions, waivers and JSON/SARIF identity/count agreement.

Independent tests exposed two real false cleans: partial manifest discovery
misclassified a custom library root, and one hidden/test mount concealed a shared
production file. Both now abstain; the independent tests pass unchanged. A
needless-borrow Clippy failure was fixed. Self-piloting also identified the builtin
`recursion_limit` attribute incorrectly poisoning descendant documentation scope;
its precise inert classification now has positive and repaired-negative coverage.

## Actual self-pilot

The root configuration and its budgets remain unchanged. Temporary configurations
under `target/style-step-4/` retain its scope/budgets and add an error-level,
zero-limit Debug rule with `library-v1`, or a separate zero-limit native docs rule.
Commands actually executed:

```sh
target/debug/rqlens measure practices --config target/style-step-4/self.toml
target/debug/rqlens measure api-health --config target/style-step-4/self.toml
target/debug/rqlens check --fail-on practice-failure --config target/style-step-4/self.toml
target/debug/rqlens sarif --config target/style-step-4/self.toml
target/debug/rqlens measure api-health --config target/style-step-4/self-native.toml
target/debug/rqlens check --config target/style-step-4/self-native.toml
target/debug/rqlens sarif --config target/style-step-4/self-native.toml
```

Measurement and final SARIF publication exited 0; both checks exited 1. The
profile check failed `configured-rules` and `practice-failure`. An intermediate
SARIF publication correctly refused stale API evidence after a helper revision;
refreshing that artifact restored publication. Final archived reports, not that
stale attempt, are under `target/style-step-4/{before,after,native}-*`.

Backend: `rustc 1.95.0 (59807616e 2026-04-14) (built from a source tarball)` and
`clippy 0.1.95`. Actual curated invocation:

```text
cargo clippy --workspace --locked --lib --message-format=json -- -D warnings -D unknown_lints -D renamed_and_removed_lints -W missing_debug_implementations -W clippy::must_use_candidate -W clippy::return_self_not_must_use -W clippy::missing_errors_doc -W clippy::new_without_default -W clippy::undocumented_unsafe_blocks
```

Scope is selected workspace libraries, not binaries/tests or unbuilt feature and
platform combinations. All six selections request `warn`, with warning denial;
observed defaults were `allow` except `new_without_default` (`warn`). Existing
baseline Clippy invocation and absent-profile behavior are preserved.

A bounded improvement adds useful `Debug` support to public `ScopeRecord`, with a
compiler-checked trait-bound regression and synchronized embedded helper source.
Actual profile diagnostics fell **17 → 16**: public-Debug positives **5 → 4**,
must-use candidates **12 → 12**. No suppression was used. Final JSON and SARIF
agree on four Debug and twelve candidate aliases. Debug policy still abstains
with four observed positives because compilation failed; this is not a negative
certificate. Before/after practice digests are `a2c32de9507a58a8` and
`2d9a01f328f6f929`, each valid for its captured source snapshot.

Native docs inventory is complete for **155 configured files**: 5 complete,
114 incomplete and 36 explicitly out of production scope. Whole native rule
coverage remains incomplete, with `observed: null`, zero definitive file findings,
and global partial confidence—not a clean zero. Its digest is `4d13f038ee087bd3`.

## Honest remaining ceilings and freeze

Final hotspots measurement succeeded. Existing maximum hotspot remains
**95.65 > 70**; measured nonblank source is **36,879 > 22,500**. New implementation
hotspots and oversized tests were decomposed rather than excluded; no new
above-ceiling function remains. Neither whole-project self acceptance nor guide
compliance is claimed.

The frontend and helper sources/manifests are frozen under
`/tmp/rqlens-workers/step4-frozen`; readiness and consumer interface are published
separately. No commit was made. Any subsequent source revision requires an
explicit revision marker and fresh validation; these captures must not be
presented as validation of a later source snapshot.
