//! The reader of files of facts, on the example of its document.
#[path = "common/make.rs"]
mod make;
use dezorkify::{Facts, FactsError, Known, Operation, Story, Value};
use proptest::prelude::*;
use serde_json::{Value as Json, json};
use std::{process::Command, sync::LazyLock};

static STORY: LazyLock<Story> = LazyLock::new(|| Story::new(make::random_story(5, 0)).unwrap());

/// The example of the document for a story, with all of its columns.
static EXAMPLE: LazyLock<Json> = LazyLock::new(|| {
    let (_, text) = include_str!("../docs/facts.md")
        .split_once("```json")
        .unwrap();
    let text = text.split("```").next().unwrap();
    let text = text.replace("SHA256", &STORY.sha256());
    let mut example: Json = serde_json::from_str(&text).unwrap();
    let columns = example["globals"]["columns"].as_array_mut().unwrap();
    columns.resize(240, json!([0, 0]));
    example
});

fn read(file: &Json) -> Result<Facts, FactsError> {
    Facts::read(file.to_string().as_bytes(), &STORY)
}

/// The example with something else at a place.
fn with(place: &str, value: Json) -> Json {
    let mut file = EXAMPLE.clone();
    *file.pointer_mut(place).unwrap() = value;
    file
}

fn known(all: &[&Value]) -> Vec<Known> {
    all.iter().map(|value| value.known.clone()).collect()
}

fn key(o: &Operation) -> (Option<u32>, u32, u32) {
    (o.routine, o.pc, o.number)
}

fn numbers(all: &[i32]) -> Known {
    Known::Numbers(all.to_vec())
}

#[test]
fn the_example_says_what_the_document_does() {
    let facts = read(&EXAMPLE).unwrap();
    assert_eq!(facts.about.version, [1, 1]);
    assert_eq!(facts.about.story.release, 1);
    assert_eq!(facts.about.options.open, [2100]);
    assert_eq!(facts.about.assumes, ["LEGAL", "BOUNDS", "TABLES", "NEXT"]);
    assert_eq!(facts.about.without["BOUNDS"], ["LEGAL", "TABLES", "NEXT"]);
    assert!(facts.about.unknown.is_empty());
    assert_eq!(facts.pcs(), [2053, 2060, 2112, 2113]);
    assert_eq!(facts.operations().count(), 8);
    assert_eq!(facts.at(2054).count(), 0);

    let load = facts.at(2053).next().unwrap();
    assert_eq!((key(&load), load.name()), ((None, 2053, 0), "z.loadw"));
    let evens = Known::Range {
        low: 0,
        high: 510,
        step: 2,
    };
    assert_eq!(known(&load.operands()), [Known::Any, numbers(&[1, 5])]);
    assert_eq!(known(&load.results()), [evens]);
    assert_eq!(
        known(&load.from()),
        [numbers(&[1536, Known::DATA + 5]), Known::Any]
    );
    assert_eq!(load.assumes(), ["BOUNDS"]);
    let needs = |value: &Value| {
        let needs = value.needs.as_deref()?;
        Some((needs.assumptions.concat(), needs.proven))
    };
    assert_eq!(needs(load.operands()[0]), None);
    assert_eq!(needs(load.operands()[1]), Some((String::new(), true)));
    assert_eq!(needs(load.results()[0]), Some(("BOUNDS".into(), false)));
    assert!(!load.never() && load.targets().is_none() && load.needs().is_none());

    // Two routines have this instruction.
    let shared: Vec<_> = facts.at(2060).collect();
    let keys: Vec<_> = shared.iter().map(key).collect();
    assert_eq!(
        keys,
        [(None, 2060, 0), (None, 2060, 1), (Some(2112), 2060, 0)]
    );
    assert_eq!(shared[0].targets(), Some(&[2112][..]));
    assert_eq!(shared[0].needs().unwrap().assumptions, ["BOUNDS"]);
    assert!(shared[1].never() && shared[1].needs().unwrap().proven);
    let store = facts.at(2113).next().unwrap();
    assert_eq!(known(&store.apart())[1], known(&load.from())[0]);
    let [table] = store.ends() else { panic!() };
    let numbers = [table.start, table.end, table.least, table.most];
    assert_eq!(
        (table.why.as_str(), numbers),
        ("next", [1536, 1600, 1540, 2048])
    );
    assert!(load.ends().is_empty());
}

