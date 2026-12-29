//! Compare literal ROUTINE definitions without expanding macros or running the compiler.
use crate::zil::metrics::{distributions, ratio};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default, Serialize)]
struct Shape {
    depth: usize,
    cognitive: usize,
    conditions: usize,
    arms: usize,
    loops: usize,
    transfers: usize,
    joins: usize,
    predicates: usize,
    numbers: usize,
    comparison_numbers: usize,
    comparison_objects: usize,
    comparison_actions: usize,
    comparison_properties: usize,
    comparison_other: usize,
    forms: usize,
}

struct Routine {
    name: String,
    messages: Vec<String>,
    shape: Shape,
    tree: Vec<(&'static str, usize)>,
}

// ZIL comments discard the next expression. Escapes can quote delimiters in atoms too.
fn tokens(mut text: &str) -> impl Iterator<Item = &str> + Clone {
    let mut skip = 0;
    let mut comment = false;
    std::iter::from_fn(move || {
        loop {
            text = text.trim_start();
            let first = *text.as_bytes().first()?;
            let mut end = 1;
            match first {
                b';' => {
                    text = &text[1..];
                    comment = true;
                    continue;
                }
                b'<' | b'(' | b'[' => {
                    if skip > 0 || comment {
                        skip += 1;
                    }
                }
                b'>' | b')' | b']' if skip > 0 => {
                    skip -= 1;
                    comment = true;
                }
                b'>' | b')' | b']' => (),
                _ => {
                    let mut chars = text.char_indices();
                    if first == b'"' {
                        chars.next();
                    }
                    end = text.len();
                    while let Some((i, c)) = chars.next() {
                        if c == '\\' {
                            chars.next();
                        } else if first == b'"' {
                            if c == '"' {
                                end = i + 1;
                                break;
                            }
                        } else if c.is_whitespace() || "<>()[];\"".contains(c) {
                            end = i;
                            break;
                        }
                    }
                }
            }
            let word = &text[..end];
            text = &text[end..];
            if !std::mem::take(&mut comment) && skip == 0 {
                return Some(word);
            }
        }
    })
}

fn definitions<'a>(files: impl IntoIterator<Item = &'a str> + Clone) -> Vec<Routine> {
    let mut objects = BTreeSet::new();
    for text in files.clone() {
        let mut words = tokens(text).peekable();
        while let Some(word) = words.next() {
            if word == "<"
                && words.next_if(|w| matches!(*w, "OBJECT" | "ROOM")).is_some()
                && let Some(name) = words.next()
            {
                objects.insert(name);
            }
        }
    }
    files
        .into_iter()
        .flat_map(|text| parse(text, &objects))
        .collect()
}

fn comparison<'a>(
    shape: &mut Shape,
    objects: &BTreeSet<&str>,
    mut words: impl Iterator<Item = &'a str>,
) {
    let op = words.next();
    if op == Some("EQUAL?") && !words.next().is_some_and(|w| w.starts_with([',', '.'])) {
        return;
    }
    let mut depth = 0;
    for word in words {
        match word {
            ">" | ")" | "]" if depth == 0 => break,
            "<" | "(" | "[" => {
                if depth == 0 {
                    shape.comparison_other += 1;
                }
                depth += 1;
            }
            ">" | ")" | "]" => depth -= 1,
            _ if depth > 0 => (),
            _ if word.parse::<i32>().is_ok() => shape.comparison_numbers += 1,
            _ if word.starts_with(",P?") => shape.comparison_properties += 1,
            _ if word.starts_with(",V?")
                || word.starts_with(",ACT-")
                || (op == Some("VERB?") && !word.starts_with(['.', ',', '"'])) =>
            {
                shape.comparison_actions += 1
            }
            _ if !word.starts_with('.')
                && objects.contains(word.strip_prefix(',').unwrap_or(word)) =>
            {
                shape.comparison_objects += 1;
            }
            _ => shape.comparison_other += 1,
        }
    }
}

