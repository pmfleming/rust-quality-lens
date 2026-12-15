# Documentation

This directory contains the design and interpretation notes for rust-quality-lens.

## Start here

- [Native documentation evidence](native-documentation.md): authored-item denominators, safety sections, comment association and unknown scope
- [Curated lint profiles](lint-profiles.md): opt-in role-aware selections, guide mappings, backend evidence and exceptions
- [Supported API policy rules](api-policy.md): explicit units, production documentation scope, compiled lint capabilities and fail-closed evaluation
- [Semantic API evidence](semantic-api.md): optional versioned rustdoc export/docs/trait/dependency joins, owned captures and explicit unknowns
- [Manual balance-risk signal](balance-risk.md): opt-in entry/exit protocols, baseline growth, potential unbalanced paths and explicit unknowns
- [Human design-review records](design-review.md): source-bound declared judgments, pending-human drafts, live validity and optional required-review enforcement

- [Project README](../README.md): installation, common commands, generated outputs, and external tools
- [Quality model](quality-model.md): evidence classes, authoritative sources, confidence, and policy interpretation
- [Testing policy](testing-policy.md): behavior ownership, value-based removal and verification
- [Extended metrics](extended-metrics.md): behavioral, maintenance, cohesion and profile evidence
- [Measurement design and upgrades](measurement-upgrades.md): artifact, extraction, confidence, and scoring design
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
rqlens schema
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

- [Fallow comparison opportunities](fallow-comparison-opportunities.md): historical architecture review and implementation status
- [Contributing](../CONTRIBUTING.md): development gates and pull-request expectations
- [Code of Conduct](../CODE_OF_CONDUCT.md): community behavior
- [Security Policy](../SECURITY.md): private vulnerability reporting and support scope
- [Changelog](../CHANGELOG.md): unreleased user-visible changes

These notes are not additional CLI contracts. Generated config and artifact schemas take precedence if prose and a machine-readable interface ever disagree.
