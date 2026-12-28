//! The command `zap`.
use super::{facts, open, show_progress};
use crate::{
    Config, Machine, Program, Story, ZapOptions, disassemble_with,
    explore::answer,
    zap::{
        trace::{Evidence, Trace},
        witnessed,
    },
};
use clap::Args;
use std::{collections::BTreeSet, error::Error, io, path::PathBuf};

#[derive(Args)]
pub struct Write {
    pub story: PathBuf,
    /// What `z-analyze` wrote with its option `facts`: words of data and constants that it shows to
    /// be addresses of routines or texts become labels, so that these can move.
    #[arg(long, value_name = "FILE")]
    facts: Option<PathBuf>,
    /// What ZAPF made of the output of this command with the same other options: write what came
    /// back in another encoding as bytes, so that ZAPF makes the same story.
    #[arg(long, value_name = "FILE")]
    built: Option<PathBuf>,
    /// Put N bytes before the first routine, to test that the story still works if its code moves.
    #[arg(long, value_name = "N", default_value_t = 0, conflicts_with = "built")]
    move_code: u32,
    /// Trace exact copies into calls and prints during this replay. Repeat for more scripts.
    #[arg(long, value_name = "FILE")]
    inputs: Vec<PathBuf>,
    #[arg(long, default_value = "1", value_delimiter = ',')]
    seeds: Vec<u32>,
    #[arg(long, default_value_t = 1_000_000)]
    budget: u64,
}

pub fn write(
    options: &Write,
    story: &Story,
    out: &mut impl io::Write,
) -> Result<(), Box<dyn Error>> {
    let facts = options.facts.as_ref();
    let facts = facts.map(|path| facts::read(path, story)).transpose()?;
    let built = options.built.as_ref().map(open).transpose()?;
    let roots = facts.iter().flat_map(|facts| facts.operations());
    let roots: BTreeSet<u32> = roots.filter_map(|operation| operation.routine).collect();
    let roots = Vec::from_iter(roots);
    let found = show_progress(|step| {
        if options.move_code != 0 && !roots.is_empty() {
            let original = disassemble_with(story, &[], true, step);
            let known: BTreeSet<_> = original.routines.iter().filter_map(|r| r.address).collect();
            let extra: Vec<_> = roots
                .iter()
                .copied()
                .filter(|at| !known.contains(at))
                .collect();
            if extra.is_empty() {
                original
            } else {
                crate::disassemble(story, &extra, true)
            }
        } else {
            disassemble_with(story, &roots, true, step)
        }
    })?;
    let mut evidence = Evidence::default();
    if !options.inputs.is_empty() && story.layout().version == 3 {
        let program = Program::interpreted(Story::new(story.bytes().to_vec())?);
        for path in &options.inputs {
            let script = std::fs::read_to_string(path)?;
            for &seed in &options.seeds {
                let mut trace = Trace::new(story, &mut evidence);
                let mut machine = Machine::new(
                    program.clone(),
                    Config {
                        seed,
                        ..Config::default()
                    },
                );
                let mut stop = machine.run(&mut trace, options.budget);
                for line in script.lines() {
                    let Some(input) = answer(&program, stop, line) else {
                        break;
                    };
                    machine.give(&input)?;
                    stop = machine.run(&mut trace, options.budget);
                }
                match stop {
                    crate::Stop::Fault(f) => return Err(f.into()),
                    crate::Stop::Observer | crate::Stop::Budget => {
                        return Err(
                            format!("replay stopped at {:x}: {stop:?}", machine.pc()).into()
                        );
                    }
                    _ => {}
                }
            }
        }
    }
    let options = ZapOptions {
        facts: facts.as_ref(),
        built: built.as_ref(),
        shift: options.move_code,
    };
    let written = witnessed(story, &found, &options, evidence)?;
    out.write_all(written.text.as_bytes())?;
    let (unshown, unknown) = (written.unshown.len(), written.open.len());
    if unshown + unknown > 0 {
        eprintln!(
            "not shown to be packed addresses: {unshown} words; not all known: the addresses that \
             {unknown} instructions get; see the end of the output"
        );
    }
    Ok(())
}
