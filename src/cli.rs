//! The command line.
mod facts;
mod idioms;
mod play;
mod roundtrip;
mod zap;

use crate::{Conflict, Disassembly, Info, Story, audit_with, disassemble_with, lift};
use clap::{Args, Parser, Subcommand};
use indicatif::{ProgressBar, ProgressStyle};
use std::{
    error::Error,
    ffi::OsString,
    io::{self, BufWriter, ErrorKind, Write},
    path::PathBuf,
};

/// Read and run Z-machine story files of versions 3 to 8.
#[derive(Parser)]
#[command(name = "dezorkify", version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Compare archived stories with ZILF builds of trusted source and recovered ZIL.
    Roundtrip(roundtrip::Options),
    /// Print the header, memory map, objects, dictionary and abbreviations.
    Info {
        story: PathBuf,
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// Print the instructions.
    Disasm(Disasm),
    /// Print the meaning of each routine as a module of MLIR.
    Pcode(Code),
    /// Print what the analysis of p-code found at some instructions.
    Facts(facts::Show),
    /// Interpret the code: print the exits and the grammar that it has in terms of its source.
    Idioms(idioms::Name),
    /// Write a story of version 3 as assembly for ZAPF, the assembler of ZILF.
    Zap(zap::Write),
    /// Measure ZIL text in a file or source directory without executing it.
    ZilMetrics {
        path: PathBuf,
        /// Compare a recovered file with original ZIL.
        #[arg(long)]
        original: Option<PathBuf>,
    },
    /// Write editable ZIL for ZILF.
    Zil {
        #[command(flatten)]
        code: Code,
        /// Try Inform dispatch inference and text packing.
        #[arg(long)]
        experimental_inform: bool,
        /// Write per-routine quality measures and distributions as JSON.
        #[arg(long, value_name = "FILE")]
        metrics: Option<PathBuf>,
        /// Write the versioned recovery IR with original IDs and ZIL byte spans.
        #[arg(long, value_name = "FILE")]
        ir: Option<PathBuf>,
        /// Include V3 byte-addressable story memory in the private IR.
        #[arg(long, requires = "ir")]
        initial_memory: bool,
        /// Compare normalized routines with the rebuilt story.
        #[arg(long, value_name = "FILE", requires = "metrics")]
        built: Option<PathBuf>,
    },
    /// Say what every byte is, and list what does not fit together. Exit with 1 at a conflict of
    /// code that is reached from the start.
    Audit {
        story: PathBuf,
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// Play a story with one input for each line.
    Run(play::Run),
    /// Repeat inputs until the state comes again or the story ends.
    Repeat(play::Repeat),
    /// Measure how fast the turns of a session run.
    Bench(play::Bench),
    /// Change memory to take the sides of branches that random play does not.
    Explore(play::Explore),
}

/// The routines that a command is about.
#[derive(Args)]
struct Code {
    story: PathBuf,
    /// Also start from the routine with its header at this address.
    #[arg(long, value_name = "HEX", value_parser = hexadecimal)]
    routine: Vec<u32>,
    /// Do not look for routines that nothing known calls.
    #[arg(long)]
    no_sweep: bool,
}

impl Code {
    fn find(&self) -> Result<(Story, Disassembly), Box<dyn Error>> {
        let story = open(&self.story)?;
        let found =
            show_progress(|step| disassemble_with(&story, &self.routine, !self.no_sweep, step))?;
        Ok((story, found))
    }
}

#[derive(Args)]
struct Disasm {
    #[command(flatten)]
    code: Code,
    /// Print JSON.
    #[arg(long, conflicts_with = "dot")]
    json: bool,
    /// Print a graph of basic blocks in the DOT language.
    #[arg(long)]
    dot: bool,
}

fn hexadecimal(text: &str) -> Result<u32, std::num::ParseIntError> {
    u32::from_str_radix(text.strip_prefix("0x").unwrap_or(text), 16)
}

fn open(path: &PathBuf) -> Result<Story, Box<dyn Error>> {
    let named = |e: &dyn Error| format!("{}: {e}", path.display());
    let bytes = std::fs::read(path).map_err(|e| named(&e))?;
    Ok(Story::new(bytes).map_err(|e| named(&e))?)
}

/// Do something that reports the bytes that it has passed and their total.
fn show_progress<T>(work: impl FnOnce(&dyn Fn(u32, u32)) -> T) -> Result<T, Box<dyn Error>> {
    let style = ProgressStyle::with_template("{bar:40} {bytes}/{total_bytes} {bytes_per_sec}")?;
    let bar = ProgressBar::new(0).with_style(style);
    let done = work(&|done, total| {
        bar.set_length(total.into());
        bar.set_position(done.into());
    });
    bar.finish_and_clear();
    Ok(done)
}

/// Whether nothing is wrong with the story.
fn run(command: &Command) -> Result<bool, Box<dyn Error>> {
    let mut good = true;
    let mut out = BufWriter::new(io::stdout().lock());
    match command {
        Command::Roundtrip(options) => return roundtrip::run(options),
        Command::Info { story, json } => {
            let info = Info::new(&open(story)?)?;
            match json {
                true => serde_json::to_writer(&mut out, &info)?,
                false => info.listing(&mut out)?,
            }
        }
        Command::Disasm(options) => {
            let (_, found) = options.code.find()?;
            match (options.json, options.dot) {
                (true, _) => serde_json::to_writer(&mut out, &found)?,
                (_, true) => found.dot(&mut out)?,
                _ => found.listing(&mut out)?,
            }
        }
        Command::Pcode(options) => {
            let (story, found) = options.find()?;
            lift(&story, &found, &mut out)?;
        }
        Command::Facts(options) => facts::show(options, &open(&options.story)?, &mut out)?,
        Command::Idioms(options) => idioms::name(options, &open(&options.story)?, &mut out)?,
        Command::Zap(options) => zap::write(options, &open(&options.story)?, &mut out)?,
        Command::ZilMetrics { path, original } => {
            let zil = roundtrip::quality::scan(path, original.as_deref())?;
            serde_json::to_writer_pretty(&mut out, &serde_json::json!({"quality":{"zil":zil}}))?;
        }
        Command::Zil {
            experimental_inform,
            code,
            metrics,
            ir,
            initial_memory,
            built,
        } => {
            let start = std::time::Instant::now();
            let (story, found) = code.find()?;
            let (text, mut report, sidecar) = if ir.is_some() {
                let result = crate::zil_ir::from_disassembly(
                    &story,
                    &found,
                    crate::zil_ir::Options {
                        sweep: !code.no_sweep,
                        routines: code.routine.clone(),
                        experimental_inform: *experimental_inform,
                        initial_memory: *initial_memory,
                    },
                )?;
                (result.text, result.metrics, Some(result.ir))
            } else {
                let (text, report) = crate::zil::write(&story, &found, *experimental_inform)?;
                (text, report, None)
            };
            let elapsed = start.elapsed();
            if let (Some(path), Some(sidecar)) = (ir, sidecar) {
                let destination = |p: &PathBuf| -> io::Result<PathBuf> {
                    if p.exists() {
                        return p.canonicalize();
                    }
                    let mut file = std::env::current_dir()?.join(p);
                    let name = file.file_name().ok_or(ErrorKind::InvalidInput)?.to_owned();
                    file.pop();
                    Ok(file.canonicalize()?.join(name))
                };
                let output = destination(path)?;
                for other in [Some(&code.story), built.as_ref(), metrics.as_ref()]
                    .into_iter()
                    .flatten()
                {
                    if output == destination(other)? {
                        return Err("choose a distinct IR output file".into());
                    }
                }
                let mut temp = tempfile::NamedTempFile::new_in(
                    output.parent().ok_or("invalid IR output path")?,
                )?;
                let mut file = BufWriter::new(&mut temp);
                serde_json::to_writer(&mut file, &sidecar)?;
                file.flush()?;
                drop(file);
                temp.persist(output)?;
            }
            if let Some(path) = built {
                report["comparison"] = crate::zil::metrics::compare(&story, &found, &open(path)?)?;
            }
            if let Some(path) = metrics {
                report["quality"] = roundtrip::quality::families(
                    &report,
                    elapsed,
                    roundtrip::source::standalone(&text),
                );
                std::fs::write(path, serde_json::to_vec_pretty(&report)?)?;
            }
            out.write_all(text.as_bytes())?;
        }
        Command::Audit { story, json } => {
            let story = open(story)?;
            let found = show_progress(|step| audit_with(&story, step))?;
            match json {
                true => serde_json::to_writer(&mut out, &found)?,
                false => found.listing(&mut out)?,
            }
            good = !found.conflicts.iter().any(Conflict::is_error);
        }
        Command::Run(options) => play::run(options, open(&options.story)?, &mut out)?,
        Command::Repeat(options) => play::repeat(options, open(&options.story)?, &mut out)?,
        Command::Bench(options) => play::bench(options, open(&options.story)?, &mut out)?,
        Command::Explore(options) => play::explore(options, open(&options.story)?, &mut out)?,
    }
    out.flush()?;
    Ok(good)
}

/// Whether an error is that the reader of the output has gone.
fn closed(error: &(dyn Error + 'static)) -> bool {
    let json = error.downcast_ref::<serde_json::Error>();
    let kind = json.and_then(serde_json::Error::io_error_kind);
    let plain = error.downcast_ref::<io::Error>().map(io::Error::kind);
    kind.or(plain) == Some(ErrorKind::BrokenPipe)
}

/// Run the command with its arguments, of which the first is its name. Returns whether all went
/// well.
pub fn main(arguments: impl IntoIterator<Item = OsString>) -> bool {
    let error = match Cli::try_parse_from(arguments) {
        Ok(cli) => match run(&cli.command) {
            Ok(good) => return good,
            Err(e) if closed(&*e) => return true,
            Err(e) => format!("error: {e}"),
        },
        Err(e) if !e.use_stderr() => return e.print().is_ok(),
        Err(e) => {
            let text = e.to_string();
            let lines = text.lines().take_while(|line| !line.is_empty());
            lines.map(str::trim).collect::<Vec<_>>().join(" ")
        }
    };
    eprintln!("{error}");
    false
}
