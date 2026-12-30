//! Arithmetic provenance, scored traversals and mutable award sources.
#[path = "common/play.rs"]
mod play;
#[path = "common/zap.rs"]
mod zap;
use dezorkify::{
    Op, Story, recover_zil,
    zil_ir::{Ir, Producer, Quantifier},
};

fn recover(bytes: Vec<u8>) -> Ir {
    recover_zil(&Story::new(bytes).unwrap(), Default::default())
        .unwrap()
        .ir
}

#[test]
#[ignore = "requires MLIR and ZILF"]
fn guarded_aggregates_and_consumed_awards() {
    let bytes = zap::compile("totals");
    assert_eq!(zap::play(&bytes, ""), "12/0\n12/1/0\n1/1\n");
    let ir = recover(bytes);
    let totals = &ir.totals;
    assert_eq!(totals.evidence, "candidates");
    let score = totals.counters.iter().find(|c| c.variable == 16).unwrap();
    let line = |id, pc| {
        ir.routines
            .iter()
            .find(|b| b.id == id)
            .unwrap()
            .instructions
            .iter()
            .find(|i| i.insn.pc == pc)
            .unwrap()
    };
    let [gate] = score.gates.as_slice() else {
        panic!("{score:?}")
    };
    let cmp = line(gate.routine, gate.pc);
    assert_eq!(cmp.insn.op, Op::Je);
    assert_eq!(cmp.insn.operands()[1].constant(), Some(12));
    let adjustment = score
        .setters
        .iter()
        .find(|s| s.site.routine == gate.routine)
        .unwrap();
    assert!(adjustment.arguments.iter().any(|a| a.delta == Some(-1)));
    let claim = adjustment
        .arguments
        .iter()
        .find(|a| a.reset.is_some())
        .unwrap();
    let Some(Producer::Result(read)) = claim.value else {
        panic!("{claim:?}")
    };
    let source = line(claim.site.routine, read);
    let reset = line(claim.site.routine, claim.reset.unwrap());
    assert_eq!((source.insn.op, reset.insn.op), (Op::GetProp, Op::PutProp));
    assert_eq!(source.insn.operands(), &reset.insn.operands()[..2]);
    assert_eq!(line(claim.site.routine, claim.site.pc).guards, reset.guards);
    let helper = score
        .setters
        .iter()
        .flat_map(|s| &s.helpers)
        .next()
        .unwrap();
    let sum = totals
        .walks
        .iter()
        .find(|w| w.routine == helper.routine)
        .unwrap();
    let [reduction] = sum.reductions.as_slice() else {
        panic!("{sum:?}")
    };
    assert_eq!(reduction.accumulator, 3);
    assert_eq!(reduction.property, Some(31));
    assert_eq!(reduction.returns.len(), 1);
    assert!(helper.returns.contains(&reduction.returns[0]));
    assert!(
        totals
            .walks
            .iter()
            .any(|w| matches!(w.quantifier, Some(Quantifier::Any)))
    );
    assert!(
        totals
            .walks
            .iter()
            .any(|w| matches!(w.quantifier, Some(Quantifier::All)))
    );
    assert!(totals.walks.iter().any(|w| {
        w.reductions
            .iter()
            .any(|r| r.delta == Some(1) && !line(w.routine, r.pc).guards.is_empty())
    }));
    let nested = totals
        .ancestry
        .iter()
        .find(|a| line(a.site.routine, a.site.pc).insn.op == Op::Jin)
        .unwrap();
    assert_eq!(
        line(nested.site.routine, nested.parents[0]).insn.op,
        Op::GetParent
    );
    assert!(!nested.repeated);
}

#[test]
#[ignore = "requires pinned story and MLIR"]
fn helper_returns_link_to_a_score_threshold() {
    let ir = recover(std::fs::read(play::cached_from("tests/dispatch.toml", "zork1")).unwrap());
    let pronoun = ir
        .dependencies
        .referents
        .iter()
        .find(|r| r.object == 66)
        .unwrap();
    assert_eq!(pronoun.variable, 155);
    assert_eq!(pronoun.direct, [22899]);
    assert_eq!(pronoun.indirect, [22906]);
    let score = ir
        .totals
        .counters
        .iter()
        .find(|c| c.variable == 17)
        .unwrap();
    assert!(score.gates.iter().any(|site| site.pc == 39029));
    let set = score.setters.iter().find(|s| s.site.pc == 44007).unwrap();
    let [helper] = set.helpers.as_slice() else {
        panic!("{set:?}")
    };
    assert_eq!((helper.call, helper.routine), (44002, 44052));
    let loop_ = ir
        .totals
        .walks
        .iter()
        .find(|w| w.routine == helper.routine)
        .unwrap();
    assert!(loop_.unresolved);
    let [sum] = loop_.reductions.as_slice() else {
        panic!("{loop_:?}")
    };
    assert_eq!((sum.pc, sum.property), (44072, Some(12)));
    assert_eq!(sum.returns, [44066]);
    assert!(helper.returns.contains(&sum.returns[0]));
    for variable in [17, 36] {
        let counter = ir
            .totals
            .counters
            .iter()
            .find(|c| c.variable == variable)
            .unwrap();
        let setter = counter
            .setters
            .iter()
            .find(|s| s.site.routine == 39018)
            .unwrap();
        assert!(setter.arguments.iter().any(|a| a.site.pc == 39119
            && a.value == Some(Producer::Result(39111))
            && a.reset == Some(39125)));
        assert!(
            setter
                .arguments
                .iter()
                .any(|a| a.site.pc == 60861 && a.reset == Some(60867))
        );
    }
}
