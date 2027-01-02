//! Differential ZILF builds and deterministic replay of a local story corpus.
mod benchmark;
mod cache;
pub(super) mod coverage;
pub(super) mod quality;
mod relax;
pub(super) mod source;
mod tune;
use super::{hexadecimal, open, play};
use crate::{Disassembly, Object, Story, disassemble, zil};
use cache::hex;
use clap::Args;
use rayon::prelude::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    error::Error,
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
    time::Instant,
};
use std::{
    num::NonZeroUsize,
    sync::atomic::{AtomicUsize, Ordering},
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
type Traces = BTreeMap<String, Vec<Value>>;

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Emission {
    sha256: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    choices: BTreeMap<u32, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    expressions: BTreeMap<String, String>,
}

#[derive(Args)]
pub struct Options {
    /// MLIR stages before recovery, in order. Repeat to compose stages.
    #[arg(long = "pass", value_enum, requires = "record_mlir")]
    passes: Vec<tune::Stage>,
    /// Keep the source MLIR, solver facts and pass timings alongside replay results.
    #[arg(long)]
    record_mlir: bool,
    /// Retain optional expression operations for controlled discovery.
    #[arg(long, requires = "record_mlir")]
    retain_expressions: bool,
    /// Test specific initializer and expression renderings from a story-bound JSON plan.
    #[arg(long, requires = "record_mlir")]
    emission_plan: Option<PathBuf>,
    /// Directory of trusted game sources, stories and input scripts.
    corpus: PathBuf,
    /// New directory for builds, transcripts and report.json.
    output: PathBuf,
    /// Decompile and measure without ZILF or replay. Enforce the per-story time limit.
    #[arg(long, conflicts_with = "record_mlir")]
    quality_only: bool,
    /// Recover from binaries without compiling or comparing original sources.
    #[arg(long)]
    stories_only: bool,
    /// Replay external <prefix><game>.z<version> files instead of building.
    #[arg(long, conflicts_with_all = ["record_mlir", "quality_only", "experimental_inform", "no_zilf_cache"])]
    compiled: Option<PathBuf>,
    /// Literal filename prefix in the external build directory.
    #[arg(long, requires = "compiled")]
    compiled_prefix: Option<String>,
    /// Compile every build without reading or writing the ZILF cache.
    #[arg(long)]
    no_zilf_cache: bool,
    /// Try Inform dispatch inference and text packing.
    #[arg(long)]
    experimental_inform: bool,
    /// Compare source quality with a previous report. Gate build and replay regressions when replaying.
    #[arg(long)]
    baseline: Option<PathBuf>,
    #[arg(long, value_delimiter = ',', default_value = "1,2,3")]
    seeds: Vec<u32>,
    /// Instruction limit per prompt.
    #[arg(long, default_value_t = 1_000_000)]
    budget: u64,
    /// Concurrent games. Each worker runs at most one ZILF compiler.
    #[arg(long, default_value = "1")]
    jobs: NonZeroUsize,
}

impl Options {
    fn prefix(&self) -> String {
        self.passes
            .iter()
            .map(|stage| stage.name())
            .collect::<Vec<_>>()
            .join(",")
    }
}

fn files(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut paths = fs::read_dir(dir)?
        .map(|e| e.map(|e| e.path()))
        .collect::<std::io::Result<Vec<_>>>()?;
    paths.sort();
    Ok(paths)
}

fn fingerprint(dir: &Path) -> Result<String> {
    let mut hash = Sha256::new();
    for p in files(dir)? {
        if p.is_symlink() {
            return Err(format!("symlink in corpus: {}", p.display()).into());
        }
        hash.update(Sha256::digest(p.file_name().unwrap().as_encoded_bytes()));
        if p.is_dir() {
            hash.update(fingerprint(&p)?)
        } else {
            hash.update(Sha256::digest(fs::read(p)?))
        }
    }
    Ok(hex(&hash.finalize()))
}

#[derive(Default)]
struct Replay {
    traces: Traces,
    states: BTreeMap<String, Vec<coverage::State>>,
}

fn replay(
    story: &Story,
    dir: &Path,
    scripts: &[PathBuf],
    options: &Options,
    observer: &mut impl crate::Observer,
) -> Result<Replay> {
    let program = crate::Program::interpreted(Story::new(story.bytes().to_vec())?);
    let mut replay = Replay::default();
    for path in scripts {
        for &seed in &options.seeds {
            let name = format!(
                "{}:{seed}",
                path.file_stem()
                    .unwrap()
                    .to_str()
                    .ok_or("invalid script name")?
            );
            let args = play::Run::replay(path.clone(), seed, options.budget, options.stories_only);
            let mut bytes = Vec::new();
            let mut states = Vec::new();
            let result = play::observed(&args, program.clone(), &mut bytes, observer, |machine| {
                states.push(coverage::state(machine))
            });
            replay.states.insert(name.clone(), states);
            fs::write(dir.join(format!("{name}.jsonl")), &bytes)?;
            let mut stops = Vec::new();
            for line in std::str::from_utf8(&bytes)?.lines() {
                let mut stop: Value = serde_json::from_str(line)?;
                let fields = stop.as_object_mut().ok_or("invalid replay stop")?;
                fields.remove("pc");
                fields.remove("steps");
                if let Some(timer) = stop["timer"].as_object_mut() {
                    timer.remove("routine");
                }
                stops.push(stop);
            }
            if let Err(e) = result
                && stops.last().is_none_or(|s| s["stop"] != "fault")
            {
                return Err(e);
            }
            replay.traces.insert(name, stops);
        }
    }
    Ok(replay)
}

fn compare(expected: &[Value], actual: &[Value]) -> Value {
    let mismatches: Vec<_> = (0..expected.len().max(actual.len()))
        .filter(|&i| expected.get(i) != actual.get(i))
        .collect();
    let prefix = mismatches.first().copied().unwrap_or(expected.len());
    let pass = mismatches.is_empty() && !actual.iter().any(failed);
    let mut result = json!({"pass":pass,"mismatches":mismatches,"prefix":prefix,"expected":expected.len(),"actual":actual.len(),
        "stop":actual.last().map(|s|&s["stop"])});
    if !mismatches.is_empty() {
        result["first_difference"] = json!(prefix);
        if let (Some(a), Some(b)) = (expected.get(prefix), actual.get(prefix)) {
            result["fields"] = json!(
                a.as_object()
                    .unwrap()
                    .keys()
                    .filter(|k| a[*k] != b[*k])
                    .collect::<Vec<_>>()
            );
        }
    }
    result
}

fn overlap<T: Ord>(expected: Vec<T>, actual: Vec<T>) -> Value {
    let (a, b) = (expected.len(), actual.len());
    let mut remaining = BTreeMap::new();
    for key in expected {
        *remaining.entry(key).or_insert(0usize) += 1;
    }
    let mut matched = 0;
    for key in actual {
        if let Some(n) = remaining.get_mut(&key)
            && *n > 0
        {
            *n -= 1;
            matched += 1;
        }
    }
    json!({"expected":a,"actual":b,"matched":matched,"f1":zil::metrics::ratio(2.*matched as f64,a+b)})
}

fn objects(expected: &[Object], actual: &[Object]) -> Value {
    fn names(objects: &[Object]) -> Vec<&str> {
        objects
            .iter()
            .map(|o| o.name.as_str())
            .filter(|n| !n.is_empty())
            .collect()
    }
    fn placements(objects: &[Object]) -> Vec<(&str, Option<&str>)> {
        objects
            .iter()
            .filter(|o| !o.name.is_empty())
            .map(|o| {
                let parent = o
                    .parent
                    .checked_sub(1)
                    .and_then(|i| objects.get(i as usize))
                    .map(|p| p.name.as_str());
                (o.name.as_str(), parent)
            })
            .collect()
    }
    json!({"names":overlap(names(expected),names(actual)), "placements":overlap(placements(expected),placements(actual))})
}

struct Game<'a> {
    choices: BTreeMap<u32, String>,
    expressions: BTreeMap<String, String>,
    path: &'a Path,
    out: PathBuf,
    story: Story,
    scripts: &'a [PathBuf],
    options: &'a Options,
    original: Replay,
    paths: coverage::Paths,
}

