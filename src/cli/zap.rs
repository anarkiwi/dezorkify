//! The command `zap`.
use super::{open, show_progress};
use crate::{
    Config, Machine, Program, Story, ZapOptions, disassemble_with,
    explore::answer,
    zap::{
        trace::{Evidence, Trace},
        witnessed,
    },
};
use clap::Args;
use std::{error::Error, io, path::PathBuf};

#[derive(Args)]
pub struct Write {
    pub story: PathBuf,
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
    let built = options.built.as_ref().map(open).transpose()?;
    let found = show_progress(|step| disassemble_with(story, &[], true, step))?;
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
