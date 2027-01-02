# ZIL round-trip regression tests

Set up [LLVM 22 and the recovery plugin](zil.md#mlir-setup) for the CLI. Install GNU coreutils and ZILF 1.10 with ZAPF on `PATH`. Run only trusted sources. ZILF evaluates compile-time code. Keep the corpus, compiler output, reports and transcripts local. The repository's Docker `test` stage runs a small fixture without downloading the Infocom corpus.

## Run

```sh
bash tools/infocom.sh out/infocom
dezorkify roundtrip out/infocom out/before --jobs 2
# After rebuilding the CLI with the changes under test
dezorkify roundtrip out/infocom out/after --jobs 2 --baseline out/before/report.json
```

The setup script needs Git, tar, curl, GNU sed and coreutils. It prepares 48 cases from pinned [historicalsource](https://github.com/historicalsource) revisions, covering all 35 published Z-machine titles, five Solid Gold editions, German Zork I, three Mini-Zorks, the Infocom Sampler and three unfinished games. The stories comprise 28 version 3, five version 4, eight version 5 and seven version 6 inputs.

The cache defaults to `.fixturecache/infocom`. Set `INFOCOM_CACHE` to use existing repositories named by game. Arthur and Wishbringer Gold lack bundled stories. The script verifies their SHA-256 digests against pinned values after copying the cached files or downloading them from the [Infocom Catalog](https://eblong.com/infocom/). Some repositories use `.zip` for a raw Z-machine story.

[Checkpoint](https://eblong.com/infocom/#checkpoint) has source but its bundled story belongs to Journey. Setup compiles `spy.zil` with ZILF using synthetic release 1 and serial 000000 as the reference. That case measures recovery from a modern build. Use `bash tools/infocom.sh --archives-only out/infocom` to prepare the 47 archived cases without running a compiler. Both modes work offline with a populated cache.

Source controls are provisional. A repository can contain source and a story from different revisions. Sorcerer and Wishbringer have conflicting build records. Mini-Zork 1982 lacks an entry file, so setup uses the include order in `zork.xzap`. Several version 6 games require [ZilLib](https://eblong.com/infocom/#zillib) files outside their repositories. Their source builds can fail even when the archived story runs.

Each run needs a new output directory outside the corpus. Workers process independent games. The default is one worker. Each ZILF invocation has a five-minute timeout. Use the same version of ZILF, input files, seeds and per-prompt budget for both runs.

## Validating external builds

Supply a directory containing one compiled file per game. The filename is the optional literal prefix followed by the corpus game directory name and the archive's version extension. A game directory named `demo` with a V5 archive uses `build-demo.z5` in this example.

```sh
dezorkify roundtrip games out/check --compiled builds --compiled-prefix build-
dezorkify roundtrip games out/next --compiled next-builds --compiled-prefix build- --baseline out/check/report.json
```

External mode needs no ZILF or MLIR installation. It skips source builds, recovery and assisted retries. The `recovered` arm records the supplied filename, SHA-256, byte identity, object and bytecode comparisons, and the usual seeded replay checks. Emission counts stay zero because this run observes no source emission. Missing, unreadable and wrong-version builds count as failed builds. The score denominator still covers the whole corpus. Use `--stories-only` for the same archive fault and input handling as a story-only recovery run.

Compare reports with the same prefix, archive corpus and replay settings. As with native builds, inspect `benchmark.total.exact` for the number of games matching every transcript and object snapshot. A successful command without a baseline means the measurement completed, even if some builds failed or diverged.

## Reusing ZILF builds

Roundtrips cache successful builds under `.cache/zilf` in the working directory. Set `DEZORKIFY_ZILF_CACHE` to a private directory outside the corpus to share builds across worktrees or mounted containers. Set it to an empty string or use `--no-zilf-cache` to skip both lookup and storage. Remove the cache when idle to reclaim space. It can contain original story material.

The key covers the ZILF and ZAPF executable contents, arguments (including release and serial), and compiler input names and contents. Controls include every file copied from the source directory. Recovery includes the generated ZIL and any supplied frequency table. Keep includes within that set. Disable caching for compile-time code that reads external files, environment settings or the clock.

A hit restores verified build outputs and the compiler log into the new run directory. The CLI prints `ZILF cache hit` for that build. Decompilation, comparison and VM replay still run with the requested settings. Failed compilations and branch relaxation always run fresh. Quality-only runs skip the build cache.

The test and MLIR Docker targets share a separate layer of fixed ZIL fixtures with serial `000000`. The layer depends on the pinned compiler and fixture sources. Local tests reuse the build cache for isolated ZIL inputs.

## Read the results

`report.json` contains a corpus fingerprint, settings, per-game results, summary scores and regressions. For example, to inspect the first parser difference for Zork I, read `games.zork1.recovered.runs["commands:1"]` and compare the indicated stops in `zork1/archive/commands:1.jsonl` and `zork1/recovered/commands:1.jsonl`. Stop zero is startup. Stop one follows the first input line, which may answer a key prompt.

| Result | Meaning |
| --- | --- |
| control | Compile the archived source with the story's release and serial |
| recovered | Decompile the story with the default sweep and compile the result |
| assisted_control | Use a separate compatibility copy if the source build fails |
| assisted_recovered | Retry failed recovery with an explicit routine or text repair |
| relaxed | Assemble a copy with expanded conditional branches after a ZAPF range failure |
| runs | Compare each build with the archive |
| versus_control | Compare recovered output with the successful source build, including a fallback if used |

Only attempted builds have per-game records. Assisted summary scores use the automatic build whenever it succeeds. A score is 100 times the exact passes divided by all game, script and seed combinations. Failed builds receive zero passes. The shared scripts exercise movement and a parser clarification. Both editions of Zork I also exercise containers, inventory, light and combat. Both editions of The Hitchhiker’s Guide to the Galaxy exercise clothing, a pocket and a timed sequence. Each script runs with seeds 1, 2 and 3. They do not establish full gameplay equivalence.

Each replay compares the sequence of stops, output text, upper window, window events, input room and typed length, timer interval and errors. It ignores relocated PCs, timer routine addresses and instruction counts. A fault or budget stop in the archive invalidates the run. Either in a rebuild fails the replay. The report lists all differing stop indices, the matching prefix and the fields that first differ where both stops exist. Differences include spelling, whitespace and inventory order.

With `--baseline`, a lost emission or build, fewer emitted instructions or lower object F1 in a recovered build, changed archive transcript, newly different transcript or object-state stop, shorter matching prefix, lost pass or new fault or budget stop fails the command. An automatic success replacing a fallback is checked against the earlier fallback as well. Without a baseline the command records discrepancies and exits successfully if measurement completes. Invalid inputs and incompatible baselines are errors.

### Paths and object state

Each game's `execution` counts distinct archive routine entries, basic block entries, instructions and conditional branch outcomes visited across all scripts and seeds. The totals include sweep candidates. Each conditional branch contributes two possible outcomes, even if one is unreachable. `undecoded` lists executed PCs absent from the disassembly.

Each run's `objects.mismatches` lists stops with different object state or a missing stop. `first` identifies the first differing object at a shared stop, with values in parent, sibling, child and attribute-bitmask order. The comparison uses object numbers, including unnamed objects. The recovered emitter preserves numbering. A control from another revision can differ in numbering or attribute allocation. The comparison excludes property data and globals, which can contain relocated addresses.

`object_state_passed` counts matching state sequences separately from the transcript score. A baseline containing state measurements gates new differences. Older reports still check the transcript.

### Long branches

When ZAPF reports an out-of-range conditional branch in automatic recovery, the runner copies the assembly into a separate `relaxed/` directory. It inverts the branch over an unconditional jump to the original target and reruns ZAPF. Subsequent layout passes can expose additional long branches. Inspect `expanded_branches`, the resulting assembly and `build.log` in the relaxed case. The original source, assembly and compiler diagnostics stay in `recovered/`.

`summary.relaxed` counts only this additional route to a working story. It uses the same scripts, seeds and total scheduled replay denominator. A relaxed build never contributes to `benchmark.total.built` or `exact`. A baseline with successful relaxed builds checks them against either direct recovery or the new relaxed build.

### Title results

`benchmark.total` counts games, emissions, builds and exact titles. An exact title requires a successful automatic build and matching transcripts and object state on every scheduled replay. `versions` and `compilers` group these counts by story version and compiler signature in header bytes 60 through 63. Unrecognized signatures appear as `unknown`. With a baseline, `gained` and `lost` list changes in exact titles. A loss fails the check.

`benchmark.diagnostics` counts affected titles once per compiler error code. Each failed build's `diagnostics` counts individual occurrences. `benchmark.first_divergence` groups replays by their first differing stop. A transcript difference takes precedence over a simultaneous object difference. A later fault can still appear in the separate fault total.

### Diagnostics

* `comparison` contains [structural routine matches](zil-metrics.md) against the archived story for both builds. Compiler transformations can change instruction sequences even for unchanged source.
* `objects` compares the initial multiset of nonempty short names and the multiset of (name, parent name) pairs. Each occurrence matches at most once. F1 is twice the matched count divided by the sum of both counts, or null for two empty sets. Objects with duplicate names can still be ambiguous.
* Recovered builds report emitted ROOM, OBJECT and SYNTAX counts, routine count, instruction coverage and complexity distributions. Per-routine data is in `metrics.json`. Coverage depends on which routines were discovered.
* Each build directory retains the source, `build.log`, assembly and any story produced. Structural and object scores are diagnostic. They do not gate a replay.

## Non-Infocom games

[The IF Archive](https://www.ifarchive.org/indexes/if-archive/games/zcode/) provides the raw story files. [The manifest](../tests/ifarchive.tsv) pins 386 distinct IFDB entries by ID, collection, relative archive path and SHA-256. The sample includes 8 version 3, 300 version 5 and 78 version 8 stories from 11 language collections. Each digest and ID occurs once. Translations can have separate entries. Games distributed only as ZIP or Blorb files are outside the sample.

```sh
bash tools/ifarchive.sh out/ifarchive/corpus
dezorkify roundtrip --stories-only out/ifarchive/corpus out/ifarchive/before --jobs 4
dezorkify roundtrip --stories-only out/ifarchive/corpus out/ifarchive/after --jobs 4 --baseline out/ifarchive/before/report.json
```

The setup script needs Bash, curl and GNU coreutils. Set `IFARCHIVE_CACHE` to change the default `.fixturecache/ifarchive` cache. Setup verifies cached files and can run offline with a populated cache. A checksum mismatch stops setup. Keep downloads and generated files local. Run the compiler in an isolated environment without credentials or network access, with read-only inputs and a separate writable output directory. ZILF can execute code during compilation.

`--stories-only` skips source builds and source comparisons. It needs no `source/` or `root`. The runner uses a shared interpreted program and fresh machine state per replay. In this mode a line is limited to the remaining character capacity of the current prompt. The shared script starts with two returns and tries short commands. The second script uses commands selected by collection. A game can use a different language or require menu choices. Exact matches can cover only the introductory screens.

Read `summary.archive` for the number of games loaded and valid reference replays. Unreadable stories appear under `archive_error`, and invalid reference stops under `archive_failures`. These cases remain in the denominator. Read `summary.recovered` for emitted stories, successful builds and exact replays. Inspect each game's `recovered.error` and `recovered/build.log` for failures. See [ZIL recovery](zil.md) for Inform layout support and its limits.

### Comparing experimental Inform recovery

`zil` and `roundtrip` accept `--experimental-inform` to enable extra dispatch and property inference, shared print literals and custom alphabets. These changes can alter mixed data and relocated text. Compare the experiment with a default build on the same inputs. The report records the option as `experimental_inform` at top level, so the same baseline can be used across modes.

```sh
dezorkify roundtrip --stories-only --experimental-inform out/ifarchive/corpus out/ifarchive/trial --jobs 4 --baseline out/ifarchive/before/report.json
```

### Longer archive sessions

Use the same downloaded games to run a separate set of title-specific scripts. They include Space at title prompts in Jigsaw and Break-In, numbered choices in Cavern of Doom, and navigation and object interactions in All Things Devours, Theatre and Weather.

```sh
bash tools/ifarchive-paths.sh out/ifarchive/corpus out/ifarchive/paths
dezorkify roundtrip --stories-only out/ifarchive/paths out/ifarchive/paths-before --jobs 4
```

Check the archived transcripts for which actions succeeded. Compare this set only to its own baseline. These extra scripts leave the full corpus fingerprint unchanged.

## Custom corpus

Put shared plain-text `*.txt` scripts at the corpus root and game-specific scripts under each game's `scripts/` directory, one input per line. Each game needs at least one applicable script. Give shared and local scripts distinct filenames. Each immediate subdirectory is a game. Include one `input.z3` (or another supported story version), a flat `source/` directory of ZIL files and a `root` file with the entry filename. Changing the scripts requires a new baseline. Set `--seeds 1,2` and `--budget 1000000` to control replay.

Optional files apply only on failure. An `assisted/` directory supplies an alternative source tree. A `routine` file supplies one hexadecimal routine header address. A `restore-tabs` marker replaces Unicode replacement characters with tabs in the generated ZIL. Use it only for verified tab corruption.

The pinned corpus uses routine hints for Enchanter and Planetfall and restored tabs for Zork I. Source compatibility copies repair Zork II's misplaced COND delimiter, Planetfall's truncated object and missing MOVES declaration, Sorcerer's malformed predicate and Trinity's escaped space in a routine name.

## Searching pass orders

Install `stoneburner-mlir==0.3.2` and `llvm-irbridge==0.3.0`. Set `Z_PLUGIN` to the [built plugin](zil.md#mlir-setup) and put `dezorkify`, `zilf` and `zapf` on PATH. The study uses the optimizer and plugin from the adjacent `z.json` and records their irbridge fingerprint. Choose held-out title directories before examining results. Keep releases and translations together. The adapter rejects duplicate story bytes.

```sh
dezorkify roundtrip games out/profile --stories-only --record-mlir --jobs 4
python3 tools/study.py games out/search --jobs 4 --budget 12 \
  --depth 2 --pass mem2reg --pass cse --pass sccp --holdout lamp clock
```

Stoneburner-MLIR enumerates prefixes by length and name before mandatory recovery. Repeated stages are allowed. The budget counts distinct challenger pipelines, including failed attempts. The empty prefix is the free reference. The native evaluator checks the reported pass order and rejects regressions against that reference before scoring. Set `--ttl` to bound seconds per native run. A transformation can produce valid MLIR while losing instruction boundaries needed by the writer.

Under `development/`, inspect `plan.json` for fingerprints, `result.json` for arm IDs, failures and recommendations, `recovery/report.json` for the reference and `trial-*/recovery/report.json` for completed trials. The ledger is `ledger.sqlite`. Each title’s `recovered/` directory contains `story.mlir`, `passes.json`, `solve.json` and `facts.json`. Keep artifacts local because they contain story data.

Repeat the same study command with `--resume` to continue. Successful measurements are cached and failed pipelines retried. Add `--confirm ARM` with the ID of a recommended schedule to lock the choice and evaluate the held-out titles. The replay regression gate protects individual cases. Stoneburner compares exact titles, builds, transcript matches, object matches and matching prefix lengths. Timing is diagnostic. A positive result applies only to the tested inputs. Adoption requires a separate code change.

### Discovering distinct pipeline states

Pass `--profiles out/profile --projection-budget N` to `tools/study.py` to use Stoneburner MLIR's corpus search. Each projection runs a prefix with mlir-opt on one recorded development module. The budget includes empty-prefix evaluations. The adapter checks story and IR digests, considers only the development titles and prunes duplicate vectors of output digests. The separate replay budget applies to complete native evaluations. The profiles must come from the empty prefix without emission overrides. Use enumeration when pass history or timing is part of the objective.

### Discovering facts and testing emission plans

Run these commands from the project root with the same environment as pipeline search.

```sh
python3 -m tools.plan profile out/profile --holdout lamp clock >out/decisions.json
python3 -m tools.plan probe games out/probes --jobs 4 --budget 12 \
  --holdout lamp clock >out/experiments.json
```

`profile` reads [planner decisions](zil-metrics.md) and initializer observations. For each decision kind it finds a minimum set of categorical predicates that preserves the observed sets of choices. The model lists witness pairs, the columns that separate them and contradictory observations that remain ambiguous even with all available predicates. Match counts are per distinct predicate vector and label. A match explains what the writer chose. It cannot certify that the choice was correct.

`probe` builds its own baseline from story directories. Use a small panel of trusted inputs. It takes turns across titles, testing one representative per distinct question within each title. A question specifies the current form, replacement, access pattern, demand and conflict evidence. Overlapping words are excluded. Each trial changes one initializer and runs the affected title through native compilation and replay. A regression supplies a negative label. Exact recovery without losses supplies a positive label. Inexact results without new losses are inconclusive and excluded from rule synthesis.

The development planner combines individually exact alternatives, minimizing unnamed words and then edits. It verifies the combination and excludes failing assignments before replanning. Its candidate space is limited to sampled sites. The probe budget applies separately to development substitutions, joint plans and held-out substitutions. The per-title baselines are free. Set `--ttl` to limit seconds per native run. Use `--resume` with identical inputs to reuse observations. Rules freeze before held-out trials. Nothing is automatically deployed.

For a manual counterfactual, use `roundtrip --record-mlir --emission-plan choices.json`. The plan maps each affected title to its input SHA-256 and a map of decimal byte addresses to available keys in `roles.sites[].forms`. An example schema follows.

```json
{"lamp":{"sha256":"<story digest>","choices":{"2048":"table"}}}
```

The native evaluator rejects stale hashes, unknown or overlapping sites and unavailable forms. This experimental option permits deliberately wrong relocations. Use it only to measure alternatives. Keep the plan, reports, IR, recovered source and native logs together in a local ignored output directory.

### Searching for simpler expressions

Run an experiment on a trusted corpus with distinct development and held-out titles.

```sh
python3 -m tools.plan expressions games out/expressions \
  --holdout lamp clock --budget 12 --jobs 4 --with-source
```

The default control uses the normal writer. Add `--retain-expressions` to keep
optional call and random results, branch results, two-arm stack joins and arithmetic
operations in the control. This tests whether the search can independently
recover reductions from replay feedback. Ordinary operand inlining stays on.
Omit `--with-source` for story-only experiments.

Only exact controls enter the search. Each trial changes one decision and
runs the native regression checks. Among passing trials the planner minimizes
emitted stack operations, temporary storage, forms and then differing
subtrees of paired source routines. It verifies combined edits by replay
and freezes the learned predicates in `rules.json` before opening held-out
results. Inspect `result.json` for individual probes, joint outcomes,
confirmation and repeated reasons for retained operations. A limited sample
can miss improvements. An empty inventory identifies a gap in available
alternatives and cannot establish optimality.

For a native trial use a title's `expressions` map alongside or in place of
its initializer `choices` in the emission plan. Copy the decimal
`entry/pc/kind` key and a named alternative from the same story's
`planner.choices`. Unknown keys, unsupported alternatives and edits made
unavailable by another choice fail the trial. The writer accepts no source
text through this interface.