impl Game<'_> {
    fn build(
        &self,
        arm: &str,
        found: &Disassembly,
        disassembly: std::time::Duration,
        tabs: bool,
        control: &mut Traces,
    ) -> Result<Value> {
        let dir = self.out.join(arm);
        fs::create_dir(&dir)?;
        eprintln!("{} {arm}", self.path.display());
        let mut report = json!({"built":false,"runs":{}});
        let source = match arm {
            "control" => Some("source"),
            "assisted_control" => Some("assisted"),
            _ => None,
        };
        let root = if arm == "relaxed" {
            "recovered.zil".into()
        } else if let Some(source) = source {
            for p in files(&self.path.join(source))? {
                fs::copy(&p, dir.join(p.file_name().unwrap()))?;
            }
            let root = fs::read_to_string(self.path.join("root"))?
                .trim()
                .to_owned();
            if !root.ends_with(".zil")
                || root.contains('/')
                || root.starts_with('-')
                || !dir.join(&root).is_file()
            {
                return Err(format!("invalid entry file {root}").into());
            }
            root
        } else {
            let start = Instant::now();
            let facts = if self.options.record_mlir {
                crate::mlir::lift(&self.story, found, &dir)?;
                crate::mlir::optimize(
                    &dir,
                    &self.options.prefix(),
                    Some(Path::new("stage.mlir")),
                    Some("passes.json"),
                )?;
                let stage = dir.join("stage.mlir");
                report["ir_sha256"] = json!(hex(&Sha256::digest(fs::read(&stage)?)));
                fs::rename(stage, dir.join("story.mlir"))?;
                crate::mlir::analyze(&self.story, &dir, true)?
            } else {
                crate::mlir::recover(&self.story, found)?
            };

            let (mut text, mut metrics) = match zil::emit(
                &self.story,
                found,
                self.options.experimental_inform,
                &facts,
                &self.choices,
                &self.expressions,
                self.options.retain_expressions,
            ) {
                Ok(pair) => pair,
                Err(e) if !self.choices.is_empty() || !self.expressions.is_empty() => {
                    return Err(e.into());
                }
                Err(e) => {
                    report["error"] = json!(e);
                    return Ok(report);
                }
            };
            let elapsed = disassembly + start.elapsed();
            report["mlir"] = tune::profile(&facts);
            report["quality_cost"] = metrics["quality_cost"].clone();
            report["roles"] = metrics["roles"]["counts"].clone();
            if !self.options.stories_only {
                let originals = quality::read(&self.path.join("source"))?;
                let mut comparison = source::compare(&originals, &text);
                source::identify(&mut comparison, &metrics["types"]["named_handlers"]);
                fs::write(
                    dir.join("source.json"),
                    serde_json::to_vec_pretty(&comparison)?,
                )?;
                if let Some(baseline) = &self.options.baseline {
                    let previous = baseline
                        .with_file_name(self.path.file_name().unwrap())
                        .join(arm)
                        .join("source.json");
                    if previous.try_exists()? {
                        let old = serde_json::from_slice(&fs::read(previous)?)?;
                        let mut delta = source::quality_delta(&old, &comparison);
                        if !delta.is_null() {
                            fs::write(
                                dir.join("quality.json"),
                                serde_json::to_vec_pretty(&delta)?,
                            )?;
                            let changes = delta["changes"].as_array().unwrap().len();
                            delta["changes"] = json!(changes);
                            comparison["zil"]["three_way"] =
                                delta.as_object_mut().unwrap().remove("zil").unwrap();
                            report["quality"] = delta;
                        }
                    }
                }
                let pairs = comparison["pairs"].as_array().unwrap();
                if !pairs.is_empty() {
                    report["quality_cost"]["subtrees"] = json!(
                        pairs
                            .iter()
                            .map(|p| p["different_subtrees"].as_u64().unwrap())
                            .sum::<u64>()
                    );
                }
                comparison["pairs"] = json!(comparison["pairs"].as_array().unwrap().len());
                report["source"] = comparison;
            }
            let zil = if self.options.stories_only {
                source::standalone(&text)
            } else {
                report["source"]
                    .as_object_mut()
                    .unwrap()
                    .remove("zil")
                    .unwrap()
            };
            let mut quality = quality::families(&metrics, elapsed, zil);
            if let Some(delta) = report["quality"].take().as_object_mut() {
                quality.as_object_mut().unwrap().append(delta);
            }
            metrics["quality"] = quality;
            fs::write(
                dir.join("metrics.json"),
                serde_json::to_vec_pretty(&metrics)?,
            )?;
            report["quality"] = metrics["quality"].take();
            report["types"] = metrics["types"].clone();
            report["coverage"] = metrics["coverage"].clone();
            report["distributions"] = metrics["distributions"].clone();
            report["routines"] = json!(metrics["routines"].as_array().unwrap().len());
            for form in ["ROOM", "OBJECT", "SYNTAX"] {
                let prefix = format!("<{form} ");
                report[form] = json!(text.lines().filter(|l| l.starts_with(&prefix)).count());
            }
            if tabs {
                report["tabs_restored"] = json!(text.matches(char::REPLACEMENT_CHARACTER).count());
                text = text.replace(char::REPLACEMENT_CHARACTER, "\t");
            }
            if self.options.experimental_inform
                && let Some(freq) = zil::packing::frequent_words(&self.story)
            {
                fs::write(dir.join("recovered_freq.zap"), freq)?;
            }
            fs::write(dir.join("recovered.zil"), text)?;
            if self.options.quality_only {
                report.as_object_mut().unwrap().remove("built");
                report.as_object_mut().unwrap().remove("runs");
                return Ok(report);
            }
            "recovered.zil".into()
        };
        let header = self.story.bytes();
        let release = u16::from_be_bytes([header[2], header[3]]);
        let serial = match std::str::from_utf8(&header[18..24]) {
            Ok(serial) if !serial.contains('\0') => serial,
            _ if self.options.stories_only => {
                report["error"] = json!("invalid story serial");
                return Ok(report);
            }
            _ => return Err("invalid story serial".into()),
        };
        let mut publish = None;
        if arm == "relaxed" {
            let count = relax::assemble(&dir, release, serial)?;
            if count == 0 {
                report["error"] = json!("branch relaxation failed");
                return Ok(report);
            }
            report["expanded_branches"] = json!(count);
        } else {
            let flags = format!("--asm-options=-r,{release},-s,{serial}");
            let args = [root.as_str(), flags.as_str()];
            let cache = if self.options.no_zilf_cache {
                None
            } else {
                cache::Entry::open(&dir, &args, |name| {
                    source.is_some() || name == root || name == "recovered_freq.zap"
                })
            };
            if cache
                .as_ref()
                .map(|c| c.restore(&dir))
                .transpose()?
                .unwrap_or(false)
            {
                eprintln!("{} {arm}: ZILF cache hit", self.path.display());
            } else {
                publish = cache;
                let log = fs::File::create(dir.join("build.log"))?;
                let status = Command::new("timeout")
                    .args(["-k", "10", "300", "zilf"])
                    .args(args)
                    .current_dir(&dir)
                    .stderr(log.try_clone()?)
                    .stdout(log)
                    .status()?;
                if !status.success() {
                    let log = fs::read(dir.join("build.log"))?;
                    report["diagnostics"] =
                        json!(benchmark::errors(&String::from_utf8_lossy(&log)));
                    if arm == "recovered"
                        && !relax::overflows(&String::from_utf8_lossy(&log)).is_empty()
                    {
                        report["branch_overflow"] = json!(true);
                    }
                    report["error"] = json!(format!("ZILF {status}"));
                    return Ok(report);
                }
            }
        }
        let file = dir.join(root).with_extension(format!("z{}", header[0]));
        let built = match open(&file) {
            Err(e) if self.options.stories_only => {
                report["error"] = json!(e.to_string());
                return Ok(report);
            }
            result => result?,
        };
        if let Some(cache) = publish
            && let Err(e) = cache.save(&dir)
        {
            eprintln!("ZILF cache write failed: {e}");
        }
        self.validate(arm, &built, found, report, control)
    }

    fn validate(
        &self,
        arm: &str,
        built: &Story,
        found: &Disassembly,
        mut report: Value,
        control: &mut Traces,
    ) -> Result<Value> {
        report["built"] = json!(true);
        report["bytes"] = json!(built.bytes().len());
        match self
            .story
            .objects()
            .and_then(|original| Ok(objects(&original, &built.objects()?)))
        {
            Ok(metrics) => report["objects"] = metrics,
            Err(e) => report["object_error"] = json!(e.to_string()),
        }
        match zil::metrics::compare(&self.story, found, built) {
            Ok(metrics) => report["comparison"] = metrics,
            Err(e) => report["comparison_error"] = json!(e),
        }
        let built_replay = replay(
            built,
            &self.out.join(arm),
            self.scripts,
            self.options,
            &mut (),
        )?;
        for (name, trace) in built_replay.traces {
            let Some(expected) = self.original.traces.get(&name) else {
                continue;
            };
            report["runs"][&name] = compare(expected, &trace);
            report["runs"][&name]["objects"] =
                coverage::differences(&self.original.states[&name], &built_replay.states[&name]);
            if matches!(arm, "control" | "assisted_control") {
                control.insert(name, trace);
            } else if let Some(reference) = control.get(&name) {
                report["versus_control"][&name] = compare(reference, &trace);
            }
        }
        Ok(report)
    }

    fn measure(&self) -> Result<Value> {
        let start = Instant::now();
        let found = disassemble(&self.story, &[], true);
        let disassembly = start.elapsed();
        let mut control = Traces::new();
        let header = self.story.bytes();
        let mut game = json!({"sha256":found.sha256, "version":header[0], "release":u16::from_be_bytes([header[2],header[3]]), "serial":String::from_utf8_lossy(&header[18..24])});
        game["compiler"] = json!(benchmark::compiler(header));
        if self.options.quality_only {
            game["recovered"] =
                self.build("recovered", &found, disassembly, false, &mut control)?;
            return Ok(game);
        }
        game["execution"] = self.paths.report(&found);
        if let Some(dir) = &self.options.compiled {
            let name = self
                .path
                .file_name()
                .unwrap()
                .to_str()
                .ok_or("invalid game name")?;
            let prefix = self.options.compiled_prefix.as_deref().unwrap_or_default();
            let file = format!("{prefix}{name}.z{}", header[0]);
            let mut report = json!({"built":false,"file":file,"runs":{}});
            fs::create_dir(self.out.join("recovered"))?;
            match open(&dir.join(file)) {
                Ok(built) if built.bytes()[0] == header[0] => {
                    report["sha256"] = json!(built.sha256());
                    report["byte_identical"] = json!(built.bytes() == header);
                    report = self.validate("recovered", &built, &found, report, &mut control)?;
                }
                Ok(_) => report["error"] = json!("compiled story version mismatch"),
                Err(e) => report["error"] = json!(e.to_string()),
            }
            game["recovered"] = report;
            return Ok(game);
        }
        if !self.options.stories_only {
            game["control"] = self.build("control", &found, disassembly, false, &mut control)?;
        }
        if game["control"]["built"] == false && self.path.join("assisted").exists() {
            game["assisted_control"] =
                self.build("assisted_control", &found, disassembly, false, &mut control)?;
        }
        game["recovered"] = self.build("recovered", &found, disassembly, false, &mut control)?;
        if game["recovered"]["built"] == false {
            if game["recovered"]["branch_overflow"] == true {
                game["relaxed"] =
                    self.build("relaxed", &found, disassembly, false, &mut control)?;
            }
            let hint = self.path.join("routine");
            let tabs = self.path.join("restore-tabs").exists();
            if tabs || hint.exists() {
                let hinted;
                let (analysis, time) = if hint.exists() {
                    let entry = hexadecimal(fs::read_to_string(hint)?.trim())?;
                    let start = Instant::now();
                    hinted = disassemble(&self.story, &[entry], true);
                    game["routine"] = json!(entry);
                    (&hinted, start.elapsed())
                } else {
                    (&found, disassembly)
                };
                game["assisted_recovered"] =
                    self.build("assisted_recovered", analysis, time, tabs, &mut control)?;
            }
        }
        for arm in ["recovered", "assisted_recovered"] {
            if game[arm].is_object() {
                quality::replay(&mut game[arm]);
            }
        }
        Ok(game)
    }
}

