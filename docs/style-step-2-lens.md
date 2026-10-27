# Step 2 — native documentation/safety self-pilot

Implemented against step-1 commit `16a4146`; no commits made by this worker.
Read the campaign contract, original HTML findings, README and repository rules.
Coordinator-owned README/changelog/ledger/config edits were not changed here.

## Implementation

- Added `rust_helpers/src/documentation.rs`. Documentation now comes from parsed
  attributes, including `//!`, `/*! ... */` and `#![doc = "..."]`, not a textual
  `//!` search. Whitespace-only/empty docs, doc metadata and HTML-comment-only
  text do not count as prose. `doc(hidden)` is an exclusion, not documentation.
- The authored denominator now includes public inherent methods/associated items,
  public struct/union fields, enum variants and their fields, public trait
  members, and exported macro definitions. Trait implementation methods do not
  create an independent public documentation obligation.
- Explicit hidden ancestry suppresses nested items/members and locally resolved
  hidden impl owners. Hidden ancestry is joined through out-of-line module files,
  including files nested below inline modules. Fixing this join also corrected
  the extractor's inline-module file path/key construction.
- Nonliteral docs (`include_str!`, `concat!`, etc.), conditional documentation,
  unknown attributes/derives, unexpanded macros (including expression macros that
  could generate impls), and unresolved/ambiguous/nonlocal impl ownership retain
  explicit limitations. API totals and percentages become `null`, with separate
  observed literal counts; they are not fabricated clean zeroes.
- Unsafe functions, public inherent methods, unsafe trait declarations and unsafe
  public-trait methods require a Markdown Safety heading **and nonempty section
  content**. A mention of “safety”, an empty heading, or a heading inside example
  code is insufficient. Supported heading forms are ATX and setext; fenced code
  tracks delimiter kind/length. Conventional block-doc decoration is supported.
- Added `rust_helpers/src/safety_comments.rs`. Tree-sitter comment tokens exclude
  ordinary/raw string contents from rationale evidence. Adjacent line/block
  comment groups have no three-line limit. Same-line `let result = unsafe ...`
  declarations are supported, including Scratchpad's unchanged four-line
  `WaitForMultipleObjects` rationale. Empty markers, intervening code, detached
  groups and trailing comments on earlier statements are not accepted.
- Failed/unsupported comment parsing becomes explicit safety uncertainty; it does
  not produce a verified clean safety result. Unknown unsafe contract docs likewise
  retain partial evidence instead of being reported as a proven missing section.
- Documentation/safety confidence is scoped to its consumers. Unknown docs do not
  make known hotspot syntax metrics unknown. API/reliability envelopes preserve
  aggregate limitations; rows carry per-file confidence rather than repeating
  every project limitation in every row.

Updated `src/facts.rs`, API/reliability producers and artifact confidence selection
accordingly. API schema now permits nullable totals and describes observed counts,
limitations, `visibility_scope = syntactic_pub_excluding_doc_hidden`, and
`documentation_model_version = 2`; the standard envelope remains version 3.
Regenerate old API evidence rather than interpreting the previous denominator as
this model. Updated the two existing `ModuleFileFact` test constructors and the
malformed-file assertion: without a parsed AST, crate docs are unknown, not a
textually established `true`.

All helper changes are mirrored in `src/bundled_helpers/`; new modules are included
in `src/util.rs`'s install/cache identity and the bundled-parity script. Package
smoke testing compiled an unpacked package and analyzed an external fixture,
exercising the bundled helper rather than relying only on workspace sources.

## Regression tests and independent feedback

Added seven helper integration tests in `rust_helpers/tests/documentation.rs` and
five real CLI tests in `tests/native_documentation.rs`. The latter use fresh
unique temporary Cargo fixtures with private target directories and offline Cargo
metadata; they do not execute a full self measurement.

Coverage includes positive/negative crate doc syntax, empty/hidden docs, hidden
ancestors, field/variant/member denominators, trait-impl exclusion, hidden owner
name collisions, unknown/generated scope, Safety keyword/empty-heading/code-fence
negatives, real Safety sections, public unsafe methods/traits, four-line and
40-line rationale groups, multiline block comments, Unicode source coordinates,
raw-string spoofing, empty markers, intervening statements and unavailable comment
parsing. End-to-end unknown evidence is partial with null totals, not zero.

