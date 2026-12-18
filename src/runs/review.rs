//! Reviewing run history: views over the recorded runs, kept in `runs.db`
//! so TursoBench shows them too, and `rqlens runs report`, which prints
//! them. Every view carries `project_id` and `project`, so a review can be
//! narrowed to one project.
use anyhow::Result;
use std::collections::BTreeSet;
use turso::Value;

use super::store::{Derived, RunStore};

const fn view(name: &'static str, sql: &'static str) -> Derived {
    Derived {
        kind: "view",
        name,
        sql,
    }
}

/// Both determinism views compare only complete, published publications of
/// deterministic tools: the static producers whose rows must not change for
/// unchanged inputs (`contracts/determinism.md`).
pub(super) const VIEWS: &[Derived] = &[
    view(
        "review_nondeterminism",
        "CREATE VIEW review_nondeterminism AS \
         SELECT t.project_id, p.name AS project, t.tool, COUNT(*) AS publications, \
         COUNT(DISTINCT t.rows_digest) AS distinct_results, MIN(r.started_at) AS first_seen, \
         MAX(r.started_at) AS last_seen \
         FROM run_tool t JOIN run r ON r.run_id = t.run_id \
         LEFT JOIN project p ON p.project_id = t.project_id \
         WHERE t.deterministic = 1 AND t.published = 1 AND t.complete = 1 AND t.input_digest IS NOT NULL \
         GROUP BY t.project_id, t.tool, t.input_digest, t.config_digest, r.rqlens_build \
         HAVING COUNT(DISTINCT t.rows_digest) > 1",
    ),
    view(
        "review_repeated_work",
        "CREATE VIEW review_repeated_work AS \
         SELECT t.project_id, p.name AS project, t.tool, COUNT(*) - 1 AS repeats, \
         SUM(t.duration_ms) - MIN(t.duration_ms) AS repeated_ms, MAX(r.started_at) AS last_seen \
         FROM run_tool t JOIN run r ON r.run_id = t.run_id \
         LEFT JOIN project p ON p.project_id = t.project_id \
         WHERE t.deterministic = 1 AND t.published = 1 AND t.complete = 1 AND t.input_digest IS NOT NULL \
         AND t.duration_ms IS NOT NULL \
         GROUP BY t.project_id, t.tool, t.input_digest, t.config_digest, r.rqlens_build \
         HAVING COUNT(*) > 1 AND COUNT(DISTINCT t.rows_digest) = 1",
    ),
    view(
        "review_tool_time",
        "CREATE VIEW review_tool_time AS \
         SELECT t.project_id, p.name AS project, t.tool, r.rqlens_version, COUNT(*) AS publications, \
         CAST(AVG(t.duration_ms) AS INTEGER) AS average_ms, MIN(t.duration_ms) AS min_ms, \
         MAX(t.duration_ms) AS max_ms, SUM(t.duration_ms) AS total_ms \
         FROM run_tool t JOIN run r ON r.run_id = t.run_id \
         LEFT JOIN project p ON p.project_id = t.project_id \
         WHERE t.duration_ms IS NOT NULL \
         GROUP BY t.project_id, t.tool, r.rqlens_version",
    ),
    view(
        "review_phase_time",
        "CREATE VIEW review_phase_time AS \
         SELECT r.project_id, p.name AS project, ph.name AS phase, ph.detail, COUNT(*) AS occurrences, \
         SUM(ph.duration_ms) AS total_ms, CAST(AVG(ph.duration_ms) AS INTEGER) AS average_ms, \
         MAX(ph.duration_ms) AS max_ms \
         FROM run_phase ph JOIN run r ON r.run_id = ph.run_id \
         LEFT JOIN project p ON p.project_id = r.project_id \
         GROUP BY r.project_id, ph.name, ph.detail",
    ),
    view(
        "review_command_time",
        "CREATE VIEW review_command_time AS \
         SELECT r.project_id, p.name AS project, c.program, \
         CASE WHEN c.arguments LIKE '/%' THEN '(path)' \
         WHEN instr(c.arguments, ' ') > 0 THEN substr(c.arguments, 1, instr(c.arguments, ' ') - 1) \
         ELSE c.arguments END AS subcommand, \
         COUNT(*) AS runs, SUM(c.duration_ms) AS total_ms, CAST(AVG(c.duration_ms) AS INTEGER) AS average_ms, \
         MAX(c.duration_ms) AS max_ms, SUM(c.status <> 'passed') AS not_passed, \
         SUM(c.status = 'timed-out') AS timed_out \
         FROM run_command c JOIN run r ON r.run_id = c.run_id \
         LEFT JOIN project p ON p.project_id = r.project_id \
         GROUP BY r.project_id, c.program, \
         CASE WHEN c.arguments LIKE '/%' THEN '(path)' \
         WHEN instr(c.arguments, ' ') > 0 THEN substr(c.arguments, 1, instr(c.arguments, ' ') - 1) \
         ELSE c.arguments END",
    ),
    view(
        "review_test_binary_time",
        "CREATE VIEW review_test_binary_time AS \
         SELECT r.project_id, p.name AS project, b.build, b.target, b.kind, b.source, COUNT(*) AS runs, \
         CAST(AVG(b.duration_ms) AS INTEGER) AS average_ms, MAX(b.duration_ms) AS max_ms, \
         SUM(b.duration_ms) AS total_ms, MAX(r.started_at) AS last_seen \
         FROM run_test_binary b JOIN run r ON r.run_id = b.run_id \
         LEFT JOIN project p ON p.project_id = r.project_id \
         GROUP BY r.project_id, b.build, b.target, b.kind, b.source",
    ),
    // Per command and its first argument when that is not an option, such
    // as `check` or `runs report`; for `measure` every tool it was given, as
    // typed, such as `measure hotspots` or `measure locality map`.
    view(
        "review_unaccounted",
        "CREATE VIEW review_unaccounted AS \
         WITH timed AS (SELECT r.project_id, r.command, r.rqlens_version, r.duration_ms, r.unaccounted_ms, \
         CASE WHEN r.arguments LIKE r.command || ' %' THEN substr(r.arguments, length(r.command) + 2) \
         ELSE '' END AS rest, r.command = 'measure' AS several \
         FROM run r WHERE r.unaccounted_ms IS NOT NULL AND r.duration_ms > 0), \
         named AS (SELECT x.*, CASE WHEN x.rest LIKE '-%' THEN '' \
         WHEN x.several AND instr(x.rest, ' -') > 0 THEN substr(x.rest, 1, instr(x.rest, ' -') - 1) \
         WHEN x.several THEN x.rest \
         WHEN instr(x.rest, ' ') > 0 THEN substr(x.rest, 1, instr(x.rest, ' ') - 1) \
         ELSE x.rest END AS subject FROM timed x) \
         SELECT n.project_id, p.name AS project, n.command, n.subject, n.rqlens_version, COUNT(*) AS runs, \
         CAST(AVG(n.duration_ms) AS INTEGER) AS average_ms, \
         CAST(AVG(n.unaccounted_ms) AS INTEGER) AS average_unaccounted_ms, \
         MAX(n.unaccounted_ms) AS max_unaccounted_ms, SUM(n.unaccounted_ms) AS total_unaccounted_ms, \
         ROUND(100.0 * SUM(n.unaccounted_ms) / SUM(n.duration_ms), 1) AS unaccounted_percent \
         FROM named n LEFT JOIN project p ON p.project_id = n.project_id \
         GROUP BY n.project_id, n.command, n.subject, n.rqlens_version",
    ),
    view(
        "review_input_changes",
        "CREATE VIEW review_input_changes AS \
         SELECT r.project_id, p.name AS project, c.path, c.change, COUNT(*) AS runs, \
         MIN(c.checkpoint) AS checkpoint, MAX(r.started_at) AS last_seen \
         FROM run_input_change c JOIN run r ON r.run_id = c.run_id \
         LEFT JOIN project p ON p.project_id = r.project_id \
         GROUP BY r.project_id, c.path, c.change",
    ),
    view(
        "review_gaps",
        "CREATE VIEW review_gaps AS \
         SELECT t.project_id, p.name AS project, t.tool, g.kind, g.detail, COUNT(*) AS publications, \
         MIN(r.started_at) AS first_seen, MAX(r.started_at) AS last_seen \
         FROM run_gap g JOIN run_tool t ON t.run_id = g.run_id AND t.ordinal = g.ordinal \
         JOIN run r ON r.run_id = t.run_id \
         LEFT JOIN project p ON p.project_id = t.project_id \
         GROUP BY t.project_id, t.tool, g.kind, g.detail",
    ),
    view(
        "review_gap_kinds",
        "CREATE VIEW review_gap_kinds AS \
         SELECT t.project_id, p.name AS project, t.tool, g.kind, \
         COUNT(DISTINCT g.detail) AS distinct_gaps, \
         COUNT(DISTINCT t.run_id || '/' || t.ordinal) AS publications, \
         MAX(r.started_at) AS last_seen, MIN(g.detail) AS example \
         FROM run_gap g JOIN run_tool t ON t.run_id = g.run_id AND t.ordinal = g.ordinal \
         JOIN run r ON r.run_id = t.run_id \
         LEFT JOIN project p ON p.project_id = t.project_id \
         GROUP BY t.project_id, t.tool, g.kind",
    ),
    view(
        "review_failures",
        "CREATE VIEW review_failures AS \
         SELECT r.project_id, p.name AS project, r.command, r.status, \
         CASE WHEN instr(COALESCE(r.error, ''), char(10)) > 0 \
         THEN substr(r.error, 1, instr(r.error, char(10)) - 1) ELSE r.error END AS error, \
         COUNT(*) AS runs, MAX(r.started_at) AS last_seen \
         FROM run r LEFT JOIN project p ON p.project_id = r.project_id \
         WHERE r.status <> 'succeeded' \
         GROUP BY r.project_id, r.command, r.status, \
         CASE WHEN instr(COALESCE(r.error, ''), char(10)) > 0 \
         THEN substr(r.error, 1, instr(r.error, char(10)) - 1) ELSE r.error END",
    ),
    view(
        "review_rules",
        "CREATE VIEW review_rules AS \
         SELECT f.project_id, p.name AS project, f.tool, f.rule_id, COUNT(*) AS findings, \
         SUM(f.status = 'open') AS open, \
         SUM(f.status = 'open' AND COALESCE(f.policy_selected, 1) = 1) AS open_in_policy, \
         SUM(f.resolution = 'fixed') AS fixed, \
         SUM(f.resolution = 'removed') AS removed, SUM(f.resolution = 'config-changed') AS config_changed, \
         SUM(f.resolution = 'lens-changed') AS lens_changed, SUM(f.resolution = 'other-change') AS other_change, \
         ROUND(AVG(CASE WHEN f.resolution = 'fixed' \
         THEN julianday(f.resolved_at) - julianday(f.first_seen) END), 1) AS days_to_fix, \
         (SELECT COUNT(*) FROM finding_event e JOIN finding g \
         ON g.project_id = e.project_id AND g.finding_id = e.finding_id \
         WHERE e.kind = 'reopened' AND g.project_id = f.project_id AND g.tool = f.tool \
         AND g.rule_id = f.rule_id) AS reopened \
         FROM finding f JOIN project p ON p.project_id = f.project_id \
         GROUP BY f.project_id, f.tool, f.rule_id",
    ),
    view(
        "review_open_findings",
        "CREATE VIEW review_open_findings AS \
         SELECT f.project_id, p.name AS project, f.tool, f.rule_id, f.severity, f.scope, \
         f.policy_selected, f.path, f.line, \
         f.first_seen, ROUND(julianday('now') - julianday(f.first_seen), 1) AS days_open \
         FROM finding f JOIN project p ON p.project_id = f.project_id WHERE f.status = 'open'",
    ),
    view(
        "review_trajectory",
        "CREATE VIEW review_trajectory AS \
         SELECT project_id, project, tool, metric, runs, first_value, latest_value, \
         latest_value - first_value AS change, first_run, last_run FROM ( \
         SELECT b.project_id, p.name AS project, b.tool, b.metric, b.runs, \
         (SELECT MAX(m.value) FROM run_metric m JOIN run_tool t ON t.run_id = m.run_id AND t.ordinal = m.ordinal \
         WHERE t.published = 1 AND t.project_id = b.project_id AND t.tool = b.tool AND m.name = b.metric \
         AND t.run_id = b.first_run) AS first_value, \
         (SELECT MAX(m.value) FROM run_metric m JOIN run_tool t ON t.run_id = m.run_id AND t.ordinal = m.ordinal \
         WHERE t.published = 1 AND t.project_id = b.project_id AND t.tool = b.tool AND m.name = b.metric \
         AND t.run_id = b.last_run) AS latest_value, \
         b.first_run, b.last_run \
         FROM (SELECT t.project_id, t.tool, m.name AS metric, COUNT(DISTINCT t.run_id) AS runs, \
         MIN(t.run_id) AS first_run, MAX(t.run_id) AS last_run \
         FROM run_metric m JOIN run_tool t ON t.run_id = m.run_id AND t.ordinal = m.ordinal \
         WHERE t.published = 1 GROUP BY t.project_id, t.tool, m.name) b \
         JOIN project p ON p.project_id = b.project_id)",
    ),
    view(
        "review_outcomes",
        "CREATE VIEW review_outcomes AS \
         SELECT o.project_id, p.name AS project, o.kind, COUNT(*) AS outcome_files, \
         SUM(EXISTS (SELECT 1 FROM finding f WHERE f.project_id = o.project_id AND f.path = x.path \
         AND julianday(f.first_seen) <= julianday(o.timestamp) \
         AND (f.resolved_at IS NULL OR julianday(f.resolved_at) > julianday(o.timestamp)))) AS flagged_files, \
         SUM(EXISTS (SELECT 1 FROM run_module m JOIN run r ON r.run_id = m.run_id \
         WHERE m.project_id = o.project_id AND m.path = x.path AND m.risk_level IN ('high', 'extreme') \
         AND julianday(r.started_at) <= julianday(o.timestamp))) AS high_risk_files, \
         (SELECT COUNT(DISTINCT f.path) FROM finding f WHERE f.project_id = o.project_id \
         AND f.status = 'open' AND f.path IS NOT NULL) AS files_flagged_now, \
         (SELECT COUNT(DISTINCT m.path) FROM run_module m WHERE m.project_id = o.project_id) AS files_measured \
         FROM outcome o JOIN outcome_file x \
         ON x.project_id = o.project_id AND x.commit_hash = o.commit_hash AND x.kind = o.kind \
         JOIN project p ON p.project_id = o.project_id \
         WHERE julianday(o.timestamp) >= julianday(p.first_seen) \
         GROUP BY o.project_id, o.kind",
    ),
];

