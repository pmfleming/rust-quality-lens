# Supported API policy rules

These are scoped rules, not whole-guide compliance. The authoritative registry and
coverage references are in [`contracts/blocking-rules.json`](../contracts/blocking-rules.json)
and `rqlens catalog`.

| Stable rule | Evidence | Counting unit |
| --- | --- | --- |
| `rust.api.public-docs` | Native documentation model v2, production-only coverage | Source files with missing authored public/crate documentation |
| `rust.api.public-debug` | Explicit library-profile `missing_debug_implementations` execution | Projected compiler diagnostics |
| `rust.api.must-use-self` | Explicit `clippy::return_self_not_must_use` execution | Projected compiler diagnostics |
| `rust.api.must-use-candidate` | Explicit `clippy::must_use_candidate` execution | Projected compiler diagnostics |
| `rust.imports.wildcard` | Explicit `clippy::wildcard_imports` execution | Projected compiler diagnostics |

## Native documentation

```toml
[policy.rules."rust.api.public-docs"]
level = "error"
max = 0
```

```sh
rqlens measure api-health
rqlens check
```

This rule deliberately counts **files**, not every undocumented declaration.
Findings retain missing-item counts and the separate crate-documentation
obligation; aggregate file findings do not invent item-level locations. The same
counting unit and findings are retained through JSON, policy and SARIF.

The scope is configured authored Rust sources, not externally reachable API.
Model-v2 member/hidden/documentation rules apply. Explicit hidden ancestry,
syntactically test-only code and Cargo test/bench/example targets are outside the
production obligation. Crate roots come from Cargo attribution, including custom
root filenames. Incomplete manifest-only fallback is not enough to certify that
target inventory. Test-only unknown generation must not become a production
obligation, but unknown production generation/nonliteral documentation cannot
become a clean zero. Dedicated rule coverage is distinct from broader API-health
uncertainty and from calibrated structural-risk inputs.

## Compiled lint-backed obligations

For example:

```toml
[verification]
lint_profile = "library-v1"

[policy.rules."rust.api.public-debug"]
level = "error"
max = 0

[policy.rules."rust.api.must-use-self"]
level = "error"
max = 0
```

Run `rqlens verify` followed by `rqlens check`, or use `rqlens enforce` to refresh
all required evidence. Report-only `verify` still returns success when it
successfully publishes a failed child check. Baseline Clippy and the selected
profile are separate checks.

Only explicit supported profile capabilities establish these rule evaluations.
Public Debug requires library-target applicability. Library/Google profiles
supply selected must-use checks; Google supplies the wildcard check. Configure
rules supported by the chosen profile: an unsupported combination fails closed,
rather than silently enabling additional lints or accepting zero findings.

A **successful, complete selected invocation on the registry-tested stable
backend** can establish no observed violations within its recorded scope. Other
releases may execute the profile, but do not automatically gain stable-rule
negative-evidence support. Failed compilation can retain concrete
positive diagnostics, but cannot prove absence across other lints/packages.
Consequently policy distinguishes `observed_findings` from a complete `observed`
count: the latter is null for incomplete evaluations. Missing, disabled, stale,
unsupported or truncated evidence never establishes a passing negative.

Projected findings retain the original compiler diagnostic and profile execution
provenance. Arbitrary compiler diagnostic IDs do not gain negative-evidence
support merely by appearing in a report. Local lint overrides remain effective
and visible as authored observations, not authenticated approvals.

The wildcard rule follows **Clippy's tested exception model**, not an invented
universal glob ban. Enum imports use a separate unselected lint; test/super,
prelude and public-reexport behavior must be read with the registry and tested
backend. Google's C++/reviewer-approved exceptions are not fully automated.
Neither Debug presence nor must-use candidates prove API design quality.

## Enforcement and review

Configured rule limits apply even without a CLI `--fail-on` selection. Standard
path/package selection and valid explicit waivers remain visible through the
shared finding/policy/export path. Error-level incomplete rules block; a waiver
cannot manufacture missing evidence. Practice execution failures remain separate
from any individual API rule budget.

See [native documentation](native-documentation.md), [lint profiles](lint-profiles.md)
and the [implementation campaign](style-guide-implementation.md) for scope and
pilot evidence. Semantic reachable-API joins and human design judgments are
separate responsibilities, not inferred from these checks.
