# Measurement Design and Upgrades

This document summarizes the current artifact, extraction, confidence, and
scoring design. The [changelog](../CHANGELOG.md) records individual user-visible
changes.

## Artifact contract v3

Standard producer files use envelope version 3, which intentionally breaks the
version 2 contract. Each envelope includes:

- generator and Rust toolchain provenance;
- generation time and a source/manifest fingerprint;
- artifact-level confidence and summary data;
- risk-model identity and calibration metadata;
- `records` for row-oriented output or `data` for structured output.

The toolchain object records active Rust, Cargo, host, LLVM, declared MSRV, and
pinned channel evidence. `verify` compares the declared, pinned, and active
versions and preserves compiler and Clippy diagnostics with source locations.
Policy checks reject stale fingerprints when incomplete evidence is configured
to fail.

Readers remain compatible with legacy unenveloped artifacts. Performance,
outcome, telemetry, validation, calibration, policy, SARIF, and review reports
use separate contracts rather than the standard producer envelope. A checked-in
snapshot guards envelope conformance.

## Rust 1.95 and TOML 1.1

The workspace MSRV is Rust 1.95. Cargo manifests and RQLens configuration use a
TOML 1.1 parser so metadata accepted by Cargo 1.95 can be inspected directly.
Cross-process locks protect helper, semantic-cache, and measurement writes.

Extraction covers inferred const arguments, 128-bit representations,
C-variadic declarations, and `if let` match guards. `cfg_select!` requires macro
expansion, so RQLens reports it as unsupported evidence rather than silently
omitting conditional items.

## Rust extraction

A bundled `syn` helper provides shared facts for Rust-aware measurements.
`measure all` creates one `RunContext`, avoiding repeated parsing and test-fact
collection across producers.

The extractor handles:

- grouped, relative, crate-qualified, and external imports and calls;
- re-exports and same-named types in different modules;
- tuple and unit structs, variants, and payload fields;
- `#[path = "..."]` modules and structured Cargo target paths;
- common macro-shaped tests and explicit unsupported-pattern reporting.

An item macro the extractor cannot expand is an unsupported pattern
("unexpanded item macro ...; generated items/methods are not inventoried")
that makes every tool reading the inventory partial, unless its output is
known. Four are: `compile_error!` declares nothing; `thread_local!` declares
statics of type `LocalKey`, never a function, method, type, impl or
`static mut`; Criterion's `criterion_group!` declares one function named by
its first argument and `criterion_main!` a `main`, each only calling the
benchmarks it names, generated functions that are not measured, like those
of other macros. Bare or qualified by their own crate (`std::thread_local`,
`criterion::criterion_main`), they leave no gap, no type-identity
limitation, no structural-cohesion limitation and no invocation for source
expansion; a `thread_local!` without `pub` also leaves documentation
complete (Criterion's function is public, so its macros still limit the
documentation inventory). A `macro_rules!` of the same name in the file
shadows them, and every other item macro, such as a project's own, remains
a gap.

Attribute names do not become dependencies. Only values that wire modules, such
as `#[path]`, affect the graph. Bare `crate`, `self`, and `super` prefixes also
do not create pseudo-dependencies without a qualified segment.

### Parse recovery

When a readable file fails full `syn` parsing, `tree-sitter-rust` recovers text
metrics, Cargo target evidence, function spans, and raw complexity where
possible. Recovered facts record the backend and error-node count.

Recovery remains partial: calibrated hotspot scores are `null`, and map inputs
that require complete syntax remain unknown. If Tree-sitter cannot produce a
tree, RQLens retains text-only evidence.

### Complexity model v4

Function facts include versioned cyclomatic and cognitive complexity.
Cyclomatic complexity starts at one and counts Rust decisions, match arms and
guards, `?`, and short-circuit operators. Cognitive complexity counts nested
control flow, guards, `else` branches, logical sequences, labeled jumps, and
closures.

Every per-function measure covers the function's own code. An item declared
in its body (a function, an impl block with its methods, a module, trait,
const, static, struct, enum, type, import or `macro_rules!`) is measured on its
own and adds nothing to the enclosing function's cyclomatic or cognitive
complexity, branch and path pressure, nesting depth, Halstead counts, lines
(`sloc`), executable and covered lines in function risk, or a test's
assertions and calls. A line the item shares with the function's own code
stays the function's. Closures and blocks belong to the function that contains
them. `start_line` and `end_line` still span the function's whole text, so
token-clone windows and code classes are unchanged. A nested const or static
belongs to no function, like one outside it; a nested trait's default
methods, like those of any trait, have no function rows. Version 2 counted a
nested function's branches, tokens and lines in both functions; the
tree-sitter recovery applies the same rule, except that it leaves a nested
item's outer attributes and doc comments with the enclosing function.

