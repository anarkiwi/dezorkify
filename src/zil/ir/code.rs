//! Story instructions, with control and data dependencies in original PC space.
use crate::{Facts, Insn, Layout, Line, Op, Operand, Routine, Target, idioms::flow};
use serde::Serialize;

/// A necessary outcome on every path from the routine entry.
/// `when` describes the predicate, including when the branch jumps on false.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Guard {
    pub pc: u32,
    pub when: bool,
}

/// Candidate origins from intraprocedural reaching definitions. An intervening
/// call or indirect write can change a variable. An empty set is unknown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Producer {
    Constant(u16),
    Variable(u8),
    Result(u32),
    Cell(u32),
}

fn producers(values: &flow::Origins) -> Vec<Producer> {
    use flow::Origin::*;
    values
        .iter()
        .map(|&origin| match origin {
            Constant(n) => Producer::Constant(n),
            Variable(n) => Producer::Variable(n),
            Result(pc) => Producer::Result(pc),
            Cell(at) => Producer::Cell(at),
        })
        .collect()
}

#[derive(Clone, Debug, Serialize)]
pub struct Call {
    /// The encoded packed target, including variable and null targets.
    pub target: Operand,
    pub arguments: Vec<Operand>,
    /// Routine byte addresses. None is unresolved, an empty set calls nothing.
    pub targets: Option<Vec<u32>>,
    /// True for an interpreter callback.
    pub callback: bool,
    /// Operation ordinal within this routine and PC in Facts.
    pub operation: Option<u32>,
}

/// Operand references identify values already evaluated by the instruction.
/// A variable destination is its number, possibly computed by an operand.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Effect {
    Attribute {
        object: Operand,
        attribute: Operand,
        value: bool,
    },
    Variable {
        variable: Operand,
        value: Operand,
    },
    Result {
        variable: u8,
    },
    Adjust {
        variable: Operand,
        delta: i8,
    },
    Move {
        object: Operand,
        parent: Operand,
    },
    /// None reads, Some writes. Width is in bytes. Operation indexes Facts at this PC.
    Table {
        base: Operand,
        index: Operand,
        width: u8,
        value: Option<Operand>,
        operation: Option<u32>,
    },
    Property {
        object: Operand,
        property: Operand,
        value: Option<Operand>,
    },
    /// A call or interpreter operation can modify other story memory.
    MayClobber,
}

#[derive(Clone, Debug, Serialize)]
pub struct Instruction {
    /// Original range [pc, next), ordered operands, result slot and branch.
    /// Branch.to includes immediate returns. The other edge goes to next.
    #[serde(flatten)]
    pub insn: Insn,
    pub successors: Vec<u32>,
    /// Incoming PCs at a join, including backedges at a loop header.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub join: Vec<u32>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub guards: Vec<Guard>,
    /// One candidate set per operand, in evaluation order.
    pub origins: Vec<Vec<Producer>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub call: Option<Call>,
    /// Unconditional return, including an implicit pop of variable zero.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub returns: Option<Operand>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub return_origins: Vec<Producer>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<Effect>,
}

fn instruction(
    r: &Routine,
    line: &Line,
    facts: &Facts,
    layout: &Layout,
    flow: &mut flow::Flow,
) -> Instruction {
    use Op::*;
    let insn = line.insn;
    let args = insn.operands();
    let at = || facts.at(insn.pc).filter(|op| op.routine == r.address);
    let call = insn.routine_place().and_then(|place| {
        let target = *args.get(place)?;
        let callback = place != 0;
        let op = at().find(|op| matches!(op.name(), "z.dispatch" | "func.call"));
        let disabled =
            matches!(insn.op, Aread | Sread | ReadChar) && args[place - 1].constant() == Some(0);
        let targets = match target.constant() {
            _ if disabled => Some(vec![]),
            Some(0) => Some(vec![]),
            Some(_) => insn.routine_address(layout).map(|address| vec![address]),
            None => op.and_then(|op| op.targets()).map(<[_]>::to_vec),
        };
        Some(self::Call {
            target,
            arguments: if callback { vec![] } else { args[1..].to_vec() },
            targets,
            callback,
            operation: op.map(|op| op.number),
        })
    });
    let mut effects = vec![];
    if let Some(effect) = effect(&insn, call.as_ref(), || {
        at().find(|op| op.name().strip_prefix("z.") == Some(insn.op.name()))
            .map(|op| op.number)
    }) {
        effects.push(effect);
    }
    if let Some(variable) = insn.store {
        effects.push(Effect::Result { variable });
    }
    let returns = match insn.op {
        Rtrue | PrintRet => Some(Operand::Small(1)),
        Rfalse => Some(Operand::Small(0)),
        Ret => args.first().copied(),
        RetPopped => Some(Operand::Variable(0)),
        _ => None,
    };
    let origins = match flow.before.get_mut(&insn.pc) {
        Some(state) => state.operands(&insn).iter().map(producers).collect(),
        None => vec![vec![]; args.len()],
    };
    Instruction {
        insn,
        successors: line.successors.clone(),
        join: vec![],
        guards: vec![],
        origins,
        call,
        returns,
        return_origins: flow
            .returns
            .get(&insn.pc)
            .map(producers)
            .unwrap_or_default(),
        effects,
    }
}

