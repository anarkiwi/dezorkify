//! ZIL text, writer, rebuild and elapsed-time measures have separate inputs.
use super::{Result, Value, files, fs, json, source};
use std::{path::Path, time::Duration};

const DEADLINE: Duration = Duration::from_secs(60);

pub(super) fn read(path: &Path) -> Result<Vec<String>> {
    let paths = if path.is_dir() {
        files(path)?
            .into_iter()
            .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("zil")))
            .collect()
    } else {
        vec![path.to_owned()]
    };
    if paths.is_empty() {
        return Err(format!("no ZIL files in {}", path.display()).into());
    }
    paths
        .into_iter()
        .map(|p| Ok(String::from_utf8_lossy(&fs::read(p)?).into_owned()))
        .collect()
}

pub(in crate::cli) fn scan(path: &Path, original: Option<&Path>) -> Result<Value> {
    let files = read(path)?;
    if let Some(dir) = original {
        if path.is_dir() {
            return Err("comparison requires a recovered ZIL file".into());
        }
        return Ok(source::compare(&read(dir)?, &files[0])["zil"].take());
    }
    Ok(source::sources(&files))
}

fn performance(elapsed: Duration) -> Value {
    json!({"decompile_ns":elapsed.as_nanos(), "limit_ns":DEADLINE.as_nanos(),
        "under_limit": elapsed < DEADLINE})
}

pub(in crate::cli) fn families(metrics: &Value, elapsed: Duration, zil: Value) -> Value {
    let plan = &metrics["planner"];
    json!({"zil":zil,"performance":performance(elapsed),
        "emission":{"cost":metrics["quality_cost"],"roles":metrics["roles"]["counts"],
            "dispatcher":metrics["types"]["dispatcher"],
            "stack_inputs":plan["stack_inputs"],"blocked":plan["blocked"].as_array().map(Vec::len)},
        "bytecode":{"coverage":metrics["coverage"],"comparison":metrics["comparison"]},
        "replay":null})
}

pub(super) fn replay(arm: &mut Value) {
    let replay = json!({"built":arm["built"],"error":arm["error"],"runs":arm["runs"]});
    let comparison = arm["comparison"].clone();
    arm["quality"]["replay"] = replay;
    arm["quality"]["bytecode"]["comparison"] = comparison;
}

