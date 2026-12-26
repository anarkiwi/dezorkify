//! The command line.
mod play;

use clap::{Args, Parser, Subcommand};
use dezorkify::{Conflict, Info, Story, audit_with, disassemble_with};
use indicatif::{ProgressBar, ProgressStyle};
use std::{
    error::Error,
    io::{self, BufWriter, ErrorKind, Write},
    path::PathBuf,
    process::ExitCode,
};

/// Batches allocate and free many small pages on all threads.
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

/// Read and run Z-machine story files of versions 3 to 8.
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Print the header, memory map, objects, dictionary and abbreviations.
    Info {
        story: PathBuf,
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// Print the instructions.
    Disasm(Disasm),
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
}

#[derive(Args)]
struct Disasm {
    story: PathBuf,
    /// Print JSON.
    #[arg(long, conflicts_with = "dot")]
    json: bool,
    /// Print a graph of basic blocks in the DOT language.
    #[arg(long)]
    dot: bool,
    /// Also start from the routine with its header at this address.
    #[arg(long, value_name = "HEX", value_parser = hexadecimal)]
    routine: Vec<u32>,
    /// Do not look for routines that nothing known calls.
    #[arg(long)]
    no_sweep: bool,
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

fn run(command: &Command) -> Result<ExitCode, Box<dyn Error>> {
    let mut code = ExitCode::SUCCESS;
    let mut out = BufWriter::new(io::stdout().lock());
    match command {
        Command::Info { story, json } => {
            let info = Info::new(&open(story)?)?;
            match json {
                true => serde_json::to_writer(&mut out, &info)?,
                false => info.listing(&mut out)?,
            }
        }
        Command::Disasm(options) => {
            let (story, sweep) = (open(&options.story)?, !options.no_sweep);
            let found =
                show_progress(|step| disassemble_with(&story, &options.routine, sweep, step))?;
            match (options.json, options.dot) {
                (true, _) => serde_json::to_writer(&mut out, &found)?,
                (_, true) => found.dot(&mut out)?,
                _ => found.listing(&mut out)?,
            }
        }
        Command::Audit { story, json } => {
            let story = open(story)?;
            let found = show_progress(|step| audit_with(&story, step))?;
            match json {
                true => serde_json::to_writer(&mut out, &found)?,
                false => found.listing(&mut out)?,
            }
            if found.conflicts.iter().any(Conflict::is_error) {
                code = ExitCode::FAILURE;
            }
        }
        Command::Run(options) => play::run(options, open(&options.story)?, &mut out)?,
        Command::Repeat(options) => play::repeat(options, open(&options.story)?, &mut out)?,
        Command::Bench(options) => play::bench(options, open(&options.story)?, &mut out)?,
    }
    out.flush()?;
    Ok(code)
}

/// Whether an error is that the reader of the output has gone.
fn closed(error: &(dyn Error + 'static)) -> bool {
    let json = error.downcast_ref::<serde_json::Error>();
    let kind = json.and_then(serde_json::Error::io_error_kind);
    let plain = error.downcast_ref::<io::Error>().map(io::Error::kind);
    kind.or(plain) == Some(ErrorKind::BrokenPipe)
}

fn main() -> ExitCode {
    let error = match Cli::try_parse() {
        Ok(cli) => match run(&cli.command) {
            Ok(code) => return code,
            Err(e) if closed(&*e) => return ExitCode::SUCCESS,
            Err(e) => format!("error: {e}"),
        },
        Err(e) if !e.use_stderr() => e.exit(),
        Err(e) => {
            let text = e.to_string();
            let lines = text.lines().take_while(|line| !line.is_empty());
            lines.map(str::trim).collect::<Vec<_>>().join(" ")
        }
    };
    eprintln!("{error}");
    ExitCode::FAILURE
}
