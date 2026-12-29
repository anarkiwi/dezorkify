#!/usr/bin/env bash
# Materialize the pinned IF Archive corpus for roundtrip --stories-only.
set -euo pipefail
if [[ $# == 0 || -z $1 || -e $1 ]]; then
    echo "usage: $0 NEW_DIRECTORY [ID ...]" >&2
    exit 2
fi
root=$(cd "$(dirname "$0")/.." && pwd)
cache=${IFARCHIVE_CACHE:-"$root/.fixturecache/ifarchive"}
dest=${1%/}
shift
declare -A requested=()
for id in "$@"; do
    [[ $id =~ ^[a-z0-9]+$ ]]
    requested[$id]=1
done
mkdir -p -- "$cache" "$(dirname "$dest")"
stage=$(mktemp -d -- "$dest.tmp.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
manifest="$root/tests/ifarchive.tsv"
total=$(wc -l <"$manifest")
if (( $# )); then total=${#requested[@]}; fi
n=0
declare -A seen
while read -r id language path sha; do
    [[ $id =~ ^[a-z0-9]+$ && $path =~ ^[a-zA-Z0-9_./+-]+\.z[34568]$ && $path != *..* && $sha =~ ^[a-f0-9]{64}$ ]]
    [[ ! -v seen[$sha] ]] || { echo "duplicate story $path" >&2; exit 1; }
    seen[$sha]=1
    if (( $# )) && [[ ! -v requested[$id] ]]; then continue; fi
    file="$cache/$id.${path##*.}"
    if [[ ! -f $file ]]; then
        curl -fsSL --retry 3 --max-time 90 "https://www.ifarchive.org/if-archive/games/zcode/$path" -o "$stage/download"
        echo "$sha  $stage/download" | sha256sum --check --status || { echo "checksum mismatch: $path" >&2; exit 1; }
        mv -- "$stage/download" "$file"
    fi
    dir="$stage/$id"
    mkdir "$dir" "$dir/scripts"
    story="$dir/input.${path##*.}"
    cp -- "$file" "$story"
    echo "$sha  $story" | sha256sum --check --status || { echo "bad cache: $file" >&2; exit 1; }
    case $language in
        english) commands=(look inventory 'examine me' wait north south east west 'take all' inventory 'drop all' look) ;;
        french) commands=(regarder inventaire attendre nord sud est ouest 'prendre tout' inventaire) ;;
        german) commands=(schau inventar warte norden süden osten westen 'nimm alles' inventar) ;;
        italian) commands=(guarda inventario aspetta nord sud est ovest 'prendi tutto' inventario) ;;
        spanish) commands=(mira inventario espera norte sur este oeste 'coge todo' inventario) ;;
        swedish) commands=(titta inventarie vänta norr söder öster väster 'ta allt' i) ;;
        dutch) commands=(kijk i wacht noord zuid oost west 'pak alles' i) ;;
        danish) commands=(se i vent nord syd øst vest 'tag alt' i) ;;
        russian) commands=(осмотреться инвентарь ждать север юг восток запад) ;;
        slovenian) commands=(poglej i čakaj sever jug vzhod zahod) ;;
        lojban) commands=(i n s e w) ;;
        *) echo "missing script for $language" >&2; exit 1 ;;
    esac
    printf '%s\n' "${commands[@]}" >"$dir/scripts/$language.txt"
    ((++n))
    if (( n == 1 || n % 20 == 0 || n == total )); then
        printf '[%d/%d] %s (%d games/min)\n' "$n" "$total" "$path" "$((60*n/(SECONDS+1)))" >&2
    fi
done <"$manifest"
if (( n != total )); then
    echo "expected $total stories, found $n" >&2
    exit 1
fi
printf '%s\n' '' '' i z n s e w i >"$stage/short.txt"
mv -T -- "$stage" "$dest"
