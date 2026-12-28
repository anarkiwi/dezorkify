//! Title-level outcomes for automatic recovery.
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(super) fn compiler(header: &[u8]) -> String {
    match &header[60..64] {
        [b'6', b'.', a @ b'0'..=b'9', b @ b'0'..=b'9'] => {
            format!("Inform 6.{}{}", char::from(*a), char::from(*b))
        }
        b"ZAPF" => "ZAPF".into(),
        _ => "unknown".into(),
    }
}

pub(super) fn errors(log: &str) -> BTreeMap<&str, usize> {
    let mut counts = BTreeMap::new();
    for code in log
        .lines()
        .filter_map(|line| line.strip_prefix("[error ")?.split_once(']').map(|p| p.0))
    {
        *counts.entry(code).or_default() += 1;
    }
    counts
}

fn exact(game: &Value, arm: &str) -> bool {
    let r = &game[arm];
    r["built"] == true
        && r["runs"].as_object().is_some_and(|runs| {
            !runs.is_empty()
                && game["replays"].as_u64() == Some(runs.len() as u64)
                && runs.values().all(|run| {
                    run["pass"] == true
                        && run["objects"]["mismatches"]
                            .as_array()
                            .is_some_and(Vec::is_empty)
                })
        })
}

fn divergence(run: &Value) -> Option<&'static str> {
    let state = run["objects"]["mismatches"][0].as_u64();
    let output = run["mismatches"][0].as_u64();
    if state.is_some() && (output.is_none() || state < output) {
        return Some("object_state");
    }
    let at = output?;
    let fields = run["fields"].as_array();
    if run["actual"].as_u64() == Some(at + 1) {
        match run["stop"].as_str() {
            Some("fault") => return Some("fault"),
            Some("budget") => return Some("budget"),
            _ => (),
        }
    }
    Some(
        if fields.is_some_and(|fs| {
            fs.iter()
                .any(|f| matches!(f.as_str(), Some("text" | "upper" | "windows")))
        }) {
            "output"
        } else {
            "input_or_stop"
        },
    )
}

#[derive(Default, Serialize)]
struct Totals {
    games: usize,
    emitted: usize,
    built: usize,
    exact: usize,
}

pub(super) fn report(games: &Value, baseline: &Value, arm: &str) -> Value {
    let mut total = Totals::default();
    let mut versions = BTreeMap::<String, Totals>::new();
    let mut compilers = BTreeMap::<&str, Totals>::new();
    let mut diagnostics = BTreeMap::<&str, usize>::new();
    let mut causes = BTreeMap::<_, usize>::new();
    let mut gained = vec![];
    let mut lost = vec![];
    for (name, game) in games.as_object().unwrap() {
        let r = &game[arm];
        let success = exact(game, arm);
        let version = game["version"]
            .as_u64()
            .map_or_else(|| "unknown".to_string(), |v| v.to_string());
        let compiler = game["compiler"].as_str().unwrap_or("unknown");
        for counts in [
            &mut total,
            versions.entry(version).or_default(),
            compilers.entry(compiler).or_default(),
        ] {
            counts.games += 1;
            counts.emitted += usize::from(r["routines"].is_number());
            counts.built += usize::from(r["built"] == true);
            counts.exact += usize::from(success);
        }
        if let Some(errors) = r["diagnostics"].as_object() {
            for code in errors.keys() {
                *diagnostics.entry(code).or_default() += 1;
            }
        }
        if let Some(runs) = r["runs"].as_object() {
            for cause in runs.values().filter_map(divergence) {
                *causes.entry(cause).or_default() += 1;
            }
        }
        if !baseline[name].is_null() && exact(&baseline[name], "recovered") != success {
            if success {
                gained.push(name);
            } else {
                lost.push(name);
            }
        }
    }
    json!({"total":total,"versions":versions,"compilers":compilers,"diagnostics":diagnostics,
        "first_divergence":causes,"gained":gained,"lost":lost})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_requires_all_runs_and_state() {
        let good = json!({"replays":1,"version":5,"compiler":"Inform 6.32","recovered":{"built":true,"routines":3,"runs":{"a":{"pass":true,"objects":{"mismatches":[]}}}}});
        let mut bad = good.clone();
        bad["recovered"]["runs"]["a"]["objects"]["mismatches"] = json!([1]);
        let mut partial = good.clone();
        partial["replays"] = json!(2);
        assert!(!exact(&partial, "recovered"));
        let old = json!({"a":good,"b":bad});
        let new = json!({"a":bad,"b":good,"c":{"recovered":{"diagnostics":errors("[error MDL0440] twice\n[error MDL0440] more")}}});
        let result = report(&new, &old, "recovered");
        assert_eq!(result["gained"], json!(["b"]));
        assert_eq!(result["lost"], json!(["a"]));
        assert_eq!(result["versions"]["5"]["exact"], 1);
        assert_eq!(result["first_divergence"]["object_state"], 1);
        assert_eq!(result["diagnostics"]["MDL0440"], 1);
    }

    #[test]
    fn earliest_difference_precedes_later_fault() {
        let mut run = json!({"stop":"fault","actual":3,"mismatches":[0,2],"fields":["text"]});
        assert_eq!(divergence(&run), Some("output"));
        run["mismatches"] = json!([2]);
        assert_eq!(divergence(&run), Some("fault"));
        run["stop"] = json!("budget");
        assert_eq!(divergence(&run), Some("budget"));
        let mut header = [0; 64];
        header[60..].copy_from_slice(b"6.32");
        assert_eq!(compiler(&header), "Inform 6.32");
    }
}
