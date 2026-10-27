# Step 3 — curated opt-in lint profiles

Implemented against lens `50de84d` / consumer `4335c17`; no commits made by this
worker. Step 3 only: no new stable native API policy rules, semantic API joining,
or human-design approval system were implemented.

## Interface and authoritative registry

Configuration is **`verification.lint_profile`**, with these versioned IDs:

| ID | Additional command scope | Intent |
| --- | --- | --- |
| `application-v1` | Configured Cargo targets/features | Small application hygiene and unsafe-comment subset, without library-only Debug/must-use obligations |
| `library-v1` | Cargo `--lib`, preserving configured workspace/features/packages | Selected exported-library Debug, must-use, error-documentation and new/Default obligations |
| `google-v1` | Configured Cargo targets/features | Finite Google-guide-aligned recommendations, not whole-guide certification |

The **single authoritative registry** is `contracts/lint-profiles.json`, embedded
and validated by `src/lint_profiles.rs`. Inspection requires no project/tool run:

```sh
rqlens lint-profiles
rqlens lint-profiles library-v1
rqlens config-schema
```

The configuration schema obtains its enum from that registry. Unknown profile
IDs are configuration failures, not ignored defaults. Registry/profile versions
and the embedded registry digest are recorded. Profiles reference individual lint
entries; each entry contains the backend, tested default level, requested level,
exact guide identifier/URL, tool URL, applicability and limitations. No blanket
`pedantic`, `restriction`, `nursery` or other lint group is enabled.

Reviewed primary guide sections and confirmed the selected lint names/defaults
using the installed **rustc 1.95.0 / Clippy 0.1.95**. The registry maps public Debug
to API **C-DEBUG**, selected Errors documentation to **C-FAILURE**, new/Default to
**C-COMMON-TRAITS** and Google's expected API sets, and selected result-use checks
to Google's exact `must_use-on-functions` section. Application `dbg_macro`/`todo`
hygiene is explicitly attributed to Clippy, not invented as an official/Google
rule. Google unsafe/import mappings are partial and name their real guide
sections. Google enum/prelude/C++ import exceptions are documented;
`enum_glob_use` is intentionally not selected. No rustfmt/Google design
conformance claim is made. See the registry and coordinator's
[profile documentation](lint-profiles.md), rather than maintaining a second
normative lint table here.

## Actual execution, availability and evidence

With no setting, **baseline commands are unchanged**, including the original
`cargo clippy ... -- -D warnings`; a real fixture asserts that exact command.
Selection adds a separate **executed** `rust.official.clippy-profile` practice
check. It never adds a passing record merely for selecting/inspecting a profile.
The selected command retains `-D warnings`, explicitly adds individual `-W` lint
requests, and denies unknown and renamed/removed lints.

The separate check is intentional: library obligations receive `--lib`, while
baseline Clippy still checks its configured binaries/tests/examples. An
application-only package with no library target fails the library check rather
than claiming an empty successful library assessment. Effective scope records
all-target/workspace/feature/exclude choices and distinguishes ignored configured
options (`all_features` supersedes feature/default-feature options; exclusions
are not applied without workspace selection).

Before executing selected lints, inspect the active project's:

- `clippy-driver -W help` inventory/default levels;
- `cargo clippy --version`, `clippy-driver --version`, and `rustc --version --verbose`.

Incomplete/unavailable inventory, absent selected lint names, unknown versions or
inconsistent Cargo-Clippy/driver versions produce **unavailable** selected checks,
not passes. Version/inventory probes are bounded to at most 15 seconds each.
Other releases with the selected names can execute, but are not certified to have
the tested diagnostic semantics. The tested-release comparison normalizes release
numbers rather than treating build hashes as untested releases, and compares both
rustc and Clippy. Full observed version output remains available.

Evidence locations in `rust_practices.json`:

- `data.profile` retains its existing baseline practice meaning;
- `data.lint_profile` is selected registry/profile identity, or `null`;
- `data.checks[rule_id = rust.official.clippy-profile].evidence` is the actual
  command outcome and normal structured compiler diagnostics;
- that check's `.lint_profile` records identity, registry semantics, selected lint
  entries, tested/observed default levels, requested levels and warning denial,
  actual execution-attempt flag, planned command, scope, backend inventory/version
  outcomes, execution context and local override observations.

Local `allow`/`expect` remains a deliberate supported choice: no `forbid` or
`force-warn` secretly overrides source decisions. Authored allow/expect/warn/deny/
forbid attributes, reasons, source coordinates and conditional `cfg_attr` context
are machine-readable. The inventory explicitly does **not** evaluate cfg, macro
expansion, lint-group membership or final per-item effective levels, and retains
read/parse input errors. Sources are limited to configured source roots; generated
code/dependencies/other Cargo-selected sources are not a complete suppression
audit. Successful Clippy execution is therefore not unsuppressed guide compliance.

