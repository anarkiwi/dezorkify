//! Random stories that mix all operations with values at the edges.
#![allow(dead_code)]
use rand::{Rng, SeedableRng, rngs::StdRng, seq::IndexedRandom};
use std::collections::BTreeSet;

/// Dynamic memory: the header, globals, an object table, and tables that anything can write to.
pub const GLOBALS: usize = 0x40;
const OBJECTS: usize = 0x220;
pub const TABLES: usize = 0x600;
pub const STATIC: usize = 0x800;
const DICTIONARY: usize = STATIC;
pub const CODE: usize = STATIC + 0x40;
const COUNT: u16 = 24;

#[derive(Clone, Copy)]
pub struct Form {
    pub kind: &'static str,
    pub number: u8,
    pub name: &'static str,
    pub store: bool,
    pub branch: bool,
    text: bool,
}

impl Form {
    /// How many operands it can have.
    pub fn counts(self) -> std::ops::RangeInclusive<usize> {
        match (self.kind, self.name) {
            (_, "je") => 2..=4,
            ("2OP", _) => 2..=2,
            ("1OP", _) => 1..=1,
            ("0OP", _) => 0..=0,
            (_, "push" | "pull" | "print_char" | "print_num" | "check_arg_count" | "random") => {
                1..=1
            }
            (_, "storew" | "storeb" | "put_prop") => 3..=3,
            (_, "scan_table") => 3..=4,
            (_, name) if name.ends_with("vs2") || name.ends_with("vn2") => 1..=8,
            _ => 1..=4,
        }
    }
}

pub fn forms(version: u8) -> Vec<Form> {
    let table = include_str!("../opcodes.tsv").lines().skip(1);
    let form = |line: &'static str| {
        let fields: Vec<&str> = line.split('\t').collect();
        let number = |n: usize| fields[n].parse::<u8>().unwrap();
        let flag = |c| fields.get(5).is_some_and(|f| f.contains(c));
        (number(2)..=number(3)).contains(&version).then(|| Form {
            kind: fields[0],
            number: number(1),
            name: fields[4],
            store: flag('S'),
            branch: flag('B'),
            text: flag('T'),
        })
    };
    table.filter_map(form).collect()
}

#[derive(Clone, Copy)]
pub enum Operand {
    Large(u16),
    Small(u8),
    Variable(u8),
    /// The packed address of a routine.
    Routine(usize),
    /// An offset to an instruction of the routine.
    Label(usize),
}
use Operand::*;

pub const EDGES: [u16; 16] = [
    0, 1, 2, 3, 7, 0x7f, 0x80, 0xff, 0x100, 0x7ffe, 0x7fff, 0x8000, 0x8001, 0xff00, 0xfffe, 0xffff,
];

struct Maker {
    rng: StdRng,
    version: u8,
    forms: Vec<Form>,
    plain: Vec<Form>,
    /// The locals of each routine. The first is the start.
    locals: Vec<u8>,
}

/// What follows the operands.
struct Rest {
    store: Option<u8>,
    /// Whether it branches on true, and where: an instruction, or a return.
    branch: Option<(bool, Result<usize, u16>)>,
    text: bool,
}

struct Insn(Form, Vec<Operand>, Rest);

/// The operations that compiled code has, which runs are to have most of.
const PLAIN: &str = "je jl jg jz test jin test_attr set_attr clear_attr or and not add sub mul div \
    mod loadw loadb storew storeb push pull pop get_prop get_prop_addr get_prop_len get_parent \
    get_sibling get_child check_arg_count ret rtrue rfalse ret_popped jump inc dec inc_chk dec_chk \
    store load scan_table call call_vs call_vn call_1s call_1n call_2s call_2n call_vs2 call_vn2";

impl Maker {
    fn variable(&mut self, routine: usize, write: bool) -> u8 {
        let locals = self.locals[routine];
        match self.rng.random_range(0..100) {
            0..12 => 0,
            12..60 if locals > 0 => self.rng.random_range(1..=locals),
            // One that is not there.
            60 if locals < 15 => locals + 1,
            // The globals at the end hold the routines, and those before them nothing.
            61..64 if !write => self.rng.random_range(240..=255),
            _ => self.rng.random_range(16..48),
        }
    }

    fn value(&mut self, routine: usize) -> Operand {
        match self.rng.random_range(0..10) {
            0..5 => Variable(self.variable(routine, false)),
            5..7 => Small(self.rng.random_range(0..12)),
            7 => Small(self.rng.random()),
            _ => Large(*EDGES.choose(&mut self.rng).unwrap()),
        }
    }

