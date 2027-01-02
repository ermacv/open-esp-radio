//! `cargo passes`: the passes of `oer-tools-test-passes-program`, compiled as an image is, and those of `oer-tools-test-passes-chip` over the chip's own port, run on
//! the evaluator and counted in instructions: each case, the engine's steps, and its functions
//! with the lines of the code's cache that each takes. With `--against` a checkout of another
//! revision is counted beside it. A report: no number fails.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{CommandFactory as _, Parser};
use oer_host_os_process::Parent;

use crate::asked::At;
use crate::checkout::{Asked, Read, ready};

mod asked;
mod beacon;
mod build;
mod calls;
mod checkout;
mod chip;
mod copies;
mod count;
mod document;
mod frames;
mod growth;
mod history;
mod history_page;
mod image;
mod lease;
mod names;
mod never;
mod nightly;
mod path;
mod places;
mod played;
mod programs;
mod radio;
mod renamed;
mod report;
mod run;
mod scenario;
mod spread;
mod stream;
mod words;

pub(crate) type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(clap::Subcommand)]
enum What {
    /// What the cases cost by the merges of main, and which merge moved them.
    History(nightly::Cli),
    /// What runs for the frames of a program's role, for who makes an image: of a program that is built already, and with
    /// nothing built.
    Path(path::Cli),
}

#[derive(Parser)]
#[command(
    args_conflicts_with_subcommands = true,
    about = "What the cases of the passes cost in instructions, by owner, by step and by function"
)]
struct Cli {
    #[command(subcommand)]
    what: Option<What>,
    /// A checkout of another revision, counted beside this one.
    #[arg(long, value_name = "CHECKOUT")]
    against: Option<PathBuf>,
    /// The program counted alone, by its name; every one that the checkout has when it is not given.
    #[arg(long, value_name = "NAME")]
    program: Option<String>,
    /// The image whose radio's numbers the program is built with, in place of the one that it names.
    #[arg(long, value_name = "PACKAGE", requires = "program")]
    image: Option<String>,
    /// An ELF of the program that was built before, counted in place of building it.
    #[arg(
        long,
        value_name = "FILE",
        requires = "program",
        conflicts_with = "image"
    )]
    elf: Option<PathBuf>,
    /// The cases whose names hold this; every one when it is not given.
    #[arg(long, value_name = "TEXT", default_value = "")]
    case: String,
    /// One point of what grows, a number for each of its axes, as `8` or `2,32`: it is counted as a case by itself. A
    /// scenario is played at any number, be it in its list or not.
    #[arg(long, value_name = "NUMBERS", requires = "case", value_parser = At::read)]
    at: Option<At>,
    /// Everything is printed, and not what a reader wants first alone.
    #[arg(long)]
    whole: bool,
    /// The functions printed of each list, the dearest first.
    #[arg(long, value_name = "NUMBER", default_value_t = 25)]
    functions: usize,
}