fn effect(
    insn: &Insn,
    call: Option<&Call>,
    operation: impl FnOnce() -> Option<u32>,
) -> Option<Effect> {
    use Op::*;
    let args = insn.operands();
    Some(match (insn.op, args) {
        (SetAttr | ClearAttr, &[object, attribute, ..]) => Effect::Attribute {
            object,
            attribute,
            value: insn.op == SetAttr,
        },
        (Store, &[variable, value, ..]) => Effect::Variable { variable, value },
        (Pull, &[variable, ..]) if insn.store.is_none() => Effect::Variable {
            variable,
            value: Operand::Variable(0),
        },
        (Inc | IncChk | Dec | DecChk, &[variable, ..]) => Effect::Adjust {
            variable,
            delta: if matches!(insn.op, Inc | IncChk) {
                1
            } else {
                -1
            },
        },
        (InsertObj, &[object, parent, ..]) => Effect::Move { object, parent },
        (RemoveObj, &[object, ..]) => Effect::Move {
            object,
            parent: Operand::Small(0),
        },
        (GetProp, &[object, property, ..]) => Effect::Property {
            object,
            property,
            value: None,
        },
        (PutProp, &[object, property, value, ..]) => Effect::Property {
            object,
            property,
            value: Some(value),
        },
        (Loadw | Loadb | Storew | Storeb, &[base, index, ..])
            if !matches!(insn.op, Storew | Storeb) || args.len() >= 3 =>
        {
            Effect::Table {
                base,
                index,
                width: if matches!(insn.op, Loadw | Storew) {
                    2
                } else {
                    1
                },
                value: args.get(2).copied(),
                operation: operation(),
            }
        }
        (
            Save | Restore | SaveUndo | RestoreUndo | Tokenise | EncodeText | OutputStream
            | GetCursor | PictureData | ReadMouse | Aread | Sread | CopyTable | PushStack
            | PopStack | Pull | Storew | Storeb | PutProp | Restart,
            _,
        ) => Effect::MayClobber,
        _ if call.is_some_and(|c| c.targets.as_ref().is_none_or(|v| !v.is_empty())) => {
            Effect::MayClobber
        }
        _ => return None,
    })
}

/// The edge p -> v is required exactly when p is v's immediate dominator,
/// p branches to v on only one outcome, and v dominates every other
/// predecessor (they can only re-enter v). Number the dominator subtrees
/// in contiguous intervals for constant-time ancestry checks.
fn guards(code: &mut [Instruction], graph: &[Vec<u32>]) {
    let index = |pc| code.binary_search_by_key(&pc, |i| i.insn.pc).unwrap();
    let tree: Vec<_> = graph
        .iter()
        .skip(1)
        .map(|row| (index(row[0]), index(row[1])))
        .collect();
    let mut size = vec![1usize; code.len()];
    for &(child, parent) in tree.iter().rev() {
        size[parent] += size[child];
    }
    let mut first = vec![0; code.len()];
    let mut offset = vec![1; code.len()];
    for &(child, parent) in &tree {
        first[child] = first[parent] + offset[parent];
        offset[parent] += size[child];
    }
    let mut incoming = vec![Vec::new(); code.len()];
    for row in graph {
        let from = index(row[0]);
        for &to in &row[2..] {
            incoming[index(to)].push(from);
        }
    }
    for (child, parent) in tree {
        let insn = &code[parent].insn;
        let mut guards = code[parent].guards.clone();
        if let Some(branch) = insn.branch {
            let dest = Target::Address(code[child].insn.pc);
            let taken = branch.to == dest;
            let subtree = first[child]..first[child] + size[child];
            if taken != (Target::Address(insn.next) == dest)
                && incoming[child]
                    .iter()
                    .all(|&i| i == parent || subtree.contains(&first[i]))
            {
                guards.push(Guard {
                    pc: insn.pc,
                    when: branch.when == taken,
                });
            }
        }
        code[child].guards = guards;
    }
    for (i, mut predecessors) in incoming.into_iter().enumerate() {
        if predecessors.len() > 1 || (!predecessors.is_empty() && code[i].insn.pc == graph[0][0]) {
            predecessors.sort_unstable();
            code[i].join = predecessors
                .into_iter()
                .map(|from| code[from].insn.pc)
                .collect();
        }
    }
}

