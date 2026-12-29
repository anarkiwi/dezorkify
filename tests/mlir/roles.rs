//! End-to-end word provenance through the registered recovery pipeline.
use super::{make, mlir_opt, output, play, room_for_code};
use dezorkify::{Facts, Role, Story, disassemble, lift};
use std::fs;

fn recover(bytes: Vec<u8>, options: &str) -> Facts {
    let story = Story::new(bytes).unwrap();
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let path = dir.path().join("story.mlir");
    let facts = dir.path().join("facts.json");
    lift(
        &story,
        &disassemble(&story, &[], true),
        &mut fs::File::create(&path).unwrap(),
    )
    .unwrap();
    output(
        mlir_opt()
            .arg(format!(
                "--pass-pipeline=builtin.module(z-recover{{facts={} {options}}})",
                facts.display()
            ))
            .arg(path)
            .args(["-o", "/dev/null"]),
    );
    Facts::read(&fs::read(facts).unwrap(), &story).unwrap()
}

#[test]
fn dispatch_and_rulebook_origins() {
    let mut bytes = play::compile("rules", 5);
    let global = usize::from(u16::from_be_bytes([bytes[12], bytes[13]]));
    let base = u16::from_be_bytes([bytes[global], bytes[global + 1]]);
    bytes[global..global + 2].copy_from_slice(&(base + 1).to_be_bytes());
    let facts = recover(bytes, "basis=true");
    let mut tables = vec![];
    let mut routines = vec![];
    for (init, why) in facts.initializers() {
        assert!(![0, u16::MAX].contains(&init.word));
        assert!(init.sources.iter().all(|s| s.name == "z.loadw"));
        match init.role {
            Role::Table => tables.push(init.address),
            Role::Routine => routines.push(init.address),
            _ => panic!("{init:?}"),
        }
        assert!(why.is_some());
    }
    assert_eq!(tables, [base, base + 2, base + 4].map(u32::from));
    assert_eq!(routines.len(), 5);
}

// loadw TABLES 0 -> l1; call_2s identity l1 -> l2; print_paddr l2.
fn packed_print(extra: &[u8]) -> Facts {
    let mut bytes = room_for_code();
    bytes[make::TABLES..][..2].copy_from_slice(&make::called(5).to_be_bytes());
    let [a, b] = (make::TABLES as u16).to_be_bytes();
    let [h, l] = make::called(5).to_be_bytes();
    let mut code = vec![0xcf, 0x1f, a, b, 0, 1, 0xd9, 0x2f, h, l, 1, 2, 0xad, 2];
    code.extend_from_slice(extra);
    code.push(0xb0);
    bytes[make::SINGLE + 1..][..code.len()].copy_from_slice(&code);
    bytes[make::CALLED + 1..][..2].copy_from_slice(&[0xab, 1]);
    recover(bytes, "assume=FOUND basis=false")
}

#[test]
fn a_returned_argument_retains_its_provenance() {
    let facts = packed_print(&[]);
    let (init, why) = facts.initializers().next().unwrap();
    assert_eq!(init.address, make::TABLES as u32);
    assert_eq!(init.role, Role::Text);
    assert!(why.unwrap().proven);
    assert_eq!(init.sources[0].pc, (make::SINGLE + 1) as u32);
    assert_eq!(init.sources[0].demand, Some(2));
    assert!(init.reasons.is_empty());
    let span = init.sources[0].span.as_ref().unwrap();
    assert_eq!(
        (span.low, span.high, span.width),
        (init.address, init.address, 2)
    );
}

#[test]
fn a_mixed_use_or_overlapping_store_blocks_relocation() {
    let [a, b] = (make::TABLES as u16).to_be_bytes();
    // print_num l1, or storeb TABLES 1 0.
    for (extra, reason) in [
        (&[0xe6, 0xbf, 1][..], "numeric"),
        (&[0xe2, 0x17, a, b, 1, 0], "blocked"),
    ] {
        let facts = packed_print(extra);
        let (init, _) = facts.initializers().next().unwrap();
        assert_eq!(init.role, Role::Conflict);
        assert!(init.reasons.iter().any(|value| value == reason), "{init:?}");
    }
}

#[test]
fn a_global_can_store_a_recursive_dispatch_target() {
    let facts = recover(make::main_that_calls_itself(5), "");
    let (init, _) = facts.initializers().next().unwrap();
    assert_eq!(init.address, (make::GLOBALS + 12) as u32);
    assert_eq!(init.word, (make::CODE / 4) as u16);
    assert_eq!(init.sources[0].name, "z.get");
    assert_eq!(init.role, Role::Routine);
}

#[test]
fn only_a_copy_that_reaches_the_word_blocks_it() {
    for (offset, expected) in [(1, Role::Conflict), (2, Role::Text)] {
        let [a, b] = ((make::TABLES + offset) as u16).to_be_bytes();
        // copy_table address 0 1 clears a single byte.
        let facts = packed_print(&[0xfd, 0x17, a, b, 0, 1]);
        assert_eq!(facts.initializers().next().unwrap().0.role, expected);
    }
}

#[test]
fn scan_fields_block_only_the_bytes_read() {
    // scan_table 0 address 1 form -> sp, both branches fall through.
    for (distance, form, expected) in [
        (1, 0x82, Role::Conflict),
        (1, 0x01, Role::Text),
        (2, 0x82, Role::Text),
    ] {
        let [a, b] = ((make::TABLES - distance) as u16).to_be_bytes();
        let facts = packed_print(&[0xf7, 0x45, 0, a, b, 1, form, 0, 0xc2]);
        assert_eq!(facts.initializers().next().unwrap().0.role, expected);
    }
}

#[test]
fn distinct_address_uses_and_shifted_reads_have_separate_witnesses() {
    // loadw l1 0 -> l3, using the packed string argument as a table.
    let mixed = packed_print(&[0x6f, 1, 0, 3]);
    let (init, _) = mixed.initializers().next().unwrap();
    assert_eq!(init.role, Role::Conflict);
    assert_eq!(init.sources[0].demand, Some(2 | 4));
    assert_eq!(init.reasons, ["blocked", "mixed_roles"]);

    // loadw TABLES+1 0 -> l3; print_paddr l3.
    let [a, b] = ((make::TABLES + 1) as u16).to_be_bytes();
    let shifted = packed_print(&[0xcf, 0x1f, a, b, 0, 3, 0xad, 3]);
    let mut sites = vec![];
    for (init, _) in shifted.initializers() {
        assert_eq!(init.role, Role::Conflict);
        assert_eq!(init.reasons, ["overlap"]);
        sites.push(init.address);
    }
    assert_eq!(sites, [make::TABLES as u32, (make::TABLES + 1) as u32]);
}
