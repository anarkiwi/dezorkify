//! Reference exploration using instruction dependencies and guards only.
#[path = "common/play.rs"]
mod play;

use dezorkify::{Op, Story, disassemble};
use serde_json::{Value, json};
use std::{fs, process::Command};

#[test]
fn computed_exit_requires_a_change_of_room() {
    let dir = tempfile::tempdir().unwrap();
    let story_path = dir.path().join("story");
    let ir_path = dir.path().join("ir.json");
    let story = Story::new(play::compile("references", 5)).unwrap();
    fs::write(&story_path, story.bytes()).unwrap();
    let code = disassemble(&story, &[], true);
    let pc = code
        .unresolved
        .iter()
        .find(|u| u.op == "call_vn")
        .unwrap()
        .pc;
    let reader = code
        .routines
        .iter()
        .flat_map(|r| &r.code)
        .find(|line| line.insn.op == Op::GetPropAddr)
        .unwrap()
        .insn
        .pc;
    let objects = story.objects().unwrap();
    let room = |name| objects.iter().find(|o| o.name == name).unwrap();
    let remote = room("remote");
    let prop = &remote.properties[0];
    let target = story
        .layout()
        .routine(u16::from_be_bytes(prop.data[..].try_into().unwrap()));
    let by_op = |op| {
        code.routines
            .iter()
            .flat_map(|r| &r.code)
            .find(|l| l.insn.op == op)
            .unwrap()
            .insn
            .pc
    };
    let check = by_op(Op::Je);
    let load = code
        .routines
        .iter()
        .flat_map(|r| &r.code)
        .find(|l| l.insn.op == Op::Loadw && l.insn.pc > reader)
        .unwrap()
        .insn
        .pc;
    let mut ir = json!({
        "story":{"sha256":story.sha256()},
        "routines":[{"id":target,"instructions":[]},{"id":reader,"instructions":[
        {"pc":pc,"call":{"targets":null},"origins":[[{"result":load}]],"guards":[{"pc":check,"when":true}]},
        {"pc":reader},{"pc":check},{"pc":load,"origins":[[{"result":reader}],[{"constant":0}]]}
        ]}]
    });
    let run = |ir: &Value, rounds: &str, json: bool| {
        fs::write(&ir_path, ir.to_string()).unwrap();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_dezorkify"));
        cmd.arg("explore")
            .arg(&story_path)
            .arg("--references")
            .arg(&ir_path)
            .args(["--players", "1", "--turns", "1", "--rounds", rounds]);
        if json {
            cmd.arg("--json");
        }
        cmd.output().unwrap()
    };
    let report = |rounds| {
        let output = run(&ir, rounds, true);
        assert!(output.status.success(), "{:?}", output.stderr);
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    assert_eq!(report("0")["covered"], 0);
    let found = report("1");
    assert_eq!(found["total"], 1);
    assert_eq!(found["covered"], 1);
    assert_eq!(found["candidate_edges"], json!({"total":1,"covered":1}));
    assert_eq!(found["guard_sides"], json!({"total":1,"covered":1}));
    let way = &found["sites"][pc.to_string()][target.to_string()];
    assert_eq!(
        way["changes"][0]["old"],
        json!(room("origin").id.to_be_bytes())
    );
    assert_eq!(way["changes"][0]["new"], json!(remote.id.to_be_bytes()));
    assert_eq!(way["changes"][0]["address"], story.layout().globals);
    assert!(
        String::from_utf8(run(&ir, "1", false).stdout)
            .unwrap()
            .contains(&format!("{pc:#x} -> {target:#x}"))
    );
    ir["story"]["sha256"] = json!("other");
    assert!(!run(&ir, "1", false).status.success());
}

#[test]
fn solve_caller_guard_to_reach_an_indirect_table_call() {
    let dir = tempfile::tempdir().unwrap();
    let story_path = dir.path().join("story");
    let ir_path = dir.path().join("ir.json");
    let story = Story::new(play::compile("guarded-call", 5)).unwrap();
    fs::write(&story_path, story.bytes()).unwrap();
    let code = disassemble(&story, &[], true);
    let op = |op| {
        code.routines
            .iter()
            .flat_map(|r| &r.code)
            .find(|l| l.insn.op == op)
            .unwrap()
            .insn
    };
    let mul = op(Op::Mul);
    let sub = op(Op::Sub);
    let add = op(Op::Add);
    let je = op(Op::Je);
    let load = op(Op::Loadw);
    let offset = usize::from(load.operands()[0].constant().unwrap()) + 2;
    let selected = story.layout().routine(u16::from_be_bytes(
        story.bytes()[offset..offset + 2].try_into().unwrap(),
    ));
    let direct = op(Op::Call1n);
    let dispatch = direct.routine_address(story.layout()).unwrap();
    let site = op(Op::CallVn).pc;
    let input = json!({"story":{"sha256":story.sha256()},"routines":[
    {"id":mul.pc,"instructions":[
        {"pc":mul.pc,"origins":[[{"variable":19}],[{"constant":13}]]},
        {"pc":sub.pc,"origins":[[{"variable":20}],[{"variable":20}]]},
        {"pc":add.pc,"origins":[[{"result":mul.pc}],[{"result":sub.pc}]]},
        {"pc":je.pc,"origins":[[{"result":add.pc}],[{"constant":31337}]]},
        {"pc":direct.pc,"call":{"targets":[dispatch]},"guards":[{"pc":je.pc,"when":true}]}]},
    {"id":selected,"instructions":[]},
    {"id":dispatch,"instructions":[{"pc":load.pc},{"pc":site,"call":{"targets":null},"origins":[[{"result":load.pc}]]}]}]});
    fs::write(&ir_path, input.to_string()).unwrap();
    let run = |rounds: &str| {
        let res = Command::new(env!("CARGO_BIN_EXE_dezorkify"))
            .arg("explore")
            .arg(&story_path)
            .arg("--references")
            .arg(&ir_path)
            .args([
                "--players",
                "1",
                "--turns",
                "0",
                "--rounds",
                rounds,
                "--json",
            ])
            .output()
            .unwrap();
        assert!(
            res.status.success(),
            "{}",
            String::from_utf8_lossy(&res.stderr)
        );
        serde_json::from_slice::<Value>(&res.stdout).unwrap()
    };
    assert_eq!(run("0")["covered"], 0);
    let found = run("1");
    assert_eq!(found["covered"], 1);
    assert_eq!(found["candidates"][site.to_string()], json!([selected]));
    let ways = found["sites"][site.to_string()].as_object().unwrap();
    let (target, way) = ways.iter().next().unwrap();
    let change = &way["changes"][0];
    let bytes: [u8; 2] = serde_json::from_value(change["new"].clone()).unwrap();
    assert_eq!(u16::from_be_bytes(bytes).wrapping_mul(13), 31337);
    let mut vm = dezorkify::Machine::new(dezorkify::Program::new(story), Default::default());
    let mut seen = dezorkify::Coverage::default();
    assert_eq!(
        vm.run(&mut seen, change["step"].as_u64().unwrap()),
        dezorkify::Stop::Budget
    );
    assert_eq!(vm.pc(), mul.pc);
    vm.poke(change["address"].as_u64().unwrap() as u32, &bytes)
        .unwrap();
    assert_eq!(vm.run(&mut seen, play::BUDGET), dezorkify::Stop::Quit);
    assert!(seen.calls().contains(&(site, target.parse().unwrap())));
    assert!(vm.take_output().text.contains("selected"));
}

fn explore_startup(story: &Story, ir: Value) -> Value {
    explore_turns(story, ir, "0")
}

fn explore_turns(story: &Story, ir: Value, turns: &str) -> Value {
    let dir = tempfile::tempdir().unwrap();
    let story_path = dir.path().join("story");
    let ir_path = dir.path().join("ir.json");
    fs::write(&story_path, story.bytes()).unwrap();
    fs::write(&ir_path, ir.to_string()).unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_dezorkify"))
        .arg("explore")
        .arg(story_path)
        .arg("--references")
        .arg(ir_path)
        .args([
            "--players",
            "1",
            "--turns",
            turns,
            "--rounds",
            "1",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    serde_json::from_slice(&run.stdout).unwrap()
}

#[test]
fn startup_receivers_follow_parent_and_local_copy() {
    let story = Story::new(play::compile("receivers", 5)).unwrap();
    let objects = story.objects().unwrap();
    let active = objects.iter().find(|o| o.name == "active").unwrap();
    let hook = &active.properties[0];
    let target = story
        .layout()
        .routine(u16::from_be_bytes(hook.data[..].try_into().unwrap()));
    let code = disassemble(&story, &[], true);
    let main = code
        .routines
        .iter()
        .find(|r| r.code.first().is_some_and(|l| l.insn.op == Op::GetParent))
        .unwrap();
    let [parent, first, via_parent, copy, second, via_copy, _] =
        main.code.iter().map(|l| l.insn.pc).collect::<Vec<_>>()[..]
    else {
        panic!("unexpected receiver fixture");
    };
    let ir = json!({"story":{"sha256":story.sha256()},"routines":[
        {"id":target,"instructions":[]},
        {"id":main.address.unwrap(),"instructions":[
            {"pc":parent,"origins":[[{"variable":16}]]},
            {"pc":first,"origins":[[{"result":parent}],[{"constant":hook.id}]]},
            {"pc":via_parent,"origins":[[{"result":first}]],"call":{"targets":null}},
            {"pc":copy,"origins":[[{"constant":1}],[{"variable":16}]]},
            {"pc":second,"origins":[[{"variable":16}],[{"constant":hook.id}]]},
            {"pc":via_copy,"origins":[[{"result":second}]],"call":{"targets":null}}
        ]}
    ]});
    let found = explore_startup(&story, ir);
    assert_eq!(found["covered"], 2);
    let globals = story.layout().globals;
    let program = dezorkify::Program::new(story);
    for (site, reader, receiver) in [
        (via_parent, parent, active.child),
        (via_copy, copy, active.id),
    ] {
        assert_eq!(
            found["property_scans"][site.to_string()],
            json!({"accepted":1,"outside_story":1,"null":1,"short":0,"unknown_routine":0})
        );
        let way = &found["sites"][site.to_string()][target.to_string()];
        assert_eq!(way["inputs"], json!([]));
        assert_eq!(way["changes"].as_array().unwrap().len(), 1);
        let change = &way["changes"][0];
        assert_eq!(change["turn"], 0);
        assert_eq!(change["address"], globals);
        assert_eq!(change["new"], json!(receiver.to_be_bytes()));
        let mut vm = dezorkify::Machine::new(program.clone(), Default::default());
        let mut seen = dezorkify::Coverage::default();
        assert_eq!(
            vm.run(&mut seen, change["step"].as_u64().unwrap()),
            dezorkify::Stop::Budget
        );
        assert_eq!(vm.pc(), reader);
        vm.poke(globals, &receiver.to_be_bytes()).unwrap();
        assert_eq!(vm.run(&mut seen, play::BUDGET), dezorkify::Stop::Quit);
        assert!(seen.calls().contains(&(site, target)));
    }
}

#[test]
fn table_argument_then_guard_then_receiver() {
    let story = Story::new(play::compile("prerequisites", 5)).unwrap();
    let code = disassemble(&story, &[], true);
    let routine = |op| {
        code.routines
            .iter()
            .find(|r| r.code.iter().any(|line| line.insn.op == op))
            .unwrap()
    };
    let main = routine(Op::Call2n);
    let call = main
        .code
        .iter()
        .find(|l| l.insn.op == Op::Call2n)
        .unwrap()
        .insn;
    let dispatch = routine(Op::Loadw);
    let check = routine(Op::TestAttr);
    let zero = check.code[0].insn.pc;
    let attr = check.code[1].insn.pc;
    let relation = check.code[2].insn.pc;
    let before = dispatch.code[0].insn.pc;
    let test = dispatch.code[1].insn.pc;
    let load = dispatch.code[2].insn;
    let table = load.operands()[0].constant().unwrap();
    let resolve = |data: &[u8]| {
        story
            .layout()
            .routine(u16::from_be_bytes(data[..2].try_into().unwrap()))
    };
    let noop = resolve(&story.bytes()[usize::from(table)..]);
    let gated = routine(Op::GetProp);
    let guard = gated.code[0].insn;
    let read = gated.code[1].insn.pc;
    let site = gated.code[2].insn.pc;
    let objects = story.objects().unwrap();
    let active = objects.iter().find(|o| o.name == "active").unwrap();
    let hook = &active.properties[0];
    let target = resolve(&hook.data);
    let guards = json!([{"pc":guard.pc,"when":true}]);
    let ir = json!({"story":{"sha256":story.sha256()},"routines":[
        {"id":main.address.unwrap(),"instructions":[
            {"pc":call.pc,"origins":[[{"constant":call.operands()[0].constant().unwrap()}],[{"variable":16}]],
             "call":{"targets":[dispatch.address.unwrap()]}}]},
        {"id":check.address.unwrap(),"instructions":[
            {"pc":zero},
            {"pc":attr,"guards":[{"pc":zero,"when":false}]},
            {"pc":relation,"guards":[{"pc":zero,"when":false},{"pc":attr,"when":true}]}]},
        {"id":dispatch.address.unwrap(),"instructions":[
            {"pc":before,"call":{"targets":[check.address.unwrap()]}},
            {"pc":test,"origins":[[{"result":before}]]},
            {"pc":load.pc,"origins":[[{"constant":table}],[{"variable":1}]]},
            {"pc":dispatch.code[3].insn.pc,"origins":[[{"result":load.pc}]],"guards":[{"pc":test,"when":true}],
             "call":{"targets":[noop,gated.address.unwrap()]}}]},
        {"id":noop,"instructions":[]},
        {"id":gated.address.unwrap(),"instructions":[
            {"pc":guard.pc,"origins":[[{"variable":17}],[{"constant":31337}]]},
            {"pc":read,"origins":[[{"variable":18}],[{"constant":hook.id}]],"guards":guards},
            {"pc":site,"origins":[[{"result":read}]],"call":{"targets":null},"guards":guards}]},
        {"id":target,"instructions":[]}
    ]});
    let found = explore_startup(&story, ir);
    let way = &found["sites"][site.to_string()][target.to_string()];
    assert_eq!(way["inputs"], json!([]), "{found}");
    let changes = way["changes"].as_array().unwrap();
    assert_eq!(changes.len(), 5);
    let globals = story.layout().globals;
    let mut vm = dezorkify::Machine::new(dezorkify::Program::new(story), Default::default());
    let mut seen = dezorkify::Coverage::default();
    for (change, (pc, address, value)) in changes.iter().zip([
        (call.pc, globals, 1),
        (attr, globals + 6, active.id),
        (relation, globals + 8, active.parent),
        (guard.pc, globals + 2, 31337),
        (read, globals + 4, active.id),
    ]) {
        assert_eq!(change["turn"], 0);
        assert_eq!(change["address"], address);
        assert_eq!(change["new"], json!(value.to_be_bytes()));
        let steps = change["step"].as_u64().unwrap() - vm.steps();
        assert_eq!(vm.run(&mut seen, steps), dezorkify::Stop::Budget);
        assert_eq!(vm.pc(), pc);
        vm.poke(address, &value.to_be_bytes()).unwrap();
    }
    assert_eq!(vm.run(&mut seen, play::BUDGET), dezorkify::Stop::Quit);
    assert!(seen.calls().contains(&(site, target)));
    assert!(vm.take_output().text.contains("handled"));
}

#[test]
fn key_comparison_supplies_input_without_memory_changes() {
    let story = Story::new(play::compile("key-guard", 5)).unwrap();
    let code = disassemble(&story, &[], true);
    let main = code
        .routines
        .iter()
        .find(|r| r.code.iter().any(|l| l.insn.op == Op::ReadChar))
        .unwrap();
    let [key, test, load, call, _] = main.code.iter().map(|l| l.insn).collect::<Vec<_>>()[..]
    else {
        panic!("unexpected key fixture")
    };
    let addr = usize::from(load.operands()[0].constant().unwrap());
    let target = story.layout().routine(u16::from_be_bytes(
        story.bytes()[addr..addr + 2].try_into().unwrap(),
    ));
    let ir = json!({"story":{"sha256":story.sha256()},"routines":[
        {"id":main.address.unwrap(),"instructions":[
            {"pc":key.pc},
            {"pc":test.pc,"origins":[[{"result":key.pc}],[{"constant":75}]]},
            {"pc":load.pc},
            {"pc":call.pc,"origins":[[{"result":load.pc}]],"call":{"targets":null},"guards":[{"pc":test.pc,"when":true}]}
        ]},{"id":target,"instructions":[]}
    ]});
    let found = explore_startup(&story, ir);
    let way = &found["sites"][call.pc.to_string()][target.to_string()];
    assert_eq!(way["inputs"], json!([{"key":75}]));
    assert_eq!(way["changes"], json!([]));
}

#[test]
fn property_and_word_index_share_a_caller_context() {
    let story = Story::new(play::compile("joint-property", 5)).unwrap();
    let code = disassemble(&story, &[], true);
    let starts = |op| {
        code.routines
            .iter()
            .find(|r| r.code.first().is_some_and(|l| l.insn.op == op))
            .unwrap()
    };
    let main = starts(Op::CallVn);
    let call = main.code[0].insn;
    let dispatch = starts(Op::GetPropAddr);
    let read = dispatch.code[0].insn.pc;
    let load = dispatch.code[1].insn.pc;
    let site = dispatch.code[2].insn.pc;
    let objects = story.objects().unwrap();
    let active = objects.iter().find(|o| o.name == "active").unwrap();
    let hook = active.properties.iter().find(|p| p.data != [0; 4]).unwrap();
    let target = story
        .layout()
        .routine(u16::from_be_bytes(hook.data[2..].try_into().unwrap()));
    let ir = json!({"story":{"sha256":story.sha256()},"routines":[
        {"id":main.address.unwrap(),"instructions":[
            {"pc":call.pc,"call":{"targets":[dispatch.address.unwrap()]},
             "origins":[[{"constant":call.operands()[0].constant().unwrap()}],[{"variable":16}],[{"variable":17}],[{"variable":18}]]}]},
        {"id":dispatch.address.unwrap(),"instructions":[
            {"pc":read,"origins":[[{"variable":1}],[{"variable":2}]]},
            {"pc":load,"origins":[[{"result":read}],[{"variable":3}]]},
            {"pc":site,"origins":[[{"result":load}]],"call":{"targets":null}}]},
        {"id":target,"instructions":[]}
    ]});
    let found = explore_startup(&story, ir);
    let way = &found["sites"][site.to_string()][target.to_string()];
    assert_eq!(way["inputs"], json!([]), "{found}");
    let changes = way["changes"].as_array().unwrap();
    assert_eq!(changes.len(), 3);
    let step = changes[0]["step"].as_u64().unwrap();
    let globals = story.layout().globals;
    let mut vm = dezorkify::Machine::new(dezorkify::Program::new(story), Default::default());
    assert_eq!(vm.run(&mut (), step), dezorkify::Stop::Budget);
    assert_eq!(vm.pc(), call.pc);
    let before = vm.snapshot();
    for mask in 0..8 {
        vm.restore(&before).unwrap();
        for (i, value) in [active.id, u16::from(hook.id), 1].into_iter().enumerate() {
            let address = globals + 2 * i as u32;
            let change = changes.iter().find(|c| c["address"] == address).unwrap();
            assert_eq!(change["turn"], 0);
            assert_eq!(change["step"], step);
            assert_eq!(change["old"], json!(vm.global(16 + i as u8).to_be_bytes()));
            assert_eq!(change["new"], json!(value.to_be_bytes()));
            if mask & (1 << i) != 0 {
                vm.poke(address, &value.to_be_bytes()).unwrap();
            }
        }
        let mut seen = dezorkify::Coverage::default();
        assert_eq!(vm.run(&mut seen, play::BUDGET), dezorkify::Stop::Quit);
        assert_eq!(seen.calls().contains(&(site, target)), mask == 7);
    }
}

#[test]
fn distinct_invocations_need_distinct_guards() {
    let story = Story::new(play::compile("context-property", 5)).unwrap();
    let code = disassemble(&story, &[], true);
    let dispatch = code
        .routines
        .iter()
        .find(|r| r.code.iter().any(|i| i.insn.op == Op::GetProp))
        .unwrap();
    let pcs: Vec<_> = dispatch.code.iter().map(|line| line.insn.pc).collect();
    let (guard, read, site) = (pcs[0], pcs[1], pcs[2]);
    let objects = story.objects().unwrap();
    let active = objects.iter().find(|o| o.name == "active").unwrap();
    let target = story.layout().routine(u16::from_be_bytes(
        active.properties[0].data[..].try_into().unwrap(),
    ));
    let ir = json!({"story":{"sha256":story.sha256()},"routines":[
        {"id":dispatch.address.unwrap(),"instructions":[
            {"pc":guard,"origins":[[{"variable":1}]]},
            {"pc":read,"origins":[[{"variable":2}],[{"constant":active.properties[0].id}]]},
            {"pc":site,"origins":[[{"result":read}]],"guards":[{"pc":guard,"when":false}],"call":{"targets":null}}]},
        {"id":target,"instructions":[]}
    ]});
    let found = explore_startup(&story, ir);
    let way = &found["sites"][site.to_string()][target.to_string()];
    let edits = way["changes"].as_array().unwrap();
    assert_eq!(edits.len(), 2);
    let mut vm = dezorkify::Machine::new(dezorkify::Program::new(story), Default::default());
    let mut seen = dezorkify::Coverage::default();
    assert_eq!(
        vm.run(&mut seen, edits[0]["step"].as_u64().unwrap()),
        dezorkify::Stop::Budget
    );
    assert!(seen.executed().any(|p| p == site));
    assert!(seen.calls().iter().all(|&(pc, _)| pc != site));
    for e in edits {
        assert_eq!(e["step"], vm.steps());
        let bytes: [u8; 2] = serde_json::from_value(e["new"].clone()).unwrap();
        vm.poke(e["address"].as_u64().unwrap() as u32, &bytes)
            .unwrap();
    }
    assert_eq!(vm.run(&mut seen, play::BUDGET), dezorkify::Stop::Quit);
    assert!(seen.calls().contains(&(site, target)));
}

#[test]
fn receiver_comes_from_a_word_written_before_input() {
    let story = Story::new(play::compile("word-history", 5)).unwrap();
    let code = disassemble(&story, &[], true);
    let main = code
        .routines
        .iter()
        .find(|r| r.code.first().is_some_and(|l| l.insn.op == Op::Storew))
        .unwrap();
    let [store, key, load, test, read, site, _] =
        main.code.iter().map(|l| l.insn.pc).collect::<Vec<_>>()[..]
    else {
        panic!("unexpected word-history fixture")
    };
    let table = main.code[0].insn.operands()[0].constant().unwrap();
    let objects = story.objects().unwrap();
    let active = objects.iter().find(|o| o.name == "active").unwrap();
    let hook = &active.properties[0];
    let target = story
        .layout()
        .routine(u16::from_be_bytes(hook.data[..].try_into().unwrap()));
    let guards = json!([{"pc":test,"when":false}]);
    let ir = json!({"story":{"sha256":story.sha256()},"routines":[
        {"id":main.address.unwrap(),"instructions":[
            {"pc":store,"origins":[[{"constant":table}],[{"constant":0}],[{"variable":16}]]},
            {"pc":key,"origins":[[{"constant":1}]]},
            {"pc":load,"origins":[[{"constant":table}],[{"constant":0}]]},
            {"pc":test,"origins":[[{"result":load}]]},
            {"pc":read,"origins":[[{"result":load}],[{"constant":hook.id}]],"guards":guards},
            {"pc":site,"origins":[[{"result":read}]],"call":{"targets":null},"guards":guards}]},
        {"id":target,"instructions":[]}
    ]});
    let found = explore_turns(&story, ir, "1");
    let way = &found["sites"][site.to_string()][target.to_string()];
    let inputs: Vec<dezorkify::Input> = serde_json::from_value(way["inputs"].clone()).unwrap();
    assert!(matches!(inputs.as_slice(), [dezorkify::Input::Key(_)]));
    let [edit] = way["changes"].as_array().unwrap().as_slice() else {
        panic!("expected one edit")
    };
    let address = story.layout().globals;
    let mut vm = dezorkify::Machine::new(dezorkify::Program::new(story), Default::default());
    assert_eq!(
        vm.run(&mut (), edit["step"].as_u64().unwrap()),
        dezorkify::Stop::Budget
    );
    assert_eq!(vm.pc(), store);
    assert_eq!(edit["turn"], 0);
    assert_eq!(edit["address"], address);
    assert_eq!(edit["old"], json!(vm.global(16).to_be_bytes()));
    assert_eq!(edit["new"], json!(active.id.to_be_bytes()));
    let before = vm.snapshot();
    for changed in [false, true] {
        vm.restore(&before).unwrap();
        if changed {
            vm.poke(address, &active.id.to_be_bytes()).unwrap();
        }
        let mut seen = dezorkify::Coverage::default();
        assert!(matches!(
            vm.run(&mut seen, play::BUDGET),
            dezorkify::Stop::Key { .. }
        ));
        vm.give(&inputs[0]).unwrap();
        assert_eq!(vm.run(&mut seen, play::BUDGET), dezorkify::Stop::Quit);
        assert!(seen.executed().any(|pc| pc == site));
        assert_eq!(seen.calls().contains(&(site, target)), changed);
    }
}

#[test]
fn saturation_replays_both_targets_and_object_predicates() {
    let story = Story::new(play::compile("saturate", 5)).unwrap();
    let code = disassemble(&story, &[], true);
    let main = code
        .routines
        .iter()
        .find(|r| r.code.iter().any(|l| l.insn.op == Op::GetProp))
        .unwrap();
    let reader = main
        .code
        .iter()
        .find(|l| l.insn.op == Op::GetProp)
        .unwrap()
        .insn
        .pc;
    let site = main
        .code
        .iter()
        .find(|l| l.insn.op == Op::CallVn)
        .unwrap()
        .insn
        .pc;
    let targets: Vec<_> = story
        .objects()
        .unwrap()
        .iter()
        .filter(|o| matches!(o.name.as_str(), "plain" | "other"))
        .map(|o| {
            story.layout().routine(u16::from_be_bytes(
                o.properties[0].data[..].try_into().unwrap(),
            ))
        })
        .collect();
    assert_eq!(targets.len(), 2);
    let ir = json!({"story":{"sha256":story.sha256()},"routines":[{"id":main.address,"instructions":[{"pc":reader},{"pc":site,"origins":[[{"result":reader}]],"call":{"targets":null}}]},{"id":targets[0],"instructions":[]},{"id":targets[1],"instructions":[]}]});
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("story");
    let refs = dir.path().join("ir.json");
    fs::write(&path, story.bytes()).unwrap();
    fs::write(&refs, ir.to_string()).unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_dezorkify"))
        .arg("explore")
        .arg(path)
        .arg("--references")
        .arg(refs)
        .arg("--saturate")
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let report: Value = serde_json::from_slice(&run.stdout).unwrap();
    for target in targets {
        assert!(
            report["edges"]
                .as_array()
                .unwrap()
                .contains(&json!([site, target]))
        );
    }
    for line in main.code.iter().filter(|l| l.insn.branch.is_some()) {
        for taken in [true, false] {
            assert!(
                report["branches"]
                    .as_array()
                    .unwrap()
                    .contains(&json!([line.insn.pc, taken]))
            );
        }
    }
}
