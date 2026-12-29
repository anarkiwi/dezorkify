//! Bind the SSA role analysis to source operands and storage locations.
use crate::Routine;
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

#[derive(Default)]
pub(super) struct Types {
    pub parameters: BTreeMap<(u32, usize), Kind>,
    pub literals: BTreeMap<(u32, usize), Kind>,
    pub globals: Vec<Kind>,
    pub properties: BTreeMap<u16, Kind>,
    pub vectors: BTreeMap<(u16, bool), Kind>,
    pub methods: BTreeSet<u16>,
    pub indexed: BTreeSet<u16>,
    pub text_tables: BTreeSet<u8>,
    pub object_tables: BTreeSet<u8>,
    pub dynamic_address: bool,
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

impl Types {
    pub fn read(code: &[Routine], facts: &crate::Facts) -> Result<Self, String> {
        let mut result = Self {
            globals: vec![Kind::Unknown; 256],
            ..Self::default()
        };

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
                    result.literals.insert(
                        (*id, usize::try_from(*index).map_err(|_| "invalid operand")?),
                        kind,
                    );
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
                "indexed" => {
                    result
                        .indexed
                        .insert(key.map_err(|_| "invalid vector property")?);
                }
                "dynamic" => result.dynamic_address = true,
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
