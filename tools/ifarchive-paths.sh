#!/usr/bin/env bash
# Create a separate corpus of longer, game-specific parser sessions.
set -euo pipefail
if [[ $# != 2 || ! -d $1 || -e $2 ]]; then
    echo "usage: $0 IFARCHIVE_CORPUS NEW_DIRECTORY" >&2
    exit 2
fi
src=${1%/}
dest=${2%/}
mkdir -p -- "$(dirname "$dest")"
stage=$(mktemp -d -- "$dest.tmp.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT

session() {
    local id=$1 name=$2
    shift 2
    mkdir -p "$stage/$id/scripts"
    cp -- "$src/$id"/input.z? "$stage/$id/"
    printf '%s\n' "$@" >"$stage/$id/scripts/$name.txt"
    echo "$name ($# inputs)" >&2
}

session 28uhmejlntcbccqm jigsaw ' ' east 'take all' inventory west northeast 'examine fence' east look west southwest west look
session nwsrknyhdae8u0a3 break-in ' ' stand 'search desk' 'take rucksack' 'open it' inventory 'open door' east look 'examine street light' wait look
session 5e23lnq25gon9tp3 devours 'examine desk' 'push second button' up north look south down 'push basement button' down north look
session bv8of8y9xeo7307g theatre ' ' 'examine posters' northeast 'search hooks' southwest northwest look southeast up look inventory
session 00wlim27k5d1hmf2 weather ' ' east 'examine stream' northeast look 'examine hill' southwest south look north west 'examine bridge'
session eba0215er02csy6d cavern 1 1 2 1 2 2 1 1 1 2 1 2
mv -T -- "$stage" "$dest"
