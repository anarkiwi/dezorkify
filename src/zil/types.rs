//! Infer each literal's role from its consumers. Call arguments and returns
//! carry demands towards the definition, never from one caller to another.
use super::{data, flag};
use crate::{Insn, Op, Operand, Routine};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Kind {
    #[default]
    Unknown,
    Number,
    Object,
    Attribute,
    Property,
    Routine,
    Text,
    Table,
    Conflict,
}

impl Kind {
    fn merge(&mut self, other: Self) -> bool {
        if other == Self::Unknown || *self == other || *self == Self::Conflict {
            return false;
        }
        *self = if *self == Self::Unknown {
            other
        } else {
            Self::Conflict
        };
        true
    }
}

fn role(ins: Insn, i: usize) -> Kind {
    use Op::*;
    if ins.routine_place() == Some(i) {
        return Kind::Routine;
    }
    match (ins.op, i) {
        (
            GetParent | GetChild | GetSibling | RemoveObj | PrintObj | TestAttr | SetAttr
            | ClearAttr | GetProp | GetPropAddr | PutProp | GetNextProp,
            0,
        )
        | (Jin | InsertObj, _) => Kind::Object,
        (GetProp | GetPropAddr | PutProp | GetNextProp, 1) => Kind::Property,
        (TestAttr | SetAttr | ClearAttr, 1) => Kind::Attribute,
        (PrintPaddr, _) => Kind::Text,
        _ if data::address_operand(ins.op, i) => Kind::Table,
        (Loadw | Loadb | Storew | Storeb, 1)
        | (
            And | Or | Test | Mul | Div | Mod | Not | PrintNum | PrintChar | Random | IncChk
            | DecChk | Inc | Dec | Jump | CheckArgCount,
            _,
        )
        | (Store | Load | Pull, 0) => Kind::Number,
        _ => Kind::Unknown,
    }
}

type Id = usize;
#[derive(Default)]
struct Node {
    kind: Kind,
    sources: Vec<Id>,
}

#[derive(Default)]
struct Graph(Vec<Node>);

impl Graph {
    fn new_node(&mut self) -> Id {
        self.0.push(Node::default());
        self.0.len() - 1
    }

    fn copy(&mut self, src: Id, dst: Id) {
        self.0[dst].sources.push(src);
        self.0[src].sources.push(dst);
    }

    fn solve(&mut self) {
        let mut work: Vec<_> = self
            .0
            .iter()
            .enumerate()
            .filter_map(|(i, n)| (n.kind != Kind::Unknown).then_some(i))
            .collect();
        while let Some(id) = work.pop() {
            let kind = self.0[id].kind;
            for i in 0..self.0[id].sources.len() {
                let next = self.0[id].sources[i];
                if self.0[next].kind.merge(kind) {
                    work.push(next);
                }
            }
        }
    }
}

pub(super) struct Types {
    pub literals: BTreeMap<(u32, usize), Kind>,
    pub globals: Vec<Kind>,
    pub properties: BTreeMap<u16, Kind>,
    pub vectors: BTreeMap<(u16, bool), Kind>,
    fields: BTreeMap<(u16, Option<u16>), Kind>,
}

impl Types {
    pub fn field(&self, address: u32, index: usize) -> Kind {
        let (Ok(base), Ok(offset)) = (u16::try_from(address), u16::try_from(index)) else {
            return Kind::Unknown;
        };
        let mut kind = self.fields.get(&(base, None)).copied().unwrap_or_default();
        if let Some(&specific) = self.fields.get(&(base, Some(offset))) {
            kind.merge(specific);
        }
        kind
    }
}