    fn address(&mut self, routine: usize) -> Operand {
        let near = [
            0,
            0x3f,
            GLOBALS,
            TABLES,
            TABLES + 0x80,
            STATIC - 2,
            STATIC - 1,
            STATIC,
        ];
        match self.rng.random_range(0..12) {
            0 => self.value(routine),
            1 => Large(*near.choose(&mut self.rng).unwrap() as u16),
            2 => Large(0u16.wrapping_sub(self.rng.random_range(0..4))),
            3..6 => Large((GLOBALS + self.rng.random_range(0..64)) as u16),
            _ => Large((TABLES + self.rng.random_range(0..0x1f0)) as u16),
        }
    }

    fn operands(&mut self, form: Form, routine: usize, size: usize) -> Vec<Operand> {
        let count = self.rng.random_range(form.counts());
        let mut operands: Vec<_> = (0..count).map(|_| self.value(routine)).collect();
        let usual = self.rng.random_range(0..40) > 0;
        match form.name {
            "jump" => operands[0] = Label(self.rng.random_range(0..size)),
            "inc" | "dec" | "inc_chk" | "dec_chk" | "store" | "load" | "pull" if usual => {
                operands[0] = Small(self.variable(routine, form.name != "load"));
            }
            "loadw" | "loadb" | "storew" | "storeb" if usual => {
                operands[0] = self.address(routine);
                if self.rng.random_range(0..8) > 0 {
                    operands[1] = Small(self.rng.random_range(0..8));
                }
            }
            "scan_table" if usual => {
                operands[1] = self.address(routine);
                operands[2] = Small(self.rng.random_range(0..20));
            }
            "div" | "mod" if usual => {
                operands[1] = Large(*EDGES.choose(&mut self.rng).unwrap());
            }
            "get_prop_len" if usual => operands[0] = self.address(routine),
            name if name.starts_with("call") => {
                operands[0] = match self.rng.random_range(0..10) {
                    0 => Small(0),
                    1 => self.value(routine),
                    2..5 => Variable(self.rng.random_range(248..=255)),
                    _ => Routine(self.rng.random_range(1..self.locals.len())),
                };
            }
            "test_attr" | "set_attr" | "clear_attr" | "jin" | "get_parent" | "get_sibling"
            | "get_child" | "get_prop" | "get_prop_addr" | "get_next_prop" | "put_prop"
            | "insert_obj" | "remove_obj" | "print_obj"
                if usual =>
            {
                operands[0] = Small(self.rng.random_range(0..=COUNT as u8));
                if operands.len() > 1 && self.rng.random_range(0..20) > 0 {
                    let most = if form.name.ends_with("attr") { 32 } else { 12 };
                    operands[1] = Small(self.rng.random_range(0..most));
                }
            }
            _ => {}
        }
        operands
    }

    fn insn(&mut self, routine: usize, size: usize) -> Insn {
        let plain = self.rng.random_range(0..12) > 0;
        let from = if plain { &self.plain } else { &self.forms };
        let form = *from.choose(&mut self.rng).unwrap();
        // Most returns are left out, as routines would end at once.
        let ends = [
            "ret",
            "rtrue",
            "rfalse",
            "ret_popped",
            "quit",
            "restart",
            "print_ret",
            "throw",
        ];
        if ends.contains(&form.name) && self.rng.random_range(0..4) > 0 {
            return self.insn(routine, size);
        }
        let operands = self.operands(form, routine, size);
        let store = form.store.then(|| self.variable(routine, true));
        let branch = form.branch.then(|| {
            let to = match self.rng.random_range(0..8) {
                n @ 0..2 if routine > 0 => Err(n),
                // The next instruction.
                2 => Err(2),
                _ => Ok(self.rng.random_range(0..size)),
            };
            (self.rng.random(), to)
        });
        let text = form.text;
        Insn(
            form,
            operands,
            Rest {
                store,
                branch,
                text,
            },
        )
    }