const ARMS: &[&str] = &[
    "control",
    "recovered",
    "assisted_control",
    "assisted_recovered",
    "relaxed",
];

fn regressions(old: &Value, new: &Value) -> Vec<String> {
    let mut lost = vec![];
    for (game, before) in old.as_object().unwrap() {
        let after = &new[game];
        if before["archive_error"].is_null() && before["reference"] != after["reference"] {
            lost.push(format!("{game} archive replay changed"));
        }
        for &arm in ARMS {
            let a = &before[arm];
            let b = if arm == "relaxed" && after["recovered"]["built"] == true {
                &after["recovered"]
            } else if after[arm].is_null() {
                &after[arm.trim_start_matches("assisted_")]
            } else {
                &after[arm]
            };
            if a["routines"].is_number() && b["routines"].is_null() {
                lost.push(format!("{game} {arm} emission"));
            }
            if a["built"] == true && b["built"] != true {
                lost.push(format!("{game} {arm} build"));
                continue;
            }
            if arm.ends_with("recovered") {
                for metric in [
                    "/coverage/emitted",
                    "/objects/names/f1",
                    "/objects/placements/f1",
                ] {
                    if let Some(previous) = a.pointer(metric).and_then(Value::as_f64)
                        && b.pointer(metric).and_then(Value::as_f64) < Some(previous)
                    {
                        lost.push(format!("{game} {arm} {metric}"));
                    }
                }
            }
            if let Some(runs) = a["runs"].as_object() {
                for (key, run) in runs {
                    let now = &b["runs"][key];
                    let additional = |run: &Value, now: &Value| {
                        run["mismatches"]
                            .as_array()
                            .zip(now["mismatches"].as_array())
                            .is_some_and(|(was, is)| {
                                is.iter().any(|index| {
                                    was.binary_search_by_key(&index.as_u64(), Value::as_u64)
                                        .is_err()
                                })
                            })
                    };
                    if additional(run, now)
                        || additional(&run["objects"], &now["objects"])
                        || (run["pass"] == true && now["pass"] != true)
                        || now["prefix"].as_u64() < run["prefix"].as_u64()
                        || (!failed(run) && failed(now))
                    {
                        lost.push(format!("{game} {arm} {key}"));
                    }
                }
            }
        }
    }
    lost
}