fn parse(text: &str, objects: &BTreeSet<&str>) -> Vec<Routine> {
    let mut result = vec![];
    let mut words = tokens(text).peekable();
    while let Some(word) = words.next() {
        if word != "<"
            || words
                .next_if(|w| w.eq_ignore_ascii_case("ROUTINE"))
                .is_none()
        {
            continue;
        }
        let Some(name) = words.next() else { break };
        let mut stack = vec!["ROUTINE"];
        let mut messages = vec![];
        let mut tree = vec![];
        let mut starts = vec![0];
        let mut shape = Shape::default();
        let mut depth = 0;
        let mut recursive = false;
        let mut arms = vec![];
        while let Some(token) = words.next() {
            match token {
                "<" => {
                    let op = *words.peek().unwrap_or(&"");
                    if op == ">" {
                        words.next();
                        continue;
                    }
                    shape.forms += 1;
                    match op {
                        "COND" | "REPEAT" => {
                            depth += 1;
                            shape.depth = shape.depth.max(depth);
                            shape.cognitive += depth;
                            if op == "COND" {
                                shape.conditions += 1;
                                arms.push(0);
                            }
                            shape.loops += usize::from(op == "REPEAT");
                        }
                        "AND" | "OR" if stack.last() != Some(&op) => {
                            shape.predicates += 1;
                            shape.cognitive += 1;
                        }
                        "PROG" if words.clone().nth(1).is_some_and(|w| w.starts_with("JOIN-")) => {
                            shape.joins += 1
                        }
                        "AGAIN" => shape.transfers += 1,
                        "EQUAL?" | "PRSO?" | "PRSI?" | "ROOM?" | "VERB?" => {
                            comparison(&mut shape, objects, words.clone());
                        }
                        _ if op == name => recursive = true,
                        _ => (),
                    }
                    starts.push(tree.len());
                    stack.push(op);
                }
                "(" => {
                    if stack.last() == Some(&"COND") {
                        shape.arms += 1;
                        let n = arms.last_mut().unwrap();
                        shape.cognitive += usize::from(*n > 0);
                        *n += 1;
                    }
                    starts.push(tree.len());
                    stack.push("(");
                }
                ")" | ">" => {
                    let head = stack.pop();
                    let label = match head {
                        Some("COND") => "COND",
                        Some("REPEAT") => "REPEAT",
                        Some("PROG") => "PROG",
                        Some("AND") => "AND",
                        Some("OR") => "OR",
                        Some("NOT") => "NOT",
                        Some("RETURN") => "RETURN",
                        Some("AGAIN") => "AGAIN",
                        Some("ROUTINE") => "ROUTINE",
                        Some("(") => "list",
                        _ => "form",
                    };
                    tree.push((label, starts.pop().unwrap()));
                    match head {
                        Some("COND") => {
                            arms.pop();
                            depth -= 1;
                        }
                        Some("REPEAT") => depth -= 1,
                        _ => (),
                    }
                    if stack.is_empty() {
                        shape.cognitive += usize::from(recursive);
                        messages.sort_unstable();
                        result.push(Routine {
                            name: name.into(),
                            messages,
                            tree,
                            shape,
                        });
                        break;
                    }
                }
                s if s.starts_with('"') && stack.last() == Some(&"TELL") => {
                    let message = s
                        .trim_matches('"')
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ");
                    if !message.is_empty() {
                        messages.push(message);
                    }
                }
                s if s.starts_with(".JOIN-") || s.starts_with(".LOOP-") => shape.cognitive += 1,
                s if s.parse::<i32>().is_ok() => shape.numbers += 1,
                _ => (),
            }
        }
    }
    result
}

fn unique(rows: &[Routine]) -> BTreeMap<&[String], &Routine> {
    let mut index = BTreeMap::new();
    for r in rows.iter().filter(|r| !r.messages.is_empty()) {
        index
            .entry(r.messages.as_slice())
            .and_modify(|v| *v = None)
            .or_insert(Some(r));
    }
    index
        .into_iter()
        .filter_map(|(k, v)| Some((k, v?)))
        .collect()
}