/// The caller has verified flow rows and bound shared tails with flow::routine.
pub(crate) fn instructions(r: &Routine, facts: &Facts, layout: &Layout) -> Vec<Instruction> {
    let body = r
        .code
        .iter()
        .map(|line| (line.insn.pc, &line.insn))
        .collect();
    let mut flow = flow::follow(&body, r.entry, flow::State::default(), None);
    let mut code: Vec<_> = r
        .code
        .iter()
        .map(|line| instruction(r, line, facts, layout, &mut flow))
        .collect();
    guards(&mut code, &facts.flow[&r.address]);
    code
}

#[cfg(test)]
mod tests {
    use super::*;
    use Operand::{Small, Variable};

    fn recover(bytes: &[u8]) -> Vec<Instruction> {
        let mut memory = vec![0; 768];
        memory[0] = 3;
        memory[7] = 64;
        memory[12] = 1;
        memory[64..64 + bytes.len()].copy_from_slice(bytes);
        memory[128..133].copy_from_slice(&[1, 0, 0, 0xab, 1]); // ret L1
        let story = crate::Story::new(memory).unwrap();
        let found = crate::disassemble(&story, &[], false);
        let facts = crate::mlir::recover(&story, &found).unwrap();
        instructions(&found.routines[0], &facts, story.layout())
    }

    fn guard(pc: u32, when: bool) -> Guard {
        Guard { pc, when }
    }

    #[test]
    fn early_return_guards_both_arms_and_their_join() {
        let code = recover(&[
            0x41, 17, 46, 0x40, // unless G1 is 46, return false
            0x0a, 243, 11, 0xc8, // if set, jump to clear_attr
            0x0b, 243, 11, 0x8c, 0, 5, 0x0c, 243, 11, 0x0d, 63, 1, 0xb0,
        ]);
        for (i, value) in [(2, true), (4, false)] {
            assert_eq!(code[i].guards, [guard(64, true), guard(68, !value)]);
            assert_eq!(
                code[i].effects,
                [Effect::Attribute {
                    object: Small(243),
                    attribute: Small(11),
                    value,
                }]
            );
        }
        assert_eq!(code[5].join, [75, 78]);
        assert_eq!(code[5].guards, [guard(64, true)]);
        assert_eq!(
            code[5].effects,
            [Effect::Variable {
                variable: Small(63),
                value: Small(1)
            }]
        );
        assert_eq!(code[6].returns, Some(Small(1)));
    }

    #[test]
    fn backedge_preserves_entry_guard_but_bypass_does_not_guard_join() {
        let code = recover(&[
            0xa0, 16, 0xc0, // jz G0 rfalse
            0x95, 18, // inc G2
            0xa0, 17, 0xbf, 0xfc, // jz G1 back to inc
            0x41, 19, 1, 0xc5, // je G3 1 skip store
            0x0d, 20, 3, 0xb1,
        ]);
        assert_eq!(code[1].join, [64, 69]);
        assert_eq!(code[1].guards, [guard(64, false)]);
        assert_eq!(
            code[4].guards,
            [guard(64, false), guard(69, false), guard(73, false)]
        );
        assert_eq!(code[5].guards, [guard(64, false), guard(69, false)]);
    }

    #[test]
    fn calls_keep_ordered_arguments_and_stack_producers() {
        let code = recover(&[
            0xe0, 0x5f, 64, 243, 0, // call 128(243) -> stack
            0xe2, 0x5b, 80, 3, 0, // storeb 80 3 stack
            0x6f, 16, 17, 0, // loadw G0 G1 -> stack
            0xe0, 0x9f, 0, 7, 0, // call stack(7) -> stack
            0xb8,
        ]);
        let direct = code[0].call.as_ref().unwrap();
        assert_eq!(direct.targets, Some(vec![128]));
        assert_eq!(direct.arguments, [Small(243)]);
        assert_eq!(code[1].origins[2], [Producer::Result(64)]);
        assert!(matches!(
            code[1].effects[0],
            Effect::Table {
                base: Small(80),
                index: Small(3),
                width: 1,
                value: Some(Variable(0)),
                operation: Some(_)
            }
        ));
        assert!(matches!(
            code[2].effects[0],
            Effect::Table {
                base: Variable(16),
                index: Variable(17),
                width: 2,
                value: None,
                operation: Some(_)
            }
        ));
        let indirect = code[3].call.as_ref().unwrap();
        assert_eq!(indirect.target, Variable(0));
        assert!(indirect.operation.is_some());
        assert_eq!(code[3].origins[0], [Producer::Result(74)]);
        assert_eq!(code[4].return_origins, [Producer::Result(78)]);
    }
}
