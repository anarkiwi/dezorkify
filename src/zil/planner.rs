//! Legal emission choices, their lexicographic costs and their evidence.
use super::Kind;
use crate::{Insn, Op, Routine};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(PartialEq, Eq, Debug)]
pub(super) enum Stack {
    Inline,
    Materialize,
    Constrained,
}

#[derive(Default, Serialize)]
pub(super) struct Dispatch {
    pub named_globals: usize,
    pub named_routines: usize,
    pub action_arguments: usize,
    pub object_arguments: usize,
    pub unresolved_actions: usize,
    pub unresolved_objects: usize,
}

#[derive(Default)]
pub(super) struct Plan {
    pub dispatcher: Dispatch,
    pub source: Option<super::ir::SourceMap>,
    overrides: BTreeMap<String, String>,
    retain: bool,
    blocked: Vec<Value>,
    pub spills: usize,
    entry: u32,
    signatures: Vec<Signature>,
    discarded: Vec<(u32, u32)>,
    pub tests: Vec<(u32, u32)>,
    pub selections: BTreeMap<(u32, u32), u32>,
    choices: Vec<Value>,
    linked_inputs: usize,
    materialized_inputs: usize,
}

#[derive(Serialize)]
struct Signature {
    entry: u32,
    locals: usize,
    direct: Option<usize>,
    indirect: Option<usize>,
    checked: usize,
    slots: usize,
}

impl Plan {
    pub fn new(overrides: &BTreeMap<String, String>, retain: bool) -> Self {
        Self {
            overrides: overrides.clone(),
            retain,
            ..Self::default()
        }
    }

    pub fn fold(&mut self, into: u32, from: u32) {
        if let Some(map) = &mut self.source {
            map.children.entry(into).or_default().push(from);
        }
    }

    pub fn block(
        &mut self,
        ins: Insn,
        site: &crate::facts::FrameSite,
        kind: &str,
        reason: &str,
        count: usize,
    ) {
        self.blocked.push(json!({"entry":self.entry, "pc":ins.pc, "opcode":ins.op.name(), "kind":kind, "reason":reason,
        "count":count, "ssa_users":site.users, "stack_demand":site.required, "explicit_frame":site.explicit_stack,
        "inputs":site.inputs, "ordered":site.ordered, "live":site.live, "unused_result":site.unused_result}));
    }

    pub fn report(self) -> Result<Value, String> {
        if let Some((key, value)) = self.overrides.first_key_value() {
            return Err(format!("unavailable expression {key}={value}"));
        }
        let mut report =
            json!({"signatures":self.signatures, "discarded_call_results":self.discarded});
        report["branch_only_results"] = json!(self.tests);
        report["conditional_values"] = json!(
            self.selections
                .into_iter()
                .map(|((entry, pc), join)| [entry, pc, join])
                .collect::<Vec<_>>()
        );
        report["stack_inputs"] =
            json!({"linked":self.linked_inputs,"materialized":self.materialized_inputs});
        report["choices"] = Value::Array(self.choices);
        report["blocked"] = Value::Array(self.blocked);
        Ok(report)
    }

    pub fn stack_inputs(&mut self, reads: usize, linked: usize) {
        self.linked_inputs += linked;
        self.materialized_inputs += reads - linked;
    }

    pub fn discard(&mut self, pc: u32) {
        self.discarded.push((self.entry, pc));
    }

    /// The smallest frame satisfying the encoded locals and every observed call.
    /// A zero-argument call to the initial routine still needs a callable entry.
    pub fn signature(
        &mut self,
        routine: &Routine,
        direct: &BTreeMap<u32, usize>,
        indirect: &BTreeMap<u32, usize>,
        checked: usize,
    ) -> (usize, bool) {
        self.entry = routine.entry;
        let direct = routine.address.and_then(|a| direct.get(&a).copied());
        let indirect = routine.address.and_then(|a| indirect.get(&a).copied());
        let locals = routine.locals.len();
        let slots = locals
            .max(checked)
            .max(direct.unwrap_or_default())
            .max(indirect.unwrap_or_default());
        self.signatures.push(Signature {
            entry: self.entry,
            locals,
            direct,
            indirect,
            checked,
            slots,
        });
        (slots, direct.is_some() || indirect.is_some())
    }

