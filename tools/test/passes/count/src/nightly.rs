//! `cargo passes history`: what a run a day does with the history. The file is a store of what was counted, and the sources are
//! the truth: whatever it has lost is counted again.

use std::path::{Path, PathBuf};

use clap::{Args, Subcommand};
use oer_build_repository_checkout::git::{self, Worktree};
use oer_os_process::{Parent, Program};

use crate::checkout::{self, Asked, Read};
use crate::history::{Cost, History, Merge, Outcome, Point, moved, search};
use crate::{Result, history_page};

/// The name of the artifact of a run that has the file.
const ARTIFACT: &str = "passes-history";

#[derive(Args)]
pub(crate) struct Cli {
    #[command(subcommand)]
    what: What,
    /// The file of the history.
    #[arg(
        long,
        global = true,
        value_name = "FILE",
        default_value = "target/passes-history/history.jsonl"
    )]
    file: PathBuf,
    /// The branch whose merges it is of.
    #[arg(long, global = true, value_name = "REF", default_value = "origin/main")]
    main: String,
}

#[derive(Subcommand)]
enum What {
    /// Count the newest merge, search for those that moved a case since the point before, and write the page.
    Night {
        /// So many merges are counted at the most in the search.
        #[arg(long, value_name = "NUMBER", default_value_t = 12)]
        most: usize,
    },
    /// Count these merges, as a day that is missing, and write the page.
    Add {
        #[arg(required = true, value_name = "REVISION")]
        revisions: Vec<String>,
    },
    /// Take what the last run of CI on the main branch has, beside what is there.
    Take,
    /// Write the page alone.
    Page,
}

/// The merges of the branch `main`, the first first.
fn merges(parent: Parent, root: &Path, main: &str) -> Result<Vec<Merge>> {
    if git::text(parent, root, ["rev-parse", "--is-shallow-repository"])? != "false" {
        return Err("the checkout has not its whole history, by which the merges are numbered: git fetch --unshallow".into());
    }
    let log = [
        "log",
        "--first-parent",
        "--reverse",
        "--format=%H%x09%ct%x09%cs%x09%s",
        main,
    ];
    let lines = git::lines(parent, root, log)?;
    let merge = |(number, line): (u64, &String)| {
        let mut parts = line.splitn(4, '\t');
        let (revision, time) = (parts.next()?, parts.next()?);
        let (day, subject) = (parts.next()?, parts.next()?);
        Some(Merge {
            revision: revision.to_owned(),
            number,
            time: time.parse().ok()?,
            day: day.to_owned(),
            subject: subject.to_owned(),
        })
    };
    let merges: Option<Vec<_>> = (1..).zip(&lines).map(merge).collect();
    merges.ok_or_else(|| "git tells of a merge in another form".into())
}

/// What the checkout at `root` counts as the revision of `merge`; a count that cannot be made is a point that says why.
fn counted(parent: Parent, root: &Path, merge: &Merge) -> Point {
    let asked = Asked {
        program: None,
        image: None,
        elf: None,
        case: "",
        words: Read::AsFarAsTheyGo,
        checkouts: 1,
    };
    let counted = checkout::ready(parent, root, &asked).and_then(|ready| {
        let ready = ready.ok_or("it has no program of the passes that says what it is")?;
        let mut counted = checkout::cases(&[&ready])?;
        counted.pop().ok_or_else(|| "nothing was counted".into())
    });
    let outcome = match counted {
        Ok(counted) if !counted.cases.is_empty() => Outcome::Counted {
            cases: counted
                .cases
                .iter()
                .map(|case| (case.name.clone(), Cost::of(case)))
                .collect(),
            failed: counted.failed,
        },
        Ok(counted) => Outcome::Missing(format!(
            "no case came to its end: {}",
            counted.failed.first().map_or("", String::as_str)
        )),
        Err(error) => Outcome::Missing(error.to_string()),
    };
    Point {
        merge: merge.clone(),
        outcome,
    }
}

/// Where revisions are counted.
struct Bench<'a> {
    parent: Parent,
    root: &'a Path,
    /// One for all of them, so that each is built upon the one before.
    worktree: Option<Worktree>,
}

impl Bench<'_> {
    /// The point of `merge`: counted in the checkout itself where that is it, and else in a worktree.
    fn count(&mut self, merge: &Merge) -> Result<Point> {
        eprintln!("passes: {} {}", merge.revision, merge.subject);
        let here = git::commit(self.parent, self.root, "HEAD")? == merge.revision
            && git::text(self.parent, self.root, ["status", "--porcelain"])?.is_empty();
        let point = if here {
            counted(self.parent, self.root, merge)
        } else {
            let path = self.root.join("target/passes-history/tree");
            match &self.worktree {
                Some(worktree) => worktree.checkout(&merge.revision)?,
                None => {
                    let detached =
                        Worktree::detached(self.parent, self.root, &path, &merge.revision)?;
                    self.worktree = Some(detached);
                }
            }
            counted(self.parent, &path, merge)
        };
        if let Outcome::Missing(why) = &point.outcome {
            eprintln!("passes: it has no point: {why}");
        }
        Ok(point)
    }
}