/// One section of the report: a view, how to order it and what it means.
struct Section {
    title: &'static str,
    explanation: &'static str,
    view: &'static str,
    columns: &'static str,
    /// Extra SQL condition on the view, or empty.
    condition: &'static str,
    order: &'static str,
    limit: u32,
}

const PERFORMANCE: &[Section] = &[
    Section {
        title: "Unfinished and failed runs",
        explanation: "abandoned: the process ended without recording an outcome (killed, or the machine \
                      stopped); running: still running, or killed on another host.",
        view: "review_failures",
        columns: "project, command, status, runs, last_seen, error",
        condition: "",
        order: "runs DESC, last_seen DESC",
        limit: 15,
    },
    Section {
        title: "Inputs that changed during runs",
        explanation: "Files whose change stopped a measurement. A path that changes in many runs, \
                      or appears while a test or coverage run executes, points at something the \
                      measured project writes into its own tree.",
        view: "review_input_changes",
        columns: "project, path, change, runs, checkpoint, last_seen",
        condition: "",
        order: "runs DESC, last_seen DESC",
        limit: 15,
    },
    Section {
        title: "Non-deterministic tools",
        explanation: "Same inputs, configuration and rqlens build, but different published rows.",
        view: "review_nondeterminism",
        columns: "project, tool, publications, distinct_results, last_seen",
        condition: "",
        order: "distinct_results DESC",
        limit: 15,
    },
    Section {
        title: "Recurring gaps",
        explanation: "Why publications were partial, per tool and kind; review_gaps lists each one.",
        view: "review_gap_kinds",
        columns: "project, tool, kind, distinct_gaps, publications, last_seen, example",
        condition: "",
        order: "publications DESC, distinct_gaps DESC",
        limit: 15,
    },
    Section {
        title: "Where tool time goes",
        explanation: "Producing and publishing each tool under measure, per rqlens version.",
        view: "review_tool_time",
        columns: "project, tool, rqlens_version, publications, average_ms, max_ms, total_ms",
        condition: "",
        order: "total_ms DESC",
        limit: 15,
    },
    Section {
        title: "Where phase time goes",
        explanation: "Internal steps of runs; cache misses and helper builds show here.",
        view: "review_phase_time",
        columns: "project, phase, detail, occurrences, average_ms, max_ms, total_ms",
        condition: "",
        order: "total_ms DESC",
        limit: 15,
    },
    Section {
        title: "Time no step accounts for",
        explanation: "Run time outside every phase, tool and child command, per command: \
                      in-process work that has no phase yet.",
        view: "review_unaccounted",
        columns: "project, command, subject, rqlens_version, runs, average_ms, \
                  average_unaccounted_ms, max_unaccounted_ms, unaccounted_percent",
        condition: "",
        order: "total_unaccounted_ms DESC",
        limit: 15,
    },
    Section {
        title: "Slowest child commands",
        explanation: "Processes runs started, grouped by program and first argument.",
        view: "review_command_time",
        columns: "project, program, subcommand, runs, average_ms, max_ms, not_passed, timed_out",
        condition: "",
        order: "total_ms DESC",
        limit: 15,
    },
    Section {
        title: "Slowest test binaries",
        explanation: "Wall time of each test binary of `cargo test` (plain) and `cargo llvm-cov` \
                      (instrumented) runs, as libtest measured it; review_test_binary_time.",
        view: "review_test_binary_time",
        columns: "project, build, target, kind, source, runs, average_ms, max_ms, last_seen",
        condition: "",
        order: "average_ms DESC",
        limit: 15,
    },
    Section {
        title: "Repeated work",
        explanation: "Deterministic tools measured again with unchanged inputs and identical results.",
        view: "review_repeated_work",
        columns: "project, tool, repeats, repeated_ms, last_seen",
        condition: "",
        order: "repeated_ms DESC",
        limit: 15,
    },
];