Coordinator-owned `tests/style_doc_contract.rs` independently checks the published
contracts (nine tests in the final workspace run). Its adversarial cases prompted
three useful corrections before freeze: fence lengths must match Markdown rules;
unknown docs must not contaminate known hotspot metrics; and exported macro
*definitions* themselves belong in authored API counts. The worker's own first
hidden-module test caught the inline-to-out-of-line hidden propagation bug.

## Evidence-driven self-quality improvements

Focused measurements with the new extractor initially showed:

- `rust_helpers/src/lib.rs`: 10 observed public items, 6 documented;
- `rust_helpers/src/documentation.rs`: 14 observed items/members, 8 documented;
- 16 reliability findings, all test-scope advisory explicit panic paths; no
  observed native production safety defect warranted an unsafe-code edit.

Added four substantive module contracts in the helper library (including its
pre-existing undocumented module declarations) and documented the six inventory
fields' observation/uncertainty semantics. Final observed documentation counts
are **10/10** and **14/14**, respectively. These remain *observed* improvements:
macros/derives leave both complete API totals and percentages `null`.

The first self API report was about 56 MiB (`du -h`) because each row repeated
global uncertainty. Per-file row confidence reduced the final report to **1,329,877
bytes**, without dropping aggregate envelope reasons or claiming completeness.

The first self-metric check also exposed unacceptable **new** parsing hotspots.
Readiness was revoked via `/tmp/rqlens-workers/step2-revision` before changing core
code. Refactored cohesive responsibilities: attribute/value parsing, Markdown
section/fence state, comment adjacency versus marker content, and hidden-file
closure. Regression tests preserve their intended behavior.

| Function | First score | Final score |
| --- | ---: | ---: |
| `Docs::safety_section` | 207.48 | 0.00 (delegates to the section-state parser) |
| `Docs::from_attrs` | 99.29 | 27.44 |
| `Rationales::group_before` | 84.39 | 27.44 |
| API `hidden_files` | 74.03 | 24.42 |

The new `SafetySection::observe` scores 38.30. Across the two new production helper
modules and the revised API producer, maxima are hotspot **52.53**, cyclomatic
**16**, cognitive **7**. This is a responsibility refactor, not an assertion that
moving code establishes correctness or makes the whole repository pass.

Final focused artifacts share input digest `803d2ea94c1e3574`, config digest
`640062f29f779e31`:

| Artifact | Rows | Confidence |
| --- | ---: | --- |
| `hotspots.json` | 1,580 | complete authored syntax |
| `reliability_findings.json` | 16 | partial documentation/generated scope; all observed findings are test advisories |
| `api_health.json` | 138 | partial documentation/generated scope, with explicit null totals |

The coordinator added new test roots during this step. Before/after whole-project
row counts are therefore not presented as comparable quality scores. No source
roots were hidden and no thresholds or waivers were changed by this worker.

## Initial handoff validation (superseded by follow-up below)

All commands ran in `/home/laufan/Projects/rust-quality-lens`.

| Command | Status / result |
| --- | --- |
| `cargo test --workspace --locked` | 0; **212 passed, 0 failed, 9 existing ignored** across all test binaries/doctests |
| `cargo clippy --workspace --all-targets --locked -- -D warnings` | 0 |
| `RUSTDOCFLAGS='-D warnings' cargo doc --workspace --no-deps --locked` | 0 |
| `CARGO_NET_OFFLINE=true bash scripts/check-package.sh` | 0; unpacked package + external bundled-helper smoke pass |
| `cargo build --locked --bin rqlens` | 0 |
| `cargo build --locked -p rust-quality-lens-helpers --bins` | 0 |
| `bash scripts/check-bundled-helpers.sh` | 0 |
| `cargo fmt --all -- --check` | 0 |
| `git diff --check` | 0 |
| `timeout 120 target/debug/rqlens measure hotspots` | 0 |
| `timeout 120 target/debug/rqlens measure reliability` | 0 |
| `timeout 120 target/debug/rqlens measure api-health` | 0 |
| `bash scripts/check-self-metrics.sh` | **1**; first failing ceiling is hotspot 70, final repository maximum **95.65** in an existing compiler-architecture test |

