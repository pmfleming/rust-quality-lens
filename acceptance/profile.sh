#!/usr/bin/env bash
# Verify the pinned native resource profile.
set -euo pipefail

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)
cd -- "$root"
if [[ $(uname -sm) != 'Linux x86_64' ]]; then
    printf '%s\n' 'Unsupported resource profile. Native RSS units require review.' >&2
    exit 1
fi

plan=$(jq -ecs '
    def positive: type == "number" and isfinite and . > 0;
    def count: positive and . == floor;
    if length == 1 then .[0] else error("expected one resource plan") end
    | if (.repetitions | count and . >= 3)
        and (.records_per_repetition | count)
        and (.max_duration_ms | positive) and (.max_peak_rss_kib | positive)
        and (.rss_field | type == "string" and length > 0)
        and (.command | type == "array" and (.[0] | type == "string" and length > 0)
            and all(.[]; type == "string" and index("\u0000") == null))
      then . else error("invalid resource plan") end
' acceptance/resource-budgets.json)
mapfile -d '' -t benchmark < <(jq -j '.command[] + "\u0000"' <<<"$plan")
repetitions=$(jq '.repetitions' <<<"$plan")
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT

for ((repetition = 1; repetition <= repetitions; repetition++)); do
    timeout 240 "${benchmark[@]}" > "$scratch/output"
    jq -ecs --argjson plan "$plan" --argjson repetition "$repetition" '
        def within($ceiling): type == "number" and isfinite and . >= 0 and . <= $ceiling;
        . as $documents
        | [ .[] | if has("results") then .results[] else . end ] as $records
        | if ($records | length) != $plan.records_per_repetition
          then error("missing or unexpected benchmark samples")
          elif any($records[]; ((.duration_ms | within($plan.max_duration_ms)) and
              (.[$plan.rss_field] | within($plan.max_peak_rss_kib)) and
              (if has("status") then .status == "complete" else true end)) | not)
          then error("partial or invalid benchmark evidence, or resource ceiling exceeded")
          else {
              repetition: $repetition,
              environment: ($documents[0] | {benchmark, node, platform, scope} | with_entries(select(.value != null))),
              records: $records
          } end
    ' "$scratch/output"
done > "$scratch/samples"

jq -s --argjson budgets "$plan" --arg revision "$(git rev-parse HEAD)" --arg platform "$(uname -srm)" \
  '{status: "passed", revision: $revision, platform: $platform, budgets: $budgets, samples: .}' "$scratch/samples"
