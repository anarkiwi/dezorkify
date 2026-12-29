//! Native pass schedules and measurements for paired experiments.
use crate::{Facts, Known};
use clap::ValueEnum;
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Clone, Copy, ValueEnum, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Stage {
    #[value(name = "z-recover")]
    Recover,
    Mem2reg,
    Cse,
    Sccp,
    Canonicalize,
    IntRangeOptimizations,
    LoopInvariantCodeMotion,
}

impl Stage {
    pub(super) fn name(self) -> String {
        if self == Self::Recover {
            return "z-recover{globals=false basis=false}".into();
        }
        format!(
            "func.func({})",
            self.to_possible_value().unwrap().get_name()
        )
    }
}

pub(super) fn profile(facts: &Facts) -> Value {
    let mut ops = BTreeMap::new();
    let (mut bounded, mut dispatch, mut proven, mut dead) = (0, 0, 0, 0);
    let (mut accesses, mut bases, mut indices, mut unrestricted) = (0, 0, 0, 0);
    for op in facts.operations() {
        if !op.never() && matches!(op.name(), "z.loadb" | "z.loadw" | "z.storeb" | "z.storew") {
            accesses += 1;
            let operands = op.operands();
            let mut address = operands.iter().rev();
            let index = address.next().is_none_or(|v| v.known == Known::Any);
            let base = address.next().is_none_or(|v| v.known == Known::Any);
            bases += usize::from(base);
            indices += usize::from(index);
            unrestricted += usize::from(base || index);
        }
        *ops.entry(op.name()).or_insert(0usize) += 1;
        bounded += usize::from(!op.ends().is_empty());
        dead += usize::from(op.never());
        if op.targets().is_some() && !op.never() {
            dispatch += 1;
            proven += usize::from(facts.proven(op.needs()));
        }
    }
    json!({"accesses":accesses, "unrestricted":unrestricted,
           "unrestricted_bases":bases, "unrestricted_indices":indices,
           "operations":ops,"bounded":bounded,"dead":dead,"resolved":dispatch,"proven":proven,
           "instructions":facts.flow.values().map(Vec::len).sum::<usize>(),"assumptions":facts.about.assumes})
}
