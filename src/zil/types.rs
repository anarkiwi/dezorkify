//! Bind the SSA role analysis to source operands and storage locations.
use crate::Routine;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Kind {
    #[default]
    Unknown,
    Number,
    Object,
    Action,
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum TableUse {
    Base,
    Byte,
    Word,
}

#[derive(Default)]
pub(super) struct Types {
    pub induction_bases: BTreeSet<u32>,
    pub computed_bases: BTreeSet<u32>,
    pub dispatch: BTreeMap<(bool, u32), BTreeSet<u8>>,
    pub action_properties: BTreeMap<u32, BTreeSet<u16>>,
    pub actor_slots: BTreeMap<u32, BTreeSet<u8>>,
    actors: BTreeMap<u8, [BTreeSet<u16>; 4]>,
    indexes: BTreeMap<(bool, u32), BTreeSet<u32>>,
    dispatchers: BTreeMap<u8, BTreeSet<u32>>,
    bindings: BTreeMap<u32, [BTreeSet<u8>; 2]>,
    pub object_or_property: BTreeSet<(u32, usize)>,
    pub comparisons: BTreeMap<(u32, usize), Kind>,
    pub text_parameters: BTreeSet<(u32, usize)>,
    pub table_parameters: BTreeMap<(u32, usize), TableUse>,
    pub parameters: BTreeMap<(u32, usize), Kind>,
    pub literals: BTreeMap<(u32, usize), Kind>,
    pub globals: Vec<Kind>,
    pub properties: BTreeMap<u16, Kind>,
    pub vectors: BTreeMap<(u16, bool), Kind>,
    pub guarded_selectors: BTreeMap<u16, BTreeSet<u32>>,
    pub guarded_methods: BTreeMap<u16, BTreeSet<u32>>,
    pub methods: BTreeSet<u16>,
    pub indexed: BTreeSet<u16>,
    pub text_tables: BTreeSet<u8>,
    pub arithmetic: BTreeSet<u8>,
    pub fixed_scans: BTreeSet<u8>,
    pub object_tables: BTreeSet<u8>,
    pub dynamic_address: bool,
    fields: BTreeMap<(u16, Option<u16>), Kind>,
}

impl Types {
    /// Resolve a packed callback that is also a data address. Require the
    /// same formal to receive only routine constants and at least one that
    /// cannot be a data address. Zero is a null routine.
    pub fn callback_arguments(
        &mut self,
        code: &[Routine],
        layout: &crate::Layout,
        data: impl Fn(u32) -> bool,
    ) {
        let packed: BTreeSet<_> = code
            .iter()
            .filter_map(|r| layout.packed_routine(r.address?))
            .collect();
        let mut numeric = BTreeSet::new();
        let mut callbacks = BTreeSet::new();
        let mut rejected = BTreeSet::new();
        let mut collisions = Vec::new();
        for line in code.iter().flat_map(|r| &r.code) {
            let Some(target) = line.call else { continue };
            for (index, arg) in line.insn.operands().iter().enumerate().skip(1) {
                let Some(n) = arg.constant().filter(|&n| n != 0) else {
                    continue;
                };
                let parameter = (target, index);
                let site = (line.insn.pc, index);
                let role = self.literals.get(&site);
                if role == Some(&Kind::Number) {
                    numeric.insert(parameter);
                }
                let candidate = matches!(
                    role,
                    None | Some(Kind::Unknown | Kind::Routine | Kind::Number)
                );
                if !packed.contains(&n) || !candidate {
                    rejected.insert(parameter);
                } else if data(u32::from(n)) {
                    collisions.push((parameter, site));
                } else {
                    callbacks.insert(parameter);
                }
            }
        }
        // Trace unmodified formals through wrappers. A scan compares raw
        // words, so its key can carry a callback despite a numeric constraint.
        let mut keys = BTreeSet::new();
        let mut callers = BTreeMap::<_, Vec<_>>::new();
        for r in code.iter().filter(|r| {
            r.code.iter().any(|l| {
                l.insn.op == crate::Op::ScanTable
                    || (l.call.is_some()
                        && l.insn
                            .operands()
                            .iter()
                            .skip(1)
                            .any(|v| matches!(v, crate::Operand::Variable(1..=15))))
            })
        }) {
            use crate::idioms::flow;
            let body = r.code.iter().map(|l| (l.insn.pc, &l.insn)).collect();
            let flow = flow::follow(&body, r.entry, flow::State::default(), None);
            for l in &r.code {
                let Some(state) = flow.before.get(&l.insn.pc) else {
                    continue;
                };
                let parameter = |arg: &crate::Operand| {
                    let crate::Operand::Variable(v @ 1..=15) = *arg else {
                        return None;
                    };
                    (state.get(v) == [flow::Origin::Variable(v)].into())
                        .then_some((r.start(), usize::from(v)))
                };
                let args = l.insn.operands();
                if l.insn.op == crate::Op::ScanTable
                    && let Some(p) = args.first().and_then(parameter)
                {
                    keys.insert(p);
                }
                if let Some(target) = l.call {
                    for (i, arg) in args.iter().enumerate().skip(1) {
                        if let Some(p) = parameter(arg) {
                            callers.entry((target, i)).or_default().push(p);
                        }
                    }
                }
            }
        }
        let propagate = |set: &mut BTreeSet<(u32, usize)>, blocked: &BTreeSet<_>| {
            let mut work: Vec<_> = set.iter().copied().collect();
            while let Some(p) = work.pop() {
                for &caller in callers.get(&p).into_iter().flatten() {
                    if !blocked.contains(&caller) && set.insert(caller) {
                        work.push(caller);
                    }
                }
            }
        };
        propagate(&mut keys, &rejected);
        rejected.extend(numeric.difference(&keys));
        callbacks.retain(|p| !rejected.contains(p));
        propagate(&mut callbacks, &rejected);
        for (parameter, site) in collisions {
            if callbacks.contains(&parameter) {
                self.literals.insert(site, Kind::Routine);
            }
        }
    }

    pub fn actor(&self, action: u8) -> Option<(u8, u8, u16, u16)> {
        let [actor, room, player, property] = self.actors.get(&action)?;
        let unique = |ids: &BTreeSet<u16>| (ids.len() == 1).then(|| ids.first().copied()).flatten();
        Some((
            unique(actor)?.try_into().ok()?,
            unique(room)?.try_into().ok()?,
            unique(player)?,
            unique(property)?,
        ))
    }

    pub fn dispatcher(&self, table: (bool, u32), action: u8) -> Option<u32> {
        let mut matches = self
            .indexes
            .get(&table)?
            .intersection(self.dispatchers.get(&action)?);
        let address = *matches.next()?;
        matches.next().is_none().then_some(address)
    }

    pub fn parser_objects(&self, address: u32, action: u8) -> Option<[u8; 2]> {
        let [direct, indirect] = self.bindings.get(&address)?;
        let (&a, &b) = (direct.first()?, indirect.first()?);
        (direct.len() == 1 && indirect.len() == 1 && a != b && a != action && b != action)
            .then_some([a, b])
    }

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

impl Types {
    pub fn read(code: &[Routine], facts: &crate::Facts) -> Result<Self, String> {
        let mut result = Self {
            globals: vec![Kind::Unknown; 256],
            ..Self::default()
        };

        let mut writes = BTreeSet::new();
        for ins in code.iter().flat_map(|r| &r.code).map(|l| &l.insn) {
            writes.extend(crate::idioms::whole::written(ins));
            if matches!(ins.op, crate::Op::Div | crate::Op::Mod | crate::Op::Mul)
                && let [crate::Operand::Variable(v), ..] = ins.operands()
                && *v >= 16
            {
                result.arithmetic.insert(*v);
            }
            if ins.op == crate::Op::ScanTable
                && let [_, crate::Operand::Variable(v), ..] = ins.operands()
                && *v >= 16
            {
                result.fixed_scans.insert(*v);
            }
        }
        result.fixed_scans.retain(|v| !writes.contains(v));

        for (space, id, index, mask) in &facts.types {
            let kind = match mask {
                1 => Kind::Routine,
                2 => Kind::Text,
                4 => Kind::Table,
                8 => Kind::Number,
                16 => Kind::Object,
                32 => Kind::Property,
                64 => Kind::Attribute,
                _ => Kind::Conflict,
            };
            let key = u16::try_from(*id);
            match space.as_str() {
                "literal" => {
                    let key = (*id, usize::try_from(*index).map_err(|_| "invalid operand")?);
                    if *mask == (16 | 32) {
                        result.object_or_property.insert(key);
                    }
                    result.literals.insert(key, kind);
                }
                "induction-base" => {
                    result.induction_bases.insert(*id);
                }
                "computed-base" => {
                    result.computed_bases.insert(*id);
                }
                "dispatch-actor" | "dispatch-room" | "dispatch-player" | "dispatch-property" => {
                    let slot = match space.as_str() {
                        "dispatch-actor" => 0,
                        "dispatch-room" => 1,
                        "dispatch-player" => 2,
                        _ => 3,
                    };
                    let action = u8::try_from(*id).map_err(|_| "invalid dispatch variable")?;
                    let value = u16::try_from(*index).map_err(|_| "invalid actor binding")?;
                    result.actors.entry(action).or_default()[slot].insert(value);
                }
                "dispatch-actor-slot" => {
                    let actor = u8::try_from(*index).map_err(|_| "invalid actor variable")?;
                    result.actor_slots.entry(*id).or_default().insert(actor);
                }
                "dispatch-action-property" => {
                    let property = u16::try_from(*index).map_err(|_| "invalid action property")?;
                    result
                        .action_properties
                        .entry(*id)
                        .or_default()
                        .insert(property);
                }
                "dispatch-routine" => {
                    let action = u8::try_from(*id).map_err(|_| "invalid dispatch variable")?;
                    let at = u32::try_from(*index).map_err(|_| "invalid dispatcher address")?;
                    result.dispatchers.entry(action).or_default().insert(at);
                }
                "dispatch-routine-global" | "dispatch-routine-table" => {
                    let at = u32::try_from(*index).map_err(|_| "invalid dispatcher address")?;
                    result
                        .indexes
                        .entry((space == "dispatch-routine-global", *id))
                        .or_default()
                        .insert(at);
                }
                "dispatch-direct-slot" | "dispatch-indirect-slot" => {
                    let dest = u8::try_from(*index).map_err(|_| "invalid object variable")?;
                    result.bindings.entry(*id).or_default()
                        [usize::from(space == "dispatch-indirect-slot")]
                    .insert(dest);
                }
                // Older evidence did not identify the routine owning the slots.
                "dispatch-direct" | "dispatch-indirect" => {}
                "comparison-context" => {
                    let index =
                        usize::try_from(*index).map_err(|_| "invalid comparison operand")?;
                    result.comparisons.insert((*id, index), kind);
                }
                "dispatch-global" | "dispatch-table" => {
                    let dst = u8::try_from(*index).map_err(|_| "invalid action global")?;
                    result
                        .dispatch
                        .entry((space == "dispatch-global", *id))
                        .or_default()
                        .insert(dst);
                }
                "parameter" => {
                    result.parameters.insert(
                        (
                            *id,
                            usize::try_from(*index).map_err(|_| "invalid parameter")?,
                        ),
                        kind,
                    );
                }
                "text-elements" if kind == Kind::Text => {
                    result.text_parameters.insert((
                        *id,
                        usize::try_from(*index).map_err(|_| "invalid text parameter")?,
                    ));
                }
                "byte-base" | "word-base" | "table-base" if kind == Kind::Table => {
                    let access = match space.as_str() {
                        "byte-base" => TableUse::Byte,
                        "word-base" => TableUse::Word,
                        _ => TableUse::Base,
                    };
                    let arg = usize::try_from(*index).map_err(|_| "invalid table parameter")?;
                    result.table_parameters.insert((*id, arg), access);
                }
                "indexed" => {
                    result
                        .indexed
                        .insert(key.map_err(|_| "invalid vector property")?);
                }
                "dynamic" => result.dynamic_address = true,
                "guarded-selector" if kind == Kind::Property => {
                    let property =
                        u16::try_from(*index).map_err(|_| "invalid selector property")?;
                    result
                        .guarded_selectors
                        .entry(property)
                        .or_default()
                        .insert(*id);
                }
                "guarded-method" if kind == Kind::Routine => {
                    let property = u16::try_from(*index).map_err(|_| "invalid method selector")?;
                    result
                        .guarded_methods
                        .entry(property)
                        .or_default()
                        .insert(*id);
                }
                "method" => {
                    result.methods.insert(key.map_err(|_| "invalid method")?);
                }
                "elements" if *id < 256 => match kind {
                    Kind::Object => {
                        result.object_tables.insert(*id as u8);
                    }
                    Kind::Text => {
                        result.text_tables.insert(*id as u8);
                    }
                    _ => {}
                },
                "global" if *id < 256 => result.globals[*id as usize] = kind,
                "property" => {
                    result
                        .properties
                        .insert(key.map_err(|_| "invalid property")?, kind);
                }
                "vector" => {
                    result
                        .vectors
                        .insert((key.map_err(|_| "invalid vector")?, *index == 1), kind);
                }
                "field" => {
                    result.fields.insert(
                        (
                            key.map_err(|_| "invalid table")?,
                            u16::try_from(*index).ok(),
                        ),
                        kind,
                    );
                }
                _ => return Err(format!("invalid source role {space}")),
            }
        }
        for (&key, &kind) in &result.comparisons {
            if let Some(literal @ Kind::Conflict) = result.literals.get_mut(&key) {
                *literal = kind;
            }
        }
        for line in code.iter().flat_map(|r| &r.code) {
            let ins = line.insn;
            for (i, arg) in ins.operands().iter().enumerate() {
                if arg.constant().is_some() {
                    result.literals.entry((ins.pc, i)).or_insert(
                        if ins.routine_place() == Some(i) {
                            Kind::Routine
                        } else {
                            Kind::Unknown
                        },
                    );
                }
            }
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Basis, Ground, Line, Story};
    fn infer(code: &[Routine]) -> Types {
        let mut bytes = vec![0; 512];
        bytes[0] = 3;
        bytes[6..8].copy_from_slice(&(code[0].entry as u16).to_be_bytes());
        let story = Story::new(bytes).unwrap();
        let mut found = crate::disassemble(&story, &[], false);
        found.routines = code.to_vec();
        let facts = crate::mlir::recover(&story, &found).unwrap();
        Types::read(code, &facts).unwrap()
    }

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
    fn callback_words_require_consistent_callers() {
        let mut bytes = vec![0; 1024];
        bytes[0] = 3;
        let story = Story::new(bytes).unwrap();
        let words = BTreeMap::from([(256, "W?TO")]);
        let kind = |second: u16, role: Kind| {
            let [hi, lo] = second.to_be_bytes();
            let caller = routine(
                64,
                &[0xe0, 0x4f, 64, 1, 0, 0, 0xe0, 0x4f, 64, hi, lo, 0, 0xb0],
            );
            let code = [
                caller,
                routine(128, &[0xb0]),
                routine(512, &[0xb0]),
                routine(514, &[0xb1]),
            ];
            let mut types = Types::default();
            types.literals.insert((65, 1), role);
            types.callback_arguments(&code, story.layout(), |n| words.contains_key(&n));
            types.literals[&(65, 1)]
        };
        assert_eq!(kind(257, Kind::Unknown), Kind::Routine);
        assert_eq!(kind(257, Kind::Number), Kind::Number);
        assert_eq!(kind(256, Kind::Unknown), Kind::Unknown);
        assert_eq!(kind(258, Kind::Unknown), Kind::Unknown);
    }

    #[test]
    fn callback_argument_must_survive_the_wrapper() {
        let mut bytes = vec![0; 1024];
        bytes[0] = 3;
        let story = Story::new(bytes).unwrap();
        let role = |prefix: &[u8]| {
            let caller = routine(
                64,
                &[0xe0, 0x4f, 64, 1, 0, 0, 0xe0, 0x4f, 96, 1, 1, 0, 0xb0],
            );
            let body = [prefix, &[0xe0, 0x6f, 96, 1, 0, 0xb0]].concat();
            let code = [
                caller,
                routine(128, &body),
                routine(192, &[0xb0]),
                routine(512, &[0xb0]),
                routine(514, &[0xb1]),
            ];
            let mut types = Types::default();
            types.callback_arguments(&code, story.layout(), |n| n == 256);
            types.literals.get(&(65, 1)).copied()
        };
        assert_eq!(role(&[]), Some(Kind::Routine));
        assert_eq!(role(&[0x0d, 1, 0]), None);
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
        assert_eq!(infer(&code).methods, [27].into());
        code[1] = routine(128, &[0x4f, 3, 0, 0, 0xe0, 0xbf, 0, 1, 0xb0]);
        assert!(infer(&code).methods.is_empty());
    }

    #[test]
    fn guarded_method_requires_the_classified_word_on_the_routine_edge() {
        let methods = |class, index, write: &[u8]| {
            let caller = routine(
                64,
                &[
                    0xe0, 0x57, 84, 9, 11, 3, // lookup(9, 11)
                    0xe0, 0x57, 48, 9, 27, 0, 0xb0, // forward(9, 27)
                ],
            );
            let forward = routine(
                96,
                &[
                    0x41, 2, 42, 0xc0, // je L2 42 ?rfalse
                    0xe0, 0x6b, 64, 1, 2, 0, 0xb8, // dispatch(L1, L2)
                ],
            );
            let lookup = routine(168, &[0x72, 1, 2, 0, 0xb8]);
            let dispatch = routine(
                128,
                &[
                    [
                        0xe0, 0x6b, 84, 1, 2, 3, // lookup(L1, L2) -> L3
                        0x6f, 3, 1, 0, // loadw L3 L1 -> sp
                        0xe0, 0x6f, 96, 0, 16, // classify -> G0
                        0x41, 16, class, 0x40, // je G0 class else rfalse
                    ]
                    .as_slice(),
                    write,
                    &[
                        0x6f, 3, index, 0, // loadw L3 index -> sp
                        0xe0, 0xbf, 0, 1, 0xb0, // call sp -> L1
                    ],
                ]
                .concat(),
            );
            let classify = routine(
                192,
                &[
                    0xe0, 0x67, 120, 1, 200, 0, // compare L1 to packed text base
                    0x42, 0, 0, 0xc4, 0x9b, 3, // return 3 if at or above
                    0xe0, 0x67, 120, 1, 32, 0, // compare L1 to packed code base
                    0x42, 0, 0, 0xc4, 0x9b, 2, 0xb1,
                ],
            );
            let compare = routine(240, &[0x75, 1, 2, 0, 0xb8]);
            infer(&[caller, forward, dispatch, lookup, classify, compare]).guarded_methods
        };
        assert_eq!(methods(2, 1, &[]), [(27, [193].into())].into());
        assert!(methods(3, 1, &[]).is_empty());
        assert!(methods(2, 2, &[]).is_empty());
        let store = [0xe1, 0xa7, 3, 1, 0]; // storew L3 L1 0
        assert!(methods(2, 1, &store).is_empty());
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
    fn equal_literals_can_have_different_roles() {
        let caller = routine(64, &[0xe0, 0x57, 64, 9, 9, 0, 0xb0]);
        let callee = routine(128, &[0xaa, 1, 0xe6, 0xbf, 2, 0xb0]);
        let t = infer(&[caller, callee]);
        assert_eq!(t.literals[&(65, 1)], Kind::Object);
        assert_eq!(t.literals[&(65, 2)], Kind::Number);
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
    fn dispatch_index_must_reach_both_the_store_and_load() {
        let t = infer(&[routine(
            64,
            &[
                0x2d, 17, 1, // store G1 L1
                0x6f, 18, 1, 3, // loadw G2 L1 -> L3
                0x0d, 1, 7, // store L1 7
                0x6f, 19, 1, 3, // loadw G3 L1 -> L3
                0xb0,
            ],
        )]);
        assert_eq!(t.dispatch, [((true, 18), [17].into())].into());
    }

    #[test]
    fn table_parameters_follow_definitions_through_calls() {
        let forward = routine(64, &[0xe0, 0x6f, 64, 2, 0, 0xb0]);
        let callee = routine(
            128,
            &[
                0x0d, 3, 9, // store L3 9
                0x4f, 1, 0, 0, // loadw L1 0 -> sp
                0x50, 2, 0, 0, // loadb L2 0 -> sp
                0x50, 3, 0, 0, 0xb0, // loadb L3 0 -> sp
            ],
        );
        let caller = routine(192, &[0xe0, 0x53, 32, 0, 1, 0, 0, 0xb0]);
        let t = infer(&[forward, callee, caller]);
        assert_eq!(t.literals[&(193, 2)], Kind::Table);
        assert_eq!(
            t.table_parameters,
            [
                ((64, 2), TableUse::Word),
                ((128, 1), TableUse::Word),
                ((128, 2), TableUse::Byte),
            ]
            .into()
        );
    }

    #[test]
    fn text_elements_flow_from_indexed_words_to_table_parameters() {
        let reader = routine(64, &[0x6f, 1, 2, 0, 0xad, 0, 0xb0]);
        let t = infer(&[reader]);
        assert_eq!(t.text_parameters, [(64, 1)].into());
    }

    #[test]
    fn mixed_widths_and_conflicting_roles_do_not_select_a_layout() {
        let callee = routine(
            64,
            &[
                0x4f, 1, 0, 0, 0x50, 1, 0, 0, // word and byte from L1
                0x4f, 2, 0, 0, 0xaa, 2, 0xb0, // word from L2 and print_obj L2
            ],
        );
        let t = infer(&[callee]);
        assert_eq!(t.parameters[&(64, 2)], Kind::Conflict);
        assert_eq!(t.table_parameters, [((64, 1), TableUse::Base)].into());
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
    fn comparison_uses_only_the_matching_global_version() {
        let object = routine(64, &[0x41, 16, 7, 0xc1, 0xaa, 16, 0xb0]);
        let property = routine(96, &[0x41, 16, 7, 0xc1, 0x32, 1, 16, 1, 0xb0]);
        let overwritten = routine(128, &[0x41, 16, 7, 0xc1, 0x0d, 16, 1, 0xaa, 16, 0xb0]);
        let t = infer(&[object, property, overwritten]);
        assert_eq!(t.globals[16], Kind::Conflict);
        assert_eq!(t.literals[&(65, 1)], Kind::Object);
        assert_eq!(t.literals[&(97, 1)], Kind::Property);
        assert_eq!(t.literals[&(129, 1)], Kind::Conflict);
    }

    #[test]
    fn dispatch_arguments_need_distinct_unique_destinations() {
        let dispatch = routine(
            64,
            &[0x2d, 17, 1, 0x2d, 18, 2, 0x2d, 19, 3, 0x6f, 16, 1, 0, 0xb8],
        );
        let mut t = infer(&[dispatch]);
        assert_eq!(t.dispatcher((true, 16), 17), Some(64));
        assert_eq!(t.dispatcher((false, 16), 17), None);
        assert_eq!(t.dispatcher((true, 16), 18), None);
        t.indexes.get_mut(&(true, 16)).unwrap().insert(96);
        assert_eq!(t.dispatcher((true, 16), 17), Some(64));
        t.dispatchers.get_mut(&17).unwrap().insert(96);
        assert_eq!(t.dispatcher((true, 16), 17), None);
        assert_eq!(t.parser_objects(64, 17), Some([18, 19]));
        t.bindings.get_mut(&64).unwrap()[0].insert(20);
        assert_eq!(t.parser_objects(64, 17), None);
        t.bindings.insert(64, [[18].into(), [18].into()]);
        assert_eq!(t.parser_objects(64, 17), None);
    }

    #[test]
    fn paired_pronoun_substitutions_share_the_referent() {
        let dispatch = |referent| {
            routine(
                64,
                &[
                    0x41, 2, 6, 0x45, 0x2d, 2,
                    20, // replace object argument if it is the pronoun
                    0x41, 3, 6, 0x45, 0x2d, 3, referent, 0x2d, 17, 1, 0x2d, 18, 2, 0x2d, 19, 3,
                    0x6f, 16, 1, 0, 0xb8,
                ],
            )
        };
        assert_eq!(
            infer(&[dispatch(20)]).parser_objects(64, 17),
            Some([18, 19])
        );
        assert_eq!(infer(&[dispatch(21)]).parser_objects(64, 17), None);
    }

    #[test]
    fn actor_and_room_share_a_callback_and_move_destination() {
        let dispatch = routine(
            64,
            &[
                0x0d, 20, 5, 0x2d, 17, 1, // set actor to 5, save action
                0x6f, 16, 1, 0, 0xe0, 0xbf, 0, 2, // action handler
                0x51, 20, 6, 0, 0xe0, 0xbf, 0, 2, // actor callback
                0xa3, 20, 0, 0x51, 0, 6, 0, 0xe0, 0xbf, 0, 2, 0xb0, // parent callback
            ],
        );
        let movement = |object| {
            routine(
                128,
                &[
                    0x2e, object, 1, 0x2d, 21, 1, // move to L1 and save it in G21
                    0x51, 21, 6, 0, 0xe0, 0xbf, 0, 2, 0xb0,
                ],
            )
        };
        assert_eq!(
            infer(&[dispatch.clone(), movement(5)]).actor(17),
            Some((20, 21, 5, 6))
        );
        assert_eq!(infer(&[dispatch, movement(7)]).actor(17), None);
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

    #[test]
    fn chained_substitutions_require_matching_referents_and_saved_slots() {
        let dispatch = |referent, restore| {
            let mut r = routine(
                64,
                &[
                    0x2d, 4, 18, 0x2d, 5, 19, // save both slots
                    0x2d, 17, 1, // bind action
                    0xa0, 1, 0xc9, // another edge forwarding the original object
                    // First pronoun
                    0x41, 2, 6, 0x45, 0x2d, 2, 20, 0x41, 3, 6, 0x45, 0x2d, 3, 20,
                    // Second pronoun
                    0x41, 2, 7, 0x45, 0x2d, 2, 21, 0x41, 3, 7, 0x45, 0x2d, 3, referent,
                    // Bind both slots before indexing the action table
                    0x2d, 18, 2, 0x2d, 19, 3, 0x6f, 16, 1, 0, // loadw G0 L1 -> sp
                    0x2d, 18, 4, 0x2d, 19, restore, 0xb8,
                ],
            );
            r.locals.resize(5, 0);
            infer(&[r]).parser_objects(64, 17)
        };
        assert_eq!(dispatch(21, 5), Some([18, 19]));
        assert_eq!(dispatch(22, 5), None);
        assert_eq!(dispatch(21, 4), None);
    }

    #[test]
    fn action_property_requires_matching_object_and_actor_callbacks() {
        let properties = |indirect, parent, target| {
            let dispatch = routine(
                64,
                &[
                    0x2d, 17, 1, 0x2d, 18, 2, 0x2d, 19, 3, // bind action and objects
                    0x6f, 16, 1, 0, 0xe0, 0xbf, 0, 1, // action handler
                    0x51, 20, 6, 0, 0xe0, 0xbf, 0, 1, // actor
                    0xa3, 20, 0, 0x51, 0, parent, 0, 0xe0, 0xbf, 0, 1, // actor's parent
                    0xa3, 18, 0, 0x51, 0, 5, 0, 0xe0, 0xbf, 0, 1, // container
                    0x51, 2, 6, 0, 0xe0, 0xbf, 0, 1, // direct object argument
                    0x51, 19, indirect, 0, 0xe0, 0x5b, 96, 1, 0, 1, // helper(1, property)
                    0xb0,
                ],
            );
            let helper = routine(192, &[0xe0, 0x6f, 120, target, 1, 0xb0]);
            let apply = routine(240, &[0xe0, 0xbf, 1, 1, 0xb0]);
            infer(&[dispatch, helper, apply])
        };
        let roles = properties(6, 6, 2);
        assert_eq!(roles.action_properties, [(64, [6].into())].into());
        assert_eq!(roles.actor_slots, [(64, [20].into())].into());
        for roles in [
            properties(7, 6, 2),
            properties(6, 5, 2),
            properties(6, 6, 1),
        ] {
            assert!(roles.action_properties.is_empty());
            assert!(roles.actor_slots.is_empty());
        }
    }
}