pub(super) fn infer(code: &[Routine]) -> Types {
    use Op::*;
    let mut graph = Graph::default();
    graph.0.resize_with(256, Node::default);
    // Slot zero in the signature represents the result.
    let signatures: Vec<[Id; 16]> = code
        .iter()
        .map(|_| std::array::from_fn(|_| graph.new_node()))
        .collect();
    let mut literals = BTreeMap::new();
    let mut properties = BTreeMap::new();
    let mut addresses = Vec::new();
    let mut reads = Vec::new();
    let mut fields = Vec::new();
    for (routine, signature) in code.iter().zip(&signatures) {
        let mut entries = BTreeMap::new();
        let mut targets = BTreeSet::from([routine.entry]);
        for line in &routine.code {
            for &to in &line.successors {
                if to != line.insn.next {
                    targets.insert(to);
                }
            }
        }
        for pc in targets {
            entries.insert(pc, std::array::from_fn::<_, 16, _>(|_| graph.new_node()));
        }
        for v in 1..16 {
            graph.copy(signature[v], entries[&routine.entry][v]);
        }
        let mut locals = entries[&routine.entry];
        let mut stack = Vec::new();
        for line in &routine.code {
            let ins = line.insn;
            if let Some(&entry) = entries.get(&ins.pc) {
                locals = entry;
                stack.clear();
                stack.push(entry[0]);
            }
            let mut args = [0; 8];
            for (i, &op) in ins.operands().iter().enumerate() {
                let id = match op {
                    Operand::Variable(0) => stack.pop().unwrap_or_else(|| graph.new_node()),
                    Operand::Variable(v @ 1..=15) => locals[usize::from(v)],
                    Operand::Variable(v) => usize::from(v),
                    _ => {
                        let id = graph.new_node();
                        literals.insert((ins.pc, i), id);
                        id
                    }
                };
                args[i] = id;
                graph.0[id].kind.merge(role(ins, i));
            }
            let result = graph.new_node();
            let mut dst = ins.store;
            let operands = ins.operands();
            let first = operands.first().and_then(|x| x.constant());
            match ins.op {
                GetParent | GetChild | GetSibling => graph.0[result].kind = Kind::Object,
                GetNextProp => graph.0[result].kind = Kind::Property,
                GetProp | PutProp | GetPropAddr => {
                    if let Some(p) = operands.get(1).and_then(|x| x.constant()) {
                        if ins.op == GetPropAddr {
                            addresses.push((result, p));
                        } else {
                            let field = *properties.entry(p).or_insert_with(|| graph.new_node());
                            if ins.op == GetProp {
                                graph.copy(field, result);
                            } else {
                                graph.0[field].sources.push(args[2]);
                            }
                        }
                    }
                }
                Loadw | Loadb | Storew => {
                    if ins.op != Storew {
                        reads.push((args[0], result, ins.op == Loadb));
                    }
                    if ins.op != Loadb
                        && let Some(base) = first
                    {
                        let offset = operands.get(1).and_then(|x| x.constant());
                        fields.push((
                            (base, offset),
                            if ins.op == Storew { args[2] } else { result },
                        ));
                    }
                }
                Je => {
                    if let Some(i) = operands.iter().position(|o| o.constant().is_none()) {
                        for (j, op) in operands.iter().enumerate() {
                            if op.constant().is_some() {
                                graph.0[args[i]].sources.push(args[j]);
                            }
                        }
                    }
                }
                Ret => graph.0[signature[0]].sources.push(args[0]),
                RetPopped | Pop => {
                    if let Some(v) = stack.pop()
                        && ins.op == RetPopped
                    {
                        graph.0[signature[0]].sources.push(v);
                    }
                }
                Push => {
                    dst = Some(0);
                    graph.copy(args[0], result);
                }
                Pull if ins.store.is_some() => {
                    if operands.is_empty()
                        && let Some(v) = stack.pop()
                    {
                        graph.copy(v, result);
                    }
                }
                Load | Store | Pull | Inc | Dec | IncChk | DecChk => {
                    let var = first.and_then(|v| u8::try_from(v).ok());
                    if ins.op != Load {
                        dst = var;
                    }
                    match ins.op {
                        Load => {
                            if let Some(v) = var {
                                let src = match v {
                                    0 => stack.last().copied(),
                                    1..=15 => Some(locals[usize::from(v)]),
                                    _ => Some(usize::from(v)),
                                };
                                if let Some(src) = src {
                                    graph.copy(src, result);
                                }
                            }
                        }
                        Store => graph.copy(args[1], result),
                        Pull => {
                            if let Some(v) = stack.pop() {
                                graph.copy(v, result);
                            }
                        }
                        _ => graph.0[result].kind = Kind::Number,
                    }
                    if dst == Some(0) {
                        stack.pop();
                    }
                }
                _ if ins.has(flag::R0) => {
                    if let Some(at) = line.call
                        && let Ok(j) = code.binary_search_by_key(&at, Routine::start)
                    {
                        let callee = &signatures[j];
                        for i in 1..operands.len() {
                            graph.0[callee[i]].sources.push(args[i]);
                        }
                        graph.0[result].sources.push(callee[0]);
                    }
                }
                _ => {}
            }
            match dst {
                Some(0) => stack.push(result),
                Some(v @ 1..=15) => locals[usize::from(v)] = result,
                Some(v) => graph.0[usize::from(v)].sources.push(result),
                None => {}
            }
            for to in &line.successors {
                if let Some(entry) = entries.get(to) {
                    for v in 1..=routine.locals.len() {
                        graph.copy(locals[v], entry[v]);
                    }
                    if let Some(&top) = stack.last() {
                        graph.copy(top, entry[0]);
                    }
                }
            }
        }
    }
    graph.solve();
    let mut schema = BTreeMap::<_, Kind>::new();
    for (key, id) in fields {
        schema.entry(key).or_default().merge(graph.0[id].kind);
    }
    let values: Vec<_> = graph.0.iter().map(|n| n.kind).collect();
    let mut vectors = BTreeMap::<_, Kind>::new();
    for byte in [false, true] {
        for node in &mut graph.0 {
            node.kind = Kind::Unknown;
        }
        for &(base, result, width) in &reads {
            if width == byte {
                graph.0[base].kind.merge(values[result]);
            }
        }
        graph.solve();
        for &(id, p) in &addresses {
            vectors
                .entry((p, byte))
                .or_default()
                .merge(graph.0[id].kind);
        }
    }
    Types {
        literals: literals
            .into_iter()
            .map(|(k, id)| (k, values[id]))
            .collect(),
        globals: values[..256].to_vec(),
        properties: properties
            .into_iter()
            .map(|(k, id)| (k, values[id]))
            .collect(),
        vectors,
        fields: schema,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Basis, Ground, Line, Story};
    fn routine(at: u16, code: &[u8]) -> Routine {
        let mut bytes = vec![0; usize::from(at) + 1];
        bytes[0] = 3;
        bytes.extend_from_slice(code);
        let story = Story::new(bytes).unwrap();
        let mut r = Routine {
            address: Some(u32::from(at)),
            entry: u32::from(at) + 1,
            locals: vec![0; 3],
            basis: Basis::Decoded,
            code: vec![],
            ground: Ground::Reached,
        };
        let mut pc = r.entry;
        while pc < story.layout().length {
            let insn = story.decode(pc).unwrap();
            r.code.push(Line {
                insn,
                text: None,
                call: insn.routine_address(story.layout()),
                successors: insn.successors().collect(),
            });
            pc = insn.next;
        }
        r
    }

    #[test]
    fn property_calls_through_dispatcher() {
        let caller = routine(64, &[0xe0, 0x57, 64, 9, 27, 0, 0xb0]);
        let dispatch = routine(
            128,
            &[
                0x72, 1, 2, 3, // get_prop_addr L1 L2 -> L3
                0x4f, 3, 0, 0, // loadw L3 0 -> sp
                0xe0, 0xbf, 0, 1, 0xb0, // call sp -> L1
            ],
        );
        let mut code = [caller, dispatch];
        assert_eq!(crate::zil::inform::called_properties(&code), [27].into());
        code[1].code.remove(0);
        assert!(crate::zil::inform::called_properties(&code).is_empty());
    }

    #[test]
    fn definitions_do_not_share_a_local_type() {
        let r = routine(
            64,
            &[
                0x0d, 1, 9, 0xaa, 1, // store L1 9, print_obj L1
                0x0d, 1, 9, 0xe6, 0xbf, 1, // store L1 9, print_num L1
                0x0d, 1, 9, 0xaa, 1, 0xe6, 0xbf, 1, // incompatible consumers
                0x9b, 9,
            ],
        );
        let t = infer(&[r]);
        assert_eq!(t.literals[&(65, 1)], Kind::Object);
        assert_eq!(t.literals[&(70, 1)], Kind::Number);
        assert_eq!(t.literals[&(76, 1)], Kind::Conflict);
        assert_eq!(t.literals[&(84, 0)], Kind::Unknown);
    }

    #[test]
    fn call_arguments_results_and_stack() {
        let caller = routine(64, &[0xe0, 0x5f, 64, 9, 0, 0xaa, 0, 0xb0]);
        let callee = routine(128, &[0xaa, 1, 0x9b, 8]);
        let t = infer(&[caller, callee]);
        assert_eq!(t.literals[&(65, 1)], Kind::Object);
        assert_eq!(t.literals[&(131, 0)], Kind::Object);
    }

    #[test]
    fn byte_property_and_word_table_keep_separate_fields() {
        let r = routine(
            64,
            &[
                0x12, 1, 5, 1, // get_prop_addr 1 5 -> L1
                0x50, 1, 0, 2, 0xaa, 2, // loadb L1 0 -> L2, print_obj L2
                0x0f, 100, 1, 0, 0xaa, 0, // loadw 100 1 -> stack, print_obj
                0x0f, 100, 2, 0, 0xe6, 0xbf, 0, 0xb0,
            ],
        );
        let t = infer(&[r]);
        assert_eq!(t.vectors[&(5, true)], Kind::Object);
        assert_eq!(t.field(100, 1), Kind::Object);
        assert_eq!(t.field(100, 2), Kind::Number);
    }

    #[test]
    fn mixed_table_access_conflicts_only_at_overlapping_indices() {
        let r = routine(
            64,
            &[
                0x2f, 100, 1, 0, 0xaa, 0, // loadw 100 L1 -> stack, print_obj
                0x0f, 100, 2, 0, 0xe6, 0xbf, 0, 0xb0,
            ],
        );
        let t = infer(&[r]);
        assert_eq!(t.field(100, 1), Kind::Object);
        assert_eq!(t.field(100, 2), Kind::Conflict);
    }

    #[test]
    fn both_arms_reach_global_consumer() {
        let r = routine(
            64,
            &[
                0x90, 1, 0xc8, 0x0d, 1, 4, 0x8c, 0, 5, 0x0d, 1, 5, 0x2d, 16, 1, 0xaa, 16, 0xb0,
            ],
        );
        let t = infer(&[r]);
        assert_eq!(t.literals[&(68, 1)], Kind::Object);
        assert_eq!(t.literals[&(74, 1)], Kind::Object);
        assert_eq!(t.globals[16], Kind::Object);
    }
}