/// Intern ordered subtrees in postorder, counting repeated occurrences separately.
fn difference(a: &Routine, b: &Routine) -> usize {
    let mut ids = BTreeMap::new();
    let mut balance = Vec::<isize>::new();
    for (routine, sign) in [(a, 1), (b, -1)] {
        let mut forest = Vec::new();
        for &(label, start) in &routine.tree {
            let mut children = Vec::new();
            while forest.last().is_some_and(|&(at, _)| at >= start) {
                children.push(forest.pop().unwrap().1);
            }
            let id = *ids.entry((label, children)).or_insert_with(|| {
                balance.push(0);
                balance.len() - 1
            });
            balance[id] += sign;
            forest.push((start, id));
        }
    }
    balance.into_iter().map(isize::unsigned_abs).sum()
}

pub(super) fn compare(files: &[String], emitted: &str) -> Value {
    let original = definitions(files.iter().map(String::as_str));
    let recovered = definitions([emitted]);
    let before = unique(&original);
    let after = unique(&recovered);
    let mut pairs = vec![];
    for (key, a) in before {
        if let Some(b) = after.get(key) {
            pairs.push(
                json!({"original":a.name,"recovered":b.name,"before":a.shape,"after":b.shape,
                "different_subtrees":difference(a,b),
                "cognitive_ratio":ratio(b.shape.cognitive as f64,a.shape.cognitive)}),
            );
        }
    }
    let stats =
        |rows: &[Routine]| distributions(&json!(rows.iter().map(|r| &r.shape).collect::<Vec<_>>()));
    json!({"original":stats(&original),"recovered":stats(&recovered),"definitions":original.len(),"generated":recovered.len(),"pairs":pairs})
}

/// Address identities keep the same handler paired across naming changes.
pub(super) fn identify(report: &mut Value, handlers: &Value) {
    let Some(handlers) = handlers.as_object() else {
        return;
    };
    let addresses: BTreeMap<_, _> = handlers
        .iter()
        .filter_map(|(at, name)| Some((name.as_str()?, at.parse::<u32>().ok()?)))
        .collect();
    if let Some(pairs) = report["pairs"].as_array_mut() {
        for pair in pairs {
            if let Some(at) = pair["recovered"]
                .as_str()
                .and_then(|name| addresses.get(name))
            {
                pair["address_name"] = json!(format!("R{at:X}"));
            }
        }
    }
}

fn pair_index(pairs: &[Value]) -> BTreeMap<(&str, &str), Option<&Value>> {
    let mut index = BTreeMap::new();
    for pair in pairs {
        if let (Some(a), Some(b)) = (
            pair["original"].as_str(),
            pair["address_name"]
                .as_str()
                .or_else(|| pair["recovered"].as_str()),
        ) {
            index
                .entry((a, b))
                .and_modify(|v| *v = None)
                .or_insert(Some(pair));
        }
    }
    index
}