fn run(parent: Parent, cli: &Cli) -> Result<()> {
    let root = oer_build_repository_checkout::built_root();
    match &cli.what {
        Some(What::History(history)) => return nightly::run(parent, &root, history),
        Some(What::Path(asked)) => {
            print!("{}", path::run(&root, asked)?);
            return Ok(());
        }
        None => {}
    }
    let asked = Asked {
        program: cli.program.as_deref(),
        image: cli.image.as_deref(),
        elf: cli.elf.as_deref(),
        case: &cli.case,
        at: cli.at.as_ref(),
        words: Read::Whole,
        checkouts: if cli.against.is_some() { 2 } else { 1 },
    };
    let others = Asked { elf: None, ..asked };
    // The two know nothing of each other, and each is one long link.
    let (now, before) = std::thread::scope(|scope| {
        let other = cli.against.as_ref().map(|checkout| {
            let others = &others;
            scope.spawn(move || ready(parent, &std::path::absolute(checkout)?, others))
        });
        let now = ready(parent, &root, &asked);
        let before = other.map(|other| {
            other
                .join()
                .unwrap_or_else(|_| Err("the build of the other checkout panicked".into()))
        });
        (now, before)
    });
    let now = now?.ok_or_else(|| format!("{} has no program of the passes", root.display()))?;
    if let Some(why) = checkout::nothing_asked(&now, &asked) {
        return Err(why.into());
    }
    let before = before.transpose()?.flatten();
    let checkouts: Vec<_> = core::iter::once(&now)
        .chain(&before)
        .map(Vec::as_slice)
        .collect();
    let mut counted = checkout::cases(&checkouts)?.into_iter();
    let now = counted.next().unwrap_or_default();
    let mut before = counted.next();
    if let Some(before) = &mut before {
        renamed::cases(&mut before.cases);
    }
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
    if let (Some(checkout), Some(before)) = (&cli.against, &before)
        && let Some(hint) = counting_hint(parent, &root, checkout, (before, &now))?
    {
        println!("{hint}\n");
    }
    // What is not asked for is not said to be run by no case.
    let whole = cli.program.is_none() && cli.case.is_empty();
    let all = whole.then_some(&now.functions);
    let text = if cli.whole || !cli.case.is_empty() {
        report::text(&now.cases, was, all, (cli.functions, !cli.case.is_empty()))
    } else {
        report::screen(&now.cases, was)
    };
    print!("{text}");
    let of = match &cli.elf {
        Some(elf) => elf.display().to_string(),
        None => revision(parent, &root)?,
    };
    let of = match (&cli.against, &before) {
        (Some(checkout), Some(_)) => format!("{of} beside {}", revision(parent, checkout)?),
        _ => of,
    };
    let of = match cli.case.as_str() {
        "" => of,
        case => format!("{of}, the cases with \"{case}\" in their names alone"),
    };
    let page = write(&root, &report::page(&now.cases, was, all, &of))?;
    eprintln!("passes: the page is {}", page.display());
    for case in &now.left_out {
        eprintln!("passes: left out: {case}");
    }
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

/// What is said of a change of the cases alone that moves a number and keeps the number of the counting: the lines of the history
/// would join two numbers that do not compare.
fn counting_hint(
    parent: Parent,
    root: &Path,
    checkout: &Path,
    (before, now): (&checkout::Counted, &checkout::Counted),
) -> Result<Option<String>> {
    use oer_build_repository_checkout::git;
    let was = git::commit(parent, checkout, "HEAD")?;
    let changed = git::lines(parent, root, ["diff", "--name-only", &was])?;
    let workspace = oer_build_image_build::manifest::workspace_metadata(parent, root)?;
    if !programs::is_the_count_alone(&workspace, &programs::of(&workspace)?, &changed) {
        return Ok(None);
    }
    let moved = history::moved_alike(&before.cases, &now.cases);
    Ok((!moved.is_empty()).then(|| {
        format!(
            "**The cases or their count changed, and nothing of what is counted, and {} cases moved by a hundredth or more**: {}. Where a \
             number does not compare with those before, `counting` in the words is raised.",
            moved.len(),
            moved.iter().take(5).cloned().collect::<Vec<_>>().join("; ")
        )
    }))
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
    let fs = &oer_host_os_files::Host;
    let directory = root.join("target/fw");
    oer_host_os_files::create_directories(
        fs,
        &directory,
        oer_host_os_files::jsonl::Durability::Cached,
    )?;
    let path = directory.join(oer_build_image_report::index::PASSES);
    oer_host_os_files::write(fs, &path, page.as_bytes(), oer_host_os_files::NEW_FILE_MODE)?;
    oer_build_image_build::index::write(fs, root)?;
    Ok(path)
}

fn tool(parent: Parent) -> ExitCode {
    if oer_host_os_command_line::requested() {
        let tree =
            oer_host_os_command_line::command_tree(&Cli::command(), &[String::from("passes")]);
        return match oer_host_os_command_line::json(&tree) {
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

fn main() -> oer_host_os_process::stub::Role<ExitCode> {
    oer_host_os_process::route(tool)
}
