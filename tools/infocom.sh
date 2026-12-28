#!/usr/bin/env bash
# Prepare pinned Infocom sources and story files in a new or empty directory.
set -euo pipefail
if [[ $# != 1 || -z $1 ]]; then
    echo "usage: $0 DIRECTORY" >&2
    exit 2
fi
dest=${1%/}
cache=${INFOCOM_CACHE:-$(dirname "$0")/../.fixturecache/infocom}
mkdir -p -- "$cache" "$(dirname "$dest")"
stage=$(mktemp -d -- "$dest.tmp.XXXXXXXX")
trap 'if [[ -d $stage ]]; then rm -r -- "$stage"; fi' EXIT

games=(
    'zork1 zork1.z3 97b7b3d68c075dd9af7da499c3e9690ada3471fd'
    'zork2 zork2.z3 3da9661098809788a99cef00f00c865c6c204f96'
    'zork3 zork3.z3 3ec9ed412b5f3cafe65d83c727d07db1fe4a86a8'
    'enchanter z4.z3 472c3b938010e0beb54189284e35ab9ac1bba25e'
    'planetfall planetfall.z3 7e7af123451789d7d1e59a057e299d6ceed43df8'
    'hitchhikersguide s4.z3 128885503222367dea5cfed81af3ffeeafd173e4'
    'trinity tr.z4 16a024ce6bc5b9da85f42e65d7f9fd93b32c808c'
    'sorcerer sorcerer.z3 6417e1efd7debc9c7ad188608ad01c1ff9d08302'
    'wishbringer j2.z3 e46c2ed7467cb98c59e6738f7ef8b897bfcbf7fd'
)

for i in "${!games[@]}"; do
    read -r game story revision <<<"${games[i]}"
    printf '[%d/%d, %ds] %s\n' "$((i + 1))" "${#games[@]}" "$SECONDS" "$game" >&2
    repo=$cache/$game
    if [[ ! -f $repo/HEAD && ! -e $repo/.git ]]; then
        git init -q --bare "$repo"
    fi
    if ! git -C "$repo" cat-file -e "$revision^{commit}" 2>/dev/null; then
        git -C "$repo" fetch -q --depth=1 "https://github.com/historicalsource/$game" "$revision"
    fi
    dir=$stage/$game
    mkdir -p "$dir/source"
    git -C "$repo" archive "$revision" -- ':(glob)*.zil' | tar -x -C "$dir/source"
    git -C "$repo" show "$revision:COMPILED/$story" >"$dir/input.${story##*.}"
    echo "${story%.*}.zil" >"$dir/root"
    echo "$revision" >"$dir/revision"

    case $game in
        enchanter) echo 7e30 >"$dir/routine" ;;
        planetfall) echo beec >"$dir/routine" ;;
        zork1) touch "$dir/restore-tabs" ;;
    esac

    # Compatibility fixes for the pinned revisions only.
    fixed=$dir/assisted
    case $game in
        zork2|planetfall|trinity|sorcerer) cp -r "$dir/source" "$fixed" ;;
    esac
    case $game in
        zork2) sed -i '1559s/>$//;1560s/$/>/' "$fixed/2actions.zil" ;;
        planetfall)
            sed -i '3089c\\t(FLAGS ACTORBIT)>' "$fixed/comptwo.zil"
            sed -i '5a <GLOBAL MOVES 0>' "$fixed/planetfall.zil"
            ;;
        sorcerer) sed -i '1157s/<NOT <NOT ,LIT>/,LIT/;1158d' "$fixed/verbs.zil" ;;
        trinity) sed -i '111s/\\ / /' "$fixed/verbs.zil" ;;
    esac
done

printf '%s\n' look inventory score north south east west up down wait again look inventory score >"$stage/movement.txt"
sed '3a examine\nme' "$stage/movement.txt" >"$stage/commands.txt"
mv -T -- "$stage" "$dest"
