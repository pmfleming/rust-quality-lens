#!/usr/bin/env bash
set -euo pipefail

case "${1-}" in
    ""|--release) ;;
    *) printf '%s\n' 'Usage: bash acceptance/check.sh [--release]' >&2; exit 2 ;;
esac
[[ $# -le 1 ]] || exit 2

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)
ledger=$(jq -ecs '
    def require($condition; $message): if $condition then . else error($message) end;
    def nonblank: type == "string" and test("\\S");
    def pathname: nonblank and (index("\u0000") == null);
    require(length == 1; "expected one acceptance ledger") | .[0]
    | require(.version == 1 and (.criteria | type == "array"); "unsupported acceptance ledger")
    | .criteria
    | ([
        ["T", 0, 4], ["E", 1, 6], ["P", 2, 4], ["C", 3, 4], ["O", 4, 7]
      ] | map(.[0] as $prefix | .[1] as $phase | .[2] as $last
      | range(1; $last + 1) | [$prefix + tostring, $phase]) | sort) as $expected
    | require((map([.id, .phase]) | sort) == $expected; "missing, duplicate or invalid required criteria")
    | map(
        .id as $id
        | require((.criterion | nonblank) and (.evidence | type == "array"); "\($id): invalid criterion or evidence")
        | require(.status | IN("open", "blocked", "failed", "passed"); "\($id): invalid status")
        | require(if .status | IN("blocked", "failed") then .reason | nonblank else true end; "\($id): missing reason")
        | require(if .status == "passed" then (.evidence | length) > 0 else true end; "\($id): passed without evidence")
        | .evidence |= map(
            require(all(.command, .result, .scope, .revision; nonblank); "\($id): incomplete evidence metadata")
            | require((.tests | type == "array") and (.tests | length > 0 and all(.[]; pathname)); "\($id): no reproducible tests")
        )
    )
' "$root/acceptance/criteria.json")

while IFS= read -r -d '' name; do
    [[ $name == /* ]] || name="$root/$name"
    if ! IFS= read -r -d '' resolved < <(realpath -ez -- "$name") || [[ $resolved != "$root/"* || ! -f $resolved ]]; then
        printf 'Invalid evidence path: %s\n' "$name" >&2
        exit 1
    fi
done < <(jq -j '.[] | .evidence[] | .tests[] + "\u0000"' <<<"$ledger")

jq -r '.[] | [.id, .status, .criterion] | @tsv' <<<"$ledger"
unresolved=$(jq '[.[] | select(.status != "passed")] | length' <<<"$ledger")
total=$(jq length <<<"$ledger")
printf 'Unresolved required criteria: %s/%s\n' "$unresolved" "$total"
[[ ${1-} != --release || $unresolved == 0 ]]
