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

## What is recorded

Typed STRICT tables with declared primary and foreign keys, so TursoBench's
relationship view shows how they connect.

| Group | Tables |
|---|---|
| Identity | `project`, `run` |
| The lens's performance | `run_tool`, `run_gap`, `run_phase`, `run_command` |
| The project's state | `run_metric`, `run_module`, `run_policy` |
| Recommendations | `finding`, `finding_event`, `run_capability`, `outcome`, `outcome_module` |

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