#[test]
fn a_global_is_known_from_where_it_changes() {
    let facts = read(&EXAMPLE).unwrap();
    let first = |o: Operation| o.global(16).map(|value| value.known.clone());
    let all: Vec<_> = facts.operations().map(first).collect();
    let (before, after) = (Some(numbers(&[1, 5])), Some(numbers(&[0])));
    let expected = [&before, &None, &before, &None, &after, &None, &after, &None];
    assert_eq!(all.iter().collect::<Vec<_>>(), expected);
    let start = facts.operations().next().unwrap();
    assert_eq!(start.global(255).unwrap().known, Known::Any);
    assert!(start.global(15).is_none());
    assert_eq!(start.globals().map(|(n, _)| n).collect::<Vec<_>>(), [16]);

    let mut file = EXAMPLE.clone();
    file.as_object_mut().unwrap().remove("globals");
    let facts = read(&file).unwrap();
    assert!(facts.operations().all(|o| o.global(16).is_none()));
}

#[test]
fn known_values_have_their_numbers() {
    let range = Known::Range {
        low: -3,
        high: 4,
        step: 3,
    };
    let few = numbers(&[-3, 0, 3]);
    let expected = [-3i16 as u16, 0, 3];
    for known in [&range, &few] {
        assert_eq!(known.values(), expected);
        let all: Vec<u16> = (0..=u16::MAX).filter(|&n| known.has(n)).collect();
        assert_eq!(all, [0, 3, -3i16 as u16]);
    }
    assert!(Known::Any.has(7) && Known::Any.values().len() == 1 << 16);
}

#[test]
fn what_is_not_the_format_is_refused() {
    let columns = |first: Json| {
        let mut all = vec![json!([0, 0]); 240];
        all[0] = first;
        json!(all)
    };
    for (place, value, wrong) in [
        ("/version", json!([2, 0]), "version 2.0"),
        ("/version", json!([0, 9]), "version 0.9"),
        ("/version", json!("1.0"), "no file of facts"),
        (
            "/story/sha256",
            json!("00"),
            "of another story, release 1 serial \"261227\"",
        ),
        ("/values/1", json!({"numbers": []}), "value 1"),
        ("/values/1", json!({"numbers": [5, 1]}), "value 1"),
        ("/values/1", json!({"numbers": [1, 1]}), "value 1"),
        ("/values/1", json!({"numbers": [-32769]}), "value 1"),
        ("/values/3", json!({"numbers": [131072]}), "value 3"),
        ("/values/1", json!({"numbers": [32768]}), "fact 1"),
        ("/values/2", json!({"range": [0, 32768, 1]}), "value 2"),
        ("/values/2", json!({"range": [5, 1, 1]}), "value 2"),
        ("/values/2", json!({"range": [1, 5, 0]}), "value 2"),
        (
            "/values/2",
            json!({"range": [1, 5, 1], "numbers": [1]}),
            "value 2",
        ),
        ("/values/1/needs", json!(3), "no needs 3"),
        ("/facts/1/in", json!([5]), "fact 1"),
        ("/facts/1/out", json!([5]), "fact 1"),
        ("/facts/1/out", json!([3]), "fact 1"),
        ("/facts/1/from", json!([5]), "fact 1"),
        ("/facts/3/apart", json!([5]), "fact 3"),
        ("/facts/2/needs", json!(3), "fact 2"),
        ("/facts/2/targets", json!([2113, 2112]), "fact 2"),
        ("/facts/2/needs", json!(-1), "no file of facts"),
        (
            "/facts/0",
            json!({"name": "cf.br", "other": 1}),
            "no facts.other",
        ),
        ("/values/0", json!({"other": 1}), "no values.other"),
        (
            "/routines/0/code/0",
            json!([2053]),
            "the start has wrong addresses",
        ),
        (
            "/routines/0/code/0",
            json!([]),
            "the start has wrong addresses",
        ),
        (
            "/routines/0/code/0",
            json!([2060, 0]),
            "the start has wrong addresses",
        ),
        (
            "/routines/1/code/2/0",
            json!(1 << 24),
            "routine 840 has wrong addresses",
        ),
        ("/routines/0/code/0/1", json!(5), "no such fact at 805"),
        ("/routines/1/address", json!(null), "the start is twice"),
        (
            "/globals/blocks",
            json!([0, 4, 2, 6]),
            "blocks of the globals",
        ),
        (
            "/globals/blocks",
            json!([0, 2, 4, 8]),
            "blocks of the globals",
        ),
        ("/globals/blocks", json!([]), "blocks of the globals"),
        ("/globals/columns", json!([[0, 0]]), "blocks of the globals"),
        ("/globals/columns", columns(json!([])), "global 0"),
        ("/globals/columns", columns(json!([0, 0, 1])), "global 0"),
        ("/facts/3/ends/0/end", json!(1536), "fact 3"),
        ("/globals/columns", columns(json!([1, 0])), "global 0"),
        ("/globals/columns", columns(json!([0, 0, 4, 0])), "global 0"),
        (
            "/globals/columns",
            columns(json!([0, 0, 2, 0, 1, 0])),
            "global 0",
        ),
        ("/globals/columns", columns(json!([0, 5])), "global 0"),
        ("/globals/columns", columns(json!([0, 3])), "global 0"),
    ] {
        let error = read(&with(place, value.clone())).err();
        let error = error.unwrap_or_else(|| panic!("{place} can be {value}"));
        assert!(error.to_string().contains(wrong), "{place}: {error}");
    }
}

