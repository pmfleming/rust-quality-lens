# Curated lint profiles

Profiles are **opt-in, versioned, finite recommendations**, not style-guide
certification. The authoritative registry is
[`contracts/lint-profiles.json`](../contracts/lint-profiles.json), embedded in the
executable and available without measuring a project:

```sh
rqlens lint-profiles
rqlens lint-profiles library-v1
```

Select one in the project's configuration:

```toml
[verification]
lint_profile = "library-v1"
```

Then run `rqlens enforce`, or use report-only `rqlens verify` followed by
`rqlens check --fail-on practice-failure`. `enforce --practices-only` is useful for
a practices-only workflow, but still retains configured rule/evidence obligations.
Merely selecting or inspecting a profile never constitutes a passing check.

## Roles and exceptions

| Profile | Additional selection | Intended boundary |
| --- | --- | --- |
| `application-v1` | `dbg!`, `todo!`, undocumented unsafe blocks | Small application hygiene/safety-comment subset; no public-library Debug or annotation requirement |
| `library-v1` | Public Debug, must-use candidates/self-returning methods, Errors sections, new/Default, unsafe comments | Cargo library targets only (`--lib`); baseline checks still retain their configured target selection |
| `google-v1` | Unsafe comments, wildcard imports, must-use candidates/self-returning methods, new/Default | Partial Google-guide recommendations; not Chromium/Fuchsia-specific rules or whole-guide conformance |

The registry records each lint's exact tool and guide links/IDs, tested default
level, requested level, applicability, exceptions and limitations. Tool-specific
application hygiene is labeled as such rather than attributed to a guide that
does not require it. No blanket `restriction`, `pedantic` or `nursery` group is
selected. Google permits import exceptions that Clippy does not model exactly;
`enum_glob_use` is deliberately absent. Application/library role is not guessed
from public syntax or imposed universally.

Debug presence does not establish useful or secret-safe output. Must-use
candidates do not prove semantic necessity. Errors headings do not establish
accurate error documentation. Unsafe comments do not prove soundness. Formatting
remains the independent rustfmt check.

## Execution and evidence

With no profile, baseline command behavior is unchanged. Selection adds an
**executed** `rust.official.clippy-profile` check alongside the existing
`rust.official.clippy` check. The selected command retains `-D warnings`, explicitly
requests individual lints, and denies unknown/renamed/removed lints. Unknown
profile names are configuration errors. Missing tools, unknown versions or absent
selected lints cannot become a passing profile.

`rust_practices.json` records registry/profile identity, the planned and executed
command, configured target/feature/package scope, backend version and lint
inventory evidence, requested/observed lint levels, and authored local override
observations. The registry's tested release is not a certification of equivalent
semantics on every release where the lint name exists. Cargo dependency lint
caps and inherited configuration also affect actual scope.

Rust `allow`/`expect`, Cargo lint settings and compiler flags remain relevant.
Profiles do not secretly replace them with `forbid` or `force-warn`. Authored
attributes/reasons are observations, not a complete effective-suppression audit:
conditional attributes, generated code and dependency behavior need additional
review. A reasoned exception is visible evidence to assess, not an automatic
endorsement. Runtime/compiler scope and native documentation model v2 remain
separate measurements.

See [the enforcement workflow](../README.md#verify-and-enforce-policy) and the campaign's
per-project pilot reports for tested outcomes and remaining limitations.