fn failed(run: &Value) -> bool {
    matches!(run["stop"].as_str(), Some("fault" | "budget"))
}

fn summary(games: &Value, total: usize) -> Value {
    ARMS.iter()
        .map(|&key| (key.to_owned(), score(games, total, key)))
        .collect()
}

fn score(games: &Value, total: usize, key: &str) -> Value {
    let mut emitted = 0;
    let mut built = 0;
    let mut faults = 0;
    let mut passed = 0;
    let mut state_passed = 0;
    for game in games.as_object().unwrap().values() {
        let arm = if game[key].is_null() {
            &game[key.trim_start_matches("assisted_")]
        } else {
            &game[key]
        };
        emitted += usize::from(arm["routines"].is_number());
        built += usize::from(arm["built"] == true);
        if let Some(runs) = arm["runs"].as_object() {
            faults += runs.values().filter(|r| failed(r)).count();
            state_passed += runs
                .values()
                .filter(|r| {
                    r["objects"]["mismatches"]
                        .as_array()
                        .is_some_and(Vec::is_empty)
                })
                .count();
            passed += runs.values().filter(|r| r["pass"] == true).count();
        }
    }
    let mut score = json!({"built":built,"faults_or_timeouts":faults,"passed":passed,"object_state_passed":state_passed,"total":total,"score":100.*passed as f64/total as f64});
    if key.ends_with("recovered") {
        score["emitted"] = json!(emitted);
    }
    score
}