/// The file at `path`; an empty history where there is none.
fn read(path: &Path) -> Result<History> {
    match std::fs::read_to_string(path) {
        Ok(text) => {
            History::read(&text).map_err(|error| format!("{}: {error}", path.display()).into())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(History::default()),
        Err(error) => Err(format!("{}: {error}", path.display()).into()),
    }
}

fn write(path: &Path, text: &str) -> Result<()> {
    let fs = &oer_os_files::Host;
    if let Some(directory) = path.parent() {
        oer_os_files::create_directories(fs, directory, oer_os_files::jsonl::Durability::Cached)?;
    }
    oer_os_files::write(fs, path, text.as_bytes(), oer_os_files::NEW_FILE_MODE)?;
    Ok(())
}

/// What the last run of CI on `main` has; none where no run has it.
fn taken(parent: Parent, root: &Path) -> Result<Option<History>> {
    let mut asks = Program::new("gh");
    asks.current_dir(root).args([
        "api",
        &format!("repos/{{owner}}/{{repo}}/actions/artifacts?name={ARTIFACT}&per_page=100"),
        "--jq",
        "[.artifacts[] | select(.expired | not) | select(.workflow_run.head_branch == \"main\")] | first | .workflow_run.id // empty",
    ]);
    let run = String::from_utf8(oer_os_process::capture(parent, &mut asks)?.stdout)?;
    let run = run.trim();
    if run.is_empty() {
        return Ok(None);
    }
    // What a download finds there it refuses to write over.
    let directory = root.join("target/passes-history/taken");
    if directory.exists() {
        std::fs::remove_dir_all(&directory)?;
    }
    let mut takes = Program::new("gh");
    takes
        .current_dir(root)
        .args(["run", "download", run, "--name", ARTIFACT, "--dir"])
        .arg(&directory);
    oer_os_process::run(parent, &mut takes)?;
    let file = directory.join("history.jsonl");
    if !file.exists() {
        return Err(format!("the artifact {ARTIFACT} of run {run} has no history.jsonl").into());
    }
    read(&file).map(Some)
}

pub(crate) fn run(parent: Parent, root: &Path, cli: &Cli) -> Result<()> {
    let file = root.join(&cli.file);
    let mut history = read(&file)?;
    let merges = merges(parent, root, &cli.main)?;
    let newest = merges.last().ok_or("the branch has no merge")?;
    let mut bench = Bench {
        parent,
        root,
        worktree: None,
    };
    let done = match &cli.what {
        What::Page => Ok(()),
        What::Take => take(parent, root, &mut history),
        What::Add { revisions } => add(&mut bench, &mut history, &merges, revisions),
        What::Night { most } => night(&mut bench, &mut history, &merges, *most),
    };
    if let Some(worktree) = bench.worktree {
        worktree.remove()?;
    }
    // What was counted before something failed is kept; what could not be taken is not made to look as if there were none.
    if matches!(cli.what, What::Take) {
        done?;
        write(&file, &history.written()?)?;
    } else {
        write(&file, &history.written()?)?;
        done?;
    }
    let page = root
        .join("target/fw")
        .join(oer_build_image_report::index::HISTORY);
    write(&page, &history_page::page(&history, Some(newest)))?;
    oer_build_image_build::index::write(&oer_os_files::Host, root)?;
    eprintln!(
        "passes: the history is {}, its page {}",
        file.display(),
        page.display()
    );
    Ok(())
}

fn take(parent: Parent, root: &Path, history: &mut History) -> Result<()> {
    let Some(taken) = taken(parent, root)? else {
        eprintln!("passes: no run of CI has the artifact {ARTIFACT}: the history begins here");
        return Ok(());
    };
    for point in taken.points() {
        if history.get(point.merge.number).is_none() {
            history.add(point.clone());
        }
    }
    Ok(())
}

fn add(
    bench: &mut Bench<'_>,
    history: &mut History,
    merges: &[Merge],
    revisions: &[String],
) -> Result<()> {
    for revision in revisions {
        let revision = git::commit(bench.parent, bench.root, revision)?;
        let merge = merges.iter().find(|merge| merge.revision == revision);
        let merge = merge.ok_or_else(|| format!("{revision} is no merge of the branch"))?;
        history.add(bench.count(merge)?);
    }
    Ok(())
}

fn night(
    bench: &mut Bench<'_>,
    history: &mut History,
    merges: &[Merge],
    most: usize,
) -> Result<()> {
    let Some(newest) = merges.last() else {
        return Ok(());
    };
    if history
        .get(newest.number)
        .is_none_or(|point| point.cases().is_none())
    {
        let point = bench.count(newest)?;
        history.add(point);
    }
    let Some(before) = history
        .before(newest.number)
        .map(|point| point.merge.number)
    else {
        eprintln!("passes: it is the first point");
        return Ok(());
    };
    let moves = match (history.get(before), history.get(newest.number)) {
        (Some(before), Some(newest)) => moved(before, newest).len(),
        _ => 0,
    };
    eprintln!("passes: {moves} cases moved since the point before");
    let counted = search(history, (before, newest.number), merges, most, |merge| {
        bench.count(merge)
    })?;
    eprintln!("passes: {counted} merges between were counted");
    Ok(())
}