/// What a newer version adds is named, and the rest stays as it was.
#[test]
fn a_newer_minor_version_is_read_and_its_additions_are_named() {
    let mut file = with("/version", json!([1, 7]));
    file["later"] = json!(1);
    file["story"]["later"] = json!(1);
    file["options"]["later"] = json!(1);
    file["needs"][1]["assumptions"] = json!(["BOUNDS", "LATER"]);
    file["needs"][2]["later"] = json!(1);
    file["values"][1] = json!({"bits": 3, "needs": 0});
    file["facts"][1]["later"] = json!({"most": 12});
    file["facts"][3]["ends"][0]["later"] = json!(1);
    file["routines"][0]["later"] = json!(1);
    file["globals"]["later"] = json!(1);
    let facts = read(&file).unwrap();
    let names = [
        "later",
        "story.later",
        "options.later",
        "needs.later",
        "values.bits",
        "facts.later",
        "facts.ends.later",
        "routines.later",
        "globals.later",
    ];
    assert_eq!(facts.about.unknown, names);
    let load = facts.at(2053).next().unwrap();
    assert_eq!(load.others()["later"], json!({"most": 12}));
    assert_eq!(load.operands()[1].known, Known::Any);
    let needs = load.results()[0].needs.as_deref().unwrap();
    assert_eq!(needs.assumptions, ["BOUNDS", "LATER"]);
    assert!(load.to_string().contains("later: {\"most\":12}"));
    assert_eq!(json!(load)["later"], json!({"most": 12}));
}

/// Use all that a reader gives.
fn exercise(bytes: &[u8]) {
    let Ok(facts) = Facts::read(bytes, &STORY) else {
        return;
    };
    let all: Vec<_> = facts.operations().collect();
    let again: usize = facts.pcs().iter().map(|&pc| facts.at(pc).count()).sum();
    assert_eq!(all.len(), again);
    for operation in all {
        let _ = (json!(operation), operation.to_string());
        for value in [operation.operands(), operation.results()].concat() {
            assert!(value.known.values().iter().all(|&n| value.known.has(n)));
        }
    }
}

/// The places of all numbers in a file.
fn places(file: &Json, at: String, all: &mut Vec<String>) {
    match file {
        Json::Number(_) => all.push(at),
        Json::Array(list) => {
            let parts = list.iter().enumerate();
            parts.for_each(|(n, part)| places(part, format!("{at}/{n}"), all));
        }
        Json::Object(map) => {
            let parts = map.iter();
            parts.for_each(|(name, part)| places(part, format!("{at}/{name}"), all));
        }
        _ => {}
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]
    #[test]
    fn changed_numbers(edits in prop::collection::vec((any::<prop::sample::Index>(), -2i64..9, 0u32..34), 1..4)) {
        let mut all = Vec::new();
        places(&EXAMPLE, String::new(), &mut all);
        let mut file = EXAMPLE.clone();
        for (at, small, places) in edits {
            let at = &all[at.index(all.len())];
            // Numbers near 0, and near all powers of two.
            let value = if places == 0 { small } else { (1 << places) - 3 + small };
            *file.pointer_mut(at).unwrap() = json!(value);
        }
        exercise(file.to_string().as_bytes());
    }

    #[test]
    fn changed_bytes(edits in prop::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 1..4)) {
        let mut bytes = EXAMPLE.to_string().into_bytes();
        for (at, value) in edits {
            let at = at.index(bytes.len());
            bytes[at] = value;
        }
        exercise(&bytes);
    }

    #[test]
    fn cut_short(at in any::<prop::sample::Index>()) {
        let bytes = EXAMPLE.to_string().into_bytes();
        prop_assert!(Facts::read(&bytes[..at.index(bytes.len())], &STORY).is_err());
    }
}

