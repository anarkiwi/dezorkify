//! Compare literal ROUTINE definitions without expanding macros or running the compiler.
use crate::zil::metrics::{distributions, ratio};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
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

#[derive(Default, Serialize)]
struct Detail {
    negations: usize,
    stack_ops: usize,
    temporaries: usize,
    nested: usize,
    opaque_macros: usize,
    ambiguous: usize,
    unresolved: usize,
    positions: BTreeMap<usize, BTreeMap<&'static str, usize>>,
}

type Tree = Vec<(&'static str, usize)>;

struct Routine {
    name: String,
    messages: Vec<String>,
    shape: Shape,
    detail: Detail,
    span: [usize; 3],
    tree: Tree,
    normalized: Tree,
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

#[derive(Default)]
struct Declarations<'a> {
    names: BTreeMap<&'a str, usize>,
    objects: BTreeSet<&'a str>,
    macros: BTreeSet<&'a str>,
}

struct Population {
    rows: Vec<Routine>,
    inputs: Vec<Value>,
}

fn definitions<'a>(files: impl IntoIterator<Item = &'a str> + Clone) -> Population {
    let mut declarations = Declarations::default();
    let mut inputs = vec![];
    for text in files.clone() {
        let mut words = tokens(text).peekable();
        let mut definitions = 0;
        while let Some(word) = words.next() {
            if word != "<" {
                continue;
            }
            let Some(kind) = words.next_if(|w| {
                w.eq_ignore_ascii_case("ROUTINE")
                    || matches!(*w, "OBJECT" | "ROOM" | "DEFMAC" | "GLOBAL" | "CONSTANT")
            }) else {
                continue;
            };
            definitions += usize::from(kind.eq_ignore_ascii_case("ROUTINE"));
            if let Some(name) = words.next() {
                *declarations.names.entry(name).or_default() += 1;
                if matches!(kind, "OBJECT" | "ROOM") {
                    declarations.objects.insert(name);
                } else if kind == "DEFMAC" {
                    declarations.macros.insert(name);
                }
            }
        }
        let digest: String = Sha256::digest(text.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        inputs.push(json!({"sha256":digest,"definitions":definitions}));
    }
    let mut rows = vec![];
    for (file, text) in files.into_iter().enumerate() {
        let found = parse(text, file, &declarations);
        inputs[file]["skipped"] = json!(
            inputs[file]["definitions"]
                .as_u64()
                .unwrap()
                .saturating_sub(found.len() as u64)
        );
        rows.extend(found);
    }
    Population { rows, inputs }
}

fn comparison<'a>(
    shape: &mut Shape,
    detail: &mut Detail,
    declarations: &Declarations,
    mut words: impl Iterator<Item = &'a str>,
) {
    let op = words.next();
    if op == Some("EQUAL?") && !words.next().is_some_and(|w| w.starts_with([',', '.'])) {
        return;
    }
    let mut depth = 0;
    let mut position = 0;
    for word in words {
        let nested = depth > 0;
        match word {
            ">" | ")" | "]" if !nested => break,
            "<" | "(" | "[" => depth += 1,
            ">" | ")" | "]" => depth -= 1,
            _ => (),
        }
        if nested {
            continue;
        }
        let number = word.parse::<i32>().is_ok();
        let bare = !number && depth == 0 && !word.starts_with(['.', ',', '"']);
        if let Some(name) = word
            .strip_prefix(',')
            .or_else(|| (op != Some("EQUAL?") && bare).then_some(word))
        {
            match declarations.names.get(name) {
                None => detail.unresolved += 1,
                Some(1) => (),
                _ => detail.ambiguous += 1,
            }
        }
        let (role, count) = if number {
            ("number", &mut shape.comparison_numbers)
        } else if word.starts_with(",P?") {
            ("property", &mut shape.comparison_properties)
        } else if word.starts_with(",V?")
            || word.starts_with(",ACT-")
            || (op == Some("VERB?") && bare)
        {
            ("action", &mut shape.comparison_actions)
        } else if !word.starts_with('.')
            && declarations
                .objects
                .contains(word.strip_prefix(',').unwrap_or(word))
        {
            ("object", &mut shape.comparison_objects)
        } else {
            ("other", &mut shape.comparison_other)
        };
        *count += 1;
        position += 1;
        *detail
            .positions
            .entry(position)
            .or_default()
            .entry(role)
            .or_default() += 1;
    }
}

