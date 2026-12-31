//! `cargo passes`: the passes of `oer-tools-test-passes-program`, compiled as an image is, and those of `oer-tools-test-passes-chip` over the chip's own port, run on
//! the evaluator and counted in instructions: each case, the engine's steps, and its functions
//! with the lines of the code's cache that each takes. With `--against` a checkout of another
//! revision is counted beside it. A report: no number fails.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{CommandFactory as _, Parser};
use oer_os_process::Parent;

mod build;
mod chip;
mod copies;
mod count;
mod document;
mod image;
mod names;
mod report;

pub(crate) type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Parser)]
#[command(
    about = "What a pass of the data engine and a turn of the network cost in instructions, by step and by function"
)]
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

/// The cases of the checkout at `root` whose names hold `text`; none where it has no program. A program whose
/// cases are none of them is built all the same: it is what knows their names.
fn counted(parent: Parent, root: &Path, text: &str) -> Result<Option<Vec<count::Case>>> {
    let mut cases = None;
    for of in build::Of::ALL {
        let Some(program) = build::program(parent, root, of)? else {
            continue;
        };
        let image = image::Image::read(&program.elf, of)?;
        let cases = cases.get_or_insert_with(Vec::new);
        let wanted = |(_, case): &(u32, &image::Case)| case.name.contains(text);
        for case in (0..).zip(&image.cases).filter(wanted) {
            cases.push(count::count(&image, case, program.misaligned)?);
        }
    }
    Ok(cases)
}

fn run(parent: Parent, cli: &Cli) -> Result<()> {
    let root = oer_build_repository_checkout::built_root();
    // The two know nothing of each other, and each is one long link.
    let (now, before) = std::thread::scope(|scope| {
        let other = cli.against.as_ref().map(|checkout| {
            scope.spawn(move || counted(parent, &std::path::absolute(checkout)?, &cli.case))
        });
        let now = counted(parent, &root, &cli.case);
        let before = other.map(|other| {
            other
                .join()
                .unwrap_or_else(|_| Err("the count of the other checkout panicked".into()))
        });
        (now, before)
    });
    let now = now?.ok_or_else(|| format!("{} has no program of the passes", root.display()))?;
    let before = before.transpose()?.flatten();
    if let (Some(checkout), None) = (&cli.against, &before) {
        println!(
            "{} has no program of the passes: nothing to compare with.\n",
            checkout.display()
        );
    }
    print!("{}", report::text(&now, before.as_deref(), cli.functions));
    let of = match (&cli.against, &before) {
        (Some(checkout), Some(_)) => format!(
            "{} beside {}",
            revision(parent, &root)?,
            revision(parent, checkout)?
        ),
        _ => revision(parent, &root)?,
    };
    let of = match cli.case.as_str() {
        "" => of,
        case => format!("{of}, the cases with \"{case}\" in their names alone"),
    };
    let page = write(&root, &report::page(&now, before.as_deref(), &of))?;
    eprintln!("passes: the page is {}", page.display());
    Ok(())
}

/// The revision of the checkout at `root`, as a reader names it.
fn revision(parent: Parent, root: &Path) -> Result<String> {
    use oer_build_repository_checkout::git;
    let commit = git::text(parent, root, ["rev-parse", "--short=9", "HEAD"])?;
    let changes = git::text(parent, root, ["status", "--porcelain", "-uno"])?;
    Ok(if changes.trim().is_empty() {
        commit.trim().to_owned()
    } else {
        format!("{} (dirty)", commit.trim())
    })
}

/// Write `page` beside those of the images, and the page to begin with, which links it; its path.
fn write(root: &Path, page: &str) -> Result<PathBuf> {
    let fs = &oer_os_files::Host;
    let directory = root.join("target/fw");
    oer_os_files::create_directories(fs, &directory, oer_os_files::jsonl::Durability::Cached)?;
    let path = directory.join(oer_build_image_report::index::PASSES);
    oer_os_files::write(fs, &path, page.as_bytes(), oer_os_files::NEW_FILE_MODE)?;
    oer_build_image_build::index::write(fs, root)?;
    Ok(path)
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
