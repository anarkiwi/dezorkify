//! Random stories that mix all operations with values at the edges.
#![allow(dead_code)]
use rand::{Rng, SeedableRng, rngs::StdRng, seq::IndexedRandom};
use retrochipmap::{ZKind, ZOpcode, zmachine};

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

/// The encodings of a version in the order of the Standard's table (S 14), with no extended
/// opcode before version 5.
pub fn forms(version: u8) -> Vec<Form> {
    let mut rows = zmachine::OPCODES.to_vec();
    rows.retain(|row| row.covers(version) && (row.kind != ZKind::Ext || version >= 5));
    rows.sort_by_key(|row| (row.kind as u8, row.number));
    let form = |row: &ZOpcode| Form {
        kind: ["2OP", "1OP", "0OP", "VAR", "EXT"][row.kind as usize],
        number: row.number,
        name: row.op.name(),
        store: row.flags & zmachine::OP_STORE != 0,
        branch: row.flags & zmachine::OP_BRANCH != 0,
        text: row.flags & zmachine::OP_TEXT != 0,
    };
    rows.iter().map(form).collect()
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

/// The bytes of routines with some locals and their first values, and their packed addresses.
fn code(version: u8, bodies: &[Vec<Insn>], locals: &[u8], values: &[u16]) -> (Vec<u8>, Vec<u16>) {
    let scale = usize::from(zmachine::version(version).unwrap().packed_scale);
    // The sizes do not depend on the places.
    let mut packed = Vec::new();
    let mut code = Vec::new();
    for _ in 0..2 {
        let known = std::mem::take(&mut packed);
        code.clear();
        for (body, &locals) in bodies.iter().zip(locals) {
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
    (code, packed)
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
        forms,
        plain,
        locals,
    };
    let bodies: Vec<_> = (0..count).map(|n| maker.body(n)).collect();
    let values: Vec<u16> = (0..16)
        .map(|_| *EDGES.choose(&mut maker.rng).unwrap())
        .collect();
    let (code, packed) = code(version, &bodies, &maker.locals, &values);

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
    let (defaults, size, relations) = if version <= 3 {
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
                ..=3 => story[entry + relations + n] = relative as u8,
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
                    ..=3 => table.push((size - 1) << 5 | number),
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
