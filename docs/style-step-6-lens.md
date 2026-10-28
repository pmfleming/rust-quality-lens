# Style campaign step 6: explicit human design review — Lens pilot

## Implemented boundary

This is the final bounded roadmap implementation, **not completed human review**.
No actual project approval was created or attributed to the user. All real pilot
records are explicitly **AI-authored, pending-human drafts**. Human-labelled
accepted/not-applicable records exist only in clearly synthetic test fixtures.

An optional `[design_review]` configuration declares exact requirement IDs,
topics, source scopes, required/optional applicability and finite validity limits.
The separate v1 JSON manifest contains source-linked decisions, reviewer kind and
declared identity, rationale and review/expiry metadata. Deleting a manifest
record cannot delete a configured obligation. The embedded versioned rubric in
`contracts/design-review-topics.json` covers:

- construction/builders: actual C-CTOR and C-BUILDER references;
- newtypes: C-NEWTYPE;
- ownership/borrowing: Google's actual borrow/deep-copy and Rc/Arc sections;
- operator semantics: C-OVERLOAD;
- macro ergonomics: C-EVOCATIVE, C-MACRO-ATTR and C-ANYWHERE;
- unsafe necessity/alternatives: Google's unsafe-code section;
- documentation usefulness: C-CRATE-DOC, C-EXAMPLE and Google's documentation section.

These IDs/links are present in the reviewed guide material. Topic labels are
RQLens rubric labels, not invented official guideline IDs. Applicability is
**declared**, never inferred as universal source compliance.

Syntax facts, compiled API observations and human judgments remain different
kinds of evidence. Declared identity/kind is **not authenticated**: the tool cannot
detect someone lying about being human. An admitted declaration is not a safety,
API correctness, documentation usefulness or guide-compliance proof. No approval
service, account workflow, cryptographic attestation or additional roadmap step
was implemented.

## Read-only preparation and record contract

```text
rqlens design-review schema
rqlens design-review rubric
rqlens design-review fingerprint --config reviews/style-step-6.toml
rqlens design-review prepare --config reviews/style-step-6.toml
rqlens design-review inspect --config reviews/style-step-6.toml
```

These commands print JSON; they do not write manifests or approve anything.
Review inspection uses a configuration-only reader rather than Cargo/build/helper
discovery. Tests run all five actions with an empty PATH and confirm that neither
Cargo.lock nor the manifest was created.

`prepare` emits current source/requirement/rubric bindings and AI/pending-human
records with null review/expiry times. The schema is version 1. Only explicitly
declared human accepted/not-applicable records can qualify, with:

- exact current requirement ID/topic/digest and rubric digest;
- exact supported source binding, including file set and content;
- nonempty reviewer identity and rationale of at least 80 characters/12 words;
- RFC3339 review time not in the future, finite expiry after review and current
  time, within configured `max_age_days` (1–365, default 90);
- a draft time, if present, not later than review time.

The rationale threshold is a minimum **record-shape** check, not automated
substantive review. Changes-requested, pending, AI/synthetic-kind acceptance,
stale bindings, invalid/future times and expired records do not qualify.

Binding supports bounded project-relative regular UTF-8 files/directories.
Directory additions/removals and content edits change the deterministic binding;
a file-only scope covers only its explicitly declared files. Empty/missing,
absolute/parent/dot/glob, symlink/out-of-root and self-referential manifest scopes
are rejected. Limits are 512 files/8 MiB per source scope and a 2 MiB regular-file
manifest. Reads are bounded, including against growth after the initial stat;
static FIFO inputs are rejected before reading. This is not a sandbox against
concurrently malicious filesystem replacement.

The source protocol `fnv1a64-design-source-v1` uses the existing RQLens FNV
freshness variant (seed 1469598103934665603, multiplier 1099511628211), sorted file
records and content digests. It is not cryptographic and is distinct from the
public helper's standard-offset FNV hash. Manifest metadata is fingerprinted
**separately**; there is no manifest self-hash or requirement that a commit contain
its own hash. Requirement/rubric changes also invalidate bindings/reuse. Shared
artifact freshness is now algorithm v7.

## Existing policy/findings/SARIF integration

Explicit opt-in enforcement uses the existing configured-rule engine:

```toml
[design_review]
manifest = "design-reviews.json"
[[design_review.requirements]]
id = "api-documentation-v1"
topic = "documentation-usefulness"
sources = ["src"]
required = true
max_age_days = 90
[policy.rules."rust.design.required-review"]
level = "error"
max = 0
```

The exact unit is **unmet required human-review obligation**, one per configured
requirement ID, not per file/item/comment or inferred API. Known pending, AI,
missing, stale or expired records produce unmet counts: with max 0, an error-level
rule blocks. A larger explicit numeric budget may allow known review debt but
never accepts those records; qualified-human counts remain zero. Optional
requirements inspect without adding required findings. An enforced empty required
scope abstains, and ordinary off/advisory rule semantics remain available.

Invalid/duplicate/unsupported contracts, manifests or source scopes produce
incomplete evidence and null authoritative counts, not accepted zero. Unmet
findings are nonwaivable through existing incomplete-finding semantics. Policy
exclusions cannot manufacture required coverage; revise the declared requirement
explicitly instead. No competing gate engine was added, and existing budgets,
exclusions, thresholds and native/compiled API meanings are unchanged.

`policy_report.json.design_review` and `design_review_findings` expose the live
projection; SARIF uses the same finding objects and obligation IDs. Machine
`required_coverage_complete` means qualification evaluation coverage, **not human
review completion**. `required_human_declarations_satisfied` explicitly remains
false/null without qualifying declarations.