Selected-profile fingerprints additionally retain registry identity, relevant
inherited tool/flag/target environment, ancestor Cargo/Clippy configuration, external
`CLIPPY_CONF_DIR` configuration, and Cargo-home configuration. Actual command
scope and environment/configuration observations are not a cryptographic tool
attestation or semantic expansion proof. Cargo dependency lint caps still apply.

Updated the practice artifact schema and validation for the additive identity and
execution evidence. Existing compiler diagnostic projection is reused; this is
not step 4's stable per-API rule registry.

## Tests and independent findings

Added **nine** bounded real-Cargo tests in `tests/lint_profiles.rs`, with fresh
unique temporary projects, private Cargo target directories and offline Cargo.
They exercise:

1. unselected compatibility and exact baseline command preservation;
2. actual library Debug/must-use/Errors failures and library-only target scope;
3. repaired library success and application-role alternatives;
4. actual `dbg!` failure, then successful reasoned allow/expect with visible
   observations, including an inactive conditional observation;
5. Google wildcard-import failure/repair and the supported inline-test super glob;
6. effective versus ignored feature/default-feature/workspace-exclude options;
7. nonempty library target applicability (application-only package fails);
8. registry/schema consistency and unknown-profile rejection;
9. unavailable inventory, unsupported lint inventory and unknown tool-version
   counterfactuals (POSIX shim fixtures, not claims host tools are missing).

Two unit tests validate the finite registry and inventory parsing. The coordinator
added five independent real CLI contracts in `tests/style_profile_contract.rs`.
Independent feedback caught two implementation refinements: normalize the tested
release comparison, and include `$CARGO_HOME/config{,.toml}` in selected-profile
freshness. Before the latter fix, a new independent test genuinely failed inside
the first published self-practices report; that failure was retained, then fixed
and rerun, not suppressed.

Added the worker test file to the measured source inventory, alongside the
coordinator's added test root. **No quality budget/exclusion was weakened.**
Initial measurements exposed oversized test functions (97.50 and 71.18 hotspot
scores); separated fixture/shim construction and failure-versus-repair contracts
without dropping assertions. Final new implementation/test functions have maxima
hotspot **44.80**, cyclomatic **11**, cognitive **6**, below the unchanged ceilings.

## Evidence-driven self-quality improvement

Used a temporary configuration at `target/style-step-3/self.toml`, retaining the
repository's rules, verification options and source inventory, with absolute
project root, isolated output and explicit `library-v1`. Never enabled a profile
by default in the repository configuration.

Two early measurement attempts exited 1 because source/helper fingerprints changed
during execution; no artifacts were published. A stable third attempt published
valid failure evidence: **19** selected-profile diagnostics (13 must-use
candidates, 1 missing Errors section, 5 missing Debug implementations). Its
separate official-tests failure exposed the coordinator's then-new Cargo-home
freshness regression noted above. The raw pre-improvement report is retained at
`target/style-step-3/practices-before.json` (input digest `13b29eea5d739c99`).

Made two narrow, substantive changes in `rust_helpers/src/lib.rs`, synchronizing
`src/bundled_helpers/lib.rs.txt`:

- `stable_hash` now has a meaningful `#[must_use]` message: computing an identity
  without consuming it has no side effect and should not silently do nothing;
- `read_paths_file` now documents its actual Errors contract: unreadable or
  non-UTF-8 input. No fake successful I/O, signature or runtime change was made.

Final self-practices measurement exits **0 for report publication**, but the
selected library check correctly remains **failed with 17 diagnostics**:
**12 must-use candidates + 5 Debug obligations**. Missing Errors diagnostics are
**1 → 0** and the hash annotation removes one must-use candidate. No broad cleanup,
new suppression, altered threshold or pretend green profile was used.

Final `target/style-step-3/practices-final.json` has input digest
`3ac296b48176a2fe`, 29 checks: **17 passed, 1 failed, 11 skipped, 0 unavailable**.
Execution confidence is complete: a known command failure is not missing evidence.
All baseline official checks pass; only the selected profile fails. The explicit
`check --fail-on practice-failure` exits **1**, with `practice-failure` and
`configured-rules` failures (the isolated output lacks other required rule
evidence). This remains enforcement, not a report-only pass.

Separate final focused native self reports share digest `9fa6eadea1b3c996`:

| Evidence | Rows | Confidence |
| --- | ---: | --- |
| hotspots | 1,650 | complete authored syntax |
| reliability | 16, all test-scope advisory panic paths | partial generated/documentation scope |
| API-health | 143 | partial generated/documentation scope |

Practice execution confidence does not clear native generated-scope abstention.
Whole-project before/after score counts are not offered as controlled comparisons:
new measured tests increased scope during this step. The selected library command
and its diagnostic categories remain the meaningful narrow comparison.

## Final commands and statuses

