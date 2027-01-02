//! Deterministic replay of externally built stories against a local story corpus.
mod benchmark;
pub(super) mod coverage;
use super::{open, play};
use crate::{Object, Story, disassemble};
use clap::Args;
use rayon::prelude::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    error::Error,
    fs,
    io::Write,
    num::NonZeroUsize,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
    time::Instant,
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
type Traces = BTreeMap<String, Vec<Value>>;

#[derive(Args)]
pub struct Options {
    /// Directory of archived stories and input scripts.
    corpus: PathBuf,
    /// New directory for transcripts and report.json.
    output: PathBuf,
    /// Directory of the <prefix><game>.z<version> files to replay.
    #[arg(long)]
    compiled: PathBuf,
    /// Literal filename prefix in the build directory.
    #[arg(long, default_value = "")]
    compiled_prefix: String,
    /// Keep unreadable archives and invalid archive replays as failures of their games.
    #[arg(long)]
    stories_only: bool,
    /// Gate replay regressions against a previous report.
    #[arg(long)]
    baseline: Option<PathBuf>,
    #[arg(long, value_delimiter = ',', default_value = "1,2,3")]
    seeds: Vec<u32>,
    /// Instruction limit per prompt.
    #[arg(long, default_value_t = 1_000_000)]
    budget: u64,
    /// Concurrent games.
    #[arg(long, default_value = "1")]
    jobs: NonZeroUsize,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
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
    let f1 = (a + b > 0).then(|| 2. * matched as f64 / (a + b) as f64);
    json!({"expected":a,"actual":b,"matched":matched,"f1":f1})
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
    path: &'a Path,
    out: PathBuf,
    story: Story,
    scripts: &'a [PathBuf],
    options: &'a Options,
    original: Replay,
    paths: coverage::Paths,
}

impl Game<'_> {
    fn validate(&self, built: &Story, mut report: Value) -> Result<Value> {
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
        let dir = self.out.join(ARM);
        let built_replay = replay(built, &dir, self.scripts, self.options, &mut ())?;
        for (name, trace) in built_replay.traces {
            let Some(expected) = self.original.traces.get(&name) else {
                continue;
            };
            report["runs"][&name] = compare(expected, &trace);
            report["runs"][&name]["objects"] =
                coverage::differences(&self.original.states[&name], &built_replay.states[&name]);
        }
        Ok(report)
    }

    fn measure(&self) -> Result<Value> {
        let found = disassemble(&self.story, &[], true);
        let header = self.story.bytes();
        let mut game = json!({"sha256":found.sha256, "version":header[0], "release":u16::from_be_bytes([header[2],header[3]]), "serial":String::from_utf8_lossy(&header[18..24])});
        game["compiler"] = json!(benchmark::compiler(header));
        game["execution"] = self.paths.report(&found);
        let name = self
            .path
            .file_name()
            .unwrap()
            .to_str()
            .ok_or("invalid game name")?;
        let file = format!("{}{name}.z{}", self.options.compiled_prefix, header[0]);
        let mut report = json!({"built":false,"file":file,"runs":{}});
        fs::create_dir(self.out.join(ARM))?;
        match open(&self.options.compiled.join(file)) {
            Ok(built) if built.bytes()[0] == header[0] => {
                report["sha256"] = json!(built.sha256());
                report["byte_identical"] = json!(built.bytes() == header);
                report = self.validate(&built, report)?;
            }
            Ok(_) => report["error"] = json!("compiled story version mismatch"),
            Err(e) => report["error"] = json!(e.to_string()),
        }
        game[ARM] = report;
        Ok(game)
    }
}

/// The name of the supplied build in reports and output directories.
const ARM: &str = "recovered";