#[test]
fn the_command_shows_facts() {
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name);
    std::fs::write(path("story"), STORY.bytes()).unwrap();
    let run = |file: &Json, options: &[&str]| {
        std::fs::write(path("facts"), file.to_string()).unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_dezorkify"));
        command.args(["facts".into(), path("story"), path("facts")]);
        let run = command.args(options).output().unwrap();
        let text = |bytes| String::from_utf8(bytes).unwrap();
        (run.status.success(), text(run.stdout), text(run.stderr))
    };
    let (good, text, errors) = run(&EXAMPLE, &["80c", "0x841"]);
    assert!(good && errors.is_empty());
    let expected = "\
start 80c.0 z.dispatch
  in 0: 1, 5 (needs nothing)
  targets: r840 (needs BOUNDS)
  g00: 1, 5 (needs nothing)
start 80c.1 func.return
  never (needs nothing)
r840 80c.0 z.dispatch
  in 0: 1, 5 (needs nothing)
  targets: r840 (needs BOUNDS)
  g00: 0 (needs one of several assumptions)
r840 841.0 z.storew
  in 0: 0 (needs one of several assumptions)
  in 1: anything
  in 2: 1, 5 (needs nothing)
  apart 0: anything
  apart 1: 1536, data of property 5
  apart 2: anything
  table 0: 1536 to 1600 by next, or 1540 to 2048
  assumes BOUNDS, NEXT
  g00: 0 (needs one of several assumptions)
r840 841.1 func.return
  never (needs nothing)
";
    assert_eq!(text, expected);
    let (good, text, _) = run(&EXAMPLE, &["805", "--json"]);
    let found: Json = serde_json::from_str(&text).unwrap();
    assert!(good && found[1]["name"] == "cf.br");
    let range =
        json!([{"range": [0, 510, 2], "needs": {"assumptions": ["BOUNDS"], "proven": false}}]);
    assert_eq!(found[0]["out"], range);
    assert_eq!(found[0]["globals"]["16"]["numbers"], json!([1, 5]));

    let (good, text, _) = run(&EXAMPLE, &[]);
    assert!(good && text.starts_with("facts 1.1 by dezorkify 0.3.0\nrelease 1 "));
    assert!(text.contains("\nnothing assumed of 834\n"));
    assert!(text.ends_with("\nwithout TABLES assumes LEGAL, BOUNDS, NEXT\n"));
    let (good, text, _) = run(&EXAMPLE, &["--json"]);
    let about: Json = serde_json::from_str(&text).unwrap();
    assert!(good && about["story"] == EXAMPLE["story"]);

    let mut newer = with("/version", json!([1, 6]));
    newer["later"] = json!(1);
    let (good, _, errors) = run(&newer, &[]);
    assert!(good && errors.contains("does not know later of the facts"));
    let (good, _, errors) = run(&EXAMPLE, &["806"]);
    assert!(!good && errors.contains("no facts at 806"));
    let (good, _, errors) = run(&with("/story/sha256", json!("")), &[]);
    assert!(!good && errors.contains("another story"));
}

#[test]
fn attempted_fetch_outside_the_image_must_be_a_single_stop() {
    let mut file = EXAMPLE.clone();
    let facts = file["facts"].as_array_mut().unwrap();
    let stop = facts.len();
    facts.push(json!({"name":"z.stop"}));
    let pc = STORY.bytes().len();
    let code = file["routines"][0]["code"].as_array_mut().unwrap();
    let row = code.len();
    code.push(json!([pc, stop]));
    read(&file).unwrap();
    for invalid in [json!([pc, 0]), json!([pc, stop, 0]), json!([pc, stop + 1])] {
        file["routines"][0]["code"][row] = invalid;
        assert!(read(&file).is_err());
    }
}