The source budget remains genuine debt: final measured nonblank source **33,788**
versus the unchanged **22,500** ceiling. The script stops at the earlier hotspot
failure; this independent source-budget comparison does not claim later clone,
escape or locality checks passed. No full self `measure all`/strict-enforce run was
performed here. The existing nine ignored tests require rust-analyzer/sysroot or
the pinned compiler adapter; none were newly ignored or counted as passes.

Early validation failures were real and corrected, not suppressed: missing new
fields in two Rust test constructors, the obsolete malformed-file doc assertion,
the hidden-inline-module regression, and the exported macro definition regression.
Final results above are from the post-refactor stable-source rerun.

Transient logs: `/tmp/rqlens-step2-final-{workspace-tests,clippy,doc,package,build,helper-build,hotspots,reliability,api-health,self-metrics}.log`.
Earlier measurement/debug runs use `/tmp/rqlens-step2-before-*`, `after-*`, and
`revision-*`. This document retains outcomes without depending on temporary logs.

## Initial freeze and limitations

After the initial refactor, rebuilt and revalidated both binaries, refreshed the
revision notice, and wrote `/tmp/rqlens-workers/step2-ready` containing `ready`.
The consumer-driven follow-up below supersedes this freeze and its test/binary
statuses. Initial-handoff SHA-256 values:

- `target/debug/rqlens`: `69fb34cdb8d2eef905e10d95d85ac094b23d7b95dc74af9bcbf17483dfdf9d29`
- `target/debug/rust_facts`: `407c8debd25b8ae9b3ebbb7405963d4ef8721d6cde5949b914425c294823c996`

This remains authored-syntax evidence, not externally reachable rustdoc/compiler
API, evaluated feature/cfg scope, expanded proc-macro provenance, or unsafe
soundness. Alias/nonlocal/ambiguous owner cases abstain rather than claiming a
resolved hidden-parent decision. Only measured file links can propagate external
module ancestry. The displayed crate-documentation field retains conventional
`lib`/`main` module-root selection; custom Cargo root reporting is not a semantic
crate-root proof. Markdown handling supports the tested structural forms, not a
full rustdoc rendering/prose-quality validator. Comment association intentionally
requires adjacency (detached groups are findings) and cannot prove a rationale
justifies its operation.

Scratchpad's consumer freeze/run and Windows-target execution results belong to
its separate worker report. These changes fix the unchanged four-line rationale
recognition in native regression tests; this Linux run does not claim Windows
execution. Coordinator-owned acceptance documentation and independent tests remain
separate evidence. No commits made.

## Consumer-driven follow-up — wrapped/tail unsafe expressions

Scratchpad's independent report identified a real missed case: the valid comment
before `std::convert::identity(unsafe { *pointer })` was ignored for a function's
tail expression. The same mistake affected two real wrapped System allocator
calls. Tree-sitter does not provide an `expression_statement` node for that tail
expression, so the earlier anchor whitelist could not reach the call's start.

Reproduced the failure before fixing it (`cargo test --locked -p
rust-quality-lens-helpers --test documentation`, exit **101**). The new negative
cases additionally caught an existing wrong association: an outer `if` header's
comment could leak across its body block into an inner call on the same line.

Updated `Rationales::same_line_anchor` to walk same-line containing expressions as
well as statement anchors, while **stopping at a block boundary**. This recognizes
wrapped and tail call arguments without borrowing an outer branch/body rationale.
Direct unsafe-token comments remain supported. Synced the bundled helper. Added
two helper regression tests (six wrapped-expression positives and seven related
negatives) and extended the real CLI fixture with identity/System allocator calls
and the original tail-expression shape. Original literal, unrelated-statement,
empty-marker and blank-line negatives still pass.

Preserved the coordinator's independent calibration correction: structural
`public_api_count` remains separate from new
`documentation_public_api_count`/`documentation_documented_public_api_count`
facts, including optional/unknown handling in API consumers and schema. Its
helper regression is included in the final workspace run; this follow-up did not
change those counters, schemas or scoring thresholds.

### Final validation after this fix

