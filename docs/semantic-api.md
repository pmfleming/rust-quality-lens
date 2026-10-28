# Semantic API evidence

Enable the optional compiler-backed enrichment explicitly:

```toml
[verification]
public_api_backend = "rustdoc-json-v1"
# public_api_target = "x86_64-unknown-linux-gnu"
```

```sh
rqlens measure semantic-api
```

This produces `semantic_api.json`. The current supported provider is **rustdoc
1.95.0, JSON format 57**. JSON emission requires unstable compiler support. The
producer never sets `RUSTC_BOOTSTRAP`. This campaign explicitly inherited
`RUSTC_BOOTSTRAP=1` for experimental tests/pilots on the installed compiler; that
is recorded provenance, not a claim of stable-format support. Without support,
the capture is unavailable, not a measured empty API.

Absent a selector, `public_api = false` remains disabled and `public_api = true`
retains the legacy cargo-public-api signature listing. Legacy signatures are not
expanded documentation, trait or dependency evidence. Unknown selectors fail
configuration. Disabled/unavailable verified counts are null.

## What is measured

Each selected Cargo library gets its own compilation context. The supported
scope is rustdoc's **public, nonhidden export graph**, including local reexports
from private modules, generated definitions, public members, variants, trait
members and inherent methods. Hidden but language-reachable API is outside this
scope. Counts are definition/member nodes per capture, including the crate root:
not native structural API counts, exported-name counts, or Step 4 policy units.

The artifact retains:

- Actual expanded definition docs, separate reexport docs and unknown rendered
  inheritance. Presence does not establish usefulness or correctness.
- Attached implementations, generic conditions and compiler identities. Standard
  Debug recognition uses the actual trait path plus unique compiler/sysroot
  provenance, not a trait's leaf name. Observed implementation absence is **not**
  a trait-solver result or a negative policy certificate.
- Public dependency references from exported definitions/reexports and observed
  attached implementation headers and member signatures, with relationship
  provenance. This includes trait-only exposure, not arbitrary private bodies or
  documentation links. Exact package/version bindings require unique canonical
  artifact-path matches to Cargo messages from the same invocation; names and
  documentation URLs cannot establish package identity.
- Compiler source spans. Macro invocation spans are not relabeled as authored
  declarations. Native documentation counters are not substituted for compiler
  evidence or recalibrated by this producer.

External bodies, export globs/cycles and unresolved ownership remain explicit
partial joins. Per-component observations remain available when the enriched
inventory is partial. Do not interpret an empty observation list as a complete
negative without its scope and completeness evidence.

## Capture and freshness

The artifact records package/library identity, selected target and its origin,
actual Cargo features/profile, compiler versions, commands, environment/config
inputs, `cfg(doc)`, raw compiler JSON and capture digests. Rustdoc cfg behavior
must not be inferred from Cargo runtime profile metadata. One documented capture
is not every runtime, feature, platform or MSRV configuration.

Each invocation owns a fresh private Cargo target directory. Failed, timed-out,
truncated or structurally unsupported output is never reused. This prevents
stale output attribution but rebuilds dependencies and can be expensive.

Standard Cargo profile/build/target settings, rustdoc flags and bootstrap inputs
participate in freshness fingerprints (introduced in v6; v7 additionally binds
configured design-review inputs). **Cargo, build scripts, proc macros and wrappers
execute project code**: use trusted projects. Custom environment, wrapper
contents and arbitrary external inputs are not hermetic or cryptographically
attested.

The producer does not change existing policy-rule meanings or establish whole
Rust-guide compliance. See the [self-pilot](style-step-5-lens.md) for actual
compiler evidence and remaining limitations.