fn scripts_in(path: &Path) -> Result<Vec<PathBuf>> {
    Ok(files(path)?
        .into_iter()
        .filter(|p| p.extension().is_some_and(|x| x == "txt") && p.is_file())
        .collect())
}

fn input(path: &Path, name: &str) -> Result<PathBuf> {
    let inputs: Vec<_> = files(path)?
        .into_iter()
        .filter(|p| p.file_stem().is_some_and(|n| n == "input"))
        .collect();
    let [input] = inputs.as_slice() else {
        return Err(format!("{name}: expected one input story").into());
    };
    Ok(input.clone())
}

fn measure(
    name: &str,
    path: &Path,
    common: &[PathBuf],
    options: &Options,
    emission: Option<&Emission>,
) -> Result<Value> {
    let mut scripts = common.to_vec();
    let local = path.join("scripts");
    if !options.quality_only && local.is_dir() {
        for script in scripts_in(&local)? {
            if common.iter().any(|p| p.file_name() == script.file_name()) {
                return Err(format!("duplicate script {}", script.display()).into());
            }
            scripts.push(script);
        }
    }
    if scripts.is_empty() && !options.quality_only {
        return Err("no replay scripts".into());
    }
    let out = options.output.join(name);
    let archive = out.join("archive");
    fs::create_dir_all(&archive)?;
    let input = input(path, name)?;
    let replays = scripts.len() * options.seeds.len();
    let bytes = fs::read(input)?;
    let mut expressions = BTreeMap::new();
    let mut choices = BTreeMap::new();
    if let Some(plan) = emission {
        if plan.sha256 != hex(&Sha256::digest(&bytes))
            || (plan.choices.is_empty() && plan.expressions.is_empty())
        {
            return Err("invalid emission plan or story digest".into());
        }
        choices.clone_from(&plan.choices);
        expressions.clone_from(&plan.expressions);
    }
    let story = match Story::new(bytes) {
        Err(e) if options.stories_only && !options.quality_only && emission.is_none() => {
            return Ok(json!({"archive_error":e.to_string(), "replays":replays}));
        }
        result => result?,
    };
    let mut game = Game {
        choices,
        expressions,
        path,
        out,
        story,
        scripts: &scripts,
        options,
        original: Replay::default(),
        paths: coverage::Paths::default(),
    };
    if options.quality_only {
        return game.measure();
    }
    game.original = replay(&game.story, &archive, &scripts, options, &mut game.paths)?;
    let original = &mut game.original;
    let reference = hex(&Sha256::digest(serde_json::to_vec(&original.traces)?));
    let mut failures = BTreeMap::new();
    for (key, trace) in &original.traces {
        if trace.is_empty() || trace.iter().any(failed) {
            if !options.stories_only {
                return Err(format!("{name}: invalid archive replay {key}").into());
            }
            failures.insert(key.clone(), trace.last().map(|stop| stop["stop"].clone()));
        }
    }
    original.traces.retain(|key, _| !failures.contains_key(key));
    let mut result = game.measure()?;
    if !failures.is_empty() {
        result["archive_failures"] = json!(failures);
    }
    result["replays"] = json!(replays);
    result["reference"] = json!(reference);
    result["exact"] = json!(benchmark::exact(&result));
    Ok(result)
}

