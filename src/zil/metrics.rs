//! Per-routine counts and nearest-rank distributions. See docs/zil-metrics.md.
use super::Symbols;
use crate::{Op, Operand, Routine, Story, Target};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    fmt::Write,
};

#[derive(Default, Serialize)]
pub(super) struct Metrics {
    pub entry: u32,
    pub operands: usize,
    pub unresolved_calls: usize,
    pub unnamed: usize,
    pub unnamed_per_100: Option<f64>,
    pub added_variables: usize,
    pub variables: usize,
    pub added_per_variable: Option<f64>,
    pub instructions: usize,
    pub branches: usize,
    pub decisions: usize,
    pub cyclomatic: usize,
    pub cognitive: usize,
    pub depth: usize,
    pub stack_ops: usize,
    pub forms: usize,
    pub forms_per_instruction: f64,
    pub decisions_per_branch: Option<f64>,
}

pub(crate) fn ratio(numerator: f64, denominator: usize) -> Option<f64> {
    std::num::NonZeroUsize::new(denominator).map(|n| numerator / n.get() as f64)
}

impl Metrics {
    pub fn finish(&mut self) {
        self.unnamed_per_100 = ratio(100. * self.unnamed as f64, self.operands);
        self.added_per_variable = ratio(self.added_variables as f64, self.variables);
        self.cyclomatic = self.decisions + 1;
        self.forms_per_instruction = self.forms as f64 / self.instructions as f64;
        self.decisions_per_branch = ratio(self.decisions as f64, self.branches);
    }

    // A leaf may contain nested expressions and escaped string literals.
    pub fn leaf(&mut self, text: &str) {
        let mut quoted = false;
        let mut chars = text.chars();
        while let Some(b) = chars.next() {
            match b {
                '\\' => {
                    chars.next();
                }
                '"' => quoted = !quoted,
                '<' if !quoted && !chars.as_str().starts_with('>') => {
                    self.forms += 1;
                    if chars.as_str().starts_with("PUSH ") || chars.as_str().starts_with("POP>") {
                        self.stack_ops += 1;
                    }
                }
                _ => (),
            }
        }
    }
}

pub(super) fn report(rows: &[Metrics]) -> Value {
    let rows = json!(rows);
    let distributions = distributions(&rows);
    json!({"routines":rows,"distributions":distributions})
}

pub(crate) fn distributions(rows: &Value) -> Value {
    let mut distributions = json!({});
    if let Some(first) = rows[0].as_object() {
        for field in first.keys().filter(|f| *f != "entry") {
            let mut values: Vec<_> = rows
                .as_array()
                .unwrap()
                .iter()
                .map(|row| &row[field])
                .filter(|v| v.is_number())
                .collect();
            if values.is_empty() {
                continue;
            }
            values.sort_by(|a, b| a.as_f64().unwrap().total_cmp(&b.as_f64().unwrap()));
            let n = values.len();
            distributions[field] = json!({
                "median":values[(n-1)/2],
                "p90":values[n-1-n/10],
                "p95":values[n-1-n/20],
                "p99":values[n-1-n/100],
                "worst":values[n-1],
            });
        }
    }
    distributions
}

