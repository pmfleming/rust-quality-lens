# Run history

`runs.db` is a local record of every rqlens run: what the lens did, what it
told the project, and what the project looked like each time. It exists so the
lens's own performance and the effectiveness of its recommendations can be
reviewed later. It is a reference record only.

## Decisions

- **Never gates.** `check`, `enforce` and `adoption` judge current evidence in
  `lens.db` alone. Nothing reads `runs.db` to pass or fail a project.
- **Starts when recording starts.** A project's "before" is its first recorded
  run. Older states are not backfilled.
- **One database per machine**, at `$XDG_STATE_HOME/rqlens/runs.db`
  (normally `~/.local/state/rqlens/runs.db`). TursoBench's default discovery
  searches `$XDG_STATE_HOME`, so the file appears there without setup.
  Merging databases across machines is out of scope.
- **Schema changes:** a new table or a new nullable column is applied in
  place. Any other change moves the old file to the system temporary folder
  and starts a fresh database. There is no migration code, and compatibility
  is given up rather than adding complexity.
- **Separate from evidence.** `lens.db` holds current evidence only and is
  recreated whenever its schema changes; `runs.db` is append-mostly history
  and lives outside `target/`, so `cargo clean` does not remove it.

## Panels

A project's findings are followed under one key: the repository and the
project's directory in it. Configurations with different `project_root`s are
therefore already separate histories, but several configurations over one
`project_root`, each with its own `source_roots`, share one: a complete run of
one part takes the others' findings as gone and records them as resolved
(usually `config-changed`).

Give each such configuration a panel, the name of the part it measures:

```toml
source_roots = ["daemons/bt/src"]
output_dir = "target/analysis/bt"

[runs]
panel = "bt"
```

Each panel is a `project` row of its own, with the name in `project.panel`,
so a run resolves only its own panel's findings, and `run`, `finding` and
every review view (which carry `project_id`) can be read per panel:

```bash
rqlens runs report --project . --panel bt
rqlens runs query "SELECT f.path, f.line, f.rule_id FROM finding f \
  JOIN project p USING (project_id) WHERE p.panel = 'bt' AND f.status = 'open'"
```

- Without `panel` nothing changes: the key is the same as before panels
  existed, and `--project` alone selects the runs without a panel.
- Renaming a panel starts a new history, as moving a project does.
- `finding.scope` is something else: production or test code.
- A panel names a history, not a store. `lens.db` holds only the last
  measurement, so give each panel its own `output_dir`.

## What is recorded

Typed STRICT tables with declared primary and foreign keys, so TursoBench's
relationship view shows how they connect. Every run is kept except an
`rqlens query` that succeeds: it only reads evidence, and such queries
outnumbered all other runs. A failed query is kept, since it shows a table or
column someone expected; an unknown name in `rqlens query` or
`rqlens runs query` points at where the schema is listed. `rqlens runs query` reads them with
SQL; column comments live on the row structs in `src/runs/schema.rs`.