const EFFECTIVENESS: &[Section] = &[
    Section {
        title: "Recommendations by rule",
        explanation: "open_in_policy leaves out advisory findings such as unwrap in test code; \
                      fixed: its file changed; other_change: nothing obvious changed; \
                      lens_changed and config_changed are not credited to the project.",
        view: "review_rules",
        columns: "project, tool, rule_id, findings, open, open_in_policy, fixed, removed, \
                  config_changed, lens_changed, other_change, reopened, days_to_fix",
        condition: "",
        order: "findings DESC",
        limit: 25,
    },
    Section {
        title: "Oldest open findings",
        explanation: "Recommendations policy counts that are still reported, longest-standing \
                      first; review_open_findings also lists advisory ones.",
        view: "review_open_findings",
        columns: "project, tool, rule_id, severity, days_open, path, line",
        condition: "COALESCE(policy_selected, 1) = 1",
        order: "days_open DESC",
        limit: 15,
    },
    Section {
        title: "How each project changed",
        explanation: "Metrics whose latest value differs from their first recorded one; \
                      review_trajectory lists every metric.",
        view: "review_trajectory",
        columns: "project, tool, metric, runs, first_value, latest_value, change",
        condition: "change <> 0",
        order: "ABS(change) DESC",
        limit: 25,
    },
    Section {
        title: "Was the lens right?",
        explanation: "Defect, revert and security commits since recording began: how many of their \
                      Rust files had open findings, or a high hotspot risk, beforehand.",
        view: "review_outcomes",
        columns: "project, kind, outcome_files, flagged_files, high_risk_files, files_flagged_now, files_measured",
        condition: "",
        order: "outcome_files DESC",
        limit: 15,
    },
];