fn parse(text: &str, file: usize, declarations: &Declarations) -> Vec<Routine> {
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
        let start = word.as_ptr() as usize - text.as_ptr() as usize;
        let mut stack = vec!["ROUTINE"];
        let mut opaque = 0usize;
        let mut detail = Detail::default();
        let mut normalized = vec![];
        let mut normalized_starts = vec![Some(0)];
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
                    let parent = stack.last().copied().unwrap();
                    detail.nested += usize::from(!matches!(
                        parent,
                        "ROUTINE" | "(" | "PROG" | "COND" | "REPEAT"
                    ));
                    if declarations.macros.contains(op) {
                        detail.opaque_macros += 1;
                        opaque += 1;
                    }
                    let flatten = opaque == 0
                        && matches!(op, "AND" | "OR")
                        && parent == op
                        && !declarations.names.contains_key(op)
                        && words.clone().nth(1) != Some(">");
                    normalized_starts.push((!flatten).then_some(normalized.len()));
                    detail.negations += usize::from(op == "NOT");
                    detail.stack_ops += usize::from(matches!(op, "PUSH" | "POP"));
                    if op == "SET" && words.clone().skip(2).take(4).eq(["<", "POP", ">", ">"]) {
                        detail.temporaries += 1;
                    }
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
                            comparison(&mut shape, &mut detail, declarations, words.clone());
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
                    if stack.ends_with(&["REPEAT", "("])
                        && words.clone().take(3).eq(["ROUTE", "0", ")"])
                    {
                        detail.temporaries += 1;
                    }
                    normalized_starts.push(Some(normalized.len()));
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
                    if let Some(at) = normalized_starts.pop().unwrap() {
                        normalized.push((label, at));
                    }
                    if head.is_some_and(|op| op != "ROUTINE" && declarations.macros.contains(op)) {
                        opaque -= 1;
                    }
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
                            span: [
                                file,
                                start,
                                token.as_ptr() as usize - text.as_ptr() as usize + 1,
                            ],
                            detail,
                            normalized,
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
fn difference(a: &Tree, b: &Tree) -> usize {
    let mut ids = BTreeMap::new();
    let mut balance = Vec::<isize>::new();
    for (routine, sign) in [(a, 1), (b, -1)] {
        let mut forest = Vec::new();
        for &(label, start) in routine {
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

const GROUPS: &[(&str, &[&str])] = &[
    (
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
        ],
    ),
    (
        "expressions",
        &[
            "forms",
            "negations",
            "stack_ops",
            "temporaries",
            "nested",
            "opaque_macros",
        ],
    ),
    (
        "references",
        &[
            "numbers",
            "comparison_numbers",
            "comparison_objects",
            "comparison_actions",
            "comparison_properties",
            "comparison_other",
            "ambiguous",
            "unresolved",
        ],
    ),
    ("structure", &["subtrees"]),
];

impl Routine {
    fn detail(&self) -> Value {
        let mut fields = json!(self.detail);
        fields["subtrees"] = json!(self.tree.len());
        fields["flattened"] = json!(self.tree.len() - self.normalized.len());
        fields
    }
}

fn row(mut shape: Value, detail: Value) -> Value {
    if let Value::Object(fields) = detail {
        shape.as_object_mut().unwrap().extend(fields);
    }
    shape
}

fn summary(rows: &[Value], normalized: bool) -> Value {
    let mut report = json!({"routines": rows.len(), "distributions":{}});
    let mut positions = BTreeMap::<_, BTreeMap<_, u64>>::new();
    for row in rows {
        if let Some(items) = row["positions"].as_object() {
            for (index, counts) in items {
                if let Some(counts) = counts.as_object() {
                    for (role, count) in counts {
                        *positions.entry(index).or_default().entry(role).or_default() +=
                            count.as_u64().unwrap();
                    }
                }
            }
        }
    }
    report["reference_positions"] = json!(positions);
    let mut column = Vec::with_capacity(rows.len());
    for &(group, fields) in GROUPS {
        'field: for &name in fields {
            column.clear();
            for r in rows {
                let value = r[name].as_u64().and_then(|n| {
                    if normalized && matches!(name, "forms" | "nested" | "subtrees") {
                        n.checked_sub(r["flattened"].as_u64()?)
                    } else {
                        Some(n)
                    }
                });
                let Some(n) = value else {
                    report[group][name] = Value::Null;
                    report["distributions"][name] = Value::Null;
                    continue 'field;
                };
                column.push(n);
            }
            report[group][name] = json!(column.iter().sum::<u64>());
            column.sort_unstable();
            let n = column.len();
            report["distributions"][name] = if n == 0 {
                Value::Null
            } else {
                json!({"median":column[(n-1)/2],"p90":column[n-1-n/10],
                    "p95":column[n-1-n/20],"p99":column[n-1-n/100],"worst":column[n-1]})
            };
        }
    }
    report
}

fn population(rows: &[Routine]) -> (Value, Value) {
    let rows: Vec<_> = rows
        .iter()
        .map(|r| row(json!(r.shape), r.detail()))
        .collect();
    (summary(&rows, false), summary(&rows, true))
}

fn family(recovered: &Population) -> Value {
    let (raw, normalized) = population(&recovered.rows);
    json!({"parser_version":1,"rules_version":1,"normalization_version":1,
        "inclusion":"literal-routines","inputs":{"original":null,"recovered":recovered.inputs},
        "original":null,"recovered":raw,"paired":null,
        "normalized":{"original":null,"recovered":normalized,"paired":null}})
}

pub(crate) fn standalone(emitted: &str) -> Value {
    family(&definitions([emitted]))
}

pub(crate) fn sources(files: &[String]) -> Value {
    family(&definitions(files.iter().map(String::as_str)))
}

fn paired(
    original: &[Value],
    recovered: &[Value],
    differences: [usize; 2],
    normalized: bool,
) -> Value {
    let before = summary(original, normalized);
    let after = summary(recovered, normalized);
    let total = before["structure"]["subtrees"].as_u64().unwrap()
        + after["structure"]["subtrees"].as_u64().unwrap();
    let different = differences[usize::from(normalized)];
    json!({"count":original.len(),"original":before,"recovered":after,"different_subtrees":different,
        "total_subtrees":total,"subtree_difference_share":ratio(different as f64,total as usize)})
}

pub(super) fn compare(files: &[String], emitted: &str) -> Value {
    let original = definitions(files.iter().map(String::as_str));
    let recovered = definitions([emitted]);
    let mut zil = family(&recovered);
    let (raw, normalized) = population(&original.rows);
    zil["original"] = raw;
    zil["normalized"]["original"] = normalized;
    zil["inputs"]["original"] = json!(original.inputs);
    let before = unique(&original.rows);
    let after = unique(&recovered.rows);
    let mut pairs = vec![];
    let (mut left, mut right) = (vec![], vec![]);
    let mut differences = [0, 0];
    for (key, a) in &before {
        if let Some(b) = after.get(key) {
            left.push(row(json!(a.shape), a.detail()));
            right.push(row(json!(b.shape), b.detail()));
            let raw = difference(&a.tree, &b.tree);
            let normalized =
                if a.tree.len() == a.normalized.len() && b.tree.len() == b.normalized.len() {
                    raw
                } else {
                    difference(&a.normalized, &b.normalized)
                };
            differences[0] += raw;
            differences[1] += normalized;
            pairs.push(
                json!({"original":a.name,"recovered":b.name,"before":a.shape,"after":b.shape,
                "original_span":a.span,"recovered_span":b.span,"before_detail":a.detail(),"after_detail":b.detail(),
                "different_subtrees":raw,"normalized_different_subtrees":normalized,
                "cognitive_ratio":ratio(b.shape.cognitive as f64,a.shape.cognitive)}),
            );
        }
    }
    zil["paired"] = paired(&left, &right, differences, false);
    zil["normalized"]["paired"] = paired(&left, &right, differences, true);
    let coverage = |rows: &[Routine], unique: usize| {
        let empty = rows.iter().filter(|r| r.messages.is_empty()).count();
        json!({"no_message":empty,"ambiguous":rows.len()-empty-unique,"unmatched":unique-pairs.len()})
    };
    zil["pairing"] = json!({"method":"unique-message-multiset",
        "original":coverage(&original.rows,before.len()),"recovered":coverage(&recovered.rows,after.len())});
    let stats =
        |rows: &[Routine]| distributions(&json!(rows.iter().map(|r| &r.shape).collect::<Vec<_>>()));
    json!({"original":stats(&original.rows),"recovered":stats(&recovered.rows),"definitions":original.rows.len(),"generated":recovered.rows.len(),"pairs":pairs,"zil":zil})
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
    let compatible = [
        "parser_version",
        "rules_version",
        "normalization_version",
        "inclusion",
    ]
    .iter()
    .all(|key| !old["zil"][key].is_null() && old["zil"][key] == new["zil"][key])
        && old["zil"]["inputs"]["original"] == new["zil"]["inputs"]["original"];
    let (mut source, mut baseline, mut candidate) = (vec![], vec![], vec![]);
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
        if compatible
            && a["before_detail"] == b["before_detail"]
            && a["original_span"] == b["original_span"]
            && a["after"].is_object()
        {
            source.push(row(b["before"].clone(), b["before_detail"].clone()));
            baseline.push(row(a["after"].clone(), a["after_detail"].clone()));
            candidate.push(row(b["after"].clone(), b["after_detail"].clone()));
        }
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
    let zil = compatible.then(|| json!({"count":source.len(),"original":summary(&source,false),
        "previous":summary(&baseline,false),"recovered":summary(&candidate,false),
        "normalized":{"original":summary(&source,true),"previous":summary(&baseline,true),"recovered":summary(&candidate,true)}}));
    json!({"zil":zil,"stable":stable,"lost":before.len()-stable,"gained":after.len()-stable,
        "delta":totals,"changes":changes})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_text_has_same_scores_and_inspectable_spans() {
        let text = r#";"Ignore <COND>" <OBJECT BOX> <OBJECT BOX>
            <ROUTINE A () <SET V <POP>> <PUSH 1> <NOT <EQUAL? ,X ,BOX ,MISS>> <TELL "a">>
            <ROUTINE B () <REPEAT ((ROUTE 0)) <AGAIN>>> <ROUTINE BROKEN ("#;
        let report = compare(&[text.into()], text);
        let zil = &report["zil"];
        assert_eq!(zil["original"], zil["recovered"]);
        assert_eq!(standalone(text)["recovered"], zil["original"]);
        assert_eq!(sources(&[text.into()]), standalone(text));
        assert_eq!(zil["inputs"]["original"][0]["skipped"], 1);
        assert_eq!(zil["original"]["routines"], 2);
        assert_eq!(zil["paired"]["count"], 1);
        assert_eq!(zil["paired"]["subtree_difference_share"], 0.0);
        assert_eq!(zil["original"]["references"]["unresolved"], 1);
        assert_eq!(zil["original"]["references"]["ambiguous"], 1);
        assert_eq!(zil["original"]["expressions"]["stack_ops"], 2);
        assert_eq!(zil["original"]["expressions"]["negations"], 1);
        assert_eq!(zil["original"]["expressions"]["temporaries"], 2);
        assert_eq!(zil["original"]["distributions"]["depth"]["worst"], 1);
        let span = &report["pairs"][0]["original_span"];
        assert_eq!(span[0], 0);
        let start = span[1].as_u64().unwrap() as usize;
        let end = span[2].as_u64().unwrap() as usize;
        assert_eq!(&text[start..end], text.lines().nth(1).unwrap().trim());
    }

    #[test]
    fn normalization_preserves_order_and_opaque_macro_arguments() {
        let nested = r#"<ROUTINE A () <AND <X> <AND <Y> <NOT <Z>>>> <TELL "a">>"#;
        let flat = r#"<ROUTINE A () <AND <X> <Y> <NOT <Z>>> <TELL "a">>"#;
        let report = compare(&[nested.into()], flat);
        assert_ne!(report["zil"]["paired"]["different_subtrees"], 0);
        assert_eq!(
            report["zil"]["normalized"]["paired"]["different_subtrees"],
            0
        );
        let reversed = flat.replace("<Y> <NOT <Z>>", "<NOT <Z>> <Y>");
        assert_ne!(
            compare(&[nested.into()], &reversed)["zil"]["normalized"]["paired"]["different_subtrees"],
            0
        );
        let opaque = sources(&[
            "<DEFMAC M (X) .X>".into(),
            "<ROUTINE A () <M <AND <X> <AND <Y> <Z>>>>>".into(),
        ]);
        assert_eq!(opaque["recovered"]["expressions"]["opaque_macros"], 1);
        assert_eq!(opaque["recovered"], opaque["normalized"]["recovered"]);
    }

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
        assert_eq!(
            new["zil"]["paired"]["recovered"]["reference_positions"]["1"]["object"],
            1
        );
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
    fn incompatible_or_missing_baseline_is_unavailable() {
        let source = r#"<ROUTINE A () <TELL "a">>"#;
        let current = compare(&[source.into()], source);
        let mut old = current.clone();
        old["zil"]["rules_version"] = json!(0);
        assert!(quality_delta(&old, &current)["zil"].is_null());
        old["zil"] = Value::Null;
        assert!(quality_delta(&old, &current)["zil"].is_null());
        let revised = compare(&[format!("{source} ")], source);
        assert!(quality_delta(&revised, &current)["zil"].is_null());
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
        assert_eq!(report["zil"]["count"], 2);
        assert_eq!(report["zil"]["original"]["expressions"]["forms"], 2);
        assert_eq!(report["zil"]["previous"]["expressions"]["forms"], 3);
        assert_eq!(report["zil"]["recovered"]["expressions"]["forms"], 2);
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
        let report = compare(&[a.into(), b.into()], a);
        assert_eq!(report["pairs"], json!([]));
        assert_eq!(report["zil"]["pairing"]["original"]["ambiguous"], 2);
        assert_eq!(report["zil"]["pairing"]["recovered"]["unmatched"], 1);
        assert!(report["zil"]["paired"]["subtree_difference_share"].is_null());
        assert_eq!(compare(&[a.into()], &format!("{a}{b}"))["pairs"], json!([]));
    }
}
