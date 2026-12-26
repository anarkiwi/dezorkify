//! Which claims stay where routines and the texts that code prints meet.
use crate::{Insn, Layout, Operand, Story, descend::Group, opcode::flag};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// What the claims of a routine rest on, the strongest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Ground {
    /// Reached from a root.
    Reached,
    /// Named by data, by reached code or by another routine that is named.
    Named,
    Stranded,
}

/// The constants of an instruction that can be packed addresses, without those that it calls,
/// prints or jumps by.
pub(crate) fn constants(insn: &Insn) -> impl Iterator<Item = u16> {
    let printed = insn.has(flag::J | flag::Z | flag::A).then_some(0);
    let known = insn.routine_place().or(printed);
    let operands = insn.operands().iter().enumerate();
    operands.filter_map(move |(n, o)| match *o {
        Operand::Large(value) if value != 0 && Some(n) != known => Some(value),
        _ => None,
    })
}

/// The text in the file that an instruction prints by a constant. One in dynamic memory is none,
/// because the program can write it first.
pub(crate) fn printed(insn: &Insn, layout: &Layout) -> Option<u32> {
    let address = insn.string_address(layout);
    address.filter(|&address| address >= layout.static_base)
}

/// The addresses that an instruction names if its constants are packed addresses of routines.
fn named(insn: &Insn, layout: &Layout) -> impl Iterator<Item = u32> {
    let constants = constants(insn).map(|n| layout.routine(n));
    constants.chain(insn.routine_address(layout))
}

/// Find the ground of each routine. `data` has the number of words of data with each value.
pub(crate) fn ground(groups: &mut [Group], data: &[u32], layout: &Layout) {
    let place = |(n, g): (usize, &Group)| Some((g.address?, n));
    let places: HashMap<u32, usize> = groups.iter().enumerate().filter_map(place).collect();
    let mut work: Vec<usize> = (0..groups.len())
        .filter(|&n| groups[n].ground == Ground::Reached)
        .collect();
    let words = (1..=u16::MAX).filter(|&n| data[usize::from(n)] != 0);
    let mut found: Vec<u32> = words.map(|n| layout.routine(n)).collect();
    loop {
        for address in found.drain(..) {
            if let Some(&n) = places.get(&address)
                && groups[n].ground == Ground::Stranded
            {
                groups[n].ground = Ground::Named;
                work.push(n);
            }
        }
        let Some(n) = work.pop() else { break };
        found.extend(groups[n].code.iter().flat_map(|i| named(i, layout)));
    }
}

/// The strongest ground of the other routines whose instructions name each address.
fn coded(groups: &[Group], layout: &Layout) -> HashMap<u32, Ground> {
    let mut grounds = HashMap::new();
    for g in groups {
        let names = g.code.iter().flat_map(|i| named(i, layout));
        for address in names.filter(|&address| Some(address) != g.address) {
            let ground = grounds.entry(address).or_insert(g.ground);
            *ground = g.ground.min(*ground);
        }
    }
    grounds
}

/// A routine that is not listed because code with an equal claim prints its bytes.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Contest {
    pub address: u32,
    pub length: u32,
    /// The instruction that prints.
    pub pc: u32,
    /// The ground of both.
    pub ground: Ground,
    /// Whether the routine that prints is refuted too.
    pub mutual: bool,
}

/// What the sweep has to leave out.
#[derive(Default)]
pub(crate) struct Settled {
    /// The end of each text by its address.
    pub texts: BTreeMap<u32, u32>,
    /// Routines whose claims refute each other.
    pub refuted: BTreeSet<u32>,
    contests: Vec<Contest>,
}

/// A text that a routine prints from the bytes of other routines.
struct Print {
    pc: u32,
    text: (u32, u32),
    hits: Vec<usize>,
}