/// Exclusions retain their raw instruction count. A data explanation must
/// cover the entire candidate, including the header and every local default.
pub(super) fn coverage(
    story: &Story,
    symbols: &Symbols<'_>,
    objects: &[crate::Object],
    emitted: usize,
) -> Value {
    let all = &symbols.found.routines;
    let decoded: usize = all.iter().map(|r| r.code.len()).sum();
    let first = &symbols.code[0];
    let start = first.address.unwrap_or(first.entry.saturating_sub(1));
    let stop = symbols
        .code
        .last()
        .unwrap()
        .code
        .last()
        .map_or(start, |l| l.insn.next);
    let layout = story.layout();
    let mut excluded = Vec::new();
    let mut data = 0;
    let mut texts = BTreeMap::new();
    if all.len() != symbols.code.len() {
        let mut record = |n: u16, at: u32, kind: &'static str| {
            let text = layout.string(n);
            if text >= stop && symbols.strings.contains(&n) {
                texts.entry(text).or_insert((at, kind));
            }
        };
        for line in symbols.code.iter().flat_map(|r| &r.code) {
            for (i, (at, operand)) in line.insn.places().enumerate() {
                if symbols.types.literals.get(&(line.insn.pc, i)) == Some(&super::Kind::Text)
                    && let Some(n) = operand.constant()
                {
                    record(n, at, "text_operand");
                }
            }
        }
        for &variable in symbols.found.xrefs.globals.keys() {
            let at = layout.globals + 2 * u32::from(variable - 16);
            if let Ok(n) = story.memory().word(at) {
                record(n, at, "global");
            }
        }
        let mut words = |at: u32, bytes: &[u8], kind| {
            for (i, &pair) in bytes.as_chunks::<2>().0.iter().enumerate() {
                record(u16::from_be_bytes(pair), at + 2 * i as u32, kind);
            }
        };
        for p in objects.iter().flat_map(|o| &o.properties) {
            words(p.address, &p.data, "property");
        }
        for &table in symbols.tables.range(..start) {
            let limit = if table >= layout.high {
                start
            } else {
                layout.static_base
            };
            let end = symbols
                .tables
                .range(table + 1..)
                .next()
                .map_or(limit, |&n| n.min(limit));
            if table < end {
                words(
                    table,
                    &story.bytes()[table as usize..end as usize],
                    "table_word",
                );
            }
        }
    }
    let begin = all.partition_point(|r| r.start() < first.start());
    for r in all[..begin]
        .iter()
        .chain(&all[begin + symbols.code.len()..])
    {
        let address = r.start();
        let end = r.code.last().map_or(r.entry, |l| l.insn.next);
        let instructions = r.code.len();
        let mut spans = Vec::new();
        let mut pos = address;
        while pos < end {
            if pos >= layout.high
                && pos < start
                && let Some(&table) = symbols.tables.range(layout.high..=pos).next_back()
            {
                let until = symbols
                    .tables
                    .range(table + 1..)
                    .next()
                    .map_or(start, |&b| b.min(start));
                spans.push(json!({"table":table,"end":until}));
                pos = until;
            } else if let Some((&text, &(reference, kind))) = texts.range(..=pos).next_back()
                && let Ok((_, until)) = story.text(text)
                && until > pos
            {
                spans.push(json!({"text":text,"end":until,"reference":reference,"kind":kind}));
                pos = until;
            } else {
                break;
            }
        }
        let explained = pos >= end;
        if explained {
            data += instructions;
        }
        excluded.push(json!({"address":address,"end":end,"instructions":instructions,"data":explained,"spans":spans}));
    }
    json!({
        "decoded":decoded,"emitted":emitted,"excluded_candidates":excluded.len(),
        "share":emitted as f64/decoded as f64,
        "data_instructions":data,"unresolved":decoded-emitted-data,
        "code_share":emitted as f64/(decoded-data) as f64,"exclusions":excluded,
    })
}

/// Canonical instruction sequence with instruction and routine indices for targets.
fn normalized(
    story: &Story,
    symbols: &Symbols<'_>,
    r: &Routine,
    words: &HashMap<u16, String>,
) -> String {
    let index = |pc| r.code.binary_search_by_key(&pc, |l| l.insn.pc).ok();
    let mut out = format!("{:?}", r.locals);
    for line in &r.code {
        let ins = line.insn;
        write!(out, "\n{} {:?} {:?}", ins.op.name(), ins.store, line.text).unwrap();
        if let Some(b) = ins.branch {
            let to = match b.to {
                Target::Return(v) => format!("return {v}"),
                Target::Address(pc) => format!("{:?}", index(pc)),
            };
            write!(out, " ?{} {to}", b.when).unwrap();
        }
        for (i, &v) in ins.operands().iter().enumerate() {
            let Some(n) = v.constant() else {
                write!(out, " {v:?}").unwrap();
                continue;
            };
            if ins.op == Op::Jump {
                write!(
                    out,
                    " jump {:?}",
                    line.successors.first().and_then(|&pc| index(pc))
                )
                .unwrap();
            } else if ins.routine_place() == Some(i) && n != 0 {
                let at = story.layout().routine(n);
                let routine = symbols
                    .code
                    .binary_search_by_key(&at, |r| r.address.unwrap_or(r.entry));
                match routine {
                    Ok(k) => write!(out, " routine{k}").unwrap(),
                    Err(_) => write!(out, " #{n}").unwrap(),
                }
            } else if matches!(v, Operand::Large(_))
                && let Some(word) = words.get(&n)
            {
                write!(out, " word{word:?}").unwrap();
            } else if matches!(v, Operand::Large(_))
                && symbols.strings.contains(&n)
                && let Ok((text, _)) = story.text(story.layout().string(n))
            {
                write!(out, " text{text:?}").unwrap();
            } else {
                write!(out, " #{n}").unwrap();
            }
        }
    }
    out
}

