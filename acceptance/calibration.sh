#!/usr/bin/env bash
set -euo pipefail

case "${1-}" in
    ""|--release) ;;
    *) printf '%s\n' 'Usage: bash acceptance/calibration.sh [--release]' >&2; exit 2 ;;
esac
[[ $# -le 1 ]] || exit 2

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)
candidates=$(jq -ecs '
    if length == 1 then .[0] else error("expected one calibration plan") end
    | if .version == 1 and (.frozen_candidates | type == "array" and length > 0)
      then .frozen_candidates
      else error("missing frozen calibration plan")
      end
    | if all(.[]; (.path | type == "string" and length > 0 and index("\u0000") == null)
        and (.sha256 | test("^[0-9a-f]{64}$")))
      then . else error("invalid frozen candidate") end
' "$root/acceptance/calibration-plan.json")

declare -A seen=()
while IFS= read -r candidate; do
    IFS= read -r -d '' name < <(jq -j '.path + "\u0000"' <<<"$candidate")
    expected=$(jq -r '.sha256' <<<"$candidate")
    [[ $name == /* ]] || name="$root/$name"
    if ! IFS= read -r -d '' resolved < <(realpath -ez -- "$name") || [[ $resolved != "$root/"* || ! -f $resolved ]]; then
        printf 'Missing or out-of-repository candidate: %s\n' "$name" >&2
        exit 1
    fi
    if [[ ${seen["$resolved"]+present} ]]; then
        printf 'Duplicate candidate: %s\n' "$name" >&2
        exit 1
    fi
    seen["$resolved"]=1
    checksum=$(sha256sum < "$resolved")
    if [[ ${checksum%% *} != "$expected" ]]; then
        printf 'Frozen candidate changed: %s. Review and version the corpus.\n' "$name" >&2
        exit 1
    fi
done < <(jq -c '.[]' <<<"$candidates")

if [[ ${1-} == --release ]]; then
    printf '%s\n' 'BLOCKED: independent labels, intent review and held-out native ranking results are still required'
    exit 1
fi
printf '%s\n' 'Frozen candidate hashes verified. Independent calibration acceptance remains open.'
