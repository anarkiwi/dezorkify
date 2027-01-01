//! Worklist of replayable operand substitutions at control predicates and dispatch readers.
use super::*;
use std::collections::{HashSet, VecDeque};
#[derive(Clone, Serialize)]
enum Action {
    Object {
        step: u64,
        pc: u32,
        id: u16,
        attribute: Option<u16>,
        value: u16,
    },
    Input(Input),
    Set {
        step: u64,
        pc: u32,
        variable: u8,
        old: u16,
        value: u16,
    },
}
type Path = Vec<Action>;
#[derive(Default, Serialize, PartialEq)]
struct Coverage {
    #[serde(skip)]
    fresh: Option<u32>,
    pcs: BTreeSet<u32>,
    branches: BTreeSet<(u32, bool)>,
    edges: BTreeSet<(u32, u32)>,
}
impl Coverage {
    fn finish(&mut self, stop: Stop) {
        if let (Some(pc), Stop::Fault(fault)) = (self.fresh.take(), stop)
            && pc == fault.pc
        {
            self.pcs.remove(&pc);
        }
    }
    fn size(&self) -> usize {
        self.pcs.len() + self.branches.len() + self.edges.len()
    }
}
impl Observer for Coverage {
    const STEPS: bool = true;
    const FLOW: bool = true;
    fn step(&mut self, _: &Machine, pc: u32) -> bool {
        self.fresh = self.pcs.insert(pc).then_some(pc);
        true
    }
    fn branch(&mut self, p: u32, b: bool) {
        self.branches.insert((p, b));
    }
    fn call(&mut self, p: u32, t: u32, _: &[u16]) {
        self.edges.insert((p, t));
    }
}
#[derive(Serialize)]
pub(crate) struct Report {
    sha256: String,
    open_sites: Vec<u32>,
    fault_stops: usize,
    budget_stops: usize,
    seed: u32,
    budget: u64,
    trials: u64,
    witnesses: Vec<Path>,
    #[serde(flatten)]
    coverage: Coverage,
}
struct Search<'a> {
    program: &'a Program,
    refs: &'a References,
    queue: VecDeque<Path>,
    path: Path,
    changed: HashSet<u16>,
    pending: bool,
    commands: BTreeMap<u32, Input>,
    context: u64,
    seen: HashSet<(u32, u64)>,
    choices: HashSet<(u32, u64, u8, u16)>,
    coverage: Coverage,
}
impl Search<'_> {
    fn fork(&mut self, m: &Machine, i: Insn, n: usize, value: u16) {
        let Some(v) = variable(i, n) else { return };
        let Some(old) = m.peek_variable(v) else {
            return;
        };
        if old == value || !self.choices.insert((i.pc, self.context, v, value)) {
            return;
        }
        let mut path = self.path.clone();
        path.push(Action::Set {
            step: m.steps(),
            pc: i.pc,
            variable: v,
            old,
            value,
        });
        self.queue.push_back(path);
    }
    fn expand(&mut self, m: &Machine, i: Insn) {
        if i.branch.is_none() && i.op != Op::GetPropAddr && !self.refs.readers.contains_key(&i.pc) {
            return;
        }
        use Op::*;
        let mut a = [0u16; 8];
        for (n, o) in i.operands().iter().enumerate() {
            a[n] = variable(i, n)
                .and_then(|v| m.peek_variable(v))
                .or_else(|| o.constant())
                .unwrap_or_default();
        }
        let [x, y, ..] = a;
        let objects = m.objects();
        if i.op == GetPropAddr {
            for rel in self.refs.relations.values().filter(|r| r.reader.pc == i.pc) {
                for &(id, key) in &rel.fields {
                    let mut path = self.path.clone();
                    for (n, value) in [id, key.into()].into_iter().enumerate() {
                        if let Some(variable) = variable(i, n)
                            && let Some(old) = m.peek_variable(variable)
                            && old != value
                        {
                            path.push(Action::Set {
                                step: m.steps(),
                                pc: i.pc,
                                variable,
                                old,
                                value,
                            });
                        }
                    }
                    if path.len() > self.path.len() {
                        self.queue.push_back(path)
                    }
                }
            }
            if let Some(key) = i.operands()[1].constant() {
                for id in 1..=objects.count() {
                    if let Some(data) = objects.property(id, key as u8)
                        && data.as_chunks::<2>().0.iter().any(|w| {
                            self.refs.routines.contains(
                                &self
                                    .program
                                    .story()
                                    .layout()
                                    .routine(u16::from_be_bytes(*w)),
                            )
                        })
                    {
                        self.fork(m, i, 0, id)
                    }
                }
            }
        }
        if self.context == 0 && self.refs.readers.contains_key(&i.pc) {
            let layout = self.program.story().layout();
            let mut targets = HashSet::new();
            let mut valid = |p: u16| {
                p != 0 && self.refs.routines.contains(&layout.routine(p)) && targets.insert(p)
            };
            match i.op {
                GetProp => {
                    for id in 1..=objects.count() {
                        if let Some([h, l]) = objects.property(id, y as u8)
                            && valid(u16::from_be_bytes([*h, *l]))
                        {
                            self.fork(m, i, 0, id)
                        }
                    }
                }
                Loadw if variable(i, 1).is_some() => {
                    if let Some((_, allowed)) =
                        self.refs.tables.values().find(|(load, _)| load.pc == i.pc)
                    {
                        for (index, w) in m
                            .memory()
                            .get(x as usize..)
                            .unwrap_or_default()
                            .as_chunks::<2>()
                            .0
                            .iter()
                            .take(65536)
                            .enumerate()
                        {
                            let p = u16::from_be_bytes(*w);
                            if allowed.contains(&layout.routine(p)) && valid(p) {
                                self.fork(m, i, 1, index as u16)
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        match i.op {
            Jz => {
                self.fork(m, i, 0, u16::from(x == 0));
                if x == 0
                    && matches!(variable(i, 0), Some(1..16))
                    && let Some(frame) = m.frames().last()
                {
                    for &value in &frame.locals {
                        if value != 0 {
                            self.fork(m, i, 0, value)
                        }
                    }
                }
            }
            Je => {
                let rhs = &a[1..i.operands().len()];
                if rhs.contains(&x) {
                    if let Some(v) = (1..=u16::MAX).find(|v| !rhs.contains(v)) {
                        self.fork(m, i, 0, v)
                    }
                    for (n, &v) in rhs.iter().enumerate() {
                        if v == x {
                            self.fork(m, i, n + 1, x.wrapping_add(1))
                        }
                    }
                } else {
                    for (n, &v) in rhs.iter().enumerate() {
                        self.fork(m, i, 0, v);
                        self.fork(m, i, n + 1, x)
                    }
                }
            }
            Jl | Jg | IncChk | DecChk => {
                let d = match i.op {
                    IncChk => 1,
                    DecChk => -1,
                    _ => 0,
                };
                let left = (x as i16).wrapping_add(d);
                let right = y as i16;
                let sign = if matches!(i.op, Jg | IncChk) { 1 } else { -1 };
                let delta = if (sign == 1 && left > right) || (sign == -1 && left < right) {
                    0
                } else {
                    sign
                };
                self.fork(m, i, 0, right.wrapping_add(delta).wrapping_sub(d) as u16);
                self.fork(m, i, 1, left.wrapping_sub(delta) as u16);
            }
            Test => {
                self.fork(m, i, 0, if x & y == y { x & !y } else { x | y });
            }
            Jin | GetChild | GetSibling | TestAttr => {
                if matches!(i.op, TestAttr | Jin) && x > 0 && x <= objects.count() {
                    let mut path = self.path.clone();
                    let (attribute, value) = if i.op == TestAttr {
                        (Some(y), u16::from(!objects.attribute(x, y)))
                    } else {
                        (
                            None,
                            if objects.parent(x) == y {
                                u16::from(y == 0)
                            } else {
                                y
                            },
                        )
                    };
                    path.push(Action::Object {
                        step: m.steps(),
                        pc: i.pc,
                        id: x,
                        attribute,
                        value,
                    });
                    self.queue.push_back(path);
                }
                if i.op == GetChild
                    && objects.child(x) == 0
                    && let Some(id) =
                        (1..=objects.count()).find(|&id| id != x && objects.child(id) == 0)
                {
                    let mut path = self.path.clone();
                    path.push(Action::Object {
                        step: m.steps(),
                        pc: i.pc,
                        id,
                        attribute: None,
                        value: x,
                    });
                    self.queue.push_back(path);
                }
                let predicate = |id| match i.op {
                    Jin => objects.parent(id) == y,
                    GetChild => objects.child(id) != 0,
                    GetSibling => objects.sibling(id) != 0,
                    _ => objects.attribute(id, y),
                };
                if let Some(id) = (1..=objects.count()).find(|&id| predicate(id) != predicate(x)) {
                    self.fork(m, i, 0, id)
                }
                if i.op == Jin {
                    let p = objects.parent(x);
                    self.fork(m, i, 1, if p == y { u16::from(y == 0) } else { p })
                }
            }
            _ => {}
        }
    }
}
fn variable(i: Insn, n: usize) -> Option<u8> {
    let o = i.operands()[n];
    if n == 0 && matches!(i.op, Op::IncChk | Op::DecChk) {
        return o.constant()?.try_into().ok();
    }
    if let Operand::Variable(v) = o {
        Some(v)
    } else {
        None
    }
}
impl Observer for Search<'_> {
    const STEPS: bool = true;
    const FLOW: bool = true;
    fn step(&mut self, m: &Machine, pc: u32) -> bool {
        self.context = u64::from(
            self.refs
                .records
                .get(&pc)
                .and_then(|fields| {
                    fields.iter().find_map(|&(v, index)| {
                        let base = m.peek_variable(v)?;
                        let off = usize::from(base) + 2 * usize::from(index);
                        let p = u16::from_be_bytes(m.memory().get(off..off + 2)?.try_into().ok()?);
                        (p != 0
                            && self
                                .refs
                                .routines
                                .contains(&self.program.story().layout().routine(p)))
                        .then_some(p)
                    })
                })
                .unwrap_or_default(),
        );
        if self.refs.readers.contains_key(&pc)
            && let [Action::Input(input)] = self.path.as_slice()
        {
            self.commands.entry(pc).or_insert_with(|| input.clone());
        }
        if let Some(v) = self.refs.selectors.get(&pc) {
            self.context = u64::from(m.peek_variable(*v).unwrap_or_default());
        }
        if let Some(fields) = self.refs.updates.get(&pc) {
            for &(id, key) in fields {
                if let Some([h, l]) = m.objects().property(id, key) {
                    let packed = u16::from_be_bytes([*h, *l]);
                    if self.changed.contains(&packed) {
                        self.context = u64::from(packed);
                        if let Some(i) = self.refs.readers.get(&pc) {
                            self.fork(m, *i, 0, id);
                        }
                    }
                }
            }
        }
        if self.context == 0
            && let Some(resume) = m.return_pc()
            && resume != 0
            && !self.coverage.pcs.contains(&resume)
            && self.seen.contains(&(pc, 0))
            && self
                .program
                .story()
                .decode(pc)
                .is_ok_and(|i| i.branch.is_some())
        {
            self.context = u64::from(resume) << 16;
        }
        if self.seen.insert((pc, self.context))
            && let Ok(i) = self.program.story().decode(pc)
        {
            self.expand(m, i)
        }
        self.coverage.step(m, pc)
    }
    const MEMORY: bool = true;
    fn write(&mut self, pc: u32, _: u32, size: u8, old: u16, new: u16) {
        if size == 2
            && old != new
            && new != 0
            && self
                .refs
                .routines
                .contains(&self.program.story().layout().routine(new))
            && self
                .program
                .story()
                .decode(pc)
                .is_ok_and(|i| matches!(i.op, Op::Storew | Op::PutProp))
            && self.changed.insert(new)
        {
            self.pending = true;
        }
    }
    fn branch(&mut self, p: u32, b: bool) {
        self.coverage.branch(p, b)
    }
    fn call(&mut self, p: u32, t: u32, args: &[u16]) {
        self.coverage.call(p, t, args)
    }
}
fn prefix(m: &mut Machine, path: &Path, budget: u64, o: &mut impl Observer) -> Option<()> {
    for action in path {
        match *action {
            Action::Object {
                step,
                pc,
                id,
                attribute,
                value,
            } => {
                if m.run(o, step.checked_sub(m.steps())?) != Stop::Budget || m.pc() != pc {
                    return None;
                }
                if let Some(n) = attribute {
                    m.set_attribute(&mut (), id, n, value != 0).ok()?
                } else {
                    use crate::object::Relative::*;
                    if value > m.objects().count() {
                        return None;
                    }
                    let mut parent = value;
                    for _ in 0..=m.objects().count() {
                        if parent == 0 {
                            break;
                        }
                        if parent == id {
                            return None;
                        }
                        parent = m.objects().parent(parent);
                    }
                    m.remove(&mut (), id).ok()?;
                    if value != 0 {
                        let next = m.objects().child(value);
                        m.relate(&mut (), id, Sibling, next).ok()?;
                        m.relate(&mut (), id, Parent, value).ok()?;
                        m.relate(&mut (), value, Child, id).ok()?;
                    }
                }
            }

            Action::Input(ref input) => {
                m.run(o, budget);
                m.give(input).ok()?;
            }
            Action::Set {
                step,
                pc,
                variable,
                old,
                value,
            } => {
                if m.run(o, step.checked_sub(m.steps())?) != Stop::Budget
                    || m.pc() != pc
                    || m.peek_variable(variable)? != old
                {
                    return None;
                }
                m.set_data_variable(variable, value)?;
            }
        }
    }
    Some(())
}
pub(crate) fn search(
    program: &Arc<Program>,
    plan: &Exploration,
    refs: &References,
    mut progress: impl FnMut(u64, u64),
) -> Result<Report, Box<dyn std::error::Error>> {
    let config = Config {
        text: false,
        ..plan.config.clone()
    };
    let new = || Machine::new(program.clone(), config.clone());
    let mut s = Search {
        program,
        refs,
        queue: VecDeque::from([vec![]]),
        path: vec![],
        changed: HashSet::new(),
        pending: false,
        commands: BTreeMap::new(),
        context: 0,
        seen: HashSet::new(),
        choices: HashSet::new(),
        coverage: Coverage::default(),
    };
    let mut witnesses = vec![];
    let mut trials = 0;
    let budget = plan.budget;
    while let Some(path) = s.queue.pop_front() {
        trials += 1;
        progress(trials, trials + s.queue.len() as u64);
        let mut m = new();
        if prefix(&mut m, &path, budget, &mut ()).is_none() {
            continue;
        }
        let before = s.coverage.size();
        s.path = path;
        let stop = m.run(&mut s, budget);
        s.coverage.finish(stop);
        if matches!(stop, Stop::Line { .. }) && s.pending {
            let mut inputs = vec![];
            for input in s.commands.values() {
                if !inputs.contains(input) {
                    inputs.push(input.clone());
                }
            }
            if inputs.is_empty()
                && let Some(Action::Input(input)) = s.path.first()
            {
                inputs.push(input.clone())
            }
            for input in inputs {
                let mut path = s.path.clone();
                path.push(Action::Input(input));
                s.queue.push_back(path);
            }
        }
        s.pending = false;
        if before < s.coverage.size() {
            witnesses.push(s.path.clone())
        }
        if trials == 1 && matches!(stop, Stop::Key { .. }) {
            for key in refs
                .keys
                .values()
                .flatten()
                .copied()
                .chain([13])
                .collect::<BTreeSet<_>>()
            {
                s.queue.push_back(vec![Action::Input(Input::Key(key))]);
            }
        }
        if trials == 1 && matches!(stop, Stop::Line { .. }) {
            for word in program.story().dictionary()? {
                s.queue
                    .push_back(vec![Action::Input(Input::Line(word.text))]);
            }
        }
    }
    let mut coverage = Coverage::default();
    let mut fault_stops = 0;
    let mut budget_stops = 0;
    for (n, path) in witnesses.iter().enumerate() {
        progress(trials + n as u64 + 1, trials + witnesses.len() as u64);
        let mut m = new();
        prefix(&mut m, path, budget, &mut coverage).ok_or("invalid witness")?;
        let stop = m.run(&mut coverage, budget);
        coverage.finish(stop);
        match stop {
            Stop::Fault(_) => fault_stops += 1,
            Stop::Budget => budget_stops += 1,
            _ => {}
        }
    }
    if coverage != s.coverage {
        return Err("coverage replay mismatch".into());
    }
    Ok(Report {
        sha256: program.story().sha256(),
        open_sites: refs.sites.iter().collect(),
        fault_stops,
        budget_stops,
        seed: config.seed,
        budget,
        trials,
        witnesses,
        coverage,
    })
}
