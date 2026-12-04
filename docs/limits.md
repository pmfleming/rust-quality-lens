# Metric limits

rqlens holds every project to a standard set of metric limits. A project may
override any of them in `[limits]` in `rqlens.toml`, and is expected to
tighten them over time. Loosening a limit is allowed, but it is never silent.

## The standard

| Limit | Standard | Strength | Applies to |
|---|---|---|---|
| `max_function_hotspot_score` | 70 | strong | each function's calibrated hotspot score |
| `max_function_cyclomatic_complexity` | 20 | strong | each function |
| `max_function_cognitive_complexity` | 11 | strong | each function |
| `max_function_halstead_effort` | 100,000 | strong | each function |
| `soft_max_function_halstead_effort` | 50,000 | soft | each function |
| `max_file_source_lines` | 1,000 | strong | nonblank lines of each measured Rust file |
| `soft_max_file_source_lines` | 600 | soft | nonblank lines of each measured Rust file |
| `max_duplication_percent` | 16.14 | strong | share of nonblank lines in token clones |
| `max_ast_clone_groups` | 0 | strong | syntax-tree clone groups in the project |
| `min_mean_module_locality_score` | 97 | strong | mean dependency locality of all modules |
| `soft_min_module_locality_score` | 97 | soft | each module's dependency locality |

Every limit is size-independent, so the same standard suits small and large
projects.

## Strong and soft limits

- **Strong** limits fail `rqlens enforce` and `rqlens check --fail-on limits`.
  `rqlens verify` and a plain `check` report them as warnings.
- **Soft** limits only ever warn.

File size and locality pull against each other: splitting a file into
submodules gives its users more modules to depend on. Between 600 and 1,000
lines, locality decides: split only where it keeps dependencies local, and
accept the file-size warning otherwise. At 1,000 lines file size wins and
fails the gate. Going beyond it needs a strong reason, recorded by raising
`max_file_source_lines` in `[limits]`, which warns on every run.

A gated strong limit also needs current `hotspots`, `clones` and `locality`
evidence; missing or stale evidence fails the gate rather than passing it.
`rqlens.toml` is a measured input, so after editing `[limits]` measure again
before checking.

## Overriding a limit

```toml
[limits]
max_file_source_lines = 800        # tighter than the standard
min_mean_module_locality_score = 98
```

Keys not set keep the standard. Unknown keys and values outside the valid
range (negative numbers, percentages or scores above 100) are rejected when
the config loads.

## Softening warns

A limit is *softened* when its value is looser than:

- the **standard**, for as long as it stays looser; or
- the same limit in the config's **previous commit**: `HEAD` while
  `rqlens.toml` has uncommitted changes, otherwise `HEAD~1` (in CI on a merge
  commit, the base branch). A config that did not exist in that commit is
  compared with the standard.

`verify`, `check` and `enforce` print one warning per softened limit, for
example:

```text
limits: max_file_source_lines softened to 1200, looser than the standard 1000 and 900 at HEAD~1
```

Softening never fails a command by itself. The comparison is skipped, with
the reason in the report, when the config is not in Git or the previous
commit is unavailable (for example a shallow clone).

## In the report

`rqlens check` adds these keys to its JSON report:

- `metric_limits.evaluations`: each limit's standard, configured and
  effective value, status (`passed`, `exceeded` or `incomplete`), the worst
  observed value and every function, file or module beyond it, worst first;
- `metric_limits.softened` and `metric_limits.previous_commit`: softened
  limits and the commit compared with;
- `limit_warnings`: the lines printed on stderr.