    /// The bytes of an instruction, given where the instructions and the routines are.
    fn assemble(insn: &Insn, at: usize, places: &[usize], packed: &[u16]) -> Vec<u8> {
        let Insn(form, operands, rest) = insn;
        // Offsets count from the end of the instruction, less 2.
        let offset = |to: usize, end: usize| {
            (places.get(to).map_or(0, |&p| p as i64) - end as i64 + 2) as u16
        };
        let mut out = Vec::new();
        let kind = |o: &Operand| match o {
            Small(_) => 1,
            Variable(_) => 2,
            _ => 0,
        };
        let kinds = |of: &[Operand]| (0..4).fold(0, |all, n| all << 2 | of.get(n).map_or(3, kind));
        match form.kind {
            "2OP" => match operands[..] {
                [a, b] if kind(&a) > 0 && kind(&b) > 0 => {
                    out.push(form.number | (kind(&a) - 1) << 6 | (kind(&b) - 1) << 5);
                }
                _ => out.extend([0xc0 | form.number, kinds(operands)]),
            },
            "1OP" => out.push(0x80 | kind(&operands[0]) << 4 | form.number),
            "0OP" => out.push(0xb0 | form.number),
            "VAR" => {
                out.extend([0xe0 | form.number, kinds(operands)]);
                if form.name.ends_with("vs2") || form.name.ends_with("vn2") {
                    out.push(kinds(operands.get(4..).unwrap_or(&[])));
                }
            }
            _ => out.extend([0xbe, form.number, kinds(operands)]),
        }
        for operand in operands {
            match *operand {
                Large(n) => out.extend(n.to_be_bytes()),
                Small(n) | Variable(n) => out.push(n),
                Routine(n) => out.extend(packed.get(n).copied().unwrap_or(0).to_be_bytes()),
                Label(to) => out.extend(offset(to, at + out.len() + 2).to_be_bytes()),
            }
        }
        out.extend(rest.store);
        if let Some((when, to)) = rest.branch {
            let to = to.map_or_else(|value| value, |to| offset(to, at + out.len() + 2));
            out.extend((to & 0x3fff | u16::from(when) << 15).to_be_bytes());
        }
        if rest.text {
            out.extend([0x9a, 0xa9]);
        }
        out
    }

    fn body(&mut self, routine: usize) -> Vec<Insn> {
        let size = self.rng.random_range(8..40);
        let find = |forms: &[Form], name: &str| *forms.iter().find(|f| f.name == name).unwrap();
        let mut body: Vec<_> = (0..size).map(|_| self.insn(routine, size)).collect();
        let rest = Rest {
            store: None,
            branch: None,
            text: false,
        };
        // The start goes on for ever.
        let (last, operands) = match routine {
            0 => ("jump", vec![Label(0)]),
            _ => ("rfalse", vec![]),
        };
        body.push(Insn(find(&self.forms, last), operands, rest));
        body
    }
}