#[test]
fn evidence_identifies_a_word_and_a_live_read() {
    let mut file = EXAMPLE.clone();
    file["version"] = json!([1, 2]);
    let word = u16::from_be_bytes(STORY.bytes()[64..66].try_into().unwrap());
    file["roles"] = json!([{"address":64,"word":word,"role":"routine","needs":1,
        "sources":[{"pc":2053,"ordinal":0,"name":"z.loadw"}]}]);
    let facts = read(&file).unwrap();
    let (site, needs) = facts.initializers().next().unwrap();
    assert_eq!(site.role, dezorkify::Role::Routine);
    assert_eq!(needs.unwrap().assumptions, ["BOUNDS"]);
    assert!(site.reasons.is_empty() && site.sources[0].span.is_none());
    file["roles"][0]["reasons"] = json!([]);
    file["roles"][0]["sources"][0]["span"] = json!({"low":62,"high":66,"step":2,"width":2});
    assert!(read(&file).is_ok());
    for (field, bad) in [
        ("/reasons", json!(["overlap"])),
        ("/sources/0/span/low", json!(65)),
        ("/sources/0/span/high", json!(63)),
        ("/sources/0/span/width", json!(1)),
        ("/sources/0/span/step", json!(3)),
        ("/sources/0/span/step", json!(0)),
        ("/address", json!(u32::MAX)),
        ("/word", json!(word ^ 1)),
        ("/needs", json!(3)),
        ("/sources", json!([])),
        ("/sources/0/name", json!("z.get")),
        ("/sources/0/pc", json!(2060)),
        ("/sources/0/ordinal", json!(1)),
    ] {
        let mut broken = file.clone();
        *broken["roles"][0].pointer_mut(field).unwrap() = bad;
        assert!(
            matches!(read(&broken), Err(FactsError::Damaged(_))),
            "{field}"
        );
    }
    let duplicate = file["roles"][0].clone();
    file["roles"].as_array_mut().unwrap().push(duplicate);
    assert!(read(&file).is_err());
}

#[test]
fn an_origin_uses_the_operation_order_of_its_own_routine() {
    let mut file = EXAMPLE.clone();
    file["version"] = json!([1, 2]);
    // Both routines have an operation at this PC. Only the start has a second.
    file["routines"][0]["code"][1] = json!([2060, 2, 1]);
    let word = u16::from_be_bytes(STORY.bytes()[64..66].try_into().unwrap());
    file["roles"] = json!([{"address":64,"word":word,"role":"table",
        "sources":[{"pc":2060,"ordinal":1,"name":"z.loadw"}]}]);
    assert!(read(&file).is_ok());
    file["roles"][0]["sources"][0]["routine"] = json!(2112);
    assert!(matches!(read(&file), Err(FactsError::Damaged(_))));
}

#[test]
fn source_frames_bind_inputs_to_earlier_producers() {
    let mut file = with("/version", json!([1, 4]));
    let r = &mut file["routines"][0];
    r["flow"] = json!([[100, 100, 101], [101, 100]]);
    r["frame"] = json!([
        [100, 0, false, false, 0, 0, [], false, false, []],
        [101, 0, true, false, 1, 0, [100], false, false, []]
    ]);
    read(&file).unwrap();
    for (field, value) in [
        ("checked", json!(8)),
        ("checked_loads", json!([[100, 128, 3]])),
        (
            "frame",
            json!([
                [100, 0, false, false, 0, 0, [], false, false, []],
                [101, 0, true, false, 1, 0, [101], false, false, []]
            ]),
        ),
        (
            "frame",
            json!([
                [100, 0, false, false, 0, 0, [], false, false, []],
                [100, 0, true, false, 0, 0, [], false, false, []]
            ]),
        ),
    ] {
        let mut invalid = file.clone();
        invalid["routines"][0][field] = value;
        assert!(matches!(read(&invalid), Err(FactsError::Damaged(_))));
    }
}

#[test]
fn first_address_is_separate_from_all_visits() {
    let mut file = with("/version", json!([1, 5]));
    let index = file["facts"]
        .as_array()
        .unwrap()
        .iter()
        .position(|fact| fact["name"] == "z.loadw")
        .unwrap();
    file["facts"][index]["start_address"] = json!(65534);
    let facts = read(&file).unwrap();
    let load = facts.at(2053).next().unwrap();
    assert_eq!(load.start_address(), Some(65534));
    assert_eq!(known(&load.operands())[0], Known::Any);
    assert_eq!(serde_json::to_value(load).unwrap()["start_address"], 65534);
    file["facts"][index]["start_address"] = json!(65535);
    assert!(read(&file).is_err());
}

#[test]
fn table_indices_include_wrapping_aliases_and_only_whole_cells() {
    let mut file = EXAMPLE.clone();
    for (name, width) in [
        ("z.loadw", 2),
        ("z.storeb", 1),
        ("z.storew", 2),
        ("z.loadb", 1),
    ] {
        file["facts"][3]["name"] = json!(name);
        let facts = read(&file).unwrap();
        let access = facts.at(2113).next().unwrap();
        assert_eq!(facts.at(2053).next().unwrap().table_indices(0), None);
        for base in [0u16, 1536, 1537, 1599, u16::MAX] {
            let allowed = access.table_indices(base).unwrap();
            let indices = allowed.into_iter().flatten();
            let expected = (0..65536u32).filter(|i| {
                let address = (u32::from(base) + i * width) & 65535;
                1536 <= address && address + width <= 1600
            });
            assert!(indices.eq(expected), "{name} at {base}");
        }
    }
}