| Command | Actual result |
| --- | --- |
| Focused helper documentation tests | 0; **9 passed** |
| `cargo test --locked --test native_documentation --test style_doc_contract` | 0; all five worker + nine coordinator CLI tests pass |
| `cargo test --workspace --locked` | **0; 215 passed, 0 failed, 9 existing ignored** |
| `cargo clippy --workspace --all-targets --locked -- -D warnings` | **0** |
| `cargo build --locked --bin rqlens` | 0 |
| `cargo build --locked -p rust-quality-lens-helpers --bins` | 0 |
| `cargo fmt --all -- --check` | 0 |
| `bash scripts/check-bundled-helpers.sh` | 0 |
| `git diff --check` | 0 |
| `timeout 120 target/debug/rqlens measure hotspots` | 0; complete syntax confidence |

The anchor walk scores **46.03**, cyclomatic **6**, cognitive **8**; the public
rationale entrypoint scores **12.77**, cyclomatic **3**, cognitive **1**. No new
complexity ceiling regression was introduced. The post-follow-up hotspot artifact
input digest is `56458589befd194f`. Package compilation was not repeated for this
small helper-only behavior change: packaging structure/dependencies are unchanged,
prior package smoke passed twice, and current bundle parity and compiled-helper
regressions pass.

### Consumer probe and real source rerun

Created a fresh evidence directory, with a copied binary and a separately frozen
helper workspace; no Scratchpad source, report, policy or lockfile was edited:

`/home/laufan/Projects/scratchpad/target/rqlens-style-step-2-followup.uvNL5G`

Reproduction (the probe directory must be new):

```sh
base=/home/laufan/Projects/scratchpad/target/rqlens-style-step-2-followup.uvNL5G
python3 /home/laufan/Projects/scratchpad/scripts/check-rqlens-native.py \
  /home/laufan/Projects/rust-quality-lens/target/debug/rqlens "$base/probe" \
  --helper-manifest "$base/lens-snapshot/rust_helpers/Cargo.toml"
"$base/probe/rqlens" measure reliability --config "$base/root.toml"
```

Both commands exited **0**. The unchanged consumer probe now reports `passed:
true`, no errors, documentation counts **10 / 6 / 4**, undocumented-unsafe lines
**[21, 26, 31]** (only its intended negatives), and missing-Safety-section lines
**[44, 51]**. Both probe artifacts have complete authored-scope confidence. The
previous false-positive line 16 is no longer reported.

`root.toml` copies Scratchpad's original configuration, changing only absolute
project/output paths and the frozen helper manifest. Its fresh root reliability
report contains **985** records versus the consumer's earlier **987**, with **no
native safety findings**: both allocator false positives are gone and the
unchanged four-line Windows rationale remains accepted. Overall root confidence
is still **partial** for generated/unknown scope; this is not a full gate pass or
Windows execution claim. Hashes of all **134** copied helper/source files were
checked unchanged after both runs; retained identities, raw artifacts and summaries
are under that evidence directory.

Transient final logs are `/tmp/rqlens-step2-followup-{before,helper,native,workspace,clippy,build,helper-build,consumer,consumer-root,hotspots}.log`.

The final rebuilt binaries are:

- `target/debug/rqlens`: `00f9db2d1584982020ce84eaabf1d84f9a9e729ecd991c518bc6695224e77ee3`
- `target/debug/rust_facts`: `f43999ca561c87e29aa7116f7406b16d085716da259579c97ecd2a9e2c11fabf`

Final readiness is `/tmp/rqlens-workers/step2-final-ready`. The rationale rule
still deliberately requires same-line containing anchors or immediately adjacent
token comments; it does not infer arbitrary detached/multiline explanation scope
or prove that the rationale is sound. No commits made.

## Coordinator calibration correction

Post-worker review found that the expanded documentation denominator also fed the
existing v4 structural-risk and module-responsibility clone inputs. The coordinator
separated the counters: legacy `public_api_count` keeps its original item-only,
visibility-based meaning (including hidden authored items), while API-health v2
uses new documentation counters. A new helper regression asserts distinct 2-item
structural versus 3-item documentation counts for the same fixture. The 12 helper
binary tests and all 14 CLI documentation tests pass after this correction.
Older helpers lacking v2 counters now explicitly abstain instead of supplying a
fabricated documentation zero. The initial worker freeze SHA/digest values precede
this correction; the consumer-driven follow-up binaries include it. The step
commit, not those transient binaries, is the delivery snapshot.