Every check **and SARIF export reevaluates wall-clock expiry from the manifest**.
Old accepted policy totals are never trusted. Expiry is deliberately not part of
the stable source hash. Real tests expire synthetic records without changing any
manifest/source bytes or binding and observe new failures/results. Manifest
metadata changes separately invalidate cached native evidence, even when the new
record would still qualify.

## Actual self pilot and bounded improvement

`reviews/style-step-6.toml` preserves the root source list and all existing rule
budgets, adding seven declared error/max-0 obligations for bounded real files.
`reviews/style-step-6.json` contains seven useful AI/pending-human drafts addressing
scope construction, numeric types/units, owned scope strings, operator-topic
applicability, JSON-macro ergonomics, safe process wrappers/alternatives and public
hash documentation. Observations are labelled AI/tool observations, not human
judgments. Absence of an owned macro/operator in a selected file is not recorded
as human not-applicable approval.

Actual native API output for the helper reported **10/10 observed documented
items**, with unexpanded-macro limitations. That count did not establish useful
prose. Reviewing the public `stable_hash` contract against the rubric led to a
bounded documentation improvement: UTF-8 bytes, standard 64-bit FNV-1a, exactly
16 lowercase hex digits, collision/integrity/authentication limitations, and a
known-vector doctest. Numeric/hash behavior and the must-use contract were not
changed; embedded helper sources match. The actual focused doctest passed.

The source edit made the documentation draft binding **stale-source** while the
other six remained pending. Explicit regeneration updated the binding but did
**not** approve the draft. All seven final real records have reviewer kind `ai`,
decision `pending-human`, and null reviewed/expiry fields.

Actual pinned-shell commands included:

```sh
target/debug/rqlens design-review inspect --config reviews/style-step-6.toml
target/debug/rqlens design-review prepare --config reviews/style-step-6.toml
cargo test --locked -p rust-quality-lens-helpers --doc stable_hash
target/debug/rqlens measure api-health --config reviews/style-step-6.toml
target/debug/rqlens check --config reviews/style-step-6.toml
target/debug/rqlens sarif --config reviews/style-step-6.toml
target/debug/rqlens measure hotspots
```

Preparation/inspection, doctest, measurements and final SARIF publication exited
0; both before/final checks exited **1**. Final review evidence: **7 required,
0 qualified human declarations, 7 pending obligations**; the review rule observes
7 against max 0 and is exceeded. JSON and SARIF agree on seven findings.
`required_human_declarations_satisfied=false`. Other unchanged root rules also
retain their own incomplete evidence; this is not a full-project acceptance claim.

Native API fingerprint: `655476854bffcdd1`. Supporting captures are retained under
`target/style-step-6/`, including before/stale/final inspection, manifest/rubric/
config schemas, source fingerprint, native API, policy and SARIF. Native helper
observed docs remain 10/10 after the prose improvement; no coverage/metric score
was presented as a usefulness judgment.

## Validation, failures and freeze

In `nix develop`, all final commands passed:

```sh
cargo test --locked --test design_review --test style_review_contract
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
RUSTDOCFLAGS='-D warnings' cargo doc --workspace --no-deps --locked
cargo fmt --all -- --check
bash scripts/check-bundled-helpers.sh
git diff --check
cargo package --allow-dirty --locked --list
```

**286 passed, 0 failed, 9 existing ignored**. This includes twelve worker real-CLI
contracts, three independent coordinator contracts and the new hash doctest.
Tests cover pending/synthetic-positive declarations, AI-kind spoof, duplicate and
malformed records/requirements, unsupported algorithms, source add/remove/edit,
metadata freshness, unsupported/symlink/self-bound scopes, finite/future/expired
validity, optional/disabled/debt limits, waivers/exclusions, live expiry and
policy/SARIF parity. New test files are included in `rqlens.toml`. Schemas, catalog
and blocking-rule registry are updated; package listing includes the new embedded
rubric. No dependency/packaging change warranted another package compilation smoke.

Early checks exposed compile-signature mistakes, a malformed synthetic waiver and
an incorrect exact-path exclusion assertion; these were corrected without
weakening the checks. Clippy's control-flow warnings were fixed. Coordinator
review caught the FIFO/unbounded-read issue; regular-file checks, bounded reads
and a deadline-protected real FIFO regression now pass. New validation was split
into binding, declaration and temporal responsibilities, not unrelated code churn.

Logs: `/tmp/rqlens-step6-{focused,workspace,clippy,rustdoc,build,hash-doctest}.log`
and self-check/measurement logs. The mailbox was read before full validation and
freeze. Core readiness was published **before this long report** so consumer
validation could proceed in parallel.

Immutable frontend and full helper/compiler-helper/contract workspaces:
`/tmp/rqlens-workers/step6-frozen`. Interface/readiness:
`/tmp/rqlens-workers/step6-interface` and `step6-ready`.
Frontend SHA-256:
`7185063e5ef551b9bc2fd20b96b21d366ac90f75b9e54c7b362e7781a0ec666b`.
Source-manifest SHA-256:
`375795c581dae277642df10ecdd9625e797deb1c75895072125d0a5b019bc0f3`.
The root integration-fixture tree is not part of that archive. No source edit after
readiness is permitted without a revision marker and renewed validation.

Existing whole-project ceilings remain failing: **95.65 > 70** maximum hotspot
and **40,162 > 22,500** measured source. New review implementation/test maximum is
68.66; no budgets/exclusions were relaxed. No commit was made. Implementation and
pilot completion leave actual human approvals pending; final campaign/consumer
acceptance belongs to the coordinator. No further roadmap functionality was added.
