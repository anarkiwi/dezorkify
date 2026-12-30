//! Frame-sharing jumps and address-sensitive Inform runtime operations.
#[path = "common/make.rs"]
mod make;
#[path = "common/world.rs"]
mod world;
#[path = "common/zap.rs"]
mod zap;
use dezorkify::{Story, disassemble, zil};
use std::fs;

fn game(code: &str) -> world::World<'static> {
    world::World {
        version: 5,
        code: code.into(),
        texts: vec![],
        objects: vec![(0, vec![])],
        words: vec![("key", vec![0; 3])],
    }
}

fn recover(bytes: Vec<u8>) -> String {
    let story = Story::new(bytes).unwrap();
    zil(&story, &disassemble(&story, &[], true)).unwrap()
}

fn rebuild(source: &str) -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("test.zil"), source).unwrap();
    zap::tool("zilf", &["test.zil"], dir.path());
    fs::read(dir.path().join("test.z5")).unwrap()
}

#[test]
fn jump_keeps_the_callers_frame() {
    let story = game(
        "go(0)
        call_2s @left 17 -> sp
        print_num sp
        call_2s @right 49 -> sp
        print_num sp
        quit
        left(1)
        tail:
        add l1 1 -> sp
        ret_popped
        right(1)
        jump left.tail",
    );
    let original = story.story();
    let expected = zap::play(&original, "");
    assert_eq!(expected, "1850");
    let source = recover(original);
    assert_eq!(zap::play(&rebuild(&source), ""), expected);
}

#[test]
fn invalid_unexecuted_target_is_not_a_routine() {
    let mut bytes = game(
        "go(0)
        jz g16 ?done
        call_2n 320 17
        done:
        quit",
    )
    .story();
    bytes[1280] = 0;
    bytes[1281] = 0xbe;
    bytes[1282] = 0xff;
    let source = recover(bytes);
    assert!(source.contains("<APPLY 320 17>"));
    assert!(!source.contains("<ROUTINE R500"));
    assert_eq!(zap::play(&rebuild(&source), ""), "");
}

#[test]
fn region_uses_relocated_pool_start() {
    let mut story = game(
        "go(0)
        call_2s @region @second -> sp
        print_num sp
        call_2s @region @first -> sp
        print_num sp
        quit
        region(1)
        call_vs @compare l1 @first -> sp
        jl sp 0 ?lower
        ret 3
        lower:
        call_vs @compare l1 @go -> sp
        jl sp 0 ?rfalse
        ret 2
        compare(2)
        sub l1 l2 -> sp
        ret_popped",
    );
    story.texts = vec![("first", "zebra"), ("second", "apple")];
    let original = story.story();
    assert_eq!(zap::play(&original, ""), "33");
    let source = recover(original);
    assert!(source.contains(".L1 \"\""), "{source}");
    assert_eq!(zap::play(&rebuild(&source), ""), "33");
}

#[test]
fn region_follows_promoted_results_and_checks_both_paths() {
    let code = "go(0)
        call_2s @region @first -> sp
        print_num sp
        quit
        region(2)
        call_vs @compare l1 @first -> l2
        jl l2 0 ?lower
        ret 3
        lower:
        call_vs @compare l1 @go -> l2
        jl l2 0 ?rfalse
        ret 2
        compare(2)
        sub l1 l2 -> sp
        ret_popped";
    let classify = |src: &str| {
        let mut story = game(src);
        story.texts = vec![("first", "zebra")];
        recover(story.story())
    };
    assert!(classify(code).contains(".L1 \"\""));
    for (from, to) in [
        ("?lower", "?~lower"),
        ("l1 @go", "l2 @go"),
        ("l1 @go", "l1 @compare"),
        ("ret 2", "ret 1"),
        ("lower:", "lower:\n        call_1n @effect"),
        ("ret 3", "print_num l1\n        ret 3"),
    ] {
        let source = classify(&format!("{}\neffect(0)\nrtrue", code.replace(from, to)));
        assert!(!source.contains(".L1 \"\""), "{source}");
    }
}

