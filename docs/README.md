# Documentation

This directory contains the design and interpretation notes for rust-quality-lens.

## Start here

- [Style-guide enforcement review](style-guide-enforcement-review.html): dark-mode comparison against official Rust, API, and Google guides
- [Style-guide implementation campaign](style-guide-implementation.md): ordered implementation, two-worker pilots, validation and commit checkpoints
- [Native documentation evidence](native-documentation.md): authored-item denominators, safety sections, comment association and unknown scope
- [Curated lint profiles](lint-profiles.md): opt-in role-aware selections, guide mappings, backend evidence and exceptions
- [Supported API policy rules](api-policy.md): explicit units, production documentation scope, compiled lint capabilities and fail-closed evaluation
- [Semantic API evidence](semantic-api.md): optional versioned rustdoc export/docs/trait/dependency joins, owned captures and explicit unknowns
- [Manual balance-risk signal](balance-risk.md): opt-in entry/exit protocols, baseline growth, potential unbalanced paths and explicit unknowns
- [Human design-review records](design-review.md): source-bound declared judgments, pending-human drafts, live validity and optional required-review enforcement

- [Project README](../README.md): installation, common commands, generated outputs, and external tools
- [Quality model](quality-model.md): evidence classes, authoritative sources, confidence, and policy interpretation
- [Testing policy](testing-policy.md): behavior ownership, value-based removal and verification
- [Testing policy plan](testing-policy-plan.md): staged implementation and acceptance criteria
- [Testing policy implementation](testing-policy-implementation.md): self-pilot, actual fault detection, justified removals and remaining limits
- [Self-review 6](self-review-6.md): measurement corrections, refactoring, coverage with fewer tests, and unmet budgets
- [Self-review 7](self-review-7.md): independent Cargo contexts, rule prerequisites, capture validation, and a production-workspace pilot
- [Extended metrics](extended-metrics.md): behavioral, maintenance, cohesion and profile evidence
- [Measurement design and upgrades](measurement-upgrades.md): artifact, extraction, confidence, and scoring design
- [Compiler inventory](compiler-inventory.md): opt-in macro-expanded, cfg-selected type-health with compiler ownership, source attribution, and per-context deduplication
- [Compiler architecture](compiler-architecture.md): separate opt-in static module rules, generated reference provenance, per-context graphs, and strict completeness gates
- [Halstead measurement](halstead.md): researched formulas, versioned Rust counting rules, scopes, and limitations
- [Validation corpus](validation-corpus.md): calibration limits and the outcome-validation protocol
- [Evidence pipeline](evidence-pipeline.md): typed contracts, shared snapshots, staged publication, trusted generated-symbol resolution, and regression tests
- [Run history](run-history.md): the per-machine record of every run, kept to review the lens's performance and its recommendations; never a gate
- [Metric limits](limits.md): the standard limits every project inherits, strong and soft limits, and softening warnings
- [Performance ideas](performance-ideas.md): three independent reviews of where rqlens spends its time, combined, with an order of work

The CLI is the source of truth for machine-readable interfaces:

```bash
rqlens --help
rqlens config-schema
rqlens artifact-schema
rqlens catalog
rqlens lint-profiles
```

When running from a source checkout, replace `rqlens` with `cargo run --bin rqlens --`.

## Risk model history

- [Version 5 candidate](risk-model-v5-candidate.md) — deferred pending held-out validation of new evidence
- [Version 4](risk-model-v4.md) — current model; compiler-assisted dependency identity
- [Version 3](risk-model-v3.md) — historical; function hotspots and Cargo-qualified identities
- [Version 2](risk-model-v2.md) — historical; corrected aggregate formula and coverage evidence
- [Version 1](risk-model-v1.md) — historical; original weights and score categories

Risk scores from different model versions are not directly comparable. Artifacts include `risk_model_id` and `risk_model_version` so consumers can reject incompatible baselines.

## Project notes

- [Strict-gate checkpoints](strict-gates.md): per-step commits, closed hotspot/complexity/escape gates, remaining type/cohesion evidence and LOC debt

- [Scoped self-review and measurement corrections](self-refactoring-5.md): complexity/effort refactors, clone and containment repairs, scope correction, and remaining tradeoffs
- [Self-review after extended metrics](self-refactoring-4.md): frozen/corrected-evaluator comparisons, measurement corrections, remaining locality/LOC debt, and validation

- [Self-refactoring after Halstead and compiler inventory](self-refactoring-3.md): frozen-evaluator results, cross-daemon parity, trade-offs, and remaining strict gates
- [Daemon and RQLens campaign checkpoints](daemon-campaign.md): comparable measurements, local refactors, self-metric progress, and remaining gates
- [Fallow comparison opportunities](fallow-comparison-opportunities.md): historical architecture review and implementation status
- [Contributing](../CONTRIBUTING.md): development gates and pull-request expectations
- [Code of Conduct](../CODE_OF_CONDUCT.md): community behavior
- [Security Policy](../SECURITY.md): private vulnerability reporting and support scope
- [Changelog](../CHANGELOG.md): unreleased user-visible changes

These notes are not additional CLI contracts. Generated config and artifact schemas take precedence if prose and a machine-readable interface ever disagree.