/// Signed changes across unambiguous pairs with the same source measurements.
pub(super) fn quality_delta(old: &Value, new: &Value) -> Value {
    let (Some(before), Some(after)) = (old["pairs"].as_array(), new["pairs"].as_array()) else {
        return Value::Null;
    };
    let previous = pair_index(before);
    let mut stable = 0;
    let mut totals = BTreeMap::<_, i64>::new();
    let mut changes = vec![];
    for (key, current) in pair_index(after) {
        let (Some(Some(a)), Some(b)) = (previous.get(&key), current) else {
            continue;
        };
        let Some(shape) = b["after"].as_object() else {
            continue;
        };
        let (Some(old_source), Some(new_source)) =
            (a["before"].as_object(), b["before"].as_object())
        else {
            continue;
        };
        if old_source.iter().any(|(k, v)| new_source.get(k) != Some(v))
            || new_source
                .keys()
                .any(|k| !old_source.contains_key(k) && !k.starts_with("comparison_"))
        {
            continue;
        }
        stable += 1;
        let mut delta = BTreeMap::new();
        let metrics = shape
            .iter()
            .map(|(name, value)| (name.as_str(), &a["after"][name], value))
            .chain([(
                "different_subtrees",
                &a["different_subtrees"],
                &b["different_subtrees"],
            )]);
        for (name, left, right) in metrics {
            if let (Some(x), Some(y)) = (left.as_i64(), right.as_i64()) {
                *totals.entry(name).or_default() += y - x;
                if x != y {
                    delta.insert(name, y - x);
                }
            }
        }
        if !delta.is_empty() {
            changes.push(json!({"original":key.0,"recovered":b["recovered"],"delta":delta}));
        }
    }
    json!({"stable":stable,"lost":before.len()-stable,"gained":after.len()-stable,
        "delta":totals,"changes":changes})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comparison_roles_use_each_sources_own_declarations() {
        let files = [
            r#"<ROUTINE A () <TELL "a"> <VERB? GET TAKE> <PRSO? BOX ,KEY .BOX>
                <ROOM? HALL> <EQUAL? ,PRSO ,P?NORTH ,V?GO ,COIN ;15 -2 <GET ,DATA 9>>
                <EQUAL? <GET ,DATA 1> 12>>"#
                .into(),
            "<OBJECT BOX> <OBJECT KEY> <ROOM HALL> ;<OBJECT COIN>".into(),
        ];
        let old = compare(
            &files,
            r#"<ROUTINE R () <TELL "a"> <EQUAL? ,G1 3 4 ,KEY ,ACT-LOOK>>"#,
        );
        let new = compare(
            &files,
            r#"<OBJECT BOX> <ROUTINE R () <TELL "a">
            <EQUAL? ,G1 ,BOX 4 ,KEY ,ACT-LOOK>>"#,
        );
        let pair = &new["pairs"][0];
        assert_eq!(pair["before"]["comparison_objects"], 3);
        assert_eq!(pair["before"]["comparison_numbers"], 1);
        assert_eq!(pair["before"]["comparison_actions"], 3);
        assert_eq!(pair["before"]["comparison_properties"], 1);
        assert_eq!(pair["before"]["comparison_other"], 3);
        assert_eq!(pair["after"]["comparison_objects"], 1);
        assert_eq!(pair["after"]["comparison_actions"], 1);
        assert_eq!(pair["after"]["comparison_other"], 1);
        let delta = quality_delta(&old, &new);
        assert_eq!(delta["delta"]["comparison_objects"], 1);
        assert_eq!(delta["delta"]["comparison_numbers"], -1);
    }

    #[test]
    fn quality_tracks_renamed_handlers_by_address() {
        let original = r#"<ROUTINE SAMPLE () <TELL "sample">>"#;
        let old = compare(&[original.into()], &original.replace("SAMPLE", "R1A"));
        let mut new = compare(&[original.into()], &original.replace("SAMPLE", "V-TASTE"));
        identify(&mut new, &json!({"26":"V-TASTE"}));
        assert_eq!(quality_delta(&old, &new)["stable"], 1);
        assert_eq!(new["pairs"][0]["recovered"], "V-TASTE");
    }

    #[test]
    fn quality_preserves_pre_comparison_baselines() {
        let routine = r#"<ROUTINE A () <TELL "a"> <EQUAL? ,G1 42>>"#;
        let new = compare(&[routine.into()], routine);
        let mut old = new.clone();
        for side in ["before", "after"] {
            old["pairs"][0][side]
                .as_object_mut()
                .unwrap()
                .retain(|k, _| !k.starts_with("comparison_"));
        }
        let delta = quality_delta(&old, &new);
        assert_eq!(delta["stable"], 1);
        assert_eq!(delta["delta"]["numbers"], 0);
        assert!(delta["delta"]["comparison_numbers"].is_null());
    }

    #[test]
    fn quality_compares_only_stable_pairs() {
        let original = r#"<ROUTINE A () <TELL "a" "b">>
            <ROUTINE B () <TELL "c">> <ROUTINE C () <TELL "d">>
            <ROUTINE D () <TELL "e">>"#;
        let old = compare(
            &[original.into()],
            r#"<ROUTINE R1 () <TELL "a"> <TELL "b">>
            <ROUTINE R2 () <TELL "c">> <ROUTINE R3 () <TELL "d"> <FOO 1 2 3>>"#,
        );
        let new = compare(
            &[original.into()],
            r#"<ROUTINE R4 () <TELL "e">>
            <ROUTINE R2 () <TELL "c">> <ROUTINE R1 () <TELL "a" "b">>"#,
        );
        let report = quality_delta(&old, &new);
        assert_eq!(report["stable"], 2);
        assert_eq!(report["lost"], 1);
        assert_eq!(report["gained"], 1);
        assert_eq!(report["delta"]["numbers"], 0);
        assert_eq!(report["delta"]["forms"], -1);
        assert_eq!(
            report["changes"],
            json!([{"original":"A","recovered":"R1",
            "delta":{"forms":-1, "different_subtrees":-3}}])
        );
    }

    #[test]
    fn quality_excludes_ambiguous_or_changed_sources() {
        let routine = r#"<ROUTINE A () <TELL "hello">>"#;
        let single = compare(&[routine.into()], routine);
        let pair = &single["pairs"][0];
        let duplicate = json!({"pairs":[pair,pair]});
        assert_eq!(quality_delta(&duplicate, &single)["stable"], 0);
        assert_eq!(quality_delta(&single, &duplicate)["stable"], 0);
        let changed = compare(&[r#"<ROUTINE A () <F> <TELL "hello">>"#.into()], routine);
        assert_eq!(quality_delta(&single, &changed)["stable"], 0);
        assert!(quality_delta(&json!({"pairs":1}), &single).is_null());
    }

    #[test]
    fn literal_routines() {
        let input = r#";<ROUTINE IGNORED () <TELL "bad">>
            <ROUTINE TALK ("AUX" X)
              ;"ignore <COND>"
              <REPEAT () <COND (<AND <F> <G>> <TELL "a  \"quote\" >">)
                                (<H> <AGAIN>) (T <RETURN 5>)>>>
            <ROUTINE EMPTY () <>> <ROUTINE TRUNCATED ("#;
        let emitted =
            r#"<ROUTINE R1234 () <PROG JOIN-1 () <TELL "a \"quote\" >"> <RETURN 0 .JOIN-1>>>"#;
        let report = compare(&[input.into()], emitted);
        assert_eq!(report["definitions"], 2);
        let pair = &report["pairs"][0];
        assert_eq!(pair["original"], "TALK");
        assert_eq!(pair["recovered"], "R1234");
        assert_eq!(pair["before"]["depth"], 2);
        assert_eq!(pair["before"]["arms"], 3);
        assert_eq!(pair["before"]["cognitive"], 6);
        assert_eq!(pair["before"]["numbers"], 1);
        assert_eq!(pair["after"]["joins"], 1);
        assert_eq!(pair["after"]["cognitive"], 1);
    }

    #[test]
    fn subtree_comparison_ignores_names_and_keeps_child_order() {
        let a = r#"<ROUTINE A (X) <F .X> <REPEAT () <TELL "hello">>>"#;
        let b = r#"<ROUTINE B (Y) <G .Y> <REPEAT () <TELL "hello">>>"#;
        let c = r#"<ROUTINE C (X) <REPEAT () <TELL "hello">> <F .X>>"#;
        let same = compare(&[a.into()], b);
        assert_eq!(same["pairs"][0]["different_subtrees"], 0);
        assert_eq!(same["pairs"][0]["cognitive_ratio"], 1.0);
        assert_eq!(compare(&[a.into()], c)["pairs"][0]["different_subtrees"], 2);
    }

    #[test]
    fn ambiguous_messages() {
        let a = r#"<ROUTINE A () <TELL "duplicate">>"#;
        let b = r#"<ROUTINE B () <TELL "duplicate">>"#;
        assert_eq!(compare(&[a.into(), b.into()], a)["pairs"], json!([]));
        assert_eq!(compare(&[a.into()], &format!("{a}{b}"))["pairs"], json!([]));
    }
}