#[test]
fn entry_can_be_called_with_surplus_arguments() {
    let original = game(
        "go(0)
        jz g16 ?start
        print_num g16
        rtrue
        start:
        add 4 5 -> g16
        call_2n @go 17
        quit",
    )
    .story();
    assert_eq!(zap::play(&original, ""), "9");
    let source = recover(original);
    assert_eq!(zap::play(&rebuild(&source), ""), "9");
}

#[test]
fn branch_on_a_table_backed_global() {
    let mut world = game(
        "go(0)
        get_child 1 -> g255 ?child
        quit
        child:
        print_num g255
        quit",
    );
    world.objects.push((1, vec![]));
    let original = world.story();
    assert_eq!(zap::play(&original, ""), "2");
    assert_eq!(zap::play(&rebuild(&recover(original)), ""), "2");
}

#[test]
fn omitted_input_device_and_cursor_column() {
    let ops = [
        0xf6, 0xff, 16, // READ_CHAR -> G0
        0xef, 0x7f, 2, // SET_CURSOR 2
        0xed, 0x57, 1, 2, 3, // ERASE_WINDOW 1 2 3
        0xeb, 0x5f, 1, 10, // SET_WINDOW 1 10
        0xef, 0x57, 1, 1, 1, // SET_CURSOR 1 1 1
        0xf6, 0x55, 1, 0, 0, 0, 17, // READ_CHAR 1 0 0 0 -> G1
    ];
    let world = game(&format!(
        "go(0)\njz g16 ?done\ninput:\n{}done:\nquit",
        "rtrue\n".repeat(ops.len())
    ));
    let mut bytes = world.story();
    let start = world.address("go.input") as usize;
    bytes[start..start + ops.len()].copy_from_slice(&ops);
    let source = recover(bytes);
    assert!(source.contains("<INPUT 1>"));
    assert!(source.contains("<CURSET 2 0>"));
    assert!(source.contains("<CLEAR 1>"));
    assert!(source.contains("<SCREEN 1>"));
    assert!(source.contains("<CURSET 1 1>"));
    assert!(source.contains("<INPUT 1 0 0>"));
    assert_eq!(zap::play(&rebuild(&source), ""), "");
}

#[test]
fn discard_only_dead_call_results() {
    for (tail, expected, retained) in [
        ("print_num 7", "37", false),
        ("jz g16 ?skip\nprint_num 7\nskip:\nprint_num sp", "39", true),
    ] {
        let original = game(&format!(
            "go(0)
            call_1s @effect -> sp
            {tail}
            quit
            effect(0)
            print_num 3
            ret 9"
        ))
        .story();
        assert_eq!(zap::play(&original, ""), expected);
        let source = recover(original);
        assert_eq!(source.contains("<PUSH <R"), retained, "{source}");
        assert_eq!(zap::play(&rebuild(&source), ""), expected);
    }
}

#[test]
fn equivalent_operands_preserve_effects_and_stack_consumption() {
    let original = game(
        "go(0)
        call_2s @eval 17 -> sp
        print_num sp
        quit
        eval(2)
        add l1 0 -> l2
        and l1 l2 -> sp
        mul 1 sp -> sp
        push l1
        or sp sp -> sp
        ret_popped",
    )
    .story();
    assert_eq!(zap::play(&original, ""), "17");
    let source = recover(original);
    assert!(
        !source.contains("<+ ") && !source.contains("<* ") && !source.contains("<BAND "),
        "{source}"
    );
    assert_eq!(zap::play(&rebuild(&source), ""), "17");
}

