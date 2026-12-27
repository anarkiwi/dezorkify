//! Stories of objects, words and routines that are written as text.
#![allow(dead_code)]
use super::make::forms;
use std::collections::BTreeMap;

const GLOBALS: usize = 0x40;
const OBJECTS: usize = 0x220;
/// Where a line and its words go.
pub const LINE: usize = 0xa00;
pub const PARSE: usize = 0xa80;
const STATIC: usize = 0xb00;
const CODE: usize = 0x1000;

/// Names stand for packed addresses of texts and routines.
///
/// * A routine is `name(LOCALS)`, or `name(LOCALS VALUE)` if its first local starts with a value, with a line for each instruction after it. An operand is a number,
///   `sp`, `l1`, `g16`, a name with `@`, or for `jump` a label. `-> VARIABLE` stores, and `?LABEL`
///   or `?~LABEL` branches, also to `rtrue` and `rfalse`. `LABEL:` stands on a line of its own. The
///   story starts with the first routine, which has no locals.
/// * The data of a property are bytes, and names with `@` or numbers with `=` for words.
#[derive(Clone)]
pub struct World<'a> {
    pub version: u8,
    pub code: String,
    pub texts: Vec<(&'a str, &'a str)>,
    /// The parent and the properties of each object, numbers falling. The first object is 1.
    pub objects: Vec<(u8, Vec<(u8, String)>)>,
    /// In the order of the alphabet, with at most 6 letters.
    pub words: Vec<(&'a str, Vec<u8>)>,
}

type Names = BTreeMap<String, usize>;

/// The letters of a text in words, of at least a size, of which the last has the bit of the end.
fn letters(text: &str, least: usize) -> Vec<u8> {
    let letter = |c: char| {
        if c == ' ' {
            0
        } else {
            c as u16 - 'a' as u16 + 6
        }
    };
    let mut all: Vec<u16> = text.chars().map(letter).collect();
    all.resize(all.len().max(least).next_multiple_of(3), 5);
    let mut words: Vec<u16> = all
        .chunks(3)
        .map(|c| c[0] << 10 | c[1] << 5 | c[2])
        .collect();
    *words.last_mut().unwrap() |= 0x8000;
    words.into_iter().flat_map(u16::to_be_bytes).collect()
}