fn run_set(
    options: &Options,
    dirs: &[&PathBuf],
    scripts: &[PathBuf],
    plans: &BTreeMap<String, Emission>,
) -> Result<Value> {
    let start = Instant::now();
    let done = AtomicUsize::new(0);
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(options.jobs.get().min(dirs.len()))
        .build()?;
    let games = pool.install(|| {
        dirs.par_iter()
            .map(|path| {
                let name = path
                    .file_name()
                    .unwrap()
                    .to_str()
                    .ok_or("invalid game name")?;
                let measured = measure(name, path, scripts, options, plans.get(name))
                    .map_err(|e| format!("{name}: {e}"))?;
                let n = done.fetch_add(1, Ordering::Relaxed) + 1;
                eprintln!(
                    "[{n}/{}] {name}{} ({:.2} games/min)",
                    dirs.len(),
                    measured["recovered"]["quality"]["performance"]["decompile_ns"]
                        .as_u64()
                        .map(|ns| format!(" decompiled in {:.3}s", ns as f64 / 1e9))
                        .unwrap_or_default(),
                    60.0 * n as f64 / start.elapsed().as_secs_f64()
                );
                Ok::<_, String>((name.to_owned(), measured))
            })
            .collect::<std::result::Result<BTreeMap<_, _>, _>>()
    })?;
    Ok(Value::Object(games.into_iter().collect()))
}

