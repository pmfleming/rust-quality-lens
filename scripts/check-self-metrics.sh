#!/usr/bin/env bash
set -euo pipefail

baseline=quality-baseline.json

metric() { jq -r ".$1" "$baseline"; }
rqlens=${RQLENS:-cargo run --quiet --locked --bin rqlens --}
query_options=("$@")
# One numeric value from the evidence database.
sql() { $rqlens query "$1" "${query_options[@]}" | jq -er '.[0].v | numbers'; }
require_at_most() {
  local value=$1 maximum=$2 message=$3
  if ! jq -en --argjson v "$value" --argjson m "$maximum" '$v <= $m' >/dev/null; then
    echo "self-metric regression: $message ($value > $maximum)" >&2
    exit 1
  fi
}

max_hotspot=$(metric max_function_hotspot_score)
max_cyclomatic=$(metric max_function_cyclomatic_complexity)
max_cognitive=$(metric max_function_cognitive_complexity)
max_effort=$(metric max_function_halstead_effort)
max_source_lines=$(metric max_source_nonblank_lines)
max_ast_clones=$(metric max_ast_clone_records)
max_clones=$(metric max_token_clone_records)
max_duplication=$(metric max_duplication_percent)
min_locality=$(metric min_map_locality_score)

require_at_most 5 "$(sql "SELECT count(DISTINCT tool) AS v FROM artifact WHERE complete = 1 AND tool IN ('hotspots','clones','escape-hatches','locality','leverage')")" "complete source measurements"
require_at_most "$(sql "SELECT max(score) AS v FROM function_hotspot WHERE tool = 'hotspots'")" "$max_hotspot" "function hotspot"
require_at_most "$(sql "SELECT max(cyclomatic_complexity) AS v FROM function_hotspot WHERE tool = 'hotspots'")" "$max_cyclomatic" "function cyclomatic complexity"
require_at_most "$(sql "SELECT max(cognitive_complexity) AS v FROM function_hotspot WHERE tool = 'hotspots'")" "$max_cognitive" "function cognitive complexity"
require_at_most "$(sql "SELECT max(effort) AS v FROM halstead WHERE tool = 'hotspots' AND kind = 'function'")" "$max_effort" "function Halstead effort"
require_at_most "$(sql "SELECT sum(sloc) AS v FROM module_hotspot WHERE tool = 'hotspots'")" "$max_source_lines" "source nonblank line count"
require_at_most "$(sql "SELECT count(*) AS v FROM escape_hatch WHERE tool = 'escape-hatches'")" 0 "escape hatch files"
require_at_most "$(sql "SELECT count(*) AS v FROM clone_group WHERE tool = 'clones' AND engine = 'ast'")" "$max_ast_clones" "AST clone groups"
require_at_most "$(sql "SELECT count(*) AS v FROM clone_group WHERE tool = 'clones' AND engine = 'token'")" "$max_clones" "token clone groups"
require_at_most "$(sql "SELECT duplication_percent AS v FROM clone_summary WHERE tool = 'clones'")" "$max_duplication" "duplicated-line percentage"
map_locality=$(sql "SELECT locality_score AS v FROM locality WHERE tool = 'locality' AND module_key = 'producers::map'")
require_at_most "$min_locality" "$map_locality" "map locality (minimum)"
require_at_most 1 "$(sql "SELECT count(*) AS v FROM leverage WHERE tool = 'leverage'")" "leverage rows (at least one)"
# Observed reuse must reflect recorded consumers, not a positive isolation baseline.
require_at_most "$(sql "SELECT count(*) AS v FROM leverage WHERE tool = 'leverage' AND (leverage_model != 'observed-reuse-v2' OR leverage_score != min(100.0, reach * 10.0))")" 0 "leverage rows outside observed reuse"

echo "Self metrics passed."