/// A story, which depends on the seed alone.
pub fn random_story(version: u8, seed: u64) -> Vec<u8> {
    let mut rng = StdRng::seed_from_u64(seed);
    let count = rng.random_range(3..10);
    let mut locals: Vec<u8> = (0..count).map(|_| rng.random_range(0..=15)).collect();
    if version != 6 {
        locals[0] = 0;
    }
    let forms = forms(version);
    let is_plain = |f: &&Form| PLAIN.split_whitespace().any(|name| name == f.name);
    let plain = forms.iter().filter(is_plain).copied().collect();
    let mut maker = Maker {
        rng,
        version,
        forms,
        plain,
        locals,
    };
    let bodies: Vec<_> = (0..count).map(|n| maker.body(n)).collect();
    let values: Vec<u16> = (0..16)
        .map(|_| *EDGES.choose(&mut maker.rng).unwrap())
        .collect();
    let scale = [2, 4, 4, 4, 4, 8][usize::from(version) - 3];

    // The sizes do not depend on the places.
    let mut packed = Vec::new();
    let mut code = Vec::new();
    for _ in 0..2 {
        let known = std::mem::take(&mut packed);
        code.clear();
        for (body, &locals) in bodies.iter().zip(&maker.locals) {
            code.resize(code.len().next_multiple_of(8), 0);
            packed.push(((CODE + code.len()) / scale) as u16);
            code.push(locals);
            if version < 5 {
                let initial = values.iter().take(locals.into());
                code.extend(initial.flat_map(|v| v.to_be_bytes()));
            }
            let mut places = Vec::new();
            let mut at = CODE + code.len();
            for insn in body {
                places.push(at);
                at += Maker::assemble(insn, at, &[], &known).len();
            }
            for (insn, &at) in body.iter().zip(&places) {
                code.extend(Maker::assemble(insn, at, &places, &known));
            }
        }
    }

    let mut story = vec![0; CODE];
    story[0] = version;
    let start = match version {
        6 => packed[0],
        _ => CODE as u16 + 1,
    };
    for (at, value) in [
        (0x04, CODE as u16),
        (0x06, start),
        (0x08, DICTIONARY as u16),
        (0x0a, OBJECTS as u16),
        (0x0c, GLOBALS as u16),
        (0x0e, STATIC as u16),
        (0x18, TABLES as u16),
    ] {
        story[at..at + 2].copy_from_slice(&value.to_be_bytes());
    }
    let mut set = |at: usize, value: u16| story[at..at + 2].copy_from_slice(&value.to_be_bytes());
    for n in 0..240 {
        let value = match n {
            0..32 => *EDGES.choose(&mut maker.rng).unwrap(),
            232.. => *packed[1..].choose(&mut maker.rng).unwrap(),
            _ => maker.rng.random(),
        };
        set(GLOBALS + 2 * n, value);
    }
    // Objects, in a tree by number, with properties of all sizes that the version has.
    let (defaults, size, relations) = if version == 3 {
        (31, 9, 4)
    } else {
        (63, 14, 6)
    };
    let mut tables = OBJECTS + 2 * defaults + size * usize::from(COUNT);
    for n in 0..defaults {
        set(OBJECTS + 2 * n, maker.rng.random());
    }
    let mut props = Vec::new();
    for object in 1..=COUNT {
        let entry = OBJECTS + 2 * defaults + size * usize::from(object - 1);
        let relatives = [
            object / 2,
            if object % 2 == 0 { object + 1 } else { 0 },
            2 * object,
        ];
        for (n, relative) in relatives.into_iter().enumerate() {
            let relative = if relative > COUNT { 0 } else { relative };
            match version {
                3 => story[entry + relations + n] = relative as u8,
                _ => {
                    story[entry + relations + 2 * n..][..2].copy_from_slice(&relative.to_be_bytes())
                }
            }
        }
        for n in 0..relations {
            story[entry + n] = maker.rng.random();
        }
        // Objects share tables, as there is little room.
        if object <= 5 {
            let mut table = vec![0u8];
            let mut number = 12;
            while number > 0 {
                let size = maker.rng.random_range(1..=4);
                match version {
                    3 => table.push((size - 1) << 5 | number),
                    _ if size < 3 => table.push((size - 1) << 6 | number),
                    _ => table.extend([0x80 | number, 0x80 | size]),
                }
                table.extend((0..size).map(|_| maker.rng.random::<u8>()));
                number -= maker.rng.random_range(1..=number.min(4));
            }
            table.push(0);
            story[tables..tables + table.len()].copy_from_slice(&table);
            props.push(tables as u16);
            tables += table.len();
        }
        let table = *props.choose(&mut maker.rng).unwrap();
        story[entry + size - 2..entry + size].copy_from_slice(&table.to_be_bytes());
    }
    assert!(tables <= TABLES);
    // No separators and no words.
    story[DICTIONARY + 1] = 7;
    story.extend(code);
    story.resize(story.len().next_multiple_of(8), 0);
    story
}

/// What a story with one instruction does with it.
#[derive(Clone, Copy)]
pub enum Way {
    /// The operands are locals.
    Locals,
    /// The operands are taken from the stack.
    Stack,
    /// The operands are constants.
    Constants([u16; 4]),
}

/// The routine with the instruction in a story of `single`, the instruction, and a routine that it
/// can call.
pub const SINGLE: usize = CODE + 64;
pub const CALLED: usize = CODE + 192;

/// A story that takes operands from the first four globals and runs one instruction in a routine
/// with five locals and two values on the stack. Returns the address of the instruction too.
pub fn single(
    version: u8,
    form: Form,
    count: usize,
    way: Way,
    store: u8,
    when: bool,
) -> (Vec<u8>, usize) {
    let mut story = random_story(version, 7);
    story.resize(CODE, 0);
    let scale = [2, 4, 4, 4, 4, 8][usize::from(version) - 3];
    let packed = |at: usize| ((at / scale) as u16).to_be_bytes();
    if version == 6 {
        story[6..8].copy_from_slice(&packed(CODE));
    }
    // call r g00 g01 g02 -> g05; quit
    let [high, low] = packed(SINGLE);
    story.extend([0, 0xe0, 0x2a, high, low, 16, 17, 18, 21, 0xba]);
    story.resize(SINGLE, 0);
    let header = |locals: u8, first: u8| {
        let values = (first..).take(if version < 5 { locals.into() } else { 0 });
        [vec![locals], values.flat_map(|n| [0, n]).collect()].concat()
    };
    story.extend(header(5, 1));
    // store l4 g03; push 17; push 34
    story.extend([0x2d, 4, 19, 0xe8, 0x7f, 17, 0xe8, 0x7f, 34]);
    let numbers = 0..count as u8;
    let operands = match way {
        Way::Locals => numbers.map(|n| Variable(n % 4 + 1)).collect(),
        Way::Stack => {
            let pushes = numbers.clone().rev().flat_map(|n| [0xe8, 0xbf, n % 4 + 1]);
            story.extend(pushes);
            numbers.map(|_| Variable(0)).collect()
        }
        Way::Constants(values) => numbers.map(|n| Large(values[usize::from(n % 4)])).collect(),
    };
    let at = story.len();
    let rest = Rest {
        store: form.store.then_some(store),
        // Over the first of the two instructions that follow.
        branch: form.branch.then_some((when, Err(3))),
        text: form.text,
    };
    story.extend(Maker::assemble(&Insn(form, operands, rest), at, &[], &[]));
    // rtrue; rfalse
    story.extend([0xb0, 0xb1]);
    assert!(story.len() <= CALLED);
    story.resize(CALLED, 0);
    // add l1 l2 -> g04; ret l3
    story.extend(header(3, 7));
    story.extend([0x74, 1, 2, 20, 0xab, 3]);
    story.resize(story.len().next_multiple_of(8), 0);
    (story, at)
}

