#!/usr/bin/env bash
# Prepare pinned Infocom sources and story files in a new or empty directory.
set -euo pipefail
archives_only=false
if [[ ${1:-} == --archives-only ]]; then
    archives_only=true
    shift
fi
if [[ $# != 1 || -z $1 ]]; then
    echo "usage: $0 [--archives-only] DIRECTORY" >&2
    exit 2
fi
dest=${1%/}
cache=${INFOCOM_CACHE:-$(dirname "$0")/../.fixturecache/infocom}
mkdir -p -- "$cache" "$(dirname "$dest")"
stage=$(mktemp -d -- "$dest.tmp.XXXXXXXX")
trap 'if [[ -d $stage ]]; then rm -r -- "$stage"; fi' EXIT

# Repository, entry stem with story extension, revision, optional story path.
# A SHA-256 after the path identifies an external Infocom Catalog story.
games=(
    'abyss abyss.z6 5ebc77a2febac0de6592cef391c61406d5fe8652'
    'amfv s5.z4 f575c5777a089f3e3e002c722a1ed31fd48ef605'
    'arthur arthur.z6 0f40a557e944c985c7b7c263798c5cbf70847e37 arthur-r74-s890714.z6 57bc01b8f80ec79e583b5f8c5b9fc5227af8baa770906e372d5cc538ffff511a'
    'ballyhoo m4.z3 9f779e8025e6fcc0b192d7d39dfc953d029d8744'
    'beyondzork z.z5 1022cc4be31006c61904fd471d34bf2771a4ffc0 z.zip'
    'borderzone spy.z5 5c80126798adc8c683ff7e03468b284cacb7f5ea'
    'bureaucracy b.z4 8907a9fa3a95b009f4676c60b18daec47871d21c'
    'cutthroats toa.z3 2febadb9508b74d113e0bb3c1d7816063acf23bd'
    'deadline deadline.z3 2602bd50e81e41f731de179f2615e62a3a0d774c'
    'enchanter z4.z3 472c3b938010e0beb54189284e35ab9ac1bba25e'
    'hitchhikersguide s4.z3 128885503222367dea5cfed81af3ffeeafd173e4'
    'hitchhikersguide-gold nhitch.z5 c94362d3f0e9d2742e96f6d32941fb5206e6aa0d nhitch.zip'
    'hollywoodhijinx anthill.z3 e93d08596db4297d46f3ac0065a546d27f036e74'
    'infidel infidel.z3 dca8235af85e3d69bd49119cade8fff5ac8eb271'
    'infocom-sampler sampler.z3 6dad425cf34a951be3535acaca031e68bffa8c21'
    'journey journey.z6 ac20a69920b90598e3e8dc8a2ae83d45bee267e6'
    'leathergoddesses x1.z3 17cbbc13bae76a159381aa8e6d770f733833c71a'
    'leathergoddesses-gold x1.z5 2b1e08565565f6ad95f6714fd8e0991e6c0e9cc5'
    'lurkinghorror h1.z3 51d806017f4cc630ede28ca4d92b9c7e9b9f0361'
    'minizork-1982 zork.z3 c369f869c71e0aac5cfa8147c211ac0e39a5f565'
    'minizork-1987 mini.z3 a233411aa6951efdf3f08caf30207b870927a949'
    'minizork2-1988 mini2.z3 8bae96dfcccc408101fc2e817b97998135d2ff39'
    'moonmist m5.z3 c85885ffa2a63a52ec6253cb3ecb07d1618dcaf9'
    'nordandbert j3.z4 91bb67cfcd96b1bfab0fb3a2d0c5d43557ac350b'
    'planetfall planetfall.z3 7e7af123451789d7d1e59a057e299d6ceed43df8'
    'planetfall-gold s3.z5 9d2899a2c93d2a77be83cf2f0a91f5740bc464f5 s3.zip'
    'plunderedhearts r1.z3 f3db3722c68966ad5675406938776b8ab017a47b'
    'restaurant h2.z6 0a978d3bdc6605a77b6182c0d75f9f805bac493e'
    'seastalker j1.z3 258f8255c61b929d03223a9a598831161463fb3d'
    'sherlock gamesound.z5 85ab6e5385446cb1ac8cdfe1007cbb372407c76e gamesound.zip'
    'shogun a5.z6 38a0cd0a798207933761f652a8bf242d48e6fcf2 COMPILED/a5.zip'
    'sorcerer sorcerer.z3 6417e1efd7debc9c7ad188608ad01c1ff9d08302'
    'spellbreaker z6.z3 6f83ba4c285d665362bbcd254cc52852d848803a'
    'starcross starcross.z3 3ceaa9f206b8bc6422e95b5ae7fe257fc123d38f'
    'stationfall s6.z3 5d05d5e269f22c73e20d098fb5fdbe68f5286616 s6.zip'
    'suspect m3.z3 a18e10097d098c0afc2daf55f8202c31702f4b63 m3.zip'
    'suspended suspended.z3 ce4b8edf322227593bb8bb96b9f693ee7fb169ac'
    'trinity tr.z4 16a024ce6bc5b9da85f42e65d7f9fd93b32c808c'
    'wishbringer j2.z3 e46c2ed7467cb98c59e6738f7ef8b897bfcbf7fd'
    'wishbringer-gold wishbringer.z5 b10574e8dba22726296a6b51fa85ac738f1700cb wishbringer-invclues-r23-s880706.z5 a9f5b3b3266c96b97ada128124a28dd9ade5f3fa6e2108f9e0987ff0ded783da'
    'witness witness.z3 8fe092a4b12c91546e03a41f5bb61245d98a4077'
    'zork-german zork1.z6 d5aebbbe4eb049d0375682f44a4eb12a51149c0e zork1.zip'
    'zork1 zork1.z3 97b7b3d68c075dd9af7da499c3e9690ada3471fd'
    'zork1-gold zork1.z5 89aea22aaea5be5fccae5296a7b8daf388281793 zork1.zip'
    'zork2 zork2.z3 3da9661098809788a99cef00f00c865c6c204f96'
    'zork3 zork3.z3 3ec9ed412b5f3cafe65d83c727d07db1fe4a86a8'
    'zorkzero zork0.z6 39e4c17d6f8d971aa998f2a57aebbacab1cc02a9 zork0.zip'
)

if ! "$archives_only"; then
    games+=('checkpoint spy.z4 2844b267ff427564729e2efd596ffafe3cf890d5')
fi

for i in "${!games[@]}"; do
    read -r game story revision path digest <<<"${games[i]}"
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
    input=$dir/input.${story##*.}
    if [[ -n $digest ]]; then
        if [[ -f $cache/$path ]]; then
            cp "$cache/$path" "$input"
        else
            curl -fsSL --retry 3 "https://eblong.com/infocom/gamefiles/$path" -o "$input"
        fi
        (cd "$dir" && echo "$digest  ${input##*/}" | sha256sum --check)
        if [[ ! -f $cache/$path ]]; then
            cp "$input" "$cache/$path"
        fi
    elif [[ $game == checkpoint ]]; then
        # The archived spy.zip contains an early Journey build.
        cp -r "$dir/source" "$dir/build"
        (cd "$dir/build" && timeout -k 10 300 zilf spy.zil --asm-options=-r,1,-s,000000)
        mv "$dir/build/spy.z4" "$input"
        rm -r -- "$dir/build"
    else
        git -C "$repo" show "$revision:${path:-COMPILED/$story}" >"$input"
    fi
    if [[ $game == minizork-1982 ]]; then
        # Reconstruct the missing entry file from zork.xzap's insert order.
        printf '<INSERT-FILE "%s">\n' dungeon syntax macros clock main parser demons crufty verbs actions fights melee >"$dir/source/zork.zil"
    fi
    if [[ ! -f $dir/source/${story%.*}.zil || $(od -An -tu1 -N1 "$input") -ne ${story##*.z} ]]; then
        echo "Invalid source or story version for $game" >&2
        exit 1
    fi
    echo "${story%.*}.zil" >"$dir/root"
    echo "$revision" >"$dir/revision"

    case $game in
        enchanter) echo 7e30 >"$dir/routine" ;;
        planetfall) echo beec >"$dir/routine" ;;
        zork1) touch "$dir/restore-tabs" ;;
    esac

    case $game in
        zork1|zork1-gold) script=mailbox ;;
        hitchhikersguide|hitchhikersguide-gold) script=bedroom ;;
        *) script= ;;
    esac
    if [[ -n $script ]]; then
        mkdir "$dir/scripts"
        cp "$(dirname "$0")/scripts/$script.txt" "$dir/scripts/"
    fi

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
