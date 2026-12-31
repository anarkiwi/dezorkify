//! Byte-address equations and conditional value domains for table writes.
use super::{Effect, Ir};
use crate::{Facts, Layout, Operand, Operation, TableEnd, Value};
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Debug, Default, Serialize)]
pub struct TableWrites {
    /// First byte that a store cannot modify.
    pub end: u32,
    pub assumptions: Vec<String>,
    pub sites: Vec<TableWrite>,
}

#[derive(Debug, Serialize)]
pub struct TableWrite {
    pub routine: u32,
    pub pc: u32,
    pub width: u8,
    pub address: Address,
    /// Bounds from the matching p-code operation, subject to its assumptions.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub domain: Option<WriteDomain>,
    /// Possible record layouts, conditional on the live queue invariant.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub records: Vec<RecordField>,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Address {
    pub offset: u16,
    pub terms: Vec<AddressTerm>,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct AddressTerm {
    pub scale: u8,
    pub source: AddressSource,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AddressSource {
    Variable(u8),
    /// Depth below the pre-instruction stack top, starting at zero.
    Stack(u8),
}

impl Address {
    fn new(base: Operand, index: Operand, width: u8) -> Self {
        let mut offset = 0u16;
        let mut terms = Vec::new();
        let mut depth = 0;
        for (operand, scale) in [(base, 1), (index, width)] {
            let source = match operand {
                Operand::Variable(0) => {
                    depth += 1;
                    AddressSource::Stack(depth - 1)
                }
                Operand::Variable(n) => AddressSource::Variable(n),
                _ => {
                    offset =
                        offset.wrapping_add(operand.constant().unwrap().wrapping_mul(scale.into()));
                    continue;
                }
            };
            terms.push(AddressTerm { scale, source });
        }
        Self { offset, terms }
    }
}

#[derive(Debug, Serialize)]
pub struct WriteDomain {
    pub base: Value,
    pub index: Value,
    pub ends: Vec<TableEnd>,
    pub assumes: Vec<String>,
    pub apart: Vec<Value>,
}

impl WriteDomain {
    fn new(op: Operation<'_>) -> Option<Self> {
        let [_, base, index] = op.operands()[..] else {
            return None;
        };
        Some(Self {
            base: base.clone(),
            index: index.clone(),
            ends: op.ends().to_vec(),
            assumes: op.assumes().to_vec(),
            apart: op.apart().into_iter().cloned().collect(),
        })
    }
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct RecordField {
    pub queue: usize,
    pub offset: u16,
}

fn records(ir: &Ir) -> BTreeMap<(u32, u32), Vec<RecordField>> {
    let mut fields = BTreeMap::new();
    for (queue, q) in ir.effect_paths.queues.iter().enumerate() {
        let mut add = |routine, pc, offset| {
            let values = fields.entry((routine, pc)).or_insert_with(Vec::new);
            let field = RecordField { queue, offset };
            if !values.contains(&field) {
                values.push(field);
            }
        };
        add(q.scanner, q.countdown, q.delay.offset);
        add(q.lookup.routine, q.lookup.write, q.callback_offset);
        for w in q.registrations.iter().flat_map(|r| &r.writes) {
            add(w.routine, w.pc, w.offset);
        }
    }
    fields
}

pub(super) fn build(ir: &Ir, layout: &Layout, facts: &Facts) -> TableWrites {
    let mut sites = Vec::new();
    let mut fields = records(ir);
    for body in &ir.routines {
        for line in &body.instructions {
            for effect in &line.effects {
                let Effect::Table {
                    base,
                    index,
                    width,
                    value: Some(_),
                    operation,
                } = *effect
                else {
                    continue;
                };
                let pc = line.insn.pc;
                let routine = body.id;
                let domain = facts
                    .at(pc)
                    .find(|op| {
                        op.routine == (body.id != body.entry).then_some(routine)
                            && Some(op.number) == operation
                    })
                    .and_then(WriteDomain::new);
                sites.push(TableWrite {
                    routine,
                    pc,
                    width,
                    address: Address::new(base, index, width),
                    domain,
                    records: fields.remove(&(routine, pc)).unwrap_or_default(),
                });
            }
        }
    }
    TableWrites {
        end: layout.static_base.min(layout.length),
        assumptions: facts.about.options.assume.clone(),
        sites,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Operand::{Large, Small, Variable};

    #[test]
    fn address_sources_keep_pop_order_and_wrap() {
        assert_eq!(
            Address::new(Large(65535), Small(1), 2),
            Address {
                offset: 1,
                terms: vec![]
            }
        );
        let stack = Address::new(Variable(0), Variable(0), 2);
        assert_eq!(stack.terms[0].source, AddressSource::Stack(0));
        assert_eq!(stack.terms[1].source, AddressSource::Stack(1));
        assert_eq!(stack.terms[1].scale, 2);
        let mixed = Address::new(Variable(17), Variable(0), 1);
        assert_eq!(mixed.terms[0].source, AddressSource::Variable(17));
        assert_eq!(mixed.terms[1].source, AddressSource::Stack(0));
    }
}