pub fn run(options: &Options) -> Result<bool> {
    if options
        .seeds
        .iter()
        .enumerate()
        .any(|(i, s)| options.seeds[..i].contains(s))
    {
        return Err("duplicate seed".into());
    }
    let paths = files(&options.corpus)?;
    let dirs: Vec<_> = paths.iter().filter(|p| p.is_dir()).collect();
    if dirs.is_empty() {
        return Err("need input scripts and games".into());
    }
    if options.quality_only {
        fs::create_dir(&options.output)?;
        if let Some(path) = &options.baseline {
            let old: Value = serde_json::from_slice(&fs::read(path)?)?;
            for dir in &dirs {
                let name = dir
                    .file_name()
                    .unwrap()
                    .to_str()
                    .ok_or("invalid game name")?;
                let digest = hex(&Sha256::digest(fs::read(input(dir, name)?)?));
                if old["games"][name]["sha256"] != digest {
                    return Err(format!("{name}: baseline story mismatch").into());
                }
            }
        }
        let games = run_set(options, &dirs, &[], &BTreeMap::new())?;
        let ratchet = quality::ratchet(&games, !options.stories_only)?;
        let mut good = true;
        for (name, game) in games.as_object().unwrap() {
            let timing = &game["recovered"]["quality"]["performance"];
            if timing["under_limit"] != true {
                eprintln!(
                    "{name}: decompilation took {} ns (must be under 60 s)",
                    timing["decompile_ns"]
                );
                good = false;
            }
        }
        let report = json!({"games":games,"ratchet":ratchet});
        fs::write(
            options.output.join("report.json"),
            serde_json::to_vec_pretty(&report)?,
        )?;
        return Ok(good);
    }
    let scripts = scripts_in(&options.corpus)?;
    let mut config = json!({"schema":1,"corpus":fingerprint(&options.corpus)?,"budget":options.budget,
        "seeds":options.seeds});
    if let Some(dir) = &options.compiled {
        if !dir.is_dir() {
            return Err(format!("not a compiled story directory: {}", dir.display()).into());
        }
        let prefix = options.compiled_prefix.as_deref().unwrap_or_default();
        if prefix.contains(std::path::MAIN_SEPARATOR) {
            return Err("expected a filename prefix".into());
        }
        config["compiled_prefix"] = json!(prefix);
    } else {
        let compiler = Command::new("timeout")
            .args(["30", "zilf", "--version"])
            .output()?;
        if !compiler.status.success() {
            return Err("cannot get ZILF version".into());
        }
        config["zilf"] = json!(std::str::from_utf8(&compiler.stdout)?.trim());
    }
    if options.stories_only {
        config["stories_only"] = json!(true);
    }
    let old = if let Some(file) = &options.baseline {
        let mut data: Value = serde_json::from_slice(&fs::read(file)?)?;
        if data["config"] != config
            || data["games"]
                .as_object()
                .is_none_or(|g| g.len() != dirs.len())
        {
            return Err("incompatible baseline".into());
        }
        data["games"].take()
    } else {
        json!({})
    };
    fs::create_dir(&options.output).map_err(|e| format!("{}: {e}", options.output.display()))?;
    let mut plans = BTreeMap::new();
    if let Some(file) = &options.emission_plan {
        plans = serde_json::from_slice::<BTreeMap<String, Emission>>(&fs::read(file)?)?;
        if plans.is_empty()
            || plans.keys().any(|k| {
                !dirs
                    .iter()
                    .any(|d| d.file_name().and_then(|n| n.to_str()) == Some(k.as_str()))
            })
        {
            return Err("empty emission plan or unknown title".into());
        }
    }
    let games = run_set(options, &dirs, &scripts, &plans)?;
    let benchmark = benchmark::report(&games, &old);
    let mut lost = regressions(&old, &games);
    for name in benchmark["lost"].as_array().unwrap() {
        lost.push(format!("{} lost exact recovery", name.as_str().unwrap()));
    }
    let total = games
        .as_object()
        .unwrap()
        .values()
        .map(|game| game["replays"].as_u64().unwrap() as usize)
        .sum();
    let mut scores = summary(&games, total);
    if options.stories_only {
        scores
            .as_object_mut()
            .unwrap()
            .retain(|key, _| key.ends_with("recovered") || key == "relaxed");
        let cases = games.as_object().unwrap();
        let loaded = cases
            .values()
            .filter(|g| g["archive_error"].is_null())
            .count();
        let invalid: usize = cases
            .values()
            .map(|g| {
                if g["archive_error"].is_null() {
                    g["archive_failures"]
                        .as_object()
                        .map_or(0, |runs| runs.len())
                } else {
                    g["replays"].as_u64().unwrap() as usize
                }
            })
            .sum();
        scores["archive"] =
            json!({"games":cases.len(),"loaded":loaded,"valid":total-invalid,"total":total});
    }
    let mut report = json!({"experimental_inform":options.experimental_inform,"config":config,"benchmark":benchmark});
    if options.compiled.is_some() {
        scores
            .as_object_mut()
            .unwrap()
            .retain(|key, _| matches!(key.as_str(), "archive" | "recovered"));
        report["pipeline"] = json!({"recovery":"external"});
    } else {
        report["pipeline"] = json!({"prefix":options.prefix(),"recovery":crate::mlir::RECOVERY});
    }
    if options.retain_expressions {
        report["retain_expressions"] = json!(true);
    }
    if !plans.is_empty() {
        report["emission_plan"] = json!(plans);
    }
    report["games"] = games;
    report["regressions"] = json!(lost);
    report["summary"] = scores;
    fs::write(
        options.output.join("report.json"),
        serde_json::to_vec_pretty(&report)?,
    )?;
    writeln!(
        std::io::stdout(),
        "{}",
        serde_json::to_string_pretty(&report["summary"])?
    )?;
    for item in &lost {
        eprintln!("regression: {item}");
    }
    Ok(lost.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_names_and_placement() {
        let object = |id, name: &str, parent| Object {
            id,
            name: name.to_owned(),
            parent,
            sibling: 0,
            child: 0,
            attributes: vec![],
            properties: vec![],
        };
        let original = [
            object(1, "box", 0),
            object(2, "key", 1),
            object(3, "key", 1),
        ];
        let built = [
            object(1, "key", 2),
            object(2, "box", 0),
            object(3, "key", 0),
            object(4, "key", 0),
        ];
        let metrics = objects(&original, &built);
        assert_eq!(metrics["names"]["matched"], 3);
        assert_eq!(metrics["placements"]["matched"], 2);
        assert_eq!(metrics["placements"]["f1"], 4. / 7.);
    }

    #[test]
    fn divergence_after_banner_and_missing_stops() {
        let line = json!({"stop":"line","text":"prompt"});
        let banner = json!({"stop":"line","text":"different"});
        let archive = [line.clone(), line.clone()];
        let old = compare(&archive, &[banner.clone(), line.clone()]);
        let new = compare(&archive, &[banner]);
        assert_eq!(old["fields"], json!(["text"]));
        assert_eq!(new["mismatches"], json!([0, 1]));
        let report = |run: Value| json!({"lamp":{"recovered":{"built":true,"runs":{"play":run}}}});
        assert_eq!(
            regressions(&report(old.clone()), &report(new.clone())),
            ["lamp recovered play"]
        );
        assert!(regressions(&report(new), &report(old)).is_empty());
        let budget = json!({"stop":"budget"});
        assert_eq!(
            compare(std::slice::from_ref(&budget), std::slice::from_ref(&budget))["pass"],
            false
        );
    }

    #[test]
    fn newly_unreadable_story_fails_baseline() {
        let good = json!({"lamp":{"reference":"replay","recovered":{"built":true}}});
        let bad = json!({"lamp":{"archive_error":"invalid version"}});
        assert_eq!(
            regressions(&good, &bad),
            ["lamp archive replay changed", "lamp recovered build"]
        );
        assert!(regressions(&bad, &good).is_empty());
    }

    #[test]
    fn coverage_and_placements_are_checked() {
        let game = |count, score| {
            json!({"lamp":{"recovered":{
                "coverage":{"emitted":count},"objects":{"placements":{"f1":score}}
            }}})
        };
        let old = game(24, 1.);
        let new = game(23, 0.5);
        assert_eq!(
            regressions(&old, &new),
            [
                "lamp recovered /coverage/emitted",
                "lamp recovered /objects/placements/f1"
            ]
        );
        assert!(regressions(&new, &old).is_empty());
    }

    #[test]
    fn direct_recovery_supersedes_relaxation() {
        let success = json!({"built":true,"runs":{"a":{"pass":true}}});
        let failed = json!({"built":false});
        let patched = json!({"game":{"recovered":failed,"relaxed":success}});
        let fixed = json!({"game":{"recovered":success}});
        assert!(regressions(&patched, &fixed).is_empty());
        assert_eq!(regressions(&fixed, &patched), ["game recovered build"]);
        let regression = json!({"game":{"recovered":failed,"relaxed":failed}});
        assert_eq!(regressions(&patched, &regression), ["game relaxed build"]);
    }

    #[test]
    fn assisted_build_does_not_mask_failure() {
        let good = json!({"built":true,"runs":{"a":{"pass":true}}});
        let games = json!({"one":{"recovered":good},"two":{"recovered":{"built":false},"assisted_recovered":good}});
        let scores = summary(&games, 2);
        assert_eq!(scores["recovered"]["score"], 50.);
        assert_eq!(scores["assisted_recovered"]["score"], 100.);
        assert!(regressions(&games, &games).is_empty());
    }
}