fn regressions(old: &Value, new: &Value) -> Vec<String> {
    let mut lost = vec![];
    for (game, before) in old.as_object().unwrap() {
        let after = &new[game];
        if before["archive_error"].is_null() && before["reference"] != after["reference"] {
            lost.push(format!("{game} archive replay changed"));
        }
        let (a, b) = (&before[ARM], &after[ARM]);
        if a["built"] == true && b["built"] != true {
            lost.push(format!("{game} {ARM} build"));
            continue;
        }
        for metric in ["/objects/names/f1", "/objects/placements/f1"] {
            if let Some(previous) = a.pointer(metric).and_then(Value::as_f64)
                && b.pointer(metric).and_then(Value::as_f64) < Some(previous)
            {
                lost.push(format!("{game} {ARM} {metric}"));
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
                    lost.push(format!("{game} {ARM} {key}"));
                }
            }
        }
    }
    lost
}

fn failed(run: &Value) -> bool {
    matches!(run["stop"].as_str(), Some("fault" | "budget"))
}

fn score(games: &Value, total: usize) -> Value {
    let mut built = 0;
    let mut faults = 0;
    let mut passed = 0;
    let mut state_passed = 0;
    for game in games.as_object().unwrap().values() {
        let arm = &game[ARM];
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
    json!({"built":built,"faults_or_timeouts":faults,"passed":passed,"object_state_passed":state_passed,"total":total,"score":100.*passed as f64/total as f64})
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

fn measure(name: &str, path: &Path, common: &[PathBuf], options: &Options) -> Result<Value> {
    let mut scripts = common.to_vec();
    let local = path.join("scripts");
    if local.is_dir() {
        for script in scripts_in(&local)? {
            if common.iter().any(|p| p.file_name() == script.file_name()) {
                return Err(format!("duplicate script {}", script.display()).into());
            }
            scripts.push(script);
        }
    }
    if scripts.is_empty() {
        return Err("no replay scripts".into());
    }
    let out = options.output.join(name);
    let archive = out.join("archive");
    fs::create_dir_all(&archive)?;
    let input = input(path, name)?;
    let replays = scripts.len() * options.seeds.len();
    let story = match Story::new(fs::read(input)?) {
        Err(e) if options.stories_only => {
            return Ok(json!({"archive_error":e.to_string(), "replays":replays}));
        }
        result => result?,
    };
    let mut game = Game {
        path,
        out,
        story,
        scripts: &scripts,
        options,
        original: Replay::default(),
        paths: coverage::Paths::default(),
    };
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

fn run_set(options: &Options, dirs: &[&PathBuf], scripts: &[PathBuf]) -> Result<Value> {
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
                let measured =
                    measure(name, path, scripts, options).map_err(|e| format!("{name}: {e}"))?;
                let n = done.fetch_add(1, Ordering::Relaxed) + 1;
                eprintln!(
                    "[{n}/{}] {name} ({:.2} games/min)",
                    dirs.len(),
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
    let scripts = scripts_in(&options.corpus)?;
    if !options.compiled.is_dir() {
        let dir = options.compiled.display();
        return Err(format!("not a compiled story directory: {dir}").into());
    }
    if options.compiled_prefix.contains(std::path::MAIN_SEPARATOR) {
        return Err("expected a filename prefix".into());
    }
    let mut config = json!({"schema":1,"corpus":fingerprint(&options.corpus)?,"budget":options.budget,
        "seeds":options.seeds,"compiled_prefix":options.compiled_prefix});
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
    let games = run_set(options, &dirs, &scripts)?;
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
    let mut scores = json!({ARM: score(&games, total)});
    if options.stories_only {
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
    let report = json!({"config":config,"benchmark":benchmark,"games":games,"regressions":lost,"summary":scores});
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
    fn placements_are_checked() {
        let game = |score| json!({"lamp":{"recovered":{"objects":{"placements":{"f1":score}}}}});
        let old = game(1.);
        let new = game(0.5);
        assert_eq!(
            regressions(&old, &new),
            ["lamp recovered /objects/placements/f1"]
        );
        assert!(regressions(&new, &old).is_empty());
    }
}