| Table | One row per |
|---|---|
| `project` | project, keyed by the repository's first root commit plus the project's directory in it (the canonical path outside Git), so clones and worktrees share a key; each [panel](#panels) is a row of its own, named in `panel` |
| `run` | invocation: command, arguments, revision, dirty flag, rqlens version and build, duration, `status` (`running` until it ends; `abandoned` once a later run or `rqlens runs` on the same host finds its process gone, for example after it was killed; checked on Unix only), error, and `unaccounted_ms`: the part of the duration that no phase, tool or child command covered |
| `run_tool` | tool publication: whether its evidence transaction committed (`published`), completeness, duration under `measure`, row count and a digest of the published rows, plus `source_digest`: the measured source files by project-relative path and content. It is equal for the same code whatever the checkout, commit or uncommitted state, so it tells two dirty runs at one revision apart and matches a dirty run with the commit that later recorded its code |
| `run_gap` | reason a publication was partial |
| `run_metric` | project-level metric from a committed publication: findings by severity, SLOC, scores, coverage, duplication, checks, tests and more |
| `run_module` | source file per run: hotspot measurements and line coverage |
| `run_policy` | `check` or `enforce` outcome |
| `run_limit` | metric limit judged per class of code (`project`, `inline_tests`, `external_tests`) by `check`, `enforce` or `verify`: status, warning and blocking values, observed value, subjects beyond the warning value and how many of them block, and the worst; for a mean locality that [shared modules](limits.md#shared-modules) raised, the `measured` mean, the `shared_modules` accepted and the points `excused` (empty otherwise) |
| `run_capability` | adoption capability state per run |
| `run_phase` | internal step, listed below, with the tool `measure` was producing and when it started (`started_ms` after the run did) |
| `run_command` | child process: program, arguments, status, exit code, duration, when it started |
| `run_test_binary` | test binary a `cargo test` (`build` `plain`) or `cargo llvm-cov` (`instrumented`) child process ran, keyed by that command's `ordinal`: its Cargo target (the executable's name without the hash), `kind` (`unittests` or `tests`), source file, libtest's result and counts, and its wall time as libtest measured it (below) |
| `run_input_change` | quality input file found added, removed or modified while the run measured, with the check that found it (at most twenty per run; the error counts the rest) |
| `finding` | finding per project, followed by its lens identity from first report to resolution, with its `scope` (`production` or `test`) and whether policy counts it (`policy_selected`; advisory findings such as `unwrap` in test code do not count) |
| `finding_event` | `opened`, `resolved`, `reopened` or `severity-changed`, at most one per finding and run |
| `outcome`, `outcome_file` | defect, revert and security commits `rqlens outcomes` found, and the Rust files each touched |

Each committed publication's findings update `finding`. A practice check
that could not run (`unavailable` or `timed-out`, usually because its tool is
not installed) still fails policy in `lens.db`, but run history keeps it only
as its publication's gap; otherwise installing the tool would look like a fix.
A finding resolves
when a publication of its tool measured the finding's file fully and stops
reporting it. A complete publication measured every file. A partial one
measured every file except those its gaps name (`path: reason` or
`path:line: reason`), so a gap is taken to affect only its own file. If any gap
names no file, the publication resolves nothing, and neither does a partial
one that recorded no gaps. Findings without a file resolve only in a complete
publication. The resolution records the likely reason, in this order of
precedence:

| Resolution | Meaning |
|---|---|
| `removed` | its file no longer exists |
| `lens-changed` | a different rqlens build ran; not credited to the project |
| `config-changed` | the project's settings changed; not credited to the project. Settings exclude the checkout's location and the evidence directory, so a copy measured with otherwise equal settings is not a change. They include the lens configuration, the compilation environment and compilation configuration files inside the project, but not those outside it, such as `~/.cargo/config.toml` |
| `fixed` | its file's contents changed |
| `other-change` | none of the above: for example a fix in another file, or a flaky finding |

Row digests skip `measured_at`, `generated_at` and `duration_ms`, the
execution provenance `contracts/determinism.md` allows to differ.

### Phases

Phases nest and may overlap (helper processes run in parallel), so their
durations do not add up to the run's; `run.unaccounted_ms` counts the time no
phase, tool or child command covered.

| Phase | Detail | What it times |
|---|---|---|
| `config` | | loading the configuration, including Cargo metadata |
| `fingerprint` | | the input snapshot a measurement starts from |
| `fingerprint-recheck` | who asked | every later fingerprint computation: `before publishing <tools>` (the mandatory check before `measure` publishes a group of tools: each tool that executes the project alone, consecutive static tools together), `before publishing` (the check that ends a `measure` whose last tool was reused, and the one check of other publications), `before coverage` and `after coverage`, `before the test run` and `after the test run` (correctness-run), `before the practices test run` and `after the practices test run`, `evidence` (reading current evidence in `check`, `enforce` and `sarif`; `verify` and `adoption` judge it against their snapshot instead), `testing policy subject`, `semantic cache write, sources only` (a semantic identity miss, before storing its result) |
| `helper-stamp` | helper: `current` or `build` | whether a bundled helper's stamp shows it built from its current inputs, so Cargo need not be asked |
| `helper-build` | helper | `cargo build` of a fact helper whose stamp is missing or stale, or of a configured `rust.helper_manifest` |
| `source-facts` | files | the source fact pass: helper processes, decoding, annotation |
| `observation-reused` | the command | a tool used the observation of an identical command an earlier tool in the same process ran on the same inputs, such as the `cargo test` practices ran, instead of starting it again |
| `observation-from-coverage` | the coverage command | `correctness-run` took its per-test statuses from the passed `cargo llvm-cov` run of coverage in the same run instead of starting `cargo test` |
| `observation-stored` | when and in which run the stored observation was made | a tool used a passed `cargo test` observation an earlier command stored on the same inputs (`docs/evidence-pipeline.md`) instead of executing the suite; no command is recorded for it |
| `evidence-reused` | when the reused evidence was measured | `measure` left the tool's evidence as it was, because it is current (`docs/evidence-pipeline.md`); the tool has no `run_tool` row in that run, since nothing was published |
| `helper-decode` | helper | decoding one helper process's JSON output |
| `facts-annotate` | files | Cargo target metadata and documentation scopes of one file set |
| `semantic-identity` | cache hit or miss | identity resolution, including the two below |
| `semantic-load` | `ready` or `unavailable` | starting rust-analyzer until the project is loaded |
| `semantic-queries` | requests sent, how many timed out, how many were skipped at the deadline | the definition requests, up to 64 waiting for their responses at once |
| `publish` | rows | writing one tool's rows, separate from producing them |
| `history-capture` | | reading back what a publication wrote, for run history |
| `evidence-lock-wait`, `evidence-commit` | | waiting for and committing an evidence transaction; `measure` has one per publication group, plus one to decide which tools to produce |
| `evidence-checkpoint` | after a commit: `busy` when another process kept the log; on open: `on open: <size>` for the log an earlier process left, `on open: busy` when it was kept | copying `lens.db-wal` into `lens.db` and truncating it, after a commit or on open (`docs/evidence-pipeline.md`, "The store's write-ahead log") |
| `evidence-read` | how many reads (`N steps`) | every read of current evidence (`check`, `enforce`, `verify`, `adoption`, `sarif`), summed into one phase per tool; it has no single start |
| `history-write` | | the wait at exit for run history to be written; it follows the run's duration |

## Reviewing

`rqlens runs report` prints two sections, each built on a view TursoBench
also shows. `--project <dir>` narrows every view to one project.

| View | Question |
|---|---|
| `review_failures` | Which runs failed, panicked or were abandoned? |
| `review_nondeterminism` | Did a deterministic tool publish different rows for the same inputs, configuration and build? |
| `review_gap_kinds`, `review_gaps` | Which gaps keep making publications partial, per tool and kind, and each one? |
| `review_tool_time`, `review_phase_time`, `review_command_time` | Where does the time go, per rqlens version? |
| `review_test_binary_time` | Which test binaries make the test suite slow, per project, build and target? |
| `review_unaccounted` | How much of each command's time does no phase, tool or child command explain? Grouped by command and its first argument, such as `runs report`; for `measure`, by every tool as typed, such as `measure hotspots` or `measure locality map` |
| `review_input_changes` | Which input files changed during measurements, and how often? A path that keeps changing, or appears during a test or coverage run, is likely written by the measured project itself |
| `review_repeated_work` | Which deterministic tools were rerun on unchanged inputs? |
| `review_rules` | Per rule: how many findings are open (all, and those policy counts), fixed, removed, explained by lens or configuration changes, or reopened, and how long fixes took |
| `review_open_findings` | Which recommendations have stood longest? The report lists only those policy counts |
| `review_trajectory` | How did each project's metrics move from their first recorded value? |
| `review_outcomes` | Did defect, revert and security commits touch files the lens had flagged beforehand, compared with how many files are flagged now? |

### Test binary times

Stable libtest prints no time per test, but one `test result: … finished in
<seconds>s` line per test binary on standard output, and Cargo prints
`Running <source> (<executable>)` on standard error before it starts each
binary (`Running unittests …` for a library's or binary's own tests), then
`Doc-tests <crate>` before each crate's doc-tests, which come after every
binary. The streams are captured apart, so the k-th `Running` header is
paired with the k-th result line. Nothing is recorded for a command whose
pairing is ambiguous: fewer result lines than headers (a binary crashed or
has no libtest harness), more without doc-tests, fewer left over than
doc-test runs, a doc-test status line among the binaries' results, or
truncated output. Doc-tests themselves are not recorded (a merged doc-test
run prints more than one result line). A reused test observation executed
nothing and records nothing. `test_case.last_duration` stays empty: no time
per test is invented.

The report ends with the blocking rules that have never reported a finding.
A silent rule may simply be satisfied; it is a prompt to check that it can
fire.

`rqlens runs prune --older-than-days <n>` deletes phases, commands, test
binaries, gaps, input changes and per-file state of older runs. Runs, publications, metrics, findings and
outcomes stay, so trends and effectiveness survive pruning.

## First review (2026-11-26)

Recording started on rust-quality-lens itself with its usual gate sequence:
`measure all` twice, `verify`, `check`, `adoption`, `outcomes` and two
`measure hotspots`. Eight runs left 460 KB.

What the history showed about the lens:

| Observation | Evidence |
|---|---|
| The test suite runs three times per `verify` plus `measure all` | `cargo test` 4 runs averaging 138 s (correctness-run and practices) and `cargo llvm-cov` 4 runs averaging 123 s (coverage): about 8 of 12 minutes |
| Every process checks the `rust_facts` helper build | `helper-build` averages 3.2 s per process even when nothing changed; source-fact extraction averages 9.6 s for 185 files |
| `measure all` recomputes deterministic tools on unchanged inputs | `review_repeated_work`: hotspots three repeats (8.7 s), clones 4.5 s, map 1.8 s |
| Deterministic tools were deterministic | `review_nondeterminism` empty across the two full measurements |
| The semantic identity cache works | one miss at 16.1 s, one hit at 0.5 s |
| Toolchain and Git probes repeat | 79 `git rev-parse` and 26 `rustc --version` calls, each 10 to 20 ms |
| Partial evidence is dominated by two kinds | module-cohesion `missing` (86 distinct macro-body and receiver gaps) and type-health `unsupported` (26) |

What the review changed in run history itself:

- Gaps are summarised per tool and kind (`review_gap_kinds`), since one row
  per gap detail repeated instead of summarising.
- Gap details and child-command programs drop the project root and cache
  paths, and path arguments group as `(path)`, so the same gap or helper call
  compares equal across runs and clones.
- The trajectory section shows only metrics that moved.
- The list of silent rules leaves out practice checks and design reviews,
  which pass without reporting a finding.

Recommendation effectiveness needs time: all 32 findings are open on the
first day, and no defect commit has landed since recording began.

## Limits

- A read-only TursoBench session opened while no rqlens process has the file
  open blocks writers. rqlens waits three seconds, warns and records nothing
  for that run. Open the database read-write in TursoBench instead.
- An incompatible schema change moves the file aside while other rqlens
  processes may still have it open; their remaining writes go to the moved
  copy.
- Identities change when a flagged line is edited or its file renamed, which
  appears as a resolution (`fixed` or `removed`) plus a new finding.
- `fixed` means the file changed, not that the change was made in response to
  the finding.
- Resolving file by file assumes that a gap affects only the file it names. A
  finding hidden by a gap in another file, for example an item made public
  through an unexpanded macro elsewhere, is recorded as resolved
  (`other-change`, or `fixed` if its own file changed too).
- `runs.db-wal`, Turso's write-ahead log, is never emptied when a command
  ends (the `turso` crate does not close connections, which is when Turso
  would; see `docs/evidence-pipeline.md`, "The store's write-ahead log").
  Every command commits several times, so Turso starts the log over within
  the run and it stays at a few MB: between 24 KB and 3.9 MB whenever it
  was checked on a machine with about 600 recorded runs. Opening run history
  truncates a log longer than 64 MiB, which would mean something else kept
  it growing, and warns or fails as `lens.db` does when it cannot.

## Spike results (Turso 0.8.3)

Run on 2026-11-26 against disposable files.

| Question | Result |
|---|---|
| STRICT tables with TEXT and composite primary keys | Work |
| Declared foreign keys, single and composite | Enforced, but only after `PRAGMA foreign_keys = ON` on each connection |
| `ALTER TABLE ... ADD COLUMN` on a STRICT table, with and without `CHECK` | Works |
| `sqlite_schema.sql` after `ADD COLUMN` | Rewritten by the engine (spacing and quoting change), so it cannot be compared with generated DDL; the store keeps its own copy of each table's DDL |
| `INSERT ... ON CONFLICT DO UPDATE`, `INSERT OR IGNORE`, `RETURNING` | Work |
| Views with joins, `GROUP BY`/`HAVING COUNT(DISTINCT)`, correlated subqueries | Work |
| CTEs, recursive CTEs, `ROW_NUMBER`/`LAG`, `julianday`, `group_concat`, `instr` | Work |
| `ATTACH` | Rejected unless an experimental flag is set; run history therefore reads `lens.db` rows in-process instead of joining across files |
| Eight processes appending 100 single-row transactions each | All 800 rows arrive in 1.5 s with a reader running throughout; no lost writes |
| A read while another process holds `BEGIN IMMEDIATE` | Not blocked; a second writer gets "database is locked" after its busy timeout |
| Moving the file aside while closed | The moved file stays readable; a fresh file starts empty |

TursoBench, driven through its own session code (`tursobench-db`):

| Order | Result |
|---|---|
| TursoBench opens **read-write** first, then rqlens writes | TursoBench joins shared WAL; the rqlens write succeeds in about 5 ms |
| rqlens is connected first, then TursoBench opens read-only | Shared WAL (covered by TursoBench's own suite) |
| TursoBench opens **read-only** first, with no writer connected | TursoBench reserves the file ("Read only · writers blocked"). The rqlens open blocks inside the engine with no timeout until TursoBench closes |

The last row decides the recorder's shape: it writes from its own thread, the
command only waits a bounded time for it at exit, and an open that never
completes becomes a warning naming the cause instead of a hung command.
Open `runs.db` read-write in TursoBench to keep recording while it is open.

### Finding identity churn

Findings carry `source-anchor-v1` identities: a hash of the rule, the path and
the whitespace-normalised text of the flagged line, plus an occurrence
counter. Identities survive line shifts. They change when the flagged line's
text is edited, the file is renamed, or an identical earlier occurrence is
added, and each such change appears in run history as a resolution plus a new
finding.

To measure how often that happens, the current binary measured pairs of
commits five apart in fresh clones of two repositories, running
reliability, escape-hatches, test-quality and api-health. A churned identity
is a finding with the same rule, path and message on both sides but a
different ID.

| Repository | Pairs | Rust files changed per pair | Findings | Churned identities |
|---|---|---|---|---|
| bar-daemon | 3 | 11 to 24 | 26 | 0 |
| rust-quality-lens | 3 | 6 to 22 | 33 | 0 |

One further bar-daemon pair spans a 231-file rewrite and goes from 1,825
findings to 26; none of those resolutions is a churned identity either.
Churn is too rare to justify a fuzzier identity, so run history uses the
lens's finding ID as is.

The same campaign also showed why run history is worth having. One
rust-quality-lens commit measured 3 findings in one pair and 33 in the next.
Reliability and test-quality had produced nothing in the first measurement,
and the script discarded their errors. Three repeat measurements of that
commit gave 33 each time. Failed and partial runs like this are what
`run.status`, `run_tool.complete` and `run_gap` record.
