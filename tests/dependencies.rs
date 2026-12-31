//! Conservative state dependencies and counterexamples to dead-state elimination.
#[path = "common/zap.rs"]
mod zap;
use dezorkify::{
    Story, recover_zil,
    zil_ir::{Ir, Link, Region},
};

fn recover(name: &str) -> Ir {
    let bytes = zap::compile(name);
    if name == "dependencies" {
        assert!(zap::play(&bytes, "look\nquit\n").contains("1/4"));
    }
    recover_zil(&Story::new(bytes).unwrap(), Default::default())
        .unwrap()
        .ir
}

#[test]
#[ignore = "requires ZILF and MLIR"]
fn reads_before_overwrite_and_recursive_aliases() {
    let ir = recover("dependencies");
    assert_eq!(ir.schema, [1, 8]);
    let d = &ir.dependencies;
    let sites = &d.table_writes.sites;
    for (at, width) in [(104, 2), (105, 1)] {
        let write = sites
            .iter()
            .find(|s| s.address.offset == at && s.address.terms.is_empty())
            .unwrap();
        assert_eq!(write.width, width);
    }
    let input = sites.iter().find(|s| s.pc == s.routine).unwrap();
    assert_eq!(input.width, 1);
    assert_eq!(
        input.address.terms[0].source,
        dezorkify::zil_ir::AddressSource::Variable(20)
    );
    let domain = input.domain.as_ref().unwrap();
    assert_eq!(
        domain.base.known,
        dezorkify::Known::Numbers(vec![ir.globals[4].initial.into()])
    );
    assert_eq!(domain.index.known, dezorkify::Known::Numbers(vec![0]));
    let id = |r| d.regions.iter().position(|l| l.region == r).unwrap();
    let global = |variable| id(Region::Global { variable });
    let [first, second] = d.prompts.as_slice() else {
        panic!("{:?}", d.prompts)
    };
    assert_eq!(first.next_inputs, [second.input]);
    let suspended = &d.summaries[first.at_input];
    assert!(suspended.may_read.contains(&id(Region::External)));
    assert!(suspended.overwritten_before_read.is_empty());
    let live = ir
        .totals
        .counters
        .iter()
        .find(|c| c.variable == 17)
        .unwrap();
    assert_eq!(live.choices.len(), 1);
    let arms = &live.choices[0];
    assert_eq!(arms.when_true.len(), 1);
    assert_eq!(arms.when_false.len(), 1);
    assert!(arms.when_true.is_disjoint(&arms.when_false));
    let s = &d.summaries[first.summary];
    assert!(s.overwritten_before_read.contains(&global(16)));
    assert!(!s.read_before_write.contains(&global(16)));
    assert!(s.definite_writes.contains(&global(17)));
    assert!(s.read_before_write.contains(&global(17)));
    assert!(!s.overwritten_before_read.contains(&global(17)));
    assert!(s.may_write.contains(&global(18)));
    assert!(!s.definite_writes.contains(&global(18)));
    assert!(!s.unknown);
    assert!(!s.may_write.contains(&id(Region::Rng)));
    let rest = &d.summaries[second.summary];
    assert!(rest.unknown && rest.may_write.contains(&id(Region::Unknown)));
    assert!(rest.may_read.contains(&id(Region::Rng)));
    let byte = id(Region::Table {
        address: Some(105),
        width: 1,
    });
    let word = id(Region::Table {
        address: Some(104),
        width: 2,
    });
    assert!(d.regions[byte].overlaps.contains(&word));
    assert!(rest.may_write.contains(&word) && rest.may_write.contains(&byte));
    let left = d
        .routines
        .iter()
        .find(|f| f.callees.contains(&f.routine))
        .unwrap();
    let right = d
        .routines
        .iter()
        .find(|f| f.accesses.iter().any(|a| a.writes.contains(&word)))
        .unwrap();
    for f in [left, right] {
        assert!(d.summaries[f.summary].may_write.contains(&global(23)));
    }
    assert!(!d.regions[global(23)].closed);
    assert!(d.regions[global(23)].possible_values.is_none());
}

#[test]
#[ignore = "requires ZILF and MLIR"]
fn callbacks_and_unbound_receivers_remain_possible() {
    let ir = recover("outcomes");
    let d = &ir.dependencies;
    let queue = &ir.effect_paths.queues[0];
    for (pc, offset) in [
        (queue.lookup.write, queue.callback_offset),
        (queue.countdown, queue.delay.offset),
    ] {
        let write = d.table_writes.sites.iter().find(|s| s.pc == pc).unwrap();
        assert!(
            write
                .records
                .iter()
                .any(|f| f.queue == 0 && f.offset == offset)
        );
    }
    let ctx = |i: usize| &d.summaries[d.contexts[i]];
    let tick = ir.effect_paths.queues[0]
        .registrations
        .iter()
        .find_map(|r| r.context)
        .unwrap();
    let writes =
        |s: &dezorkify::zil_ir::Summary, r| s.may_write.iter().any(|&i| d.regions[i].region == r);
    assert!(writes(ctx(tick), Region::Rng));
    let turn = &d.summaries[d.prompts[0].summary];
    assert!(writes(turn, Region::Clock) && writes(turn, Region::Rng));
    assert!(turn.unknown);
    assert!(d.bindings.values().any(|names| names.contains(&"direct")));
    let root = ir
        .effect_paths
        .roots
        .iter()
        .find(|r| {
            writes(
                ctx(r.context),
                Region::Link {
                    object: None,
                    link: Link::Parent,
                },
            )
        })
        .unwrap();
    for link in [Link::Child, Link::Sibling] {
        assert!(writes(
            ctx(root.context),
            Region::Link { object: None, link }
        ));
    }
}

#[test]
#[ignore = "requires ZILF and MLIR"]
fn closed_literal_writer_has_a_finite_domain() {
    let ir = recover("guards");
    let level = ir
        .dependencies
        .regions
        .iter()
        .find(|r| r.region == Region::Global { variable: 16 })
        .unwrap();
    assert!(level.closed);
    assert_eq!(level.possible_values.as_deref(), Some(&[0, 3, 4][..]));
    assert_eq!(level.absorbing, None);
}