pub(crate) fn compare(
    original: &Story,
    found: &crate::Disassembly,
    built: &Story,
) -> Result<Value, String> {
    if original.layout().version != built.layout().version {
        return Err("rebuilt story has a different version".into());
    }
    let decoded = crate::disassemble(built, &[], true);
    let a = Symbols::new(original, found)?;
    let b = Symbols::new(built, &decoded)?;
    let words = |s: &Story| {
        s.dictionary()
            .map(|d| {
                d.into_iter()
                    .filter_map(|w| Some((u16::try_from(w.address).ok()?, w.text)))
                    .collect()
            })
            .map_err(|e| e.to_string())
    };
    let mut remaining = HashMap::<_, Vec<u32>>::new();
    let new = words(built)?;
    for r in b.code {
        remaining
            .entry(normalized(built, &b, r, &new))
            .or_default()
            .push(r.entry);
    }
    let mut different = Vec::new();
    let old = words(original)?;
    for r in a.code {
        if remaining
            .get_mut(&normalized(original, &a, r, &old))
            .and_then(Vec::pop)
            .is_none()
        {
            different.push(r.entry);
        }
    }
    let mut extra: Vec<_> = remaining.into_values().flatten().collect();
    extra.sort_unstable();
    let same = a.code.len() - different.len();
    Ok(
        json!({"same":same,"share":same as f64/a.code.len() as f64,"different":different,"unmatched_rebuilt":extra}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sweep_needs_evidence_for_the_entire_span() {
        let mut bytes = vec![0; 0x140];
        bytes[0] = 3;
        bytes[4..8].copy_from_slice(&[1, 0, 1, 0x21]);
        bytes[15] = 128;
        bytes[0x101] = 0xb0;
        bytes[0x121] = 0xba;
        bytes[0x129] = 0xb1;
        bytes[0x12a..0x12c].copy_from_slice(&[0x94, 0xa5]);
        for linked in [false, true] {
            bytes[65..67].copy_from_slice(if linked { &[0x91, 0] } else { &[0, 0x91] });
            let story = Story::new(bytes.clone()).unwrap();
            let found = crate::disassemble(&story, &[], true);
            let mut symbols = Symbols::new(&story, &found).unwrap();
            assert_eq!(symbols.code.len(), 1);
            symbols.tables.insert(0x100);
            symbols.tables.insert(64);
            let report = coverage(&story, &symbols, &[], 1);
            assert_eq!(report["decoded"], 3, "{report}");
            assert_eq!(report["data_instructions"], if linked { 2 } else { 1 });
            assert_eq!(report["code_share"], if linked { 1.0 } else { 0.5 });
            assert_eq!(report["exclusions"][0]["spans"][0]["table"], 0x100);
            if linked {
                assert_eq!(report["exclusions"][1]["spans"][0]["reference"], 64);
            } else {
                assert_eq!(report["unresolved"], 1);
            }
        }
    }

    #[test]
    fn nested_forms() {
        let mut m = Metrics {
            instructions: 2,
            decisions: 1,
            branches: 2,
            ..Default::default()
        };
        m.leaf(r#"<TELL "a \"<word>\"" N <+ 4 <F>>> <SET X <>>"#);
        m.finish();
        assert_eq!(m.forms, 4);
        m.leaf(r#"<TELL "<POP> <PUSH 0>"> <PUSH <POP>>"#);
        assert_eq!(m.stack_ops, 2);
        assert_eq!(m.forms_per_instruction, 2.);
        assert_eq!(m.decisions_per_branch, Some(0.5));
        assert_eq!(m.cyclomatic, 2);
    }

    #[test]
    fn ranks() {
        let rows: Vec<_> = (1..=10)
            .rev()
            .map(|depth| Metrics {
                depth,
                ..Default::default()
            })
            .collect();
        let out = report(&rows);
        assert_eq!(
            out["distributions"]["depth"],
            json!({"median":5,"p90":9,"p95":10,"p99":10,"worst":10})
        );
        assert_eq!(out["routines"][0]["depth"], 10);
        assert_eq!(report(&[])["distributions"], json!({}));
    }
}
