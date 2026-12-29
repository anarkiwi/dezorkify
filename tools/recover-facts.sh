#!/usr/bin/env bash
# Generate standalone SHA-keyed facts for inspection.
set -euo pipefail
if [[ $# != 2 || ! -d $1 || -e $2 ]]; then
    echo "usage: $0 CORPUS NEW_DIRECTORY" >&2
    exit 2
fi
: "${Z_PLUGIN:?set Z_PLUGIN to the MLIR plugin}"
Z_PLUGIN=$(realpath -- "$Z_PLUGIN")
export Z_PLUGIN
export DEZORKIFY=${DEZORKIFY:-dezorkify}
shopt -s nullglob
stories=("$1"/*/input.z[3-8])
(( ${#stories[@]} )) || { echo "no stories" >&2; exit 1; }
mkdir -p -- "$2"
export destination
destination=$(realpath -- "$2")
recover() {
    set -euo pipefail
    local story=$1 digest file
    digest=$(sha256sum < "$story")
    digest=${digest%% *}
    file=$(mktemp "$destination/.facts.XXXXXXXX")
    trap 'rm -f -- "$file"' ERR
    "$DEZORKIFY" pcode "$story" |
        (cd -- "$destination" && mlir-opt --mlir-disable-threading --load-dialect-plugin="$Z_PLUGIN" --load-pass-plugin="$Z_PLUGIN" \
            "--pass-pipeline=builtin.module(z-recover{facts=${file##*/} globals=false basis=false})" -o /dev/null)
    mv -- "$file" "$destination/$digest.json"
    printf '%s\0' "$story"
}
export -f recover
printf '%s\0' "${stories[@]}" | xargs -0 -n1 -P "${JOBS:-1}" bash -c 'recover "$1"' _ |
    while IFS= read -r -d '' story; do
        count=$(( ${count:-0} + 1 ))
        printf '[%d/%d] %s (%d games/min)\n' "$count" "${#stories[@]}" "$story" "$((60 * count / (SECONDS + 1)))" >&2
    done
