#!/usr/bin/env bash
# Time source-only hotspots on disposable Rust files.
set -euo pipefail
# Throwaway fixtures do not belong in the run history.
export RQLENS_RUNS_DB=off

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
export LC_ALL=C
TIMEFORMAT=%3R
peak=0

for count in 10 50 100; do
    project="$scratch/$count"
    mkdir -p "$project/src"
    for ((index = 0; index < count; index++)); do
        printf 'pub fn value%d(flag: bool) -> u32 { if flag { %d } else { 0 } }\n' \
            "$index" "$index" > "$project/src/file$index.rs"
    done
    printf "source_roots = ['src']\n[rust]\nidentity_resolution = 'disabled'\n" > "$project/rqlens.toml"
    for run in first-process repeat-process; do
        if ! { time env time -f %M -o "$scratch/rss" timeout 120 \
            "$root/target/debug/rqlens" measure hotspots --config "$project/rqlens.toml" \
            > "$scratch/measure.log" 2>&1; } 2> "$scratch/elapsed"; then
            cat "$scratch/measure.log" >&2
            exit 1
        fi
        read -r rss < "$scratch/rss"
        read -r seconds < "$scratch/elapsed"
        [[ $rss =~ ^[0-9]+$ && $seconds =~ ^[0-9]+\.[0-9]+$ ]]
        if ((rss > peak)); then
            peak=$rss
        fi
        jq -cn --argjson files "$count" --arg run "$run" --argjson seconds "$seconds" --argjson rss "$peak" \
            '{files: $files, run: $run, duration_ms: ($seconds * 1000 | round), children_peak_rss_native_units: $rss}'
    done
done > "$scratch/samples"
jq -s --arg platform "$(uname -srm)" '{
    benchmark: "source-only-hotspots", platform: $platform,
    scope: "prebuilt binary/helper; OS caches may be warm; cumulative child RSS peak in KiB via GNU time",
    results: .
}' "$scratch/samples"
