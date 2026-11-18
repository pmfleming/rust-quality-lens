#!/usr/bin/env bash
set -euo pipefail

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
mkdir -- "$scratch/acceptance"
cp -- "$root/acceptance/check.sh" "$scratch/acceptance/"
jq 'del(.criteria[0])' "$root/acceptance/criteria.json" > "$scratch/acceptance/criteria.json"

if bash "$scratch/acceptance/check.sh" --release > "$scratch/log" 2>&1; then
    printf '%s\n' 'The release audit accepted a ledger with a deleted criterion.' >&2
    exit 1
fi
grep -q 'missing, duplicate or invalid required criteria' "$scratch/log"