/// Prints the review, optionally for one project.
pub(super) fn report(store: &RunStore, project: Option<&str>) -> Result<()> {
    println!("# Lens performance\n");
    for section in PERFORMANCE {
        print_section(store, section, project)?;
    }
    println!("# Recommendation effectiveness\n");
    for section in EFFECTIVENESS {
        print_section(store, section, project)?;
    }
    silent_rules(store, project)
}

fn print_section(store: &RunStore, section: &Section, project: Option<&str>) -> Result<()> {
    let mut conditions = Vec::new();
    let mut parameters = Vec::new();
    if let Some(project) = project {
        conditions.push("project_id = ?1");
        parameters.push(Value::Text(project.into()));
    }
    if !section.condition.is_empty() {
        conditions.push(section.condition);
    }
    let filter = if conditions.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", conditions.join(" AND "))
    };
    let sql = format!(
        "SELECT {} FROM {} {filter} ORDER BY {} LIMIT {}",
        section.columns, section.view, section.order, section.limit
    );
    let rows = store.values(&sql, parameters)?;
    println!("## {}\n{}\n", section.title, section.explanation);
    if rows.is_empty() {
        println!("(none)\n");
        return Ok(());
    }
    let headers = section
        .columns
        .split(',')
        .map(|column| column.trim().to_string())
        .collect::<Vec<_>>();
    print_table(&headers, &rows);
    Ok(())
}