    /// Only admissible alternatives enter the comparison. Ties keep source order.
    pub fn choose<const N: usize>(
        &mut self,
        pc: u32,
        kind: &'static str,
        predicates: Value,
        [(left, a), (right, b)]: [(&'static str, [usize; N]); 2],
    ) -> bool {
        let mut second = b < a;
        let mut row = json!({
            "entry": self.entry, "pc": pc, "kind": kind, "predicates": predicates,
            "alternatives": {(left): a.as_slice(), (right): b.as_slice()},
        });
        if matches!(
            kind,
            "stack" | "effect" | "test" | "select" | "expression" | "call"
        ) {
            let key = format!("{}/{pc}/{kind}", self.entry);
            if let Some(choice) = self.overrides.get(&key) {
                second = choice == right;
                if second || choice == left {
                    self.overrides.remove(&key);
                }
            } else if self.retain && kind != "stack" {
                second = false;
            }
            row["key"] = json!(key);
        }
        row["selected"] = json!(if second { right } else { left });
        self.choices.push(row);
        second
    }

    /// Relocatable addresses have no equivalent numeric spelling.
    pub fn literal(&mut self, ins: Insn, index: usize, role: Kind, n: u16, name: String) -> String {
        if !matches!(
            role,
            Kind::Action | Kind::Attribute | Kind::Property | Kind::Object
        ) {
            return name;
        }
        let number = n.to_string();
        if self.choose(ins.pc, "literal",
            json!({"operand": index, "opcode": ins.op.name(), "role": format!("{role:?}"), "value": n}),
            [("number", [1, number.len()]), ("symbol", [0, name.len()])]) {
            name
        } else {
            number
        }
    }

    /// A folded call after a global operand would read the global before
    /// the call. Multiple effectful operands can reverse evaluation order.
    pub fn stack(&mut self, ins: Insn, reads: usize, pure: bool, locals: usize) -> Stack {
        let global_first = ins
            .operands()
            .iter()
            .take_while(|&&v| v != crate::Operand::Variable(0))
            .any(|v| matches!(v, crate::Operand::Variable(16..)));
        if ins.op == Op::Pop || (!pure && (reads > 1 || global_first)) {
            return Stack::Constrained;
        }
        let slots = reads - 1;
        if locals + slots > 15 || self.choose(ins.pc, "stack",
            json!({"opcode": ins.op.name(), "reads": reads, "pure": pure, "global_first": global_first}),
            [("materialize", [2 * reads, slots]), ("inline", [0, 0])]) {Stack::Inline} else {Stack::Materialize}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Basis, Ground, Story};

    fn instruction(code: &[u8]) -> Insn {
        let mut bytes = vec![0; 64];
        bytes[0] = 5;
        bytes.extend_from_slice(code);
        Story::new(bytes).unwrap().decode(64).unwrap()
    }

    #[test]
    fn effectful_order_and_temporary_capacity() {
        let mut plan = Plan::default();
        let global_first = instruction(&[0x74, 16, 0, 1]);
        let double_pop = instruction(&[0x74, 0, 0, 1]);
        let single_pop = instruction(&[0x74, 0, 16, 1]);
        assert_eq!(plan.stack(global_first, 1, false, 0), Stack::Constrained);
        assert_eq!(plan.stack(double_pop, 2, false, 0), Stack::Constrained);
        assert_eq!(plan.stack(double_pop, 2, true, 15), Stack::Inline);
        assert!(plan.choices.is_empty());
        assert_eq!(plan.stack(single_pop, 1, false, 0), Stack::Inline);
        assert_eq!(plan.stack(double_pop, 2, true, 14), Stack::Inline);
        let row = &plan.choices[1];
        assert_eq!(row["alternatives"]["materialize"], json!([4, 1]));
        assert_eq!(row["selected"], "inline");
    }

    #[test]
    fn only_fixed_ids_admit_numeric_alternatives() {
        let mut plan = Plan::default();
        let op = instruction(&[0x9a, 1]);
        assert_eq!(
            plan.literal(op, 0, Kind::Text, 1, "quoted".into()),
            "quoted"
        );
        assert!(plan.choices.is_empty());
        assert_eq!(plan.literal(op, 0, Kind::Object, 1, ",O1".into()), ",O1");
        assert_eq!(plan.choices[0]["selected"], "symbol");
    }

    #[test]
    fn signature_binds_all_callers_and_dynamic_argument_tests() {
        let mut plan = Plan::default();
        let r = Routine {
            entry: 64,
            address: Some(63),
            locals: vec![0; 2],
            code: vec![],
            basis: Basis::Decoded,
            ground: Ground::Reached,
        };
        let empty = BTreeMap::new();
        assert_eq!(plan.signature(&r, &empty, &empty, 0), (2, false));
        let direct = BTreeMap::from([(63, 0)]);
        assert_eq!(plan.signature(&r, &direct, &empty, 0), (2, true));
        let indirect = BTreeMap::from([(63, 4)]);
        assert_eq!(plan.signature(&r, &direct, &indirect, 0), (4, true));
        assert_eq!(plan.signature(&r, &direct, &indirect, 7), (7, true));
    }
}
