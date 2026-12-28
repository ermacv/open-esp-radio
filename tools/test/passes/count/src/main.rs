//! `cargo passes`: the passes of `oer-tools-test-passes-program`, compiled as an image is, run on
//! the evaluator and counted in instructions: each case, the engine's steps, and its functions
//! with the lines of the code's cache that each takes. With `--against` a checkout of another
//! revision is counted beside it. A report: no number fails.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{CommandFactory as _, Parser};
use oer_os_process::Parent;

mod build;
mod count;
mod image;
mod names;
mod report;

pub(crate) type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Parser)]
#[command(about = "What a pass of the data engine costs in instructions, by step and by function")]
struct Cli {
    /// A checkout of another revision, counted beside this one.
    #[arg(long, value_name = "CHECKOUT")]
    against: Option<PathBuf>,
    /// The cases whose names hold this; every one when it is not given.
    #[arg(long, value_name = "TEXT", default_value = "")]
    case: String,
    /// The functions printed of each list, the dearest first.
    #[arg(long, value_name = "NUMBER", default_value_t = 25)]
    functions: usize,
}

/// The cases of the checkout at `root` whose names hold `text`; none where it has no program.
fn counted(parent: Parent, root: &Path, text: &str) -> Result<Option<Vec<count::Case>>> {
    let Some(elf) = build::program(parent, root)? else {
        return Ok(None);
    };
    let image = image::Image::read(&elf)?;
    let mut cases = Vec::new();
    for case in image.cases.iter().filter(|case| case.name.contains(text)) {
        cases.push(count::count(&image, case)?);
    }
    Ok(Some(cases))
}

fn run(parent: Parent, cli: &Cli) -> Result<()> {
    let root = oer_build_repository_checkout::built_root();
    let Some(now) = counted(parent, &root, &cli.case)? else {
        return Err(format!("{} has no program of the passes", root.display()).into());
    };
    let before = match &cli.against {
        Some(checkout) => {
            let before = counted(parent, &std::path::absolute(checkout)?, &cli.case)?;
            if before.is_none() {
                println!(
                    "{} has no program of the passes: nothing to compare with.\n",
                    checkout.display()
                );
            }
            before
        }
        None => None,
    };
    print!("{}", report::text(&now, before.as_deref(), cli.functions));
    Ok(())
}

fn tool(parent: Parent) -> ExitCode {
    if oer_os_command_line::requested() {
        let tree = oer_os_command_line::command_tree(&Cli::command(), &[String::from("passes")]);
        return match oer_os_command_line::json(&tree) {
            Ok(json) => {
                println!("{json}");
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("passes: {error}");
                ExitCode::FAILURE
            }
        };
    }
    match run(parent, &Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("passes: {error}");
            ExitCode::FAILURE
        }
    }
}

fn main() -> oer_os_process::stub::Role<ExitCode> {
    oer_os_process::route(tool)
}
