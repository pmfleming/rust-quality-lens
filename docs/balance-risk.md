# Manual entry/exit balance-risk signal

`rqlens measure balance-risk` is an **opt-in advisory** measurement for explicitly
selected manual protocols. It is not included in `measure all`, `enforce`, or the
standard `review` producers. It emits `balance_risk.json` using the normal version-3
artifact envelope, source/config freshness checks and atomic publication.

## Configuration

```toml
[[balance_risk.pairs]]
id = "lexical-scopes"
path = "rust_helpers/src/bin/rust_facts/walk.rs"
receiver = "self.lexical"
enter = "enter"
leave = "leave"
baseline_manual_sites = 6
```

A pair declares the meaning of **exact receiver spelling** in one file, not a
compiler-resolved type. Match `s` for a local/parameter or `self.lexical` for a
named-field chain. Parenthesized occurrences match the same receiver. Other
receivers are not combined with it. Choose one protocol per file/receiver and a
unique nonempty ID. The project-relative `.rs` file must be present in the measured
`source_roots`. Missing/out-of-scope, unreadable, nonregular, symlink and invalid
syntax input produces unknown evidence, not zero violations. No files or pairs
are discovered by matching method names globally.

`baseline_manual_sites` is optional and explicitly maintained in configuration.
It is a reviewed maintenance baseline, not a moving value taken from the previous
run. Increases above it generate warnings; reducing/changing the baseline changes
the input fingerprint. Without a baseline, the increase is `null`. No thresholds
for existing metrics are changed.

```sh
rqlens measure balance-risk --config rqlens.toml
rqlens sarif --config rqlens.toml
rqlens artifact-schema balance-risk
```

SARIF includes the three signal IDs below, preserving locations and the shared
finding identity. As with other evidence, stale source/config artifacts are
rejected rather than silently exported. An unrelated stale artifact can also
prevent a combined SARIF export; regenerate the relevant producers first.

## Two different measurements

1. **Manual sites** count authored method-call entry sites, with entry/leave source
   locations per function. They include syntactically unreachable/deferred code:
   this is maintenance exposure, not execution frequency or a defect count.
   Nested function declarations are inventoried independently, not double-counted
   in their enclosing function. Macro-generated/opaque-token calls are not counted.
   `observed_manual_sites` retains the observed lower bound across missing inputs;
   aggregate `manual_sites` is `null` if a pair has missing/unparseable input or
   matches no protocol sites. A successfully parsed authored count can coexist
   with unknown control-flow coverage.
2. **Potential imbalance locations** count suspect exit/leave locations found on
   supported paths. Branches are explored independently, with an entry stack per
   path; equal global enter/leave totals cannot establish balance. `return`, `?`
   error/None returns, implicit function completion, and leave-without-entry are
   checked. Findings retain one representative unmatched stack per location/kind,
   not every possible trace. Even one credible location warrants investigation.

The function state is `balanced-supported-paths`, `potential-imbalance`, or
`unknown`. The first means only the bounded local analysis found no mismatch under
its assumptions. It is not a guarantee of lifetime safety or balanced execution.
Positive findings from supported branches remain visible alongside unknowns.

| Signal ID | Meaning | Default presentation |
| --- | --- | --- |
| `rust.balance.potential-imbalance` | Suspect return/fallthrough or unmatched leave | Warning |
| `rust.balance.manual-sites-increase` | Authored entry count exceeds explicit baseline | Warning |
| `rust.balance.unknown` | At least one path or scope could not be analyzed | Advisory/incomplete |

These signals deliberately have **no registered blocking-rule coverage contract**.
They flow into current finding consumers/SARIF, but do not certify a clean policy
negative. Trying to make them blocking through `policy.rules` currently abstains,
just like other unsupported rule IDs. Measurement publication succeeds even when
warnings/unknowns are present; consumers must inspect the report.

## Supported scope and abstention

The analyzer handles straight-line expression evaluation, nested blocks, `if`,
unguarded `match`, short-circuit booleans, returns, `?`, and ordinary `let-else`
return paths. Branch conditions are not solved: paths may be infeasible, hence
**potential**, not confirmed defects. Each function starts with an empty local
protocol stack; cross-function balancing is not inferred.

Loops (including `break`/`continue`), labeled blocks, closures, async/await,
macros, cfg/unknown transforming attributes, match guards, detected receiver
shadowing, aliases, replacements, and calls that expose the receiver or its owner
are unknown. Unknown effects stop that path rather than inventing a continuation
and reporting a false balance/leak. Item macros can also leave file coverage
unknown. Other calls are assumed to return normally and not mutate the selected
receiver via hidden aliases/global state. There is **no interprocedural effect or
alias analysis, compiler type resolution, cfg selection, macro expansion, panic
unwinding, cancellation, or concurrency proof**. Conditional/deferred scopes are
not silently treated as production runtime evidence.

Analysis is bounded to 64 configured pairs, 2 MiB per source file, 128 live stack
states, and 128 analysis/protocol nesting depth. Budget exhaustion is unknown.
These are resource bounds, not a hostile-filesystem or compiler sandbox.

## Lens pilot

The project and `reviews/style-step-6.toml` explicitly select `self.lexical` in
`rust_helpers/src/bin/rust_facts/walk.rs`, with a six-site baseline. A real CLI run found
**6 authored entry sites, 0 increase, 0 potential locations on analyzed paths,
and unknown coverage**. All six entry-bearing functions encounter opaque visitor
calls/owner access, so that zero is **not a clean balance result**. The report
also retains other unknown functions/macros in the file rather than claiming
whole-file coverage. No safe-wrapper or ownership redesign was needed.

The implementation fulfills the requested signal direction. The historical
`changes-requested` human record remains unchanged as a decision: implementation
and passing tests do not automatically manufacture a new human acceptance. Its
observations link to this delivery, which is outside its original lexical-file
binding. A follow-up reviewer can extend the bound scope and accept it explicitly.

Unit cases cover nested and branching paths, same-count imbalance, early returns,
`?`, let-else, short-circuiting, wrong receivers, independent functions, unreachable
sites, opaque calls, aliases, loops, macros, cfg, unsupported scope and limits.
Real CLI contracts exercise warnings, JSON/SARIF agreement, freshness after source
and baseline changes, missing/bad inputs, disabled selection and artifact schema.
