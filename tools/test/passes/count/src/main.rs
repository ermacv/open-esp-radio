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

use crate::places::Places;
use crate::programs::Program;
use crate::words::Words;

mod build;
mod calls;
mod chip;
mod copies;
mod count;
mod document;
mod growth;
mod image;
mod names;
mod never;
mod places;
mod programs;
mod report;
mod spread;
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
    /// The functions of its programs.
    functions: never::Functions,
}

/// A program that is built and read, and those of its cases that are counted.
struct Ready {
    image: image::Image,
    misaligned: oer_build_chip_facts::MisalignedAccess,
    bus: programs::Bus,
    words: Arc<Words>,
    /// The packages that stand around what is counted.
    around: Vec<String>,
    /// By their places among the image's.
    cases: Vec<usize>,
}

/// The programs of the checkout at `root` that `cli` asks for; none where no package of it has one. A program none of whose
/// cases is asked for is built all the same: it is what knows their names. With `elf` the one that is asked for is that file,
/// by the words and the bus that its package declares.
fn ready(parent: Parent, root: &Path, cli: &Cli, elf: Option<&Path>) -> Result<Option<Vec<Ready>>> {
    let workspace = oer_build_image_build::manifest::workspace_metadata(parent, root)?;
    let programs = programs::of(&workspace)?;
    if programs.is_empty() {
        return Ok(None);
    }
    let asked = programs::asked(programs, cli.program.as_deref(), cli.image.as_deref())?;
    let built = match (elf, asked.as_slice()) {
        (Some(elf), [of]) => vec![build::Built {
            elf: std::fs::read(elf).map_err(|error| format!("{}: {error}", elf.display()))?,
            misaligned: build::misaligned(root, &of.chip)?,
        }],
        (Some(_), _) => return Err("one program is asked for with an ELF".into()),
        (None, asked) => {
            let checkouts = if cli.against.is_some() { 2 } else { 1 };
            build::programs(parent, root, &workspace, asked, checkouts)?
        }
    };
    let programs: Vec<_> = asked.iter().zip(built).collect();
    let ready = spread::spread(&programs, spread::cores(), |(of, built)| {
        read(root, of, built, &cli.case).map_err(|error| format!("{}: {error}", of.name))
    })?;
    Ok(Some(
        ready.into_iter().collect::<std::result::Result<_, _>>()?,
    ))
}

/// The program `of`, `built`, with the words of the checkout at `root`, and its cases whose names hold `text`.
fn read(root: &Path, of: &Program, built: &build::Built, text: &str) -> Result<Ready> {
    let words = Arc::new(match &of.words {
        Some(named) => Words::read(root, named)?,
        None => Words::default(),
    });
    image::steps_are_there(&built.elf, &words)?;
    let image = image::Image::read(&built.elf, of.bus, &words)?;
    // A way that grows is counted at all its points or at none.
    let called = |case: &image::Case| match &case.point {
        Some(point) => point.way.contains(text),
        None => case.name.contains(text),
    };
    let cases = image.cases.iter().enumerate();
    let cases = cases
        .filter(|(_, case)| called(case))
        .map(|(at, _)| at)
        .collect();
    let own = of.name.replace('-', "_");
    if !names::has_one_of(image.functions.iter().map(|of| of.name.as_str()), &own) {
        return Err("the ELF has no function of this program: it is another's".into());
    }
    let mut around = words.around.clone();
    around.push(own);
    Ok(Ready {
        image,
        misaligned: built.misaligned,
        bus: of.bus,
        words,
        around,
        cases,
    })
}

/// The cases of `checkouts`, each run by itself, with all the cores for all of them.
fn count(checkouts: &[&[Ready]]) -> Result<Vec<Counted>> {
    let programs = checkouts.iter().enumerate();
    let programs: Vec<_> = programs
        .flat_map(|(of, checkout)| checkout.iter().map(move |program| (of, program)))
        .map(|(of, program)| {
            let places = Places::of(&program.image, &program.words, &program.around);
            (of, program, places)
        })
        .collect();
    let mut work = Vec::new();
    for (of, program, places) in &programs {
        work.extend(
            program
                .cases
                .iter()
                .map(|case| (*of, *program, places, *case)),
        );
    }
    let results = spread::spread(&work, spread::cores(), |(_, program, places, at)| {
        let case = program.image.cases.get(*at);
        let case = case.ok_or("the program has no such case")?;
        let told = (program.bus, &program.words, *places);
        count::count(&program.image, case, program.misaligned, told)
            .map_err(|error| format!("{}: {error}", case.name))
    })?;
    let mut counted: Vec<_> = checkouts.iter().map(|_| Counted::default()).collect();
    for ((of, ..), result) in work.iter().zip(results) {
        if let Some(counted) = counted.get_mut(*of) {
            match result {
                Ok(case) => counted.cases.push(case),
                Err(error) => counted.failed.push(error),
            }
        }
    }
    for (of, _, places) in &programs {
        if let Some(counted) = counted.get_mut(*of) {
            places.functions(&mut counted.functions);
        }
    }
    Ok(counted)
}

fn run(parent: Parent, cli: &Cli) -> Result<()> {
    let root = oer_build_repository_checkout::built_root();
    // The two know nothing of each other, and each is one long link.
    let (now, before) = std::thread::scope(|scope| {
        let other = cli.against.as_ref().map(|checkout| {
            scope.spawn(move || ready(parent, &std::path::absolute(checkout)?, cli, None))
        });
        let now = ready(parent, &root, cli, cli.elf.as_deref());
        let before = other.map(|other| {
            other
                .join()
                .unwrap_or_else(|_| Err("the build of the other checkout panicked".into()))
        });
        (now, before)
    });
    let now = now?.ok_or_else(|| format!("{} has no program of the passes", root.display()))?;
    let before = before.transpose()?.flatten();
    let checkouts: Vec<_> = core::iter::once(&now)
        .chain(&before)
        .map(Vec::as_slice)
        .collect();
    let mut counted = count(&checkouts)?.into_iter();
    let now = counted.next().unwrap_or_default();
    let before = counted.next();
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
    // What is not asked for is not said to be run by no case.
    let whole = cli.program.is_none() && cli.case.is_empty();
    let all = whole.then_some(&now.functions);
    print!(
        "{}",
        report::text(&now.cases, was, all, (cli.functions, !cli.case.is_empty()))
    );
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
