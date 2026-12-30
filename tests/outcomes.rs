//! Command and rejected-input paths into a story-managed timer.
#[path = "common/zap.rs"]
mod zap;
use dezorkify::{
    Op, Story, Target,
    zil_ir::{ClockOperation, EventKind, Ir, Phase},
};

fn recover(bytes: Vec<u8>) -> Ir {
    dezorkify::recover_zil(&Story::new(bytes).unwrap(), Default::default())
        .unwrap()
        .ir
}

#[test]
#[ignore = "requires ZILF and MLIR"]
fn preaction_can_return_before_default_and_parser_rejection_ticks() {
    let bytes = zap::compile("outcomes");
    assert!(zap::play(&bytes, "take token").ends_with("blocked\ntick\n"));
    let rejected = zap::play(&bytes, "oops");
    assert!(rejected.ends_with("tick\n") && !rejected.contains("blocked"));
    let ir = recover(bytes);
    let graph = ir.outcomes.as_ref().unwrap();
    let [choice] = graph.alternatives.as_slice() else {
        panic!("{graph:?}")
    };
    let row = &ir.syntax.as_ref().unwrap().alternatives[choice.syntax];
    assert_eq!(row.action, choice.action);
    let d = ir
        .dispatch
        .candidates
        .iter()
        .find(|d| Some(d.routine) == ir.dispatch.perform)
        .unwrap();
    let stage = |phase: Phase| {
        d.stages
            .iter()
            .find(|s| s.sources.iter().any(|h| h.phase == phase))
            .unwrap()
            .pc
    };
    let roots = &ir.effect_paths.roots;
    for (phase, handler) in [
        (Phase::Preaction, row.preaction),
        (Phase::Default, row.handler),
    ] {
        let pc = stage(phase);
        let root = choice
            .roots
            .iter()
            .map(|&i| &roots[i])
            .find(|r| r.stage == pc)
            .unwrap();
        assert_eq!(
            Some(ir.effect_paths.contexts[root.context].routine),
            handler.address
        );
    }
    let transfer = graph
        .frames
        .iter()
        .find(|f| Some(f.routine) == row.handler.address)
        .unwrap();
    let moved = transfer
        .events
        .iter()
        .find(|e| e.kind == EventKind::Effect)
        .unwrap();
    assert!(
        ir.routines
            .iter()
            .find(|r| r.id == transfer.routine)
            .unwrap()
            .instructions
            .iter()
            .any(|i| i.insn.pc == moved.pc && i.insn.op == Op::InsertObj)
    );
    let direct = stage(Phase::Direct);
    assert!(
        graph
            .receiver_roots
            .iter()
            .any(|&i| roots[i].stage == direct)
    );
    let dispatch = graph
        .frames
        .iter()
        .find(|f| f.routine == d.routine)
        .unwrap();
    let preaction = stage(Phase::Preaction);
    let test = dispatch
        .events
        .iter()
        .filter_map(|e| e.branch.as_ref())
        .find(|b| b.zero_test_of == Some(preaction))
        .unwrap();
    assert_eq!(test.when_false, Some(Target::Return(true)));
    assert_eq!(test.when_true, Some(Target::Address(direct)));
    let input = graph
        .frames
        .iter()
        .find(|f| f.events.iter().any(|e| e.kind == EventKind::Input))
        .unwrap();
    let event = |kind| input.events.iter().find(|e| e.kind == kind).unwrap();
    let after = event(EventKind::Input).next;
    let condition = input
        .events
        .iter()
        .find(|e| Some(Target::Address(e.pc)) == after)
        .unwrap()
        .branch
        .as_ref()
        .unwrap();
    let dispatch = event(EventKind::Dispatch);
    assert_eq!(condition.when_true, Some(Target::Address(dispatch.pc)));
    assert_eq!(
        condition.when_false,
        Some(Target::Address(event(EventKind::Scan).pc))
    );
    assert_eq!(dispatch.next, condition.when_false);
    assert!(graph.unknown.contains(&"ticks_per_action"));
}

#[test]
#[ignore = "requires ZILF and MLIR"]
fn clock_separates_conditional_schedule_rearm_and_cancel() {
    let ir = recover(zap::compile("outcomes"));
    let clock = &ir.outcomes.as_ref().unwrap().clocks[0];
    let queue = &ir.effect_paths.queues[clock.queue];
    assert_eq!(clock.subtract_per_countdown, Some(1));
    let initial = clock.changes.iter().find(|c| c.values.len() == 2).unwrap();
    for v in &initial.values {
        let n = if v.guards[0].when { 2 } else { 1 };
        assert_eq!(v.range, Some([n, n]));
    }
    assert_ne!(
        initial.values[0].guards[0].when,
        initial.values[1].guards[0].when
    );
    assert!(
        clock
            .changes
            .iter()
            .any(|c| c.kind == ClockOperation::Enable)
    );
    let cancel = clock
        .changes
        .iter()
        .find(|c| c.kind == ClockOperation::Disable)
        .unwrap();
    assert!(!cancel.call_guards.is_empty());
    assert_ne!(initial.values[0].edge, initial.values[1].edge);
    let rearm = clock.changes.iter().find(|c| c.from_callback).unwrap();
    let callback = queue.registrations[rearm.registration].context.unwrap();
    assert_eq!(
        queue.registrations[cancel.registration].context,
        Some(callback)
    );
    let draw = &rearm.values[0];
    assert_eq!(draw.range, Some([1, 3]));
    let handler = ir.effect_paths.contexts[callback].routine;
    assert_eq!(draw.routine, handler);
    assert!(
        ir.routines
            .iter()
            .find(|r| r.id == handler)
            .unwrap()
            .instructions
            .iter()
            .any(|i| i.insn.op == Op::Random && Some(i.insn.pc) == draw.random)
    );
}