impl World<'_> {
    fn scale(&self) -> usize {
        [2, 4, 4, 4, 4, 8][usize::from(self.version) - 3]
    }

    fn packed(&self, names: &Names, name: &str) -> u16 {
        (names.get(name).copied().unwrap_or(CODE) / self.scale()) as u16
    }

    fn operand(&self, text: &str, names: &Names) -> (u8, Vec<u8>) {
        let variable = |n: &str, first: u8| (2, vec![n.parse::<u8>().unwrap() + first]);
        match text.split_at(1) {
            _ if text == "sp" => (2, vec![0]),
            ("l", n) => variable(n, 0),
            ("g", n) => variable(n, 0),
            ("@", name) => (0, self.packed(names, name).to_be_bytes().into()),
            _ => match text.parse::<u16>().unwrap() {
                n @ 0..256 => (1, vec![n as u8]),
                n => (0, n.to_be_bytes().into()),
            },
        }
    }

    fn insn(&self, line: &str, at: usize, names: &Names) -> Vec<u8> {
        let mut words = line.split_whitespace();
        let name = words.next().unwrap();
        let mut words: Vec<&str> = words.collect();
        let branch = words.pop_if(|word| word.starts_with('?'));
        let store = words.iter().position(|&word| word == "->").map(|n| {
            let to = words.split_off(n)[1];
            self.operand(to, names).1[0]
        });
        let to = |label: &str, end: usize| {
            let to = names.get(label).map_or(end, |&to| to);
            (to as i64 - end as i64 + 2) as u16
        };
        let all = forms(self.version);
        let form = all.iter().find(|form| form.name == name).expect(name);
        let mut out = Vec::new();
        if name == "jump" {
            return [vec![0x8c], to(words[0], at + 3).to_be_bytes().into()].concat();
        }
        let operands: Vec<_> = words.iter().map(|word| self.operand(word, names)).collect();
        let kinds = (0..4).fold(0, |all, n| all << 2 | operands.get(n).map_or(3, |o| o.0));
        match form.kind {
            "2OP" => out.extend([0xc0 | form.number, kinds]),
            "1OP" => out.push(0x80 | operands[0].0 << 4 | form.number),
            "0OP" => out.push(0xb0 | form.number),
            "EXT" => out.extend([0xbe, form.number, kinds]),
            _ => out.extend([0xe0 | form.number, kinds]),
        }
        out.extend(operands.into_iter().flat_map(|(_, bytes)| bytes));
        assert_eq!(form.store, store.is_some(), "{line}");
        assert_eq!(form.branch, branch.is_some(), "{line}");
        out.extend(store);
        if let Some(label) = branch {
            let label = &label[1..];
            let (when, label) = label
                .strip_prefix('~')
                .map_or((1, label), |label| (0, label));
            let offset = match label {
                "rfalse" => 0,
                "rtrue" => 1,
                _ => to(label, at + out.len() + 2) & 0x3fff,
            };
            out.extend((offset | when << 15).to_be_bytes());
        }
        out
    }

    /// The code and the texts, given the addresses of names, and these addresses.
    fn assemble(&self, known: &Names) -> (Vec<u8>, Names) {
        let (mut out, mut names) = (Vec::new(), Names::new());
        let mut routine = String::new();
        for line in self
            .code
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
        {
            if let Some(label) = line.strip_suffix(':') {
                names.insert(format!("{routine}.{label}"), CODE + out.len());
            } else if let Some((name, locals)) = line.split_once('(') {
                routine = name.into();
                out.resize(out.len().next_multiple_of(8), 0);
                names.insert(routine.clone(), CODE + out.len());
                let mut locals = locals.trim_end_matches(')').split(' ');
                let count: usize = locals.next().unwrap().parse().unwrap();
                out.push(count as u8);
                if self.version < 5 {
                    let value: u16 = locals.next().map_or(0, |n| n.parse().unwrap());
                    let mut values = vec![0; 2 * count];
                    if let Some(first) = values.first_chunk_mut() {
                        *first = value.to_be_bytes();
                    }
                    out.extend(values);
                }
            } else {
                let prefix = format!("{routine}.");
                let labels = known
                    .iter()
                    .filter_map(|(name, &at)| Some((name.strip_prefix(&prefix)?.to_string(), at)));
                let mut visible = known.clone();
                visible.extend(labels);
                out.extend(self.insn(line, CODE + out.len(), &visible));
            }
        }
        for (name, text) in &self.texts {
            out.resize(out.len().next_multiple_of(8), 0);
            names.insert((*name).into(), CODE + out.len());
            out.extend(letters(text, 1));
        }
        (out, names)
    }

    /// The address of a routine, a label as `routine.label`, or a text.
    pub fn address(&self, name: &str) -> u32 {
        self.assemble(&Names::new()).1[name] as u32
    }

    pub fn story(&self) -> Vec<u8> {
        // The sizes do not depend on the addresses.
        let (_, names) = self.assemble(&Names::new());
        let (code, _) = self.assemble(&names);
        let mut story = vec![0; CODE];
        story[0] = self.version;
        for (at, value) in [
            (0x04, CODE),
            (
                0x06,
                if self.version == 6 {
                    CODE / 4
                } else {
                    CODE + 1
                },
            ),
            (0x08, STATIC),
            (0x0a, OBJECTS),
            (0x0c, GLOBALS),
            (0x0e, STATIC),
            (0x18, LINE - 0x40),
        ] {
            story[at..at + 2].copy_from_slice(&(value as u16).to_be_bytes());
        }
        (story[LINE], story[PARSE]) = (40, 8);
        self.put_objects(&mut story, &names);
        let size = if self.version == 3 { 6 } else { 9 };
        let mut words = vec![0];
        let data = self.words[0].1.len();
        words.push((if self.version == 3 { 4 } else { 6 } + data) as u8);
        words.extend((self.words.len() as u16).to_be_bytes());
        for (text, data) in &self.words {
            words.extend(letters(text, size));
            words.extend(data);
        }
        story[STATIC..STATIC + words.len()].copy_from_slice(&words);
        story.extend(code);
        story.resize(story.len().next_multiple_of(8), 0);
        story
    }

    fn put_objects(&self, story: &mut [u8], names: &Names) {
        let (defaults, size, links, width) = match self.version {
            3 => (62, 9, 4, 1),
            _ => (126, 14, 6, 2),
        };
        let entry = |id: usize| OBJECTS + defaults + (id - 1) * size;
        let mut table = entry(self.objects.len() + 1);
        let last = |n: usize| links + n * width + width - 1;
        for (id, (parent, properties)) in (1..).zip(&self.objects) {
            if *parent > 0 {
                let first = entry((*parent).into()) + last(2);
                story[entry(id) + last(0)] = *parent;
                story[entry(id) + last(1)] = std::mem::replace(&mut story[first], id as u8);
            }
            let mut bytes = vec![0];
            for (number, data) in properties {
                let data = data
                    .split_whitespace()
                    .flat_map(|one| match one.split_at(1) {
                        ("@", name) => self.packed(names, name).to_be_bytes().to_vec(),
                        ("=", n) => n.parse::<u16>().unwrap().to_be_bytes().to_vec(),
                        _ => vec![one.parse().unwrap()],
                    });
                let data: Vec<u8> = data.collect();
                match self.version {
                    3 => bytes.push((data.len() as u8 - 1) << 5 | number),
                    _ => bytes.extend([0x80 | number, 0x80 | data.len() as u8]),
                }
                bytes.extend(data);
            }
            bytes.push(0);
            let at = entry(id) + size - 2;
            story[at..at + 2].copy_from_slice(&(table as u16).to_be_bytes());
            story[table..table + bytes.len()].copy_from_slice(&bytes);
            table += bytes.len();
        }
        assert!(table <= LINE - 0x40);
    }
}

/// A file that says of every instruction only that a run can come to it.
pub fn no_facts(story: &dezorkify::Story) -> serde_json::Value {
    use serde_json::json;
    let found = dezorkify::disassemble(story, &[], true);
    let mut names: Vec<serde_json::Value> = vec![json!({"name": "z.any"})];
    names.push(json!({"name": "z.any", "never": true}));
    let routines = found.routines.iter().map(|routine| {
        let code: Vec<_> = routine
            .code
            .iter()
            .map(|line| json!([line.insn.pc, 0]))
            .collect();
        match routine.address {
            Some(address) => json!({"address": address, "code": code}),
            None => json!({"code": code}),
        }
    });
    json!({
        "version": [1, 0],
        "dezorkify": "0",
        "story": {"sha256": story.sha256(), "release": 0, "serial": "", "checksum": 0},
        "options": {"assume": [], "open": [], "globals": false, "basis": false},
        "assumes": [],
        "needs": [],
        "globals": {"blocks": [], "columns": []},
        "values": [{}],
        "facts": names,
        "routines": routines.collect::<Vec<_>>(),
    })
}
