//! Quantifier-free 16-bit constraints for scalar inputs to branch instructions.
use super::{Producer, Slice};
use crate::{Op, explore::Side};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, BufRead, BufReader, Write},
    process::{Command, Stdio},
};

pub(crate) type Model = BTreeMap<u8, u16>;

#[derive(Default)]
struct Formula {
    definitions: BTreeMap<u32, String>,
    variables: BTreeSet<u8>,
}

fn expression(op: Op, args: &[String]) -> Option<String> {
    use Op::*;
    Some(match (op, args) {
        (Je, [a, rest @ ..]) if !rest.is_empty() => {
            let terms = rest
                .iter()
                .map(|b| format!(" (= {a} {b})"))
                .collect::<String>();
            format!("(or{terms})")
        }
        (Jz, [a]) => format!("(= {a} #x0000)"),
        (Test, [a, b]) => format!("(= (bvand {a} {b}) {b})"),
        (Not, [a]) => format!("(bvnot {a})"),
        (_, [a, b]) => {
            let f = match op {
                Jl => "bvslt",
                Jg => "bvsgt",
                Add => "bvadd",
                Sub => "bvsub",
                Mul => "bvmul",
                Or => "bvor",
                And => "bvand",
                _ => return None,
            };
            format!("({f} {a} {b})")
        }
        _ => return None,
    })
}

impl Formula {
    fn build(slice: &Slice, side: Side) -> Option<Self> {
        let mut f = Self::default();
        let mut work = BTreeSet::from([side.pc]);
        while let Some(pc) = work.pop_last() {
            let (node, insn) = slice.code.get(&pc)?;
            let mut args = Vec::new();
            for n in 0..insn.operands().len() {
                args.push(match node.origin(n)? {
                    Producer::Constant(c) => format!("#x{c:04x}"),
                    Producer::Variable(v @ 16..) => {
                        f.variables.insert(v);
                        format!("v{v}")
                    }
                    Producer::Result(p) if p < pc => {
                        work.insert(p);
                        format!("r{p}")
                    }
                    _ => return None,
                });
            }
            let mut term = expression(insn.op, &args)?;
            if pc == side.pc {
                if side.taken != insn.branch?.when {
                    term = format!("(not {term})");
                }
                term = format!("(assert {term})");
            } else {
                if insn.branch.is_some() {
                    return None;
                }
                term = format!("(define-fun r{pc} () (_ BitVec 16) {term})");
            }
            f.definitions.insert(pc, term);
        }
        (!f.variables.is_empty()).then_some(f)
    }

    fn solve(
        &self,
        input: &mut impl Write,
        output: &mut impl BufRead,
    ) -> io::Result<Option<Model>> {
        writeln!(input, "(push 1)")?;
        for v in &self.variables {
            writeln!(input, "(declare-const v{v} (_ BitVec 16))")?;
        }
        for def in self.definitions.values() {
            writeln!(input, "{def}")?;
        }
        writeln!(input, "(check-sat)")?;
        input.flush()?;
        let mut line = String::new();
        output.read_line(&mut line)?;
        let result = match line.trim() {
            "sat" => {
                let mut values = Model::new();
                for &v in &self.variables {
                    writeln!(input, "(eval v{v} :completion true)")?;
                    input.flush()?;
                    line.clear();
                    output.read_line(&mut line)?;
                    let value = u16::from_str_radix(
                        line.trim()
                            .strip_prefix("#x")
                            .ok_or_else(|| io::Error::other(format!("invalid Z3 value: {line}")))?,
                        16,
                    )
                    .map_err(io::Error::other)?;
                    values.insert(v, value);
                }
                Some(values)
            }
            "unsat" | "unknown" => None,
            _ => return Err(io::Error::other(format!("Z3 response: {line}"))),
        };
        writeln!(input, "(pop 1)")?;
        Ok(result)
    }
}

pub(super) fn models(slice: &Slice, guards: &BTreeSet<Side>) -> io::Result<BTreeMap<Side, Model>> {
    let mut queries = guards
        .iter()
        .filter_map(|&s| Some((s, Formula::build(slice, s)?)))
        .peekable();
    let mut models = BTreeMap::new();
    if queries.peek().is_none() {
        return Ok(models);
    }
    let mut z3 = Command::new("z3")
        .args(["-in", "-smt2"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| io::Error::new(e.kind(), format!("could not start z3: {e}")))?;
    let result = (|| -> io::Result<()> {
        let mut input = z3.stdin.take().unwrap();
        let mut output = BufReader::new(z3.stdout.take().unwrap());
        writeln!(input, "(set-logic QF_BV)")?;
        for (side, query) in queries {
            if let Some(model) = query.solve(&mut input, &mut output)? {
                models.insert(side, model);
            }
        }
        writeln!(input, "(exit)")
    })();
    let status = z3.wait()?;
    result?;
    if !status.success() {
        return Err(io::Error::other(format!("z3 exited with {status}")));
    }
    Ok(models)
}
