//! The objects of a machine and of its snapshots, in the smallest object table of each form.
use dezorkify::{Config, InputError, Job, Machine, Objects, Program, Stop, Story, run_batch};
use std::sync::Arc;

const TABLE: usize = 0x80;

/// The address of the entry of an object and the bytes of an entry.
fn entry(version: u8, id: usize) -> (usize, usize) {
    let (defaults, size) = if version <= 3 { (62, 9) } else { (126, 14) };
    (TABLE + defaults + (id - 1) * size, size)
}

/// Three objects. The first is "abc" with the properties 5 and 2, and the last has its table in
/// static memory.
fn program(version: u8, code: &[u8]) -> Arc<Program> {
    let mut story = vec![0; 0x500];
    let first = entry(version, 4).0;
    let head = |id: u8, size: u8| (size - 1) << if version <= 3 { 5 } else { 6 } | id;
    let word = |n: usize| (n as u16).to_be_bytes();
    let parts: [(usize, &[u8]); 13] = [
        (0, &[version]),
        (0x04, &word(0x400)),
        (0x06, &word(0x40)),
        (0x08, &word(0x4f0)),
        (0x0a, &word(TABLE)),
        (0x0c, &word(0x200)),
        (0x0e, &word(0x400)),
        (0x40, code),
        (first, &[1, 0x98, 0xe8, head(5, 2), 3, 4, head(2, 1), 9, 0]),
        (0x480, &[0, head(5, 1), 7, 0]),
        (entry(version, 2).0 - 2, &word(first)),
        (entry(version, 3).0 - 2, &word(0x1f0)),
        (entry(version, 4).0 - 2, &word(0x480)),
    ];
    for (at, bytes) in parts {
        story[at..at + bytes.len()].copy_from_slice(bytes);
    }
    Program::new(Story::new(story).unwrap())
}

fn links(objects: &Objects) -> Vec<[u16; 3]> {
    let link = |id| [objects.parent(id), objects.sibling(id), objects.child(id)];
    (0..=4).map(link).collect()
}

#[test]
fn objects_are_those_of_the_state() {
    for version in [1, 2, 3, 5] {
        let [high, low] = (entry(version, 4).0 as u16 + 2).to_be_bytes();
        // insert_obj 1 2; insert_obj 3 2; set_attr 1 9; put_prop 1 5 0x77; storeb the name; quit
        let mut code = vec![0xce, 0x5f, 1, 2, 0xce, 0x5f, 3, 2, 0xcb, 0x5f, 1, 9];
        code.extend([0xe3, 0x57, 1, 5, 0x77, 0xe2, 0x17, high, low, 0, 0xe9, 0xba]);
        let program = program(version, &code);
        let mut m = Machine::new(program.clone(), Config::default());
        let start = m.snapshot();
        assert_eq!(m.run(&mut (), 100), Stop::Quit);
        let end = m.snapshot();
        let flags = if version <= 3 { 4 } else { 6 };

        let old = start.objects(&program).unwrap();
        assert_eq!(links(&old), [[0; 3]; 5]);
        assert_eq!((old.count(), old.name(1).as_str()), (3, "abc"));
        assert_eq!(old.attributes(1), vec![0; flags]);
        assert_eq!(old.property(1, 5), Some(&[3, 4][..]));
        let all: Vec<_> = (1..=3).map(|id| old.get(id).unwrap()).collect();
        assert_eq!(all, program.story().objects().unwrap());

        for new in [m.objects(), end.objects(&program).unwrap()] {
            let expected = [[0; 3], [2, 0, 0], [0, 0, 3], [2, 1, 0], [0; 3]];
            assert_eq!(links(&new), expected);
            assert_eq!(new.name(1), "abd");
            let mut attributes = vec![0; flags];
            attributes[1] = 0x40;
            assert_eq!(new.attributes(1), attributes);
            assert!(new.attribute(1, 9) && !new.attribute(1, 8) && !new.attribute(1, 1000));
            assert_eq!(new.property(1, 5), Some(&[0, 0x77][..]));
            assert_eq!(new.property(1, 2), Some(&[9][..]));
            assert_eq!(new.property(3, 5), Some(&[7][..]));
            for (id, number) in [(1, 0), (1, 1), (1, 3), (1, 6), (2, 5)] {
                assert_eq!(new.property(id, number), None);
            }
            for id in [0, 4, u16::MAX] {
                assert_eq!((new.parent(id), new.name(id).as_str()), (0, ""));
                assert!(new.attributes(id).is_empty() && !new.attribute(id, 0));
                assert!(new.property(id, 5).is_none() && new.get(id).is_none());
            }
        }
    }
}

#[test]
fn tables_that_are_overwritten_have_nothing() {
    for version in [1, 2, 3, 5] {
        let program = program(version, &[0xba]);
        let mut m = Machine::new(program, Config::default());
        let (at, size) = entry(version, 1);
        m.poke((at + size - 2) as u32, &[0xff, 0xff]).unwrap();
        m.poke(at as u32, &[0x80]).unwrap();
        let objects = m.objects();
        assert_eq!((objects.count(), objects.name(1).as_str()), (3, ""));
        assert!(objects.property(1, 5).is_none() && objects.get(1).is_none());
        assert!(objects.attribute(1, 0) && objects.get(3).is_some());
    }
}

#[test]
fn snapshots_refuse_the_program_of_another_story() {
    let [one, other] = [3, 5].map(|version| program(version, &[0xba]));
    let state = Machine::new(one, Config::default()).snapshot();
    assert_eq!(state.objects(&other).err(), Some(InputError::Story));
}

#[test]
fn draws_are_those_with_a_positive_range() {
    // random 9 twice; random -5; quit
    let code = [
        0xe7, 0x7f, 9, 16, 0xe7, 0x7f, 9, 16, 0xe7, 0x3f, 0xff, 0xfb, 16, 0xba,
    ];
    let program = program(5, &code);
    let mut m = Machine::new(program.clone(), Config::default());
    let start = m.snapshot();
    assert_eq!((m.run(&mut (), 1), m.draws()), (Stop::Budget, 1));
    m.run(&mut (), 100);
    m.restore(&start).unwrap();
    assert_eq!((m.draws(), m.steps()), (2, 4));
    let jobs = [Job::new(&start), Job::new(&start)];
    for outcome in run_batch::<()>(&program, &Config::default(), &jobs, 100) {
        assert_eq!(outcome.unwrap().draws, 2);
    }
}

#[test]
fn duplicate_property_does_not_hide_lower_numbers() {
    let mut bytes = program(3, &[0xba]).story().bytes().to_vec();
    let at = entry(3, 4).0 + 6;
    bytes[at..at + 5].copy_from_slice(&[5, 7, 2, 9, 0]);
    let story = Story::new(bytes).unwrap();
    let properties = &story.objects().unwrap()[0].properties;
    assert_eq!(properties.len(), 2);
    assert_eq!(properties[0].data, [3, 4]);
    assert_eq!(properties[1].data, [9]);
}