Syntax-tree clone hashing is unchanged: a function's hash covers its whole
text, nested items included, and nested items are never hashed on their own,
so nothing is counted twice there; excluding them would report functions that
differ only in their nested helpers as clones over lines that differ.

Branch pressure, path pressure and maximum nesting depth, the syntax inputs of
the calibrated hotspot score, treat an `else if` as continuing the chain of its
first `if`, as cognitive complexity already did: each `else if` adds a branch
(one plus the chain's depth) and a path, not a nesting level, so a flat chain
of eight arms nests one level instead of eight. An `if` inside an arm, or
inside a plain `else` block, still nests below the chain. Version 3 nested
every `else if` one level deeper than the one before, which compounded its
branch pressure: Scratchpad's `edit_change`
(`src/app/ui/dialogs/text_history/presentation.rs`, a flat chain of 46 lines)
measured branch pressure 32, nesting 7 and hotspot score 183.57, now 11, 2
and 79.74. Cyclomatic and cognitive complexity are unchanged. Evidence from
the version 3 helper has another helper digest in its input fingerprint, so
it is stale and never reused.

Module hotspot rows aggregate these raw metrics. They do not change the
calibrated hotspot score.

## Measurement confidence

Confidence lets consumers distinguish a clean empty result from incomplete or
stale extraction. It records:

- `complete` and `partial`;
- `confidence_scope`;
- `required_inputs` and `observed_inputs`;
- `missing_input`, `stale_input`, and `unsupported_pattern`.

Syntax-backed producers require source files and syntax facts. Text-oriented
token clones require readable source files but not complete syntax. Unreadable
files are reported rather than treated as empty.

The architecture map never substitutes zero for a missing or stale required
artifact. Affected values are `null`, nodes list `unknown_metrics`, and the map
summary reports artifact status and unknown-module counts.

## Architecture identity and pressure

Source extraction records positioned dependency candidates. One bounded
rust-analyzer LSP session resolves candidates to Cargo-qualified module and
symbol identities. Each edge records semantic or syntax-fallback provenance.

Resolution modes are:

- `auto`: use semantic results with explicit fallback;
- `required`: reject unresolved candidates that leave the evidence partial (not
  the weaker class of a light pass, see below);
- `disabled`: use Cargo and syntax identity only.

The semantic cache is keyed by analyzer version, settings, and source
fingerprints. Offline projects can use a generated `rust-project.json` with
local targets, cfgs, features, and dependencies. References in code the
measured target does not compile are outside the measurement ([code the
measured target does not compile](#code-the-measured-target-does-not-compile)).
Macro-generated references the analyzer cannot resolve are gaps.

### Dependency edges (graph model 2)

A module depends on another when its file names an item the other defines
(a function, type, constant, macro or module) or calls a method or reads a
field the other defines. The facts helper records each path, method call and
field access with its position; rust-analyzer resolves those that may reach
the workspace, and the defining file is the edge's target. Graph model 2
changed which references are asked and how a module answer is read:

- A path whose first segment is a name the file imports is resolved like any
  other path when the import may name the workspace: `flow::analyze()` after
  `use super::flow`, or `Widget::make()` after `use crate::types::Widget`,
  which depends on the module whose impl block defines `make` (a child module
  of `types`, if that is where it is written), not only on `types`.
- A reference to a module depends on that module. The analyzer places a
  module at the start of its file; model 1 read the file's first word there
  as the symbol and dropped the edge when that word was `use`, `self` or
  `super`, so `use super::flow` counted only when `flow.rs` began with
  something else. The symbol of a module reference is now the module itself.
- The arguments of a macro call that parse as a comma-separated list of
  expressions (`vec!`, `format!`, `assert_eq!` and the like) are read like
  code outside it: `vec![slow::check()]` depends on `slow`. Other macro
  bodies, such as `json!` objects, are still not read.
- Calling a method or reading a field defined in the workspace depends on
  the module that defines it: `config.input_fingerprint()` on the module
  whose impl block defines `input_fingerprint`, `context.config.project_root`
  on the module declaring the struct with `project_root`. Which declaration
  a call or access reaches depends on the receiver's type, so each is
  resolved at its name. Only names that some method (of an impl block or
  trait) or named field of the workspace declares are asked; `.len()` is
  asked only if the workspace declares a method `len`, and then resolves
  outside it and adds no edge. Positional fields (`.0`) are not asked: no
  name tells a field of a workspace tuple struct from one of a tuple, which
  has no declaration, so the analyzer's empty answer for the second would
  read as a gap.
- Each reference is asked at its column counted in UTF-16 units, the unit
  the language server protocol uses. Until the correction the helper counted
  characters, so on a line holding a character outside the Basic
  Multilingual Plane (an emoji is one character and two units) the analyzer
  was asked one unit too early per such character: at the `.` before a
  method, or inside the receiver's name. The reference then went unresolved
  or resolved to the wrong item; this predates model 2 and affected paths
  too. One reference of this repository was affected.

A reference the analyzer cannot resolve is an unresolved reference, counted
in `semantic_identity.unresolved_by_status` and making the evidence partial,
as before, with one exception: a method call or field access it found no
definition for while the project's build scripts and procedural macros were
not built is published but leaves the evidence complete, since building them
may resolve it ([generated semantic
identities](evidence-pipeline.md#generated-semantic-identities)).

Without rust-analyzer the syntax fallback reads a path through the import of
its first segment when the module the path is written in, or the nearest
module enclosing it that imports that name, imports it from exactly one path
(`flow::analyze` as `super::flow::analyze`), and maps it to the longest
measured module prefix of what it denotes; its edges say `syntax_fallback`,
and every candidate reference, method calls and field accesses included,
still counts as not resolved. It cannot tell which module an impl block lives
in, nor what a method call or field access reaches, so those add no edge.
Since fallback version 2 (`semantic_identity.syntax_fallback_version`), a
path is mapped the same way however it is written ([relative paths in the
syntax fallback](#relative-paths-in-the-syntax-fallback)).

On this repository (at the commit before model 2) the paths added 25
dependency edges (992 to 1,017) and the method calls and field accesses 92
more (to 1,109): 46 through fields alone, 32 through methods alone, 14
through both. Of 15,036 method calls, 5,061 have a name the workspace
declares; of 5,870 named field accesses, 5,425. Definition requests rose
from 2,416 to 13,969, answered in 3.7 s instead of 1.0 s after a 3.6 s load,
so a cold `measure static --no-reuse` takes 8.7 s instead of 6.3 s and one
with a current semantic cache 1.52 s instead of 1.48 s. 71 references are
unresolved: `Cli::parse()` and 70 method calls and field accesses the
analyzer cannot type while build scripts and procedural macros are off (64
of them `span.start().line` and the like, proc-macro2 methods that exist
only under a cfg its build script sets), or in code for another platform. Project code's mean locality fell from 97.06 to
95.81.

Target facts identify libraries, binaries, tests, benches, examples, and module
files. Runnable entrypoints remain visible in map, locality, leverage, clone,
and review output but receive a bounded orchestration allowance. This prevents
tool wiring from being scored like ordinary domain code.

Test-support detection follows syntax-resolved dependencies rather than file
names or substring matches.

#### Code the measured target does not compile

rust-analyzer loads the workspace for one target: the host, or the build
target Cargo is configured with (`CARGO_BUILD_TARGET`, or `build.target` in
the nearest Cargo configuration file that sets one), with every feature of
each package and `cfg(test)` set. A dependency reference in code whose `cfg`
condition is false for that target is not part of the program measured: it is
not asked of the analyzer, adds no edge, not through the syntax fallback
either, and is no gap. The evidence says how many references were left out,
under which conditions and for which target, as a limit of its scope rather
than a gap: `semantic_identity.inactive_reference_count`,
`semantic_identity.inactive_conditions` (`condition: count; …`) and
`semantic_identity.cfg_scope` in `artifact_input`. The map, locality,
leverage and architecture rules describe that target's graph.

A condition is false only when what the lens can evaluate makes it false:

- the names `rustc --print cfg` reports for the target: a name it prints
  with values (`target_os`, `target_arch`, `panic`, …) is false for any other
  value, and `unix`, `windows` and `debug_assertions` are false when it does
  not print them;
- `feature = "…"`, against the package's features in Cargo's metadata
  (declared ones and the implicit feature of an optional dependency), all of
  which the analyzer enables;
- `test`, which the analyzer sets;
- `not`, `all` and `any` of these, `true` and `false`.

Any other name, such as a cfg a build script sets (`span_locations`,
`docsrs`), is unknown, and so is a condition its known parts do not decide:
a reference under it is asked like any other, and one the analyzer cannot
resolve is a gap. When compiler flags are set in the environment
(`RUSTFLAGS`, `CARGO_ENCODED_RUSTFLAGS`, `CARGO_BUILD_RUSTFLAGS`) or in a
Cargo configuration file, they may change the analyzer's cfgs, so target
names are unknown and only features and `test` are evaluated.

The conditions are those of `#[cfg(…)]` and `#![cfg(…)]` on the items,
statements, expressions, match arms, fields, field values and variants
enclosing the reference, all of which must hold. `#[cfg_attr(Q, cfg(P))]`
applies `cfg(P)` only where `Q` holds, so it counts as `any(not(Q), P)`; a
`cfg_attr` that applies no `cfg` makes nothing conditional. `cfg!(P)` is an
expression: both branches of `if cfg!(P)` are compiled, so a reference there
is asked. A file whose every module declaration is in code the target does
not compile, or in a file left out, is left out whole, under the condition of
a declaration.

rust-analyzer resolves paths in inactive items of the files it loads (not
method calls or field accesses, which need types, and nothing in a file whose
module declaration is inactive), so such a path used to add an edge: it is
now left out with the rest of that code. On this repository the four
references left out, method calls under `cfg(windows)`, were all unresolved
before, and no edge changed.

#### Relative paths in the syntax fallback

Without rust-analyzer, a path written from `crate`, `self` or `super` names
the longest measured module prefix of the path it denotes, whatever that
module is to the one writing it; an edge to an ancestor is an edge like any
other, and only an edge from a module to itself is dropped. Concretely:

- `super::Pair` in `balance::inventory` depends on `balance`, as
  `crate::balance::Pair` does, and `super::super::base()` in
  `nested::deep::leaf` on `nested`.
- An item of the crate root has no module prefix and is the root's:
  `crate::LIMIT`, or `super::LIMIT` in a top-level module, depends on
  `lib` (or `main`, or whichever file is the target's root). `self::checks`
  in the root depends on `checks`. `super` above the crate root names
  nothing.
- `super::` and `self::` count from the inline module they are written in:
  `use super::*` and `super::base()` in `mod inner { … }` of `nested` name
  `nested` itself, which is no edge. A name is read through the import of
  the module it is written in, or of the nearest enclosing module that
  imports it, never through one of a module nested in it, so an import in a
  file's inline `mod tests` does not reread the file's own code.
- A file mounted with `#[path]` counts from where it is mounted:
  `super::add_findings` in `src/sarif_reporting_tests.rs`, mounted as
  `sarif::reporting_tests`, depends on `sarif`.
- A glob of `crate`, `self` or `super` alone (`use super::*`) names no
  module, as the analyzer is not asked for it either; a glob of a module
  path (`use super::super::*`) depends on that module.

The resolved graph has the same edges, except where the named module
re-exports an item another module defines: the fallback depends on the
module the path names (`use super::InputSnapshot` in `measurement::output`
on `measurement`), the resolved graph on the defining one
(`measurement::snapshot`). Version 1 of the fallback skipped every prefix
that was the writing module or one of its ancestors when the path started
with `super::`, a rule from when a parent's `mod` declaration was itself a
dependency edge and every such path closed a parent-child cycle; it gave no
edge to a parent, none to the crate root, and read `super::` in an inline
module from the file's module. Correctness's reading of which modules a test
exercises still uses that rule.

Measured on a frozen copy of this repository (at the commit before version
2) without resolution against the resolved graph of the same copy, 1,128
dependency edges: the fallback found 703 of them before (62.3%), with 98
edges the resolved graph does not have, and finds 765 now (67.8%), with 103.
Of its 67 new edges, 62 are in the resolved graph; the other 5 depend on a
parent that re-exports what a child defines. Project code's mean locality
without resolution falls from 97.59 to 97.44 (95.84 resolved), inline tests'
from 99.32 to 98.79 (97.36). Resolved evidence is unchanged.

## Correctness and coverage

Correctness discovery uses configured roots and Cargo metadata for local
packages, integration tests, benches, examples, and explicit manifest targets.
Nested fixture crates are excluded unless configured or part of the current
workspace.

Test results attach through stable qualified identities, preventing duplicate
test names from receiving the wrong status. Compilation and command failures
remain separate from individual test results. Unsupported generated tests are
reported through confidence.

Coverage comes from `cargo-llvm-cov`. Correctness attribution accepts only fresh
coverage and records which modules have aggregate execution evidence; it does
not claim which test executed a line.

## Clone and escape-hatch analysis

Clone output separates four signals:

- `token`: normalized source windows;
- `ast`: non-trivial repeated function or method structure;
- `module-responsibility`: similar API, type, impl, and dependency footprints;
- `test-ast`: repeated non-trivial test bodies from Cargo test targets.

### Token clones (duplication model 3)

A token clone is a run of 50 tokens, inside function spans and over at least
three lines, that repeats; overlapping repeats coalesce into a group, and a
group needs a member spanning at least five lines. Windows compare by shape
and by the names that carry their meaning. An identifier keeps its spelling
when it is:

- right after `.`: a field or a method (`.name`, `.name(…)`), but not the end
  of a range such as `0..len`;
- a segment of a `::` path (`Kind::Text`, `std::fs::write`);
- the name before the `:` of an entry of a `{ }` list: a field of a struct
  literal, pattern or declaration (`name: value`), or a quoted key written the
  same way (`json!({"name": value})`).

Every other identifier becomes `ID`: local variables, parameters, closures,
bare function and macro names, and the names a declaration introduces, so a
copy with renamed locals is still found. Numbers become `LIT`; the words of
string and character literals and of comments are normalized and never kept
(except a quoted key as above); keywords and punctuation stay as written.

So `name: source.name.clone(),` five times over and `id: input.id.clone(),`
five times over are no longer one clone, nor are two builder chains calling
different methods, two `json!` objects with different keys, or two matches over
different enums. Model 2 normalized every identifier and reported such runs as
clones of each other: on this repository at the time, 37 of its 47 project
token clone groups were field lists, key lists, variant tables or other
look-alikes. Two lists of string literals that differ only in their strings
still match, as literals always have. The window, the minimum span and the
declaration filter are unchanged.

AST hashing normalizes names and literals while preserving operators, calls,
and type structure. Minimum-size thresholds suppress trivial wrappers.
Module-responsibility matches are coarse design signals, not proof that modules
should be merged.

Escape-hatch extraction is syntax-backed and keeps raw counts separate from
scores. Clippy suppressions are not scored again as generic lint suppressions.
New raw-memory and pointer-provenance APIs remain visible as unscored evidence
until calibration supports a weight change.

## Behavioral and contextual evidence

Optional verification can run cargo-mutants, repeated tests, fuzz targets,
sanitizers, and Miri. Each gate records its command and distinguishes disabled,
unavailable, failed, and timed-out states. These gates add reachability evidence;
they do not prove soundness or defect freedom.

Separate commands preserve evidence that does not belong in static quality
scores:

- `performance` captures Criterion estimates and benchmark deltas;
- `outcomes` separates reviewed labels from commit-message inference;
- `telemetry` records normalized production signals and freshness;
- `validate` measures ranking association against outcome labels.

Changed-code review records diff hunks and executable changed-line coverage when
fresh coverage exists. Missing or stale coverage remains explicit.

## Risk calibration

Raw facts and derived risk stay separate. The current model lives in
`src/risk_model.rs`, is documented in [Risk Model v4](risk-model-v4.md), and is
identified in `map.json`.

Scored tools identify their model and calibration with `risk_model_id`,
`risk_model_version`, and `risk_calibration`. Shared calibrations cover
hotspots, clone engines, escape hatches, type health, locality, and leverage.

Version 4 uses compiler-assisted dependency identity and retains positioned,
per-edge fallback provenance. The proposed version 5 remains deferred until
held-out validation supports incorporating newer correctness, architecture,
test-quality, clone, and entropy evidence.

## Portability and fixtures

Correctness and map classification use generic Rust rules rather than
project-specific taxonomy. Golden fixtures cover parsing, identity, confidence,
test discovery, fallback behavior, and Rust 1.95 syntax. The fixture and
envelope snapshots make these contracts executable and harder to regress.
