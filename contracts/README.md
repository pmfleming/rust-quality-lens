# Contracts

Versioned registries and boundary notes that the lens reads or that its
behavior is held to. Evidence itself is stored as typed tables in
`target/analysis/lens.db`; `rqlens schema` prints them.

- `blocking-rules.json`: the blocking-rule inventory, exposed by `catalog`
  and used to map configured policy rules to the evidence that evaluates
  them. `blocking-rule-coverage.md` documents its incompleteness boundary.
- `lint-profiles.json`: the versioned opt-in Clippy profiles
  (`rqlens lint-profiles`).
- `design-review-topics.json`: the human design-review rubric.
- `reporting-cases.json`: shared report cases for SARIF disposition and waivers.
- `practice-projection.md`, `source-projection.md`: how practice and
  source/imported findings are projected into reports with explicit scope.
- `semantic-abstention.md`, `determinism.md`, `operational-scope.md`,
  `calibration-design.md`: boundaries of semantic identity, determinism,
  operational evidence and calibration.

Capability status (complete, partial, unavailable) stays distinct from
quality verdicts and policy disposition: a crashing runner never becomes a
successful empty finding set.
