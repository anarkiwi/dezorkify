//! Word origins preserved by copies during a version 3 replay.
use crate::{Insn, Machine, Observer, Op, Operand, Story, program::global};
use std::collections::{BTreeMap, BTreeSet};

type Source = Option<u32>;

#[derive(Default)]
struct Frame {
    locals: [Source; 15],
    stack: Vec<Source>,
    store: Option<u8>,
}

#[derive(Default)]
pub(crate) struct Evidence {
    pub sites: BTreeMap<u32, u32>,
    equal: BTreeMap<u32, BTreeSet<u32>>,
    shared: BTreeSet<u32>,
}

impl Evidence {
    pub fn apply(self, sites: &mut BTreeMap<u32, u32>) {
        let allowed = |at: &u32| !self.shared.contains(at) && !self.shared.contains(&(at + 1));
        sites.extend(self.sites.into_iter().filter(|(at, _)| allowed(at)));
        let mut work: Vec<_> = self
            .equal
            .keys()
            .filter(|at| sites.contains_key(at))
            .copied()
            .collect();
        while let Some(at) = work.pop() {
            let to = sites[&at];
            for &other in self.equal.get(&at).into_iter().flatten() {
                if allowed(&other)
                    && let std::collections::btree_map::Entry::Vacant(e) = sites.entry(other)
                {
                    e.insert(to);
                    work.push(other);
                }
            }
        }
    }
}

pub(crate) struct Trace<'a> {
    story: &'a Story,
    evidence: &'a mut Evidence,
    frames: Vec<Frame>,
    memory: BTreeMap<u32, Source>,
    pending: Option<Insn>,
    args: [Source; 8],
    result: Source,
}

impl<'a> Trace<'a> {
    pub fn new(story: &'a Story, evidence: &'a mut Evidence) -> Self {
        Self {
            story,
            evidence,
            frames: vec![Frame::default()],
            memory: BTreeMap::new(),
            pending: None,
            args: [None; 8],
            result: None,
        }
    }
    fn word(&self, at: u32) -> Source {
        self.memory.get(&at).copied().unwrap_or(Some(at))
    }
    fn get(&mut self, var: u8, keep: bool) -> Source {
        let frame = self.frames.last_mut()?;
        match var {
            0 if keep => frame.stack.last().copied().flatten(),
            0 => frame.stack.pop().flatten(),
            1..16 => frame.locals[usize::from(var) - 1],
            _ => self.word(global(self.story.layout(), var).into()),
        }
    }
    fn set(&mut self, var: u8, value: Source) {
        let Some(frame) = self.frames.last_mut() else {
            return;
        };
        match var {
            0 => frame.stack.push(value),
            1..16 => frame.locals[usize::from(var) - 1] = value,
            _ => {
                self.memory
                    .insert(global(self.story.layout(), var).into(), value);
            }
        }
    }
}

impl Observer for Trace<'_> {
    const STEPS: bool = true;
    const MEMORY: bool = true;
    const FLOW: bool = true;
    fn step(&mut self, machine: &Machine, pc: u32) -> bool {
        if let Some(var) = self.pending.take().and_then(|i| i.store) {
            self.set(var, self.result);
        }
        let Ok(i) = self.story.decode(pc) else {
            return false;
        };
        self.pending = Some(i);
        self.result = None;
        self.args = [None; 8];
        for (n, (at, arg)) in i.places().enumerate() {
            self.args[n] = match arg {
                Operand::Large(_) => Some(at),
                Operand::Variable(v) => self.get(v, false),
                _ => None,
            };
        }
        match i.op {
            Op::Pop | Op::RetPopped => self.result = self.get(0, false),
            Op::Push => self.set(0, self.args[0]),
            Op::Ret => self.result = self.args[0],
            Op::Store | Op::Load | Op::Pull | Op::Inc | Op::Dec | Op::IncChk | Op::DecChk => {
                let name = match i.operands()[0] {
                    Operand::Variable(v) => machine.peek_variable(v),
                    constant => constant.constant(),
                };
                let Some(var) = name else {
                    return false;
                };
                let var = var as u8;
                if i.op == Op::Load {
                    self.result = self.get(var, true);
                } else {
                    let value = match i.op {
                        Op::Store => self.args[1],
                        Op::Pull => self.get(0, false),
                        _ => None,
                    };
                    if var == 0 {
                        self.get(0, false);
                    }
                    self.set(var, value);
                    self.result = value;
                }
            }
            Op::Call | Op::PrintPaddr => {
                if let (Operand::Variable(v), Some(at)) = (i.operands()[0], self.args[0]) {
                    let value = machine.peek_variable(v);
                    if let Some(word) = value
                        && word != 0
                        && self.story.memory().word(at) == Ok(word)
                    {
                        self.evidence
                            .sites
                            .insert(at, self.story.layout().routine(word));
                    }
                }
            }
            _ => {}
        }
        true
    }
    fn branch(&mut self, _: u32, taken: bool) {
        let Some(i) = self.pending else { return };
        if i.op != Op::Je || i.branch.is_none_or(|b| b.when != taken) {
            return;
        }
        let Some(first) = self.args[0] else { return };
        for &other in self.args[1..].iter().flatten() {
            if first != other
                && let Ok(word) = self.story.memory().word(first)
                && word != 0
                && self.story.memory().word(other) == Ok(word)
            {
                self.evidence.equal.entry(first).or_default().insert(other);
                self.evidence.equal.entry(other).or_default().insert(first);
            }
        }
    }
    fn read(&mut self, _: u32, at: u32, size: u8, _: u16) {
        if size == 1 {
            self.evidence.shared.insert(at);
        }
        if matches!(self.pending.map(|i| i.op), Some(Op::Loadw | Op::GetProp)) {
            self.result = if size == 2 { self.word(at) } else { None };
        }
    }
    fn write(&mut self, _: u32, at: u32, size: u8, _: u16, _: u16) {
        for address in at.saturating_sub(1)..at + u32::from(size) {
            self.memory.insert(address, None);
        }
        if size == 2 {
            let source = match self.pending.map(|i| i.op) {
                Some(Op::Storew | Op::PutProp) => self.args[2],
                _ => self.result,
            };
            self.memory.insert(at, source);
        }
    }
    fn call(&mut self, _: u32, routine: u32, args: &[u16]) {
        let mut frame = Frame {
            store: self.pending.take().and_then(|i| i.store),
            ..Frame::default()
        };
        for (n, local) in frame.locals.iter_mut().enumerate() {
            *local = if n < args.len() {
                self.args[n + 1]
            } else {
                Some(routine + 1 + 2 * n as u32)
            };
        }
        self.frames.push(frame);
    }
    fn leave(&mut self, _: u32, _: u32, _: Option<u16>) {
        self.pending = None;
        if let Some(var) = self.frames.pop().and_then(|f| f.store) {
            self.set(var, self.result);
        }
    }
    fn reset(&mut self, _: u32) {
        self.memory.clear();
        self.frames = vec![Frame::default()];
        self.pending = None;
    }
}