/// Blocking rules that have never reported anything here. A silent rule may
/// simply be satisfied, so this is a prompt to check, not a verdict.
fn silent_rules(store: &RunStore, project: Option<&str>) -> Result<()> {
    let contracts: serde_json::Value =
        serde_json::from_str(include_str!("../../contracts/blocking-rules.json"))?;
    let (filter, parameters) = match project {
        Some(project) => ("WHERE project_id = ?1", vec![Value::Text(project.into())]),
        None => ("", Vec::new()),
    };
    let reported = store
        .values(
            &format!("SELECT DISTINCT rule_id FROM finding {filter}"),
            parameters,
        )?
        .into_iter()
        .filter_map(|row| match row.into_iter().next() {
            Some(Value::Text(rule)) => Some(rule),
            _ => None,
        })
        .collect::<BTreeSet<_>>();
    let silent = contracts["rules"]
        .as_object()
        .into_iter()
        .flatten()
        // Practice checks and design reviews pass without reporting a
        // finding; their results are checks, not silence.
        .filter(|(rule, tool)| {
            !reported.contains(*rule)
                && !matches!(tool.as_str(), Some("practices" | "human-design-review"))
        })
        .map(|(rule, tool)| format!("{rule} ({})", tool.as_str().unwrap_or("?")))
        .collect::<Vec<_>>();
    println!(
        "## Finding rules that have never reported\nBlocking rules of static producers with no finding yet. A silent rule may simply be \
         satisfied; check it can fire.\n"
    );
    if silent.is_empty() {
        println!("(none)\n");
    } else {
        for rule in silent {
            println!("- {rule}");
        }
        println!();
    }
    Ok(())
}

