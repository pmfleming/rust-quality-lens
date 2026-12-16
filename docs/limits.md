# Metric limits

rqlens holds every project to a standard set of metric limits. A project may
override any of them in `[limits]` in `rqlens.toml`, and is expected to
tighten them over time. Loosening a limit is allowed, but it is never silent.

## Test code is judged separately

rqlens blocks on project code that does not meet the standard. Test code is
judged on its own, more lenient terms: it warns above the standard, so test
debt stays visible on every run, and blocks only far beyond it, so a
project need not stop measuring its tests to pass its gates.

Every measured function, file, module and clone belongs to one of three
classes, on a sliding scale from strictest to most lenient:

| Class | What it is | Above the standard | Blocks `enforce` and `check --fail-on limits` |
|---|---|---|---|
| Project code | everything that is not test code | blocks | at the standard |
| Inline tests | code a library or binary target compiles only under test: `#[test]` functions, `#[cfg(test)]` modules and items, and files mounted by `#[cfg(test)] mod tests;` | warns | at 1.5 times the standard for the per-function limits |
| External tests | Cargo test, bench and example targets: `tests/` with its support modules, `benches/`, `examples/` | warns | never, except the file-size limit |

How code is classified:

- **Per function, not per file.** A project file that holds a `#[cfg(test)]
  mod tests { ... }` is project code, but the functions inside that module are
  inline tests.
- **Only test builds compile it.** An item is test-only when it has a test
  attribute (`#[test]`, `#[tokio::test]`, `#[rstest]`, `#[test_case]`,
  `#[wasm_bindgen_test]`, `#[quickcheck]`) or a `#[cfg]` that requires
  `test`, such as `#[cfg(test)]` or `#[cfg(all(test, unix))]`. Anything a
  build without `test` can compile is project code:
  `#[cfg(any(test, feature = "x"))]`, `#[cfg(not(test))]`, and a module named
  `tests` without `#[cfg(test)]`. Helpers inside a test-only module are test
  code even when they are not `#[test]` functions.
- **Files.** A file is an inline test when it is `#![cfg(test)]` or every
  module declaration that mounts it is test-only or lies in an inline-test
  file. It is an external test when it is a Cargo test, bench or example
  target, lies in its package's `tests/`, `benches/` or `examples/`
  directory, or is mounted only by external-test files. A file that mixes
  project code and an inline test module is judged as one project file.
- **The strict class is the default.** A file whose class cannot be
  established (not mounted by any measured file, no Cargo target, unreadable)
  is project code, and so is a file mounted both by project code and by a
  test.
- **Macros.** Functions a macro generates (for example inside `proptest!`)
  are not measured as functions, so they are not judged. Attribute macros
  that generate test functions classify the function they annotate as a test.

The class is stored with the evidence the limits read (`code_class` on
`function_hotspot`, `module_hotspot`, `halstead`, `clone_group`,
`clone_instance` and `locality`, and the `clone_class_summary` table), so
`check` judges stored evidence.

## The standard

| Limit | Standard | Strength | Applies to | Inline tests | External tests |
|---|---|---|---|---|---|
| `max_function_hotspot_score` | 70 | strong | each function's calibrated hotspot score | warn above 70, block above 105 | warn above 70 |
| `max_function_cyclomatic_complexity` | 20 | strong | each function | warn above 20, block above 30 | warn above 20 |
| `max_function_cognitive_complexity` | 11 | strong | each function | warn above 11, block above 16 | warn above 11 |
| `max_function_halstead_effort` | 100,000 | strong | each function | warn above 100,000, block above 150,000 | warn above 100,000 |
| `soft_max_function_halstead_effort` | 50,000 | soft | each function | warn above 50,000 | warn above 50,000 |
| `max_file_source_lines` | 1,000 | strong | nonblank lines of each measured Rust file, per file's class | block above 1,000 | block above 1,000 |
| `soft_max_file_source_lines` | 600 | soft | nonblank lines of each measured Rust file, per file's class | warn above 600 | warn above 600 |
| `max_duplication_percent` | 16.14 | strong | share of the class's nonblank lines in token clones | warn above 16.14 | warn above 16.14 |
| `max_ast_clone_groups` | 0 | strong | syntax-tree clone groups of the class | warn above 0 | warn above 0 |
| `min_mean_module_locality_score` | 97 | strong | mean dependency locality of the class's modules | warn below 97 | warn below 97 |
| `soft_min_module_locality_score` | 97 | soft | each module's dependency locality | warn below 97 | warn below 97 |

The "Standard" column is project code's. Every limit is size-independent, so
the same standard suits small and large projects.

The inline-test blocking values are 1.5 times the standard. The hotspot score
is not capped at 100: it grows linearly with branch, path and nesting pressure,
so 1.5 times 70 (105) keeps the same proportion as the complexity limits.
Cognitive complexity is a whole number, so 1.5 times 11 blocks above 16.

The project-wide limits are computed per class:

- **Duplication:** each nonblank line in a token clone counts for the class of
  the code it lies in (the file's class, or inline tests inside a test-only
  item of a project file), over that class's nonblank source lines. The three
  classes' counts add up to the overall `clone_summary`. The 16.14% standard
  was calibrated under duplication model 2, which normalized every identifier
  and so also counted field lists, key lists and match arms of the same shape
  as clones. Model 3 compares fields, methods, paths and keys by name
  ([token clones](measurement-upgrades.md#token-clones-duplication-model-3)),
  which lowers duplication on every project, so the unchanged limit is now
  easier to meet; on this repository project-code duplication fell from 1.47%
  to 0.33%. Whether to recalibrate it is open.
- **Syntax-tree clone groups:** a group with any member in project code is
  project code; otherwise it takes the strictest class among its members,
  inline tests before external tests. A member counts as project code unless
  all its lines lie in test code.
- **Mean module locality:** the mean over the class's modules (files). Each
  module's own score is computed over the whole dependency graph as before;
  only the mean is split, so test modules no longer raise or lower project
  code's mean. The standard of 97 was set under dependency graph model 1,
  which missed calls through imported names, references to modules whose
  file starts with `use`, paths inside macro arguments, and method calls and
  field accesses. Graph model 2
  ([dependency edges](measurement-upgrades.md#dependency-edges-graph-model-2))
  sees them, so modules have more dependencies and locality is lower on
  every project for the same code; on this repository project code's mean
  fell from 97.06 to 95.81, below the standard. The limit is unchanged;
  whether to recalibrate it is open.

## Strong and soft limits

- **Strong** limits fail `rqlens enforce` and `rqlens check --fail-on limits`
  where the class's blocking value is exceeded. `rqlens verify` and a plain
  `check` report them as warnings.
- **Soft** limits only ever warn, for every class.

File size and locality pull against each other: splitting a file into
submodules gives its users more modules to depend on. Between 600 and 1,000
lines, locality decides: split only where it keeps dependencies local, and
accept the file-size warning otherwise. At 1,000 lines file size wins and
fails the gate, test files included. Going beyond it needs a strong reason,
recorded by raising `max_file_source_lines` in `[limits]`, which warns on
every run.

A gated strong limit also needs current `hotspots`, `clones` and `locality`
evidence; missing or stale evidence fails the gate rather than passing it.
`rqlens.toml` is a measured input, so after editing `[limits]` measure again
before checking.

## Overriding a limit

```toml
[limits]
max_file_source_lines = 800        # project code, tighter than the standard
min_mean_module_locality_score = 98

[limits.inline_tests]
max_function_cognitive_complexity = 11   # inline tests as strict as project code

[limits.external_tests]
max_function_cyclomatic_complexity = 30  # external tests now block above 30
```

The keys of `[limits]` are project code's limits, as before.
`[limits.inline_tests]` and `[limits.external_tests]` take the same keys for
those classes. For a strong limit, a class's value is where that class blocks;
above the standard it still warns, unless its value is stricter, in which
case it warns and blocks there. For a soft limit, a class's value is where it
warns. Keys not set keep their class's standard. Unknown keys and tables and
values outside the valid range (negative numbers, percentages or scores above
100) are rejected when the config loads.

## Softening warns

A limit is *softened* when its value for a class is looser than:

- that class's **standard**, for as long as it stays looser; or
- the same limit and class in the config's **previous commit**: `HEAD` while
  `rqlens.toml` has uncommitted changes, otherwise `HEAD~1` (in CI on a merge
  commit, the base branch). A config that did not exist in that commit is
  compared with the standard.

A class that never blocks on a limit is looser than any value, so removing a
blocking value set before warns. Setting a test class stricter than its
standard is not softening. `verify`, `check` and `enforce` print one warning
per softened limit and class, for example:

```text
limits: max_file_source_lines (project code) softened to 1200, looser than the standard 1000 and 900 at HEAD~1
limits: max_function_cognitive_complexity (inline tests) softened to 20, looser than the standard 16
```

Softening never fails a command by itself. The comparison is skipped, with
the reason in the report, when the config is not in Git or the previous
commit is unavailable (for example a shallow clone).

## Warnings on every run

`verify`, `check` and `enforce` print one line per limit and class beyond it,
with the count and the worst offender, blocking ones first:

```text
limits: max_function_cognitive_complexity (project code, strong, at most 11): functions beyond it: 2; worst src/a.rs:10 a::run at 14
limits: max_function_cognitive_complexity (inline tests, warns above 11, blocks above 16): functions beyond it: 5, 1 of them blocking; worst src/a/tests.rs:40 a::tests::big at 18
limits: soft_max_function_halstead_effort (external tests, soft, at most 50000): functions beyond it: 6; worst tests/support/evidence.rs evidence::practices at 99078.88
```

## In the report

`rqlens check` adds these keys to its JSON report:

- `metric_limits.evaluations`: one per limit and class. Each has the
  `limit`, the `class` (`project`, `inline_tests` or `external_tests`), its
  `standard` and `configured` and effective `value` for that class (`null`
  when the class never blocks on it), the `warning_value` beyond which
  subjects are reported, the `blocking_value` beyond which they fail the gate
  (`null` when none do), the `status` (`passed`, `exceeded` or
  `incomplete`), the worst `observed` value, every function, file or module
  beyond the warning value worst first with whether it `blocks`, and how many
  do (`blocking`). Project-wide values name their class as the subject
  (`project` for project code, as before).
- `metric_limits.blocking`: per limit and class that fails the gate, how many
  subjects block and the worst, or why it could not be judged;
- `metric_limits.warning`: per limit and class, how many subjects only warn
  and the worst;
- `metric_limits.softened` (each with its `class`) and
  `metric_limits.previous_commit`: softened limits and the commit compared
  with;
- `limit_warnings`: the lines printed on stderr.

Compared with earlier versions, `evaluations` has three entries per limit
instead of one; the project-code entry keeps the earlier fields and meaning,
and `standard` and `value` are `null` only on test-class entries that never
block. Run history keeps each evaluation in `run_limit`
([run history](run-history.md)).
