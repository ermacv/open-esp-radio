//! `cargo passes`: the passes of `oer-tools-test-passes-program`, compiled as an image is, and those of `oer-tools-test-passes-chip` over the chip's own port, run on
//! the evaluator and counted in instructions: each case, the engine's steps, and its functions
//! with the lines of the code's cache that each takes. With `--against` a checkout of another
//! revision is counted beside it. A report: no number fails.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use clap::{CommandFactory as _, Parser};
use oer_os_process::Parent;

use crate::words::Words;

mod build;
mod chip;
mod copies;
mod count;
mod document;
mod image;
mod names;
mod programs;
mod report;
mod words;

pub(crate) type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Parser)]
#[command(
    about = "What the cases of the passes cost in instructions, by owner, by step and by function"
)]
struct Cli {
    /// A checkout of another revision, counted beside this one.
    #[arg(long, value_name = "CHECKOUT")]
    against: Option<PathBuf>,
    /// The program counted alone, by its name; every one that the checkout has when it is not given.
    #[arg(long, value_name = "NAME")]
    program: Option<String>,
    /// The image whose radio's numbers the program is built with, in place of the one that it names.
    #[arg(long, value_name = "PACKAGE", requires = "program")]
    image: Option<String>,
    /// The cases whose names hold this; every one when it is not given.
    #[arg(long, value_name = "TEXT", default_value = "")]
    case: String,
    /// The functions printed of each list, the dearest first.
    #[arg(long, value_name = "NUMBER", default_value_t = 25)]
    functions: usize,
}

/// What a checkout's cases came to.
#[derive(Default)]
struct Counted {
    cases: Vec<count::Case>,
    /// Of each that did not come to its end, its name and why: an image may have fewer places than a case asks for.
    failed: Vec<String>,
}

/// The cases of the checkout at `root` that `cli` asks for; none where no package of it has a program of the passes. A
/// program none of whose cases is asked for is built all the same: it is what knows their names.
fn counted(parent: Parent, root: &Path, cli: &Cli) -> Result<Option<Counted>> {
    let workspace = oer_build_image_build::manifest::workspace_metadata(parent, root)?;
    let programs = programs::of(&workspace)?;
    if programs.is_empty() {
        return Ok(None);
    }
    let mut counted = Counted::default();
    for of in programs::asked(programs, cli.program.as_deref(), cli.image.as_deref())? {
        let built = build::program(parent, root, &workspace, &of)?;
        let words = Arc::new(match &of.words {
            Some(named) => Words::read(root, named)?,
            None => Words::default(),
        });
        let image = image::Image::read(&built.elf, of.bus, &words)
            .map_err(|error| format!("{}: {error}", of.name))?;
        let mut around = words.around.clone();
        around.push(of.name.replace('-', "_"));
        let wanted = |(_, case): &(u32, &image::Case)| case.name.contains(&cli.case);
        for case in (0..).zip(&image.cases).filter(wanted) {
            match count::count(&image, case, built.misaligned, (of.bus, &words, &around)) {
                Ok(case) => counted.cases.push(case),
                Err(error) => counted.failed.push(format!("{}: {error}", case.1.name)),
            }
        }
    }
    Ok(Some(counted))
}

fn run(parent: Parent, cli: &Cli) -> Result<()> {
    let root = oer_build_repository_checkout::built_root();
    // The two know nothing of each other, and each is one long link.
    let (now, before) = std::thread::scope(|scope| {
        let other = cli.against.as_ref().map(|checkout| {
            scope.spawn(move || counted(parent, &std::path::absolute(checkout)?, cli))
        });
        let now = counted(parent, &root, cli);
        let before = other.map(|other| {
            other
                .join()
                .unwrap_or_else(|_| Err("the count of the other checkout panicked".into()))
        });
        (now, before)
    });
    let now = now?.ok_or_else(|| format!("{} has no program of the passes", root.display()))?;
    let before = before.transpose()?.flatten();
    let failed: Vec<_> = core::iter::once(&now)
        .chain(&before)
        .flat_map(|counted| &counted.failed)
        .collect();
    if let (Some(checkout), None) = (&cli.against, &before) {
        println!(
            "{} has no program of the passes: nothing to compare with.\n",
            checkout.display()
        );
    }
    let was = before.as_ref().map(|before| before.cases.as_slice());
    print!("{}", report::text(&now.cases, was, cli.functions));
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
    let page = write(&root, &report::page(&now.cases, was, &of))?;
    eprintln!("passes: the page is {}", page.display());
    if failed.is_empty() {
        return Ok(());
    }
    for case in &failed {
        eprintln!("passes: {case}");
    }
    Err(format!(
        "{} cases did not come to their end and are not in the report",
        failed.len()
    )
    .into())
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
