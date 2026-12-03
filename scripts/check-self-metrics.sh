#!/usr/bin/env bash
# RQL-specific checks on its own evidence. Metric limits (complexity, file
# size, clones, locality) are the rqlens standard, enforced by `rqlens
# enforce`; see `[limits]` in docs/limits.md.
set -euo pipefail

rqlens=${RQLENS:-cargo run --quiet --locked --bin rqlens --}
query_options=("$@")
# One numeric value from the evidence database.
sql() { $rqlens query "$1" "${query_options[@]}" | jq -er '.[0].v | numbers'; }
require_at_most() {
  local value=$1 maximum=$2 message=$3
  if ! jq -en --argjson v "$value" --argjson m "$maximum" '$v <= $m' >/dev/null; then
    echo "self-check failed: $message ($value > $maximum)" >&2
    exit 1
  fi
}

require_at_most 5 "$(sql "SELECT count(DISTINCT tool) AS v FROM artifact WHERE complete = 1 AND tool IN ('hotspots','clones','escape-hatches','locality','leverage')")" "complete source measurements"
require_at_most "$(sql "SELECT count(*) AS v FROM escape_hatch WHERE tool = 'escape-hatches'")" 0 "escape hatch files"
require_at_most 1 "$(sql "SELECT count(*) AS v FROM leverage WHERE tool = 'leverage'")" "leverage rows (at least one)"
# Observed reuse must reflect recorded consumers, not a positive isolation baseline.
require_at_most "$(sql "SELECT count(*) AS v FROM leverage WHERE tool = 'leverage' AND (leverage_model != 'observed-reuse-v2' OR leverage_score != min(100.0, reach * 10.0))")" 0 "leverage rows outside observed reuse"

echo "Self checks passed."