pub(super) fn ratchet(games: &Value, paired: bool) -> Result<Value> {
    let mut result =
        json!({"lower":{},"higher":{"stories": games.as_object().unwrap().len()},"deadline":{}});
    for (name, game) in games.as_object().unwrap() {
        let quality = &game["recovered"]["quality"];
        let zil = &quality["zil"];
        let Some(ns) = quality["performance"]["decompile_ns"].as_u64() else {
            return Err(format!(
                "{name}: no recovery measurements: {}",
                game["recovered"]["error"]
            )
            .into());
        };
        result["deadline"][name] = json!(ns.saturating_sub(DEADLINE.as_nanos() as u64 - 1));
        let lower = &mut result["lower"][name];
        for key in ["stack_ops", "temporaries"] {
            lower[key] = zil["recovered"]["expressions"][key].clone();
        }
        let dispatcher = &quality["emission"]["dispatcher"];
        let count = |key: &str| {
            dispatcher[key]
                .as_u64()
                .ok_or_else(|| format!("{name}: invalid or missing dispatcher.{key}"))
        };
        for key in ["named_globals", "named_routines"] {
            result["higher"][format!("{name}/{key}")] = json!(count(key)?);
        }
        for (arguments, unresolved) in [
            ("action_arguments", "unresolved_actions"),
            ("object_arguments", "unresolved_objects"),
        ] {
            let total = count(arguments)?;
            let missing = count(unresolved)?;
            if missing > total {
                return Err(format!("{name}: {unresolved} exceeds {arguments}").into());
            }
            result["higher"][format!("{name}/{arguments}")] = json!(total);
            result["lower"][name][unresolved] = json!(missing);
        }
        if !paired {
            continue;
        }
        let pair = &zil["paired"];
        let count = pair["count"]
            .as_u64()
            .ok_or_else(|| format!("{name}: missing pair count"))?;
        result["higher"][name] = json!(count);
        if count == 0 {
            continue;
        }
        let lower = &mut result["lower"][name];
        lower["subtree_difference_share"] = pair["subtree_difference_share"].clone();
        lower["normalized_subtree_difference_share"] =
            zil["normalized"]["paired"]["subtree_difference_share"].clone();
        for (view, prefix, group, fields) in [
            (
                pair,
                "",
                "control",
                &[
                    "conditions",
                    "arms",
                    "predicates",
                    "depth",
                    "loops",
                    "transfers",
                    "joins",
                    "cognitive",
                ][..],
            ),
            (pair, "", "expressions", &["forms", "negations", "nested"]),
            (
                pair,
                "",
                "references",
                &[
                    "numbers",
                    "comparison_numbers",
                    "comparison_objects",
                    "comparison_actions",
                    "comparison_properties",
                ],
            ),
            (
                &zil["normalized"]["paired"],
                "normalized_",
                "expressions",
                &["forms", "nested"],
            ),
        ] {
            for &field in fields {
                let count = |side: &str| {
                    view[side][group][field]
                        .as_u64()
                        .ok_or_else(|| format!("{name}: missing {side} {group}.{field}"))
                };
                lower[format!("{prefix}{field}_gap")] =
                    json!(count("original")?.abs_diff(count("recovered")?));
            }
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metrics() -> Value {
        json!({"types":{"dispatcher":{
            "named_globals":3, "named_routines":1,
            "action_arguments":5, "unresolved_actions":0,
            "object_arguments":8, "unresolved_objects":2
        }}})
    }

    #[test]
    fn dispatcher_support_and_unresolved_counts_have_opposite_bounds() {
        let quality = families(&metrics(), Duration::ZERO, source::standalone(""));
        let mut games = json!({"test":{"recovered":{"quality":quality}}});
        let result = ratchet(&games, false).unwrap();
        assert_eq!(result["higher"]["test/named_globals"], 3);
        assert_eq!(result["higher"]["test/named_routines"], 1);
        assert_eq!(result["higher"]["test/action_arguments"], 5);
        assert_eq!(result["higher"]["test/object_arguments"], 8);
        assert_eq!(result["lower"]["test"]["unresolved_actions"], 0);
        assert_eq!(result["lower"]["test"]["unresolved_objects"], 2);
        for (field, value) in [
            ("unresolved_actions", json!(6)),
            ("object_arguments", json!(1)),
            ("named_globals", Value::Null),
        ] {
            games["test"]["recovered"]["quality"]["emission"]["dispatcher"][field] = value;
            let err = ratchet(&games, false).unwrap_err().to_string();
            assert!(err.contains(field), "{err}");
            games["test"]["recovered"]["quality"] = quality.clone();
        }
    }

    #[test]
    fn ratchets_pair_coverage_and_distance() {
        let original = r#"<ROUTINE READ () <TELL "one"> <F 1 2>>"#;
        let emitted = r#"<ROUTINE R1 () <TELL "one"> <F 1>>"#;
        let measure = |text| {
            let zil = source::compare(&[original.into()], text)["zil"].take();
            families(&metrics(), Duration::ZERO, zil)
        };
        let games = json!({"one":{"recovered":{"quality":measure(emitted)}},
                         "other":{"recovered":{"quality":measure("<ROUTINE R2 () <F>>")}}});
        let result = ratchet(&games, true).unwrap();
        assert_eq!(result["higher"]["stories"], 2);
        assert_eq!(result["higher"]["one"], 1);
        assert_eq!(result["higher"]["other"], 0);
        assert_eq!(result["higher"]["other/object_arguments"], 8);
        assert_eq!(result["lower"]["other"]["unresolved_objects"], 2);
        assert_eq!(result["lower"]["one"]["numbers_gap"], 1);
        assert_eq!(result["lower"]["one"]["subtree_difference_share"], 0.);
        assert!(result["lower"]["other"]["numbers_gap"].is_null());
        assert!(ratchet(&json!({"error":{}}), false).is_err());
    }

    #[test]
    fn deadline_is_exclusive() {
        for (elapsed, excess) in [
            (DEADLINE - Duration::from_nanos(1), 0),
            (DEADLINE, 1),
            (DEADLINE + Duration::from_nanos(1), 2),
        ] {
            let p = performance(elapsed);
            assert_eq!(p["under_limit"], excess == 0);
            let quality = families(&metrics(), elapsed, Value::Null);
            let games = json!({"game":{"recovered":{"quality":quality}}});
            assert_eq!(ratchet(&games, false).unwrap()["deadline"]["game"], excess);
            assert!(ratchet(&games, true).is_err());
        }
    }
}
