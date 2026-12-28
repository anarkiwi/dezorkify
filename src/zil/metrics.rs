//! Per-routine counts and nearest-rank distributions. See docs/zil-metrics.md.
use super::Symbols;
use crate::{Op, Operand, Routine, Story, Target};
use serde::Serialize;
use serde_json::{Value, json};
use std::{collections::HashMap, fmt::Write};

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
    pub forms: usize,
    pub forms_per_instruction: f64,
    pub decisions_per_branch: Option<f64>,
}

impl Metrics {
    pub fn finish(&mut self) {
        self.unnamed_per_100 =
            (self.operands != 0).then(|| 100. * self.unnamed as f64 / self.operands as f64);
        self.added_per_variable =
            (self.variables != 0).then(|| self.added_variables as f64 / self.variables as f64);
        self.cyclomatic = self.decisions + 1;
        self.forms_per_instruction = self.forms as f64 / self.instructions as f64;
        self.decisions_per_branch =
            (self.branches != 0).then(|| self.decisions as f64 / self.branches as f64);
    }

    // A leaf may contain nested expressions and escaped string literals.
    pub fn leaf(&mut self, text: &str) {
        let mut quoted = false;
        let mut bytes = text.bytes().peekable();
        while let Some(b) = bytes.next() {
            match b {
                b'\\' => {
                    bytes.next();
                }
                b'"' => quoted = !quoted,
                b'<' if !quoted && bytes.peek() != Some(&b'>') => self.forms += 1,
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
