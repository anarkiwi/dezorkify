//! The command `facts`.
use super::hexadecimal;
use crate::{Facts, Operation, Story};
use clap::Args;
use std::{error::Error, io::Write, path::PathBuf};

#[derive(Args)]
pub struct Show {
    pub story: PathBuf,
    /// What `z-analyze` wrote with its option `facts`.
    facts: PathBuf,
    /// Instructions. Without any, print what all facts rest on.
    #[arg(value_name = "HEX", value_parser = hexadecimal)]
    addresses: Vec<u32>,
    /// Print JSON.
    #[arg(long)]
    json: bool,
}

pub fn show(options: &Show, story: &Story, out: &mut impl Write) -> Result<(), Box<dyn Error>> {
    let named = |e: &dyn Error| format!("{}: {e}", options.facts.display());
    let bytes = std::fs::read(&options.facts).map_err(|e| named(&e))?;
    let facts = Facts::read(&bytes, story).map_err(|e| named(&e))?;
    if !facts.about.unknown.is_empty() {
        let names = facts.about.unknown.join(", ");
        eprintln!("this version does not know {names} of the facts");
    }
    if options.addresses.is_empty() {
        match options.json {
            true => serde_json::to_writer(&mut *out, &facts.about)?,
            false => writeln!(out, "{}", facts.about)?,
        }
        return Ok(());
    }
    let mut all: Vec<Operation> = Vec::new();
    for &pc in &options.addresses {
        let before = all.len();
        all.extend(facts.at(pc));
        if all.len() == before {
            return Err(format!("there are no facts at {pc:x}").into());
        }
    }
    match options.json {
        true => serde_json::to_writer(&mut *out, &all)?,
        false => all
            .iter()
            .try_for_each(|operation| writeln!(out, "{operation}"))?,
    }
    Ok(())
}