/// The texts that take bytes from routines. A text that meets reached code or a routine with a
/// stronger ground than its own is none, and neither are bytes that do not decode.
fn prints(groups: &[Group], story: &Story, ends: &[u32]) -> Vec<Vec<Print>> {
    let mut parts: Vec<(u32, u32, usize)> = Vec::new();
    for (n, g) in groups.iter().enumerate() {
        parts.extend(g.address.map(|address| (address, g.entry, n)));
        parts.extend(g.code.iter().map(|i| (i.pc, i.next, n)));
    }
    parts.sort_unstable();
    let last = parts.iter().scan(0, |last, p| {
        *last = p.1.max(*last);
        Some(*last)
    });
    let last: Vec<u32> = last.collect();
    let print = |g: &Group, i: &Insn| {
        let from = printed(i, story.layout())?;
        let to = ends.get(from as usize).copied().filter(|&to| to != 0)?;
        let after = &parts[last.partition_point(|&end| end <= from)..];
        let meeting = after.iter().take_while(|p| p.0 < to).filter(|p| p.1 > from);
        let mut hits: Vec<usize> = meeting.map(|p| p.2).collect();
        hits.sort_unstable();
        hits.dedup();
        let weaker =
            |&n: &usize| groups[n].ground != Ground::Reached && groups[n].ground >= g.ground;
        let stays = !hits.is_empty() && hits.iter().all(weaker) && story.text(from).is_ok();
        stays.then_some(Print {
            pc: i.pc,
            text: (from, to),
            hits,
        })
    };
    groups
        .iter()
        .map(|g| g.code.iter().filter_map(|i| print(g, i)).collect())
        .collect()
}

impl Settled {
    /// Drop the routines whose bytes a routine that stays prints. Those that only print each other
    /// all go. Return whether any did.
    pub fn settle(&mut self, groups: &[Group], story: &Story, ends: &[u32]) -> bool {
        let prints = prints(groups, story, ends);
        let coded = coded(groups, story.layout());
        let hits = |n: usize| prints[n].iter().flat_map(|p| p.hits.iter().copied());
        let mut against = vec![0u32; groups.len()];
        for n in (0..groups.len()).flat_map(hits) {
            against[n] += 1;
        }
        let mut stay: Vec<usize> = (0..groups.len()).filter(|&n| against[n] == 0).collect();
        let mut state = vec![None; groups.len()];
        while let Some(n) = stay.pop() {
            state[n] = Some(true);
            for lost in hits(n) {
                if state[lost].replace(false).is_none() {
                    for free in hits(lost) {
                        against[free] -= 1;
                        if against[free] == 0 && state[free].is_none() {
                            stay.push(free);
                        }
                    }
                }
            }
        }
        for (n, group) in groups.iter().enumerate() {
            match state[n] {
                Some(true) => self.texts.extend(prints[n].iter().map(|p| p.text)),
                Some(false) => continue,
                None => self.refuted.extend(group.address),
            }
            for print in &prints[n] {
                let others = print.hits.iter().map(|&n| &groups[n]);
                // Only words of data name the others, if anything does, and a print outranks them.
                let by_code = |g: &Group| {
                    let ground = g.address.and_then(|address| coded.get(&address));
                    ground.is_some_and(|&ground| ground <= g.ground)
                };
                let mutual = state[n].is_none();
                let equal = others.filter(|g| g.ground == group.ground && (mutual || by_code(g)));
                let contest = |g: &Group| {
                    Some(Contest {
                        address: g.address?,
                        length: g.size(),
                        pc: print.pc,
                        ground: g.ground,
                        mutual,
                    })
                };
                self.contests.extend(equal.filter_map(contest));
            }
        }
        prints.iter().any(|p| !p.is_empty())
    }

    /// The contests between claims that the listed routines still make.
    pub fn contests(self, groups: &[Group], layout: &Layout) -> Vec<Contest> {
        let coded = coded(groups, layout);
        let code = groups.iter().flat_map(|g| &g.code);
        let listed: HashSet<u32> = code.map(|insn| insn.pc).collect();
        let stands = |c: &Contest| {
            let named = coded.get(&c.address).is_some_and(|&g| g <= c.ground);
            c.mutual || named && listed.contains(&c.pc)
        };
        self.contests.into_iter().filter(stands).collect()
    }
}
