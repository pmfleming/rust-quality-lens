# Source-linked human design review

Syntax and compiler observations cannot decide whether a builder, newtype,
ownership choice, operator, macro, unsafe operation or explanation is good design.
This optional layer records **declared human judgments** about explicit source
scopes. It neither authenticates a reviewer nor proves correctness or safety.

## Declare required review scopes

```toml
[design_review]
manifest = "design-reviews.json"

[[design_review.requirements]]
id = "library-docs-v1"
topic = "documentation-usefulness"
sources = ["src/lib.rs", "Cargo.toml"]
required = true
max_age_days = 90

[policy.rules."rust.design.required-review"]
level = "error"
max = 0
```

Requirements live in configuration: deleting a record cannot delete an obligation.
Applicability is declared per requirement, not inferred as whole-guide coverage.
Available versioned topics are `construction-builders`, `newtypes`,
`ownership-borrowing`, `operator-semantics`, `macro-ergonomics`, `unsafe-necessity`
and `documentation-usefulness`. Inspect their questions and guide links:

```sh
rqlens design-review rubric
rqlens design-review schema
rqlens design-review fingerprint --config rqlens.toml
rqlens design-review prepare --config rqlens.toml
rqlens design-review inspect --config rqlens.toml
```

These are read-only JSON commands. Review-only inspection does not build the
project. `prepare` emits **AI-kind, pending-human drafts**, never an approval.
Save drafts to a new file and merge deliberately; do not overwrite existing
reviews with a fresh template. Inspection reports evidence; configured `check`
performs enforcement.

## Human decisions and binding

Manifest schema v1 binds each record to its requirement, topic, versioned rubric
and current source file set/content. Decisions are `pending-human`, `accepted`,
`not-applicable` or `changes-requested`. A qualifying accepted/not-applicable
record requires a declared human reviewer identity, rationale, valid review time
and finite expiry within the requirement's maximum age. AI/synthetic reviewer
kinds cannot qualify. Rationales require at least 80 characters and 12 words; maximum age is 1–365
days. These length checks validate record shape,
**not the quality or truth of the explanation**.

Only a human who actually reviews the scope should supply that decision. Retain
compiler/syntax evidence as observations, not substitutes for judgment. In
particular, accepting unsafe necessity does not prove soundness, and approving
documentation does not certify every Rust guideline. Actual campaign records
remain AI-authored pending-human drafts; accepted test records are explicitly
synthetic fixtures, not project approvals.

Source binding uses `fnv1a64-design-source-v1`, a deterministic **noncryptographic
freshness digest**. Project-relative regular UTF-8 files/directories are supported,
with bounded input sizes. Directory additions/removals/content edits change the
binding. Missing/empty, outside-root, symlink and unsupported scopes abstain.
The review manifest cannot be part of its own source binding. Manifest metadata
and configuration/rubric changes separately invalidate artifact freshness
(fingerprint v7); there
is no requirement for a commit to contain its own hash. Include relevant Cargo
or other assumption files explicitly when selecting a scope.

## Enforcement and limitations

The exact rule unit is **one unmet required human-review obligation** per declared
requirement ID. Missing, pending, nonhuman, stale, expired and changes-requested
records remain unmet. Structurally invalid or unsupported evidence is incomplete,
not an accepted zero. Optional requirements remain inspectable without creating
required findings; enabling enforcement with no required scope abstains.

```sh
rqlens check --config rqlens.toml
rqlens sarif --config rqlens.toml
```

Both evaluate records **live**, including current wall-clock expiry. Previously
accepted report totals cannot freeze an approval past expiry. Policy JSON and
SARIF share obligation identities/count units. Waivers/exclusions cannot turn
unsupported or unmet review evidence into accepted coverage. A deliberately
nonzero configured debt budget is not an approval of the outstanding records.

When not opted in, existing gates retain their behavior. This is local declared
review evidence, not an authentication service, hostile-filesystem sandbox,
hermetic build certificate or general compliance score.