/// A story whose first routine calls itself once, through a global that has its packed address.
pub fn main_that_calls_itself(version: u8) -> Vec<u8> {
    let (mut story, _) = single(version, forms(version)[0], 2, Way::Locals, 0, true);
    let scale = [2, 4, 4, 4, 4, 8][usize::from(version) - 3];
    let globals = [0, 0, ((CODE / scale) >> 8) as u8, (CODE / scale) as u8];
    story[GLOBALS + 10..][..4].copy_from_slice(&globals);
    // jz g05 ?~rtrue; store g05 1; call g06 -> sp; quit
    let code = [0, 0xa0, 21, 0x41, 0x0d, 21, 1, 0xe0, 0xbf, 22, 0, 0xba];
    story[CODE..][..code.len()].copy_from_slice(&code);
    story
}

/// The packed address of the routine that the instruction can call.
pub fn called(version: u8) -> u16 {
    (CALLED / [2, 4, 4, 4, 4, 8][usize::from(version) - 3]) as u16
}

/// A story that steps through random tables of its choice, each with the number of its entries in the
/// first byte. They are in memory that cannot change if `fixed`. Returns all addresses and words that
/// its last loadw can have too.
pub fn tables(version: u8, seed: u64, fixed: bool) -> (Vec<u8>, BTreeSet<u16>, BTreeSet<u16>) {
    let mut rng = StdRng::seed_from_u64(seed);
    let (mut story, _) = single(version, forms(version)[0], 2, Way::Locals, 0, true);
    let count = rng.random_range(1..=5u8);
    let words = rng.random_range(1..=3u8);
    let word = rng.random_range(0..words);
    let index = if fixed { story.len() } else { TABLES };
    let (mut data, mut starts) = (Vec::new(), Vec::new());
    let (mut addresses, mut values) = (BTreeSet::new(), BTreeSet::new());
    for _ in 0..count {
        let start = index + 2 * usize::from(count) + data.len();
        starts.extend((start as u16).to_be_bytes());
        let entries = rng.random_range(0..=6u8);
        data.push(entries);
        // The count is tested after a turn.
        for _ in 0..entries.max(1) {
            addresses.insert((index + 2 * usize::from(count) + data.len()) as u16);
            for n in 0..words {
                let value = rng.random_range(0..12u8);
                data.extend([0, value]);
                if n == word {
                    values.insert(value.into());
                }
            }
        }
        // What is read past the end of a table.
        data.extend([99; 3]);
    }
    let data = [starts, data].concat();
    story.resize(story.len().max(index + data.len()), 0);
    story[index..index + data.len()].copy_from_slice(&data);
    let [high, low] = (index as u16 - 2).to_be_bytes();
    let code = [
        // store l3 40
        &[0x0d, 3, 40][..],
        // random count -> l1; loadw index l1 -> l1; loadb l1 0 -> l2; add l1 1 -> l1
        &[0xe7, 0x7f, count, 1, 0xcf, 0x2f, high, low, 1, 1],
        &[0x50, 1, 0, 2, 0x54, 1, 1, 1],
        // loadw l1 word -> g05; add l1 size -> l1; dec_chk l2 1 ?~loadw
        &[0x4f, 1, word, 21, 0x54, 1, 2 * words, 1],
        &[0x04, 2, 1, 0x3f, 0xf5],
        // dec_chk l3 1 ?~random; rtrue
        &[0x04, 3, 1, 0x3f, 0xde, 0xb0],
    ]
    .concat();
    let locals = if version < 5 { 10 } else { 0 };
    story[SINGLE + 1 + locals..][..code.len()].copy_from_slice(&code);
    story.resize(story.len().next_multiple_of(8), 0);
    (story, addresses, values)
}