fn print_table(headers: &[String], rows: &[Vec<Value>]) {
    let cells = rows
        .iter()
        .map(|row| row.iter().map(cell).collect::<Vec<_>>())
        .collect::<Vec<_>>();
    let widths = headers
        .iter()
        .enumerate()
        .map(|(index, header)| {
            cells
                .iter()
                .map(|row| row.get(index).map_or(0, |cell| cell.chars().count()))
                .chain(std::iter::once(header.chars().count()))
                .max()
                .unwrap_or_default()
                .min(60)
        })
        .collect::<Vec<_>>();
    let line = |values: Vec<String>| {
        values
            .iter()
            .zip(&widths)
            .map(|(value, width)| {
                let value = value.chars().take(*width).collect::<String>();
                format!("{value:<width$}")
            })
            .collect::<Vec<_>>()
            .join("  ")
            .trim_end()
            .to_string()
    };
    println!("{}", line(headers.to_vec()));
    println!(
        "{}",
        line(widths.iter().map(|width| "-".repeat(*width)).collect())
    );
    for row in cells {
        println!("{}", line(row));
    }
    println!();
}

fn cell(value: &Value) -> String {
    match value {
        Value::Null => "-".into(),
        Value::Integer(number) => number.to_string(),
        Value::Real(number) if number.fract() == 0.0 && number.abs() < 1e15 => {
            format!("{number:.0}")
        }
        Value::Real(number) => format!("{number:.2}"),
        Value::Text(text) => text.replace('\n', " "),
        Value::Blob(bytes) => format!("<{} bytes>", bytes.len()),
    }
}

/// Deletes the per-step detail of runs older than `days`: phases,
/// commands, gaps and per-file state. Runs, tool publications, metrics,
/// findings and outcomes stay, so trends and effectiveness survive.
pub(super) fn prune(store: &RunStore, days: u32) -> Result<Vec<(&'static str, i64)>> {
    // Children before their parents: run_test_binary references run_command.
    const DETAIL: [&str; 6] = [
        "run_phase",
        "run_test_binary",
        "run_command",
        "run_gap",
        "run_module",
        "run_input_change",
    ];
    let old = format!(
        "run_id IN (SELECT run_id FROM run WHERE julianday(started_at) < julianday('now') - {days})"
    );
    store.transaction(|store| {
        let mut removed = Vec::new();
        for table in DETAIL {
            let count = match store
                .values(
                    &format!("SELECT COUNT(*) FROM {table} WHERE {old}"),
                    Vec::new(),
                )?
                .first()
                .and_then(|row| row.first())
            {
                Some(Value::Integer(count)) => *count,
                _ => 0,
            };
            store.execute(&format!("DELETE FROM {table} WHERE {old}"), Vec::new())?;
            removed.push((table, count));
        }
        Ok(removed)
    })
}

#[cfg(test)]
mod tests;