| Command | Actual status/result |
| --- | --- |
| `clippy-driver -W help` | 0; selected lint names/defaults confirmed |
| `cargo clippy -- -W help` | 0; initial independent default inventory inspection |
| `cargo test --workspace --locked` | **0; 231 passed, 0 failed, 9 existing ignored** |
| `cargo clippy --workspace --all-targets --locked -- -D warnings` | **0** |
| `RUSTDOCFLAGS='-D warnings' cargo doc --workspace --no-deps --locked` | 0 (after API/registry/helper edits; final scope-only metadata/test addition did not change public docs) |
| `cargo build --locked --bin rqlens` | 0 |
| `cargo build --locked -p rust-quality-lens-helpers --bins` | 0 |
| `cargo fmt --all -- --check` | 0 |
| `bash scripts/check-bundled-helpers.sh` | 0 |
| `git diff --check` | 0 |
| `cargo package --allow-dirty --locked --list` | 0; includes `contracts/lint-profiles.json` |
| `timeout 240 target/debug/rqlens measure practices --config target/style-step-3/self.toml` | 0 final publication, selected profile failure preserved |
| `target/debug/rqlens check --config target/style-step-3/self.toml --fail-on practice-failure` | **1**, as required |
| `timeout 120 target/debug/rqlens measure hotspots` | 0 |
| `timeout 120 target/debug/rqlens measure reliability` | 0 |
| `timeout 120 target/debug/rqlens measure api-health` | 0 |
| `bash scripts/check-self-metrics.sh` | **1**; unchanged hotspot ceiling 70, existing maximum **95.65** |

The measured source budget is still **35,075** nonblank lines versus **22,500**.
The script stops at its first hotspot failure, so this is not a claim later clone,
locality, escape or leverage checks passed. Nine existing tool/environment tests
remain ignored; none were newly ignored. New tests do not recursively execute full
self `measure all`. No repeated package compilation/smoke was performed: packaging
settings/dependencies are unchanged, the new embedded registry is verified in the
package file list, and the step-2 bundled smoke remains prior evidence.

Transient command logs are `/tmp/rqlens-step3-{profile-tests,focused-tests,focused-final,workspace-final,clippy-final,doc-final,build-final,helper-build-final,package-list,self-before,self-before-retry,self-before-third,self-after,self-final,self-policy,hotspots-final,reliability-final,api-health-final,self-metrics}.log`.
Retained self before/after/final artifacts are under `target/style-step-3/`.
This report records results independently of temporary logs.

## Freeze and handoff

Built both binaries after all core source changes and wrote
`/tmp/rqlens-workers/step3-ready` containing `ready`. Interface details are also in
`/tmp/rqlens-workers/step3-interface`; **copy `contracts/` as well as source/helper
workspace files when freezing a full checkout**. Readiness-build SHA-256:

- `target/debug/rqlens`: `8aa3c43bc03338cbb2f3b9f1b4bfc8a1e92edcb9787bcab702e853c5b4568aa2`
- `target/debug/rust_facts`: `b859ce9e201cb82716918c5511d4804e47cb4bb3dadf2ef951f58f661a703a02`

No further **worker** core source changes after that marker; only final
measurements and this report followed. Subsequent validation changed the shared-target
`target/debug/rust_facts` executable hash to
`c36875b2584c4633de81ff76b51431617c5d495039c7bb5fa67549f7ddfdb38c`;
the frontend hash stayed unchanged. Shared-target build artifacts are therefore
not a reliable immutable helper freeze. RQLens executes a manifest-qualified
helper-cache build; freeze helper sources/manifest and use a private build/cache
as the consumer pilot does. The helper-artifact distinction does not require a core source revision.

After the worker's frozen validation, the coordinator tightened the tested-release
comparison so `1.95.0-nightly` cannot be called the tested stable `1.95.0` release
merely because numeric triples match. Its added stable/build-metadata, nightly and
different-release regression passes in
`/tmp/rqlens-workers/step3-release-regression.log`. This metadata-only follow-up
leaves the captured stable 1.95.0 pilot behavior unchanged; the coordinator records
it in `/tmp/rqlens-workers/step3-revision` and owns the post-consumer final
build/full-suite rerun. The 231-test worker result and artifact digests above
refer to the explicitly captured pre-follow-up snapshot, not an assertion that
later-edited source shares its fingerprint. The coordinator's final stable-source
workspace rerun passed **232 tests** with the same nine existing ignored tests;
all-target Clippy also passed. Package listing contains the embedded registry, and
all selected official/API/Google guide fragments resolve in the reviewed guide
snapshots.

Consumer acceptance/further findings belong to Scratchpad's
independent worker. No whole-project strict gate, guide certification, all-platform
coverage or native Windows execution is claimed. Coordinator owns README,
changelog, campaign ledger and its independent tests. No commits made.