#[test]
fn conditional_values_flow_into_expressions_in_branch_order() {
    for (test, expected) in [("?zero", "27"), ("?~zero", "72")] {
        let story = game(&format!(
            "go(0)
            call_2s @choose 0 -> sp
            print_num sp
            call_2s @choose 1 -> sp
            print_num sp
            quit
            choose(1)
            jz l1 {test}
            push 6
            jump end
            zero:
            push 1
            end:
            add 1 sp -> sp
            ret_popped"
        ))
        .story();
        assert_eq!(zap::play(&story, ""), expected);
        let source = recover(story);
        assert!(
            source.contains("<+ 1 <COND") && !source.contains("<PUSH "),
            "{source}"
        );
        assert_eq!(zap::play(&rebuild(&source), ""), expected);
    }
}

#[test]
fn object_tests_retain_only_results_with_later_consumers() {
    for (after, retain) in [("print_num 3", false), ("print_num sp", true)] {
        let mut story = game(&format!(
            "go(0)
            get_child 1 -> sp ?found
            print_num 9
            quit
            found:
            {after}
            quit"
        ));
        story.objects.push((1, vec![]));
        let bytes = story.story();
        let expected = zap::play(&bytes, "");
        let source = recover(bytes);
        assert_eq!(source.contains("<PUSH <FIRST?"), retain, "{source}");
        assert_eq!(zap::play(&rebuild(&source), ""), expected);
    }
}

#[test]
fn fallthrough_object_tests_push_one_word_each() {
    let mut story = game(
        "go(0)
        call_1n @list
        quit
        list(0)
        push 9
        push 17
        get_child 1 -> sp ?child
        child:
        call_vn @pair sp sp
        push 42
        get_sibling 2 -> sp ?~sibling
        sibling:
        call_vn @pair sp sp
        print_num sp
        rtrue
        pair(2)
        print_num l1
        print_num l2
        rtrue",
    );
    story.objects.push((1, vec![]));
    let original = story.story();
    let expected = zap::play(&original, "");
    assert_eq!(expected, "2170429");
    assert_eq!(zap::play(&rebuild(&recover(original)), ""), expected);
}

#[test]
fn discarded_random_still_advances_the_generator() {
    let original = game(
        "go(0)
        random 65529 -> sp
        random 100 -> sp
        print_num sp
        quit",
    )
    .story();
    let source = recover(original.clone());
    assert_eq!(source.matches("<RANDOM ").count(), 2, "{source}");
    assert!(!source.contains("<PUSH <RANDOM"), "{source}");
    assert_eq!(zap::play(&rebuild(&source), ""), zap::play(&original, ""));
}

#[test]
fn terminal_ladder_short_circuits_effectful_tests() {
    let original = game(
        "go(0)
        call_2s @choose 0 -> sp
        print_num sp
        call_2s @choose 1 -> sp
        print_num sp
        call_2s @choose 2 -> sp
        print_num sp
        quit
        choose(1)
        call_vs @mark 4 l1 -> sp
        jz sp ?rfalse
        call_vs @mark 5 l1 -> sp
        je sp 1 ?rtrue
        ret 7
        mark(2)
        print_num l1
        ret l2",
    )
    .story();
    let expected = zap::play(&original, "");
    assert_eq!(expected, "40451457");
    let source = recover(original);
    assert_eq!(source.matches("<COND ").count(), 1, "{source}");
    assert_eq!(zap::play(&rebuild(&source), ""), expected);
}

#[test]
fn falling_arm_reaches_shared_work_after_the_guard() {
    let original = game(
        "go(0)
        call_2s @choose 0 -> sp
        print_num sp
        call_2s @choose 1 -> sp
        print_num sp
        call_2s @choose 2 -> sp
        print_num sp
        quit
        choose(1)
        je l1 2 ?continue
        jz l1 ?fall
        print_num 3
        ret 4
        fall:
        print_num 5
        continue:
        print_num 6
        ret 7",
    )
    .story();
    let expected = zap::play(&original, "");
    assert_eq!(expected, "5673467");
    assert_eq!(zap::play(&rebuild(&recover(original)), ""), expected);
}
