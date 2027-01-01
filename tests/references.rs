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

#[test]
fn startup_receivers_follow_parent_and_local_copy() {
    let dir = tempfile::tempdir().unwrap();
    let story_path = dir.path().join("story");
    let ir_path = dir.path().join("ir.json");
    let story = Story::new(play::compile("receivers", 5)).unwrap();
    fs::write(&story_path, story.bytes()).unwrap();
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
    fs::write(&ir_path, ir.to_string()).unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_dezorkify"))
        .arg("explore")
        .arg(story_path)
        .arg("--references")
        .arg(ir_path)
        .args(["--players", "1", "--turns", "0", "--rounds", "1", "--json"])
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let found: Value = serde_json::from_slice(&run.stdout).unwrap();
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
