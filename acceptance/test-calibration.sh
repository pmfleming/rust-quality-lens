#!/usr/bin/env bash
set -euo pipefail

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
fixture="$scratch/project"
mkdir -p -- "$fixture/acceptance"
cp -- "$root/acceptance/calibration.sh" "$fixture/acceptance/"
printf '[]\n' > "$fixture/candidate.json"
checksum=$(sha256sum < "$fixture/candidate.json")
jq -n --arg digest "${checksum%% *}" '{
    version: 1,
    frozen_candidates: [{path: "candidate.json", sha256: $digest}],
    independent_review: {status: "approved"}
}' > "$fixture/acceptance/calibration-plan.json"

bash "$fixture/acceptance/calibration.sh"
if bash "$fixture/acceptance/calibration.sh" --release > "$scratch/log" 2>&1; then
    printf '%s\n' 'The freeze audit accepted a declared approval.' >&2
    exit 1
fi
grep -q '^BLOCKED:' "$scratch/log"

printf '[1]\n' > "$fixture/candidate.json"
if bash "$fixture/acceptance/calibration.sh" > "$scratch/log" 2>&1; then
    printf '%s\n' 'The freeze audit accepted a modified candidate.' >&2
    exit 1
fi
grep -q '^Frozen candidate changed:' "$scratch/log"

printf '[]\n' > "$scratch/outside.json"
jq '.frozen_candidates[0].path = "../outside.json"' "$fixture/acceptance/calibration-plan.json" > "$scratch/escaped-plan"
mv -- "$scratch/escaped-plan" "$fixture/acceptance/calibration-plan.json"
if bash "$fixture/acceptance/calibration.sh" > "$scratch/log" 2>&1; then
    printf '%s\n' 'The freeze audit accepted a candidate outside the repository.' >&2
    exit 1
fi
grep -q 'out-of-repository candidate' "$scratch/log"
