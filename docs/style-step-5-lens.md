# Style campaign step 5: optional semantic API enrichment — Lens pilot

**Revision status:** the original sections below record frozen **v1** observations
from commit `4cc52e5`. They are historical, not validation of R2. The separate
[R2 correction and capture](#r2-attached-implementation-dependency-correction)
section records the current bounded correction and new evidence. V1 snapshots
and the 43 → 53 documentation history remain unchanged.

## Delivered boundary

`verification.public_api_backend = "rustdoc-json-v1"` explicitly enables the new
backend. The supported provider is **rustdoc 1.95.0, JSON format 57**, with a
versioned enrichment model (`model_version: 1`). Optional `public_api_target`
selects a target. Without a selector, legacy `public_api = true` still invokes
cargo-public-api and exposes **signatures only**, not invented docs or traits.
Disabled/unavailable inventories have null verified counts, not verified API zero.
Unknown backend selectors fail configuration.

This is a documented rustdoc-visible **public/nonhidden export graph**, not every
reachable language API or a universal privacy theorem. It includes root/module
exports, local named reexports (including definitions in private modules), public
fields, enum variants/fields, trait members and public inherent methods. Counts
are rustdoc definition nodes per library capture, including the root and members;
they are neither native structural API counts nor Step 4 policy units.

Actual expanded rustdoc definition docs and use/reexport docs remain separate.
Rendered/inherited docs are not silently copied. Attached implementation records
retain their compiler identities, generic conditions, ownership observations and
source spans. Standard Debug recognition requires the actual `core::fmt::Debug`
trait path, a unique external core identity, and canonical artifact provenance
under the probed sysroot. A local trait named Debug, or ambiguous external crates
named core, cannot become standard Debug. Absence of a direct implementation
observation is **not** a trait-solver result or Step 4 negative certificate.

External public references, including external-only reexports, retain their path
IDs and provenance. Exact package/version joins use unique canonical rmeta/rlib
path matches against compiler-artifact filenames from the **same Cargo
invocation**, followed by exact package-ID metadata lookup. Missing/ambiguous
bindings remain unknown; crate names and documentation URLs are not identities.
External definition stubs, globs, cycles and unsupported ownership remain partial
rather than silently disappearing. Shared source files in separate Cargo contexts
are not merged. Source attribution preserves actual rustdoc span candidates;
macro invocation spans are not relabeled as authored declarations.

No calibrated native measurement, Step 4 rule meaning/count unit, budget,
exclusion or threshold was changed. Semantic output does not fill native evidence
gaps. No new policy engine or Step 6 human-review functionality was added.

## Capture ownership and compilation context

Each package/library uses a fresh private Cargo target directory. After a failed,
timed-out, truncated or otherwise incomplete invocation, output is **not parsed**.
Successful output must be uniquely owned, have the expected crate name and
attributable root source, and pass format/structural validation. Supported captures
retain actual JSON in `contexts[].capture.raw_document`, original/canonical
output digests, actual commands and private-output provenance. Temporary build
outputs are removed, not reused as a cache.

Cargo metadata is filtered to the same explicitly selected target as rustdoc,
with configured offline/locked/features options. Target resolution is explicit
selector, environment, an unambiguous Cargo configuration, or probed host;
conflicting/structured unsupported choices abstain. Actual Cargo compilation
artifacts supply selected features/profile metadata; metadata resolution is kept
separately. Scope records `cfg(doc)`, target, features, tool versions and standard
compilation environment/configuration. It is not every runtime configuration.
A real probe demonstrated that rustdoc's `cfg(debug_assertions)` must **not** be
inferred from Cargo runtime profile metadata; custom rustdoc `--cfg` is tested
separately, and this limitation is explicit in output.

Compilation freshness now captures standard `CARGO_PROFILE_*`, `CARGO_BUILD_*`,
`CARGO_TARGET_*`, `RUSTC_BOOTSTRAP`, `RUSTDOC`, `RUSTDOCFLAGS` and
`CARGO_ENCODED_RUSTDOCFLAGS`, alongside the existing Rust/compiler settings and
ancestor/Cargo-home configuration files. This shared context participates in
fingerprints even without a lint profile; the fingerprint algorithm is now v6.
Real CLI regressions reject reuse after changing Cargo debug assertions, including
a formerly clean profile whose cfg-gated public type becomes active.

Cargo, build scripts, proc macros and wrappers execute project code: this is a
trust boundary. Private targets rebuild dependencies (potentially expensive for
GUI/workspace consumers). Custom environment, wrapper contents, build-script
inputs and arbitrary external state are not hermetic or cryptographically
attested. The supported graph and required joins can be complete while trait
solving, rendered inheritance and declaration/expansion ownership remain unknown.

## V1 validation and defects corrected

Installed tools were rustc/rustdoc/cargo **1.95.0**; no matching nightly or
cargo-public-api executable was found. Production never sets bootstrap. Fixtures
and the self pilot explicitly inherited `RUSTC_BOOTSTRAP=1` to exercise unstable
JSON. An actual stable invocation without that support is unavailable, with no
reuse of an earlier successful capture.

Final stable validation in the pinned Nix shell:

```sh
nix develop -c bash -c 'cargo test --workspace --locked'
nix develop -c bash -c 'cargo clippy --workspace --all-targets --locked -- -D warnings'
nix develop -c bash -c 'RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked'
nix develop -c bash -c 'cargo fmt --all -- --check'
nix develop -c bash -c 'bash scripts/check-bundled-helpers.sh'
git diff --check
```

All exited 0: **268 passed, 0 failed, 9 existing ignored**. Nine worker real-CLI
cases, four independent coordinator CLI cases and two shape/version unit cases
are included. New test files are registered in `rqlens.toml`. Schemas/config schema
and catalog were updated. No packaging/helper dependency change warranted another
package compilation smoke.

Cases cover generated/include-str docs, private-module reexports, private/hidden
items, fields/variants/trait members/inherent methods, local and external-core
Debug collisions, actual feature/custom-cfg scope, shared-source contexts, exact
external dependency joins, external stubs/globs/cycles, disabled/unsupported
captures, compilation failure/non-reuse and real freshness rejection. Negative
shape tests ensure missing docs fields or malformed children are not zero counts.

Early focused testing exposed the mistaken Cargo-profile/rustdoc-cfg assumption;
the test now exercises actual rustdoc flags and records the distinction. Review
also corrected missing dependency provenance for external-only reexports and
unfiltered metadata that could unnecessarily require non-host dependencies.
Clippy found collapsible control flow and test-module/unwrap issues; these were
fixed without suppression. Newly introduced oversized capture/implementation
functions were decomposed; the new maximum function score is **69.61**.

Logs: `/tmp/rqlens-step5-{focused,workspace-final,clippy-final,doc-final,build-final}.log`.

## V1 Lens self pilot and bounded improvement

Temporary configurations under `target/style-step-5/` preserve the root source
scope and budgets and enable this backend. Both real captures ran:

```sh
nix develop -c bash -c 'RUSTC_BOOTSTRAP=1 target/debug/rqlens measure semantic-api --config target/style-step-5/self.toml'
nix develop -c bash -c 'RUSTC_BOOTSTRAP=1 target/debug/rqlens measure semantic-api --config target/style-step-5/self-after.toml'
```

Both measurement/publication statuses were 0. Selected workspace library:
`rust-quality-lens-helpers@0.1.0`, target `x86_64-unknown-linux-gnu`, actual feature
list `[]`, `cfg(doc)=true`; binaries/tests and other feature/platform combinations
are not claimed. Actual invocations, with only the private directory abbreviated:

```text
cargo metadata --format-version=1 --filter-platform x86_64-unknown-linux-gnu --offline --locked
cargo rustdoc --package path+file:///home/laufan/Projects/rust-quality-lens/rust_helpers#rust-quality-lens-helpers@0.1.0 --lib --target-dir <fresh-private-directory> --locked --target x86_64-unknown-linux-gnu --offline --message-format=json -- -Z unstable-options --output-format json
```

The real export graph identified an undocumented public `HalsteadMetrics` type
and its nine fields. Meaningful type/field docs now explain distinct/total token
identities, vocabulary/length, volume and undefined difficulty/effort. Helper and
embedded sources match; numeric measurement behavior was not changed.

| Captured observation | Before | After |
| --- | ---: | ---: |
| Definition/member nodes | 53 | 53 |
| Export/member edges | 52 | 52 |
| Nodes carrying definition docs | 43 | 53 |
| Exact Cargo public-dependency joins | 3 | 3 |
| Probed-sysroot public-dependency origins | 2 | 2 |

The three exact dependency packages were proc-macro2 1.0.106, syn 2.0.117 and
quote 1.0.45. Supported export/docs/required attachment and dependency joins were
complete in this context. `trait_solver.complete` remains false; inherited docs
are not resolved. Standard Debug was observed on HalsteadMetrics and ScopeRecord;
four other types lack a direct observation, not a proved implementation absence.

Before/after source-specific fingerprints: `729d530def87ce69` and
`76c6f6d92299c441`. Context ID `ecfb1c1b86d0fc26` matches because the selected
compilation scope is the same; raw capture digests distinguish the captures.
Actual rustdoc invocation durations were 6,490 / 7,243 ms; reports were about
2.75 MB including raw compiler evidence. Reports are retained under
`target/style-step-5/{before,after}/semantic_api.json`. Earlier source snapshots
must not be represented as validation of the final revision.

## V1 freeze and honest remaining limits

Core readiness was published **before this longer report**, allowing independent
consumer validation in parallel. Immutable frontend/helper build sources:
`/tmp/rqlens-workers/step5-frozen`; exact interface/readiness:
`/tmp/rqlens-workers/step5-interface` and `step5-ready`.

Frontend SHA-256:
`f0304b03a09fb569dcace1ff2c5560773b0cffa61eab88530988a355491d805e`.
Source-manifest SHA-256:
`e536e9d28662ed4982899f1f8521dce5c0145c8219aa97e7e6a76014428f629f`.
Shared target binaries are not a freeze guarantee. No source edit after readiness
is permitted without an explicit revision marker and fresh validation.

Native hotspots measurement succeeded but existing whole-project ceilings remain
failing: **95.65 > 70** maximum hotspot and **38,685 > 22,500** measured nonblank
source. The semantic result is not whole-project acceptance, API correctness,
public dependency safety, trait quality, guide compliance, or human approval.
No commits were made by the original implementation worker before v1 readiness;
commit `4cc52e5` was subsequently made at the user's request. Final consumer
integration and campaign acceptance belong to the coordinator.

## R2: attached implementation dependency correction

The coordinator's real `step5-trait-dependency` fixture exposed an omission in
v1: exported `Public` implemented external `trait_provider::Operation`, and its
attached `trait_origin` had an exact Cargo artifact binding, but
`public_dependencies` was empty with complete status. V1 dependency projection
walked exported definition signatures and reexport targets only. That was an
incomplete projection, not evidence of an absent dependency.

R2 additionally traverses compiler-observed attached implementation **trait,
for/type, generic bounds and blanket-impl headers**, plus indexed function,
associated-type and associated-const member signatures. Trait members have
inherited trait visibility; inherent members must be public. No documentation,
doc links or arbitrary private bodies are dependency inputs. Every dependency
row retains its exact same-invocation path/package binding and now records
`relationships[]` with definition/implementation/member IDs and header component.
Generic/conditional/blanket attachments remain observations, not trait solving.
Missing or ambiguous identities still abstain. Native measurements, Step 4
policy units, budgets and exclusions are unchanged; no Step 6 code was added.

The fifth independent test passes unchanged. A focused worker fixture also
checks an external impl-only trait, generic bound, method parameter/return and
associated type, while excluding doc-link-only and private-signature types.
Validation commands in `nix develop` all passed:

```sh
cargo test --locked --test semantic_api --test style_semantic_contract
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
RUSTDOCFLAGS='-D warnings' cargo doc --workspace --no-deps --locked
cargo build --locked --bin rqlens
cargo fmt --all -- --check
bash scripts/check-bundled-helpers.sh
git diff --check
```

R2 totals: **270 passed, 0 failed, 9 existing ignored**, including ten worker and
five independent CLI cases. Logs are `/tmp/rqlens-step5-r2-{focused,workspace,
clippy,build,rustdoc}.log`. No packaging/helper dependency change required a
package smoke. The coordinator owns its test and general README/docs/ledger;
those files were not rewritten by this correction worker. No R2 commit or amend
was made.

New real captures, explicitly inheriting experimental bootstrap:

```sh
RUSTC_BOOTSTRAP=1 target/debug/rqlens measure semantic-api --config target/style-step-5/self-r2.toml
RUSTC_BOOTSTRAP=1 target/debug/rqlens measure semantic-api --config /tmp/rqlens-workers/step5-trait-dependency/rqlens-r2.toml
```

Both producer/publication statuses were 0. The coordinator fixture's new
`analysis-r2/semantic_api.json` has fingerprint `3542b69159a06ceb` and binds
trait-provider through `attached-implementation-header`, component `trait`.
Its original `analysis` capture was not overwritten.

The updated Lens result is **only an R2 post-correction capture**, not a recreated
43 → 53 before/after campaign:

- `target/style-step-5/r2/semantic_api.json`, fingerprint `885922a556b42626`.
- 53 definition/member nodes, 53 documented nodes and 52 export/member edges.
- Six dependency origins: **four exact Cargo artifact bindings** and two sysroot
  origins. The newly projected `serde_core 1.0.228` relation appears through four
  impl headers and four impl member signatures; proc-macro2 1.0.106, syn 2.0.117
  and quote 1.0.45 remain present.
- Context `cb9af95230fec9b6`; canonical capture digest `75c3f3967e6737a9`;
  actual rustdoc duration 5,710 ms. Full actual feature/profile/target/environment
  context is retained in that report.
- Supported graph/docs/required joins complete for the captured library scope;
  `trait_solver.complete=false`, rendered/inherited documentation unknown.

R2 native hotspots publication also succeeded. Existing ceilings still fail:
**95.65 > 70** maximum hotspot, **38,831 > 22,500** measured source. New semantic
maximum remains 69.61; no budget or exclusion was changed.

A separate immutable snapshot was published before this R2 report append:
`/tmp/rqlens-workers/step5-frozen-r2`. Frontend SHA-256:
`8893d3bc3bdcdd5f1ea155a1230f1c6f5cf5a493071bd6c788b97f168d32ef74`.
Source-manifest SHA-256:
`6f9480e15431729f12c3c2f9acff0124d177975b72495cc3f3bddb39f65e2ff7`.
Current `step5-ready`/`step5-interface` identify R2. The original
`step5-frozen`, v1 reports, and copied `step5-ready-v1`/`step5-interface-v1` remain
unchanged for historical consumer validation. Final acceptance must rerun R2;
a successful v1 consumer run is not retroactively R2 evidence.
