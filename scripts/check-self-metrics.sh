#!/usr/bin/env bash
set -euo pipefail

baseline=quality-baseline.json
analysis=target/analysis

metric() { jq -r ".$1" "$baseline"; }
rqlens=${RQLENS:-cargo run --quiet --locked --bin rqlens --}
# One numeric value from the evidence database.
sql() { $rqlens query "$1" | jq -r '.[0].v // 0'; }
require_at_most() {
  local value=$1 maximum=$2 message=$3
  if ! jq -en --argjson v "$value" --argjson m "$maximum" '$v <= $m' >/dev/null; then
    echo "self-metric regression: $message ($value > $maximum)" >&2
    exit 1
  fi
}
require() {
  local file=$1 expression=$2 message=$3
  if ! jq -e "$expression" "$file" >/dev/null; then
    echo "self-metric regression: $message" >&2
    exit 1
  fi
}

max_hotspot=$(metric max_function_hotspot_score)
max_cyclomatic=$(metric max_function_cyclomatic_complexity)
max_cognitive=$(metric max_function_cognitive_complexity)
max_source_lines=$(metric max_source_nonblank_lines)
max_ast_clones=$(metric max_ast_clone_records)
max_clones=$(metric max_token_clone_records)
max_duplication=$(metric max_duplication_percent)
min_locality=$(metric min_map_locality_score)

require_at_most "$(sql "SELECT max(score) AS v FROM function_hotspot")" "$max_hotspot" "function hotspot"
require_at_most "$(sql "SELECT max(cyclomatic_complexity) AS v FROM function_hotspot")" "$max_cyclomatic" "function cyclomatic complexity"
require_at_most "$(sql "SELECT max(cognitive_complexity) AS v FROM function_hotspot")" "$max_cognitive" "function cognitive complexity"
require_at_most "$(sql "SELECT sum(sloc) AS v FROM module_hotspot")" "$max_source_lines" "source nonblank line count"
require "$analysis/rust_escape_hatches.json" \
  '.summary.record_count == 0' 'escape hatch detected'
require "$analysis/clones.json" \
  "[.records[] | select(.engine == \"ast\")] | length <= $max_ast_clones" \
  "AST clone count exceeds $max_ast_clones"
require "$analysis/clones.json" \
  "[.records[] | select(.engine == \"token\")] | length <= $max_clones" \
  "token clone count exceeds $max_clones"
require "$analysis/clones.json" \
  ".summary.duplication_percent <= $max_duplication" \
  "duplicated-line percentage exceeds $max_duplication"
require "$analysis/locality_metrics.json" \
  "[.records[] | select(.module_key == \"producers::map\") | .locality_score][0] >= $min_locality" \
  "map locality fell below $min_locality"
require "$analysis/leverage_metrics.json" \
  '(.records | length) > 0 and all(.records[]; .leverage_model == "observed-reuse-v2" and .leverage_score == ([100, (.reach * 10)] | min))' \
  'observed reuse must reflect recorded consumers, not a positive isolation baseline'

echo "Self metrics passed."
