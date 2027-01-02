//! `cargo interop`: our station and our access point against `hostapd` and `wpa_supplicant`, over the simulated radios of this
//! computer's kernel. See the README.
#![forbid(unsafe_code)]

mod air;
mod cases;
mod hwsim;
mod names;
mod native;
mod numbers;
mod seal;
mod space;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use clap::{CommandFactory as _, Parser, Subcommand, ValueEnum as _};

use cases::{Case, Exchange, Outcome, Role};

/// Our station and our access point against hostapd and wpa_supplicant over a simulated air.
#[derive(Parser)]
struct Arguments {
    #[command(subcommand)]
    inside: Option<Inside>,
    /// The exchanges; every one when none is given.
    exchanges: Vec<Exchange>,
    /// The role that is ours; both when it is not given.
    #[arg(long)]
    role: Option<Role>,
    /// Only the runs that nothing disturbs.
    #[arg(long)]
    undisturbed: bool,
    /// How many runs go side by side.
    #[arg(long, default_value_t = 6)]
    jobs: usize,
}

#[derive(Subcommand)]
enum Inside {
    /// One run, in a space of its own: the tool starts itself so.
    #[command(hide = true)]
    Inside {
        case: String,
        number: u32,
        directory: PathBuf,
    },
}

/// What a run may take beside its own script.
const MOST: Duration = Duration::from_secs(40);

fn main() -> ExitCode {
    if oer_host_os_command_line::requested() {
        let tree = oer_host_os_command_line::command_tree(
            &Arguments::command(),
            &[String::from("interop")],
        );
        return match oer_host_os_command_line::json(&tree) {
            Ok(text) => {
                println!("{text}");
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("interop: {error}");
                ExitCode::FAILURE
            }
        };
    }
    let arguments = Arguments::parse();
    let result = match arguments.inside {
        Some(Inside::Inside {
            case,
            number,
            directory,
        }) => inside(&case, number, &directory),
        None => every(&arguments),
    };
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(why) => {
            eprintln!("interop: {why}");
            ExitCode::from(2)
        }
    }
}

/// The run of `case`: its outcome goes to the directory, for who started it.
fn inside(case: &str, number: u32, directory: &Path) -> Result<bool, String> {
    let case: Case = serde_json::from_str(case).map_err(|error| error.to_string())?;
    let outcome = cases::runs(case, number, directory)?;
    let text = serde_json::to_string_pretty(&outcome).map_err(|error| error.to_string())?;
    std::fs::write(directory.join("outcome.json"), text).map_err(|error| error.to_string())?;
    Ok(true)
}

/// The number of the space of the run `number` of the tool whose process is `tool`: it names the radio, and the processes of the
/// space are counted from it. No two that are near in time have the same, whoever else runs the tool.
fn space_of(tool: u32, number: u32) -> u32 {
    /// So many processes a run has at the most.
    const PROCESSES: u32 = 100;
    /// Above the numbers of a young space, and below the most of a computer.
    const FIRST: u32 = 1_000;
    const SPACES: u32 = 40_000;
    let space = tool.wrapping_mul(401).wrapping_add(number) % SPACES;
    space.saturating_mul(PROCESSES).saturating_add(FIRST)
}

/// The runs of this tool, each in a directory and by a name of its own.
struct Runs {
    root: PathBuf,
    next: AtomicU32,
}

impl Runs {
    /// Run `case` in a space of its own, and read what it showed.
    fn runs(&self, case: Case) -> Result<(Outcome, PathBuf), String> {
        let number = self.next.fetch_add(1, Ordering::SeqCst);
        let directory = self.root.join(number.to_string());
        std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
        let number = space_of(std::process::id(), number).to_string();
        let text = serde_json::to_string(&case).map_err(|error| error.to_string())?;
        let place = directory.to_str().ok_or("the checkout's path is no text")?;
        let mut child = space::inside(&["inside", &text, &number, place])?
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|error| format!("unshare: {error}"))?;
        let begun = Instant::now();
        let status = loop {
            if let Some(status) = child.try_wait().map_err(|error| error.to_string())? {
                break status;
            }
            if begun.elapsed() > MOST {
                drop(child.kill());
                drop(child.wait());
                return Err(format!("the run has no end; see {place}"));
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        if !status.success() {
            let mut said = String::new();
            if let Some(mut errors) = child.stderr.take() {
                drop(std::io::Read::read_to_string(&mut errors, &mut said));
            }
            return Err(format!("{} (see {place})", said.trim()));
        }
        let text = std::fs::read_to_string(directory.join("outcome.json"))
            .map_err(|error| error.to_string())?;
        let outcome = serde_json::from_str(&text).map_err(|error| error.to_string())?;
        Ok((outcome, directory))
    }

    /// Run `case` and say what is wrong with it: its outcome, and whether it was right. One that was not is run once more, alone
    /// of its kind: told is both.
    fn judged(&self, case: Case) -> (Option<Outcome>, bool) {
        let once = || match self.runs(case) {
            Ok((outcome, directory)) => {
                let wrong = cases::judges(case, &outcome);
                (Some(outcome), wrong, directory.display().to_string())
            }
            Err(why) => (None, vec![why], String::new()),
        };
        let (outcome, wrong, place) = once();
        if wrong.is_empty() {
            let beside = outcome
                .as_ref()
                .and_then(|outcome| cases::beside(case, outcome));
            let beside = beside.map_or_else(String::new, |beside| format!("  ({beside})"));
            println!("right  {case}{beside}");
            return (outcome, true);
        }
        let (_, again, second) = once();
        let mut text = format!("WRONG  {case}\n  {} ({place})", wrong.join("\n  "));
        if again.is_empty() {
            text.push_str(&format!("\n  and right as it was run again ({second})"));
        } else {
            text.push_str(&format!("\n  again: {} ({second})", again.join("\n  ")));
        }
        println!("{text}");
        (outcome, false)
    }
}

/// Run `cases`, so many at a time: each with its outcome, and whether all were right.
fn beside(runs: &Runs, cases: &[Case], jobs: usize) -> (Vec<(Case, Outcome)>, usize) {
    let next = AtomicU32::new(0);
    let outcomes = Mutex::new((Vec::new(), 0_usize));
    std::thread::scope(|scope| {
        for _ in 0..jobs.clamp(1, cases.len().max(1)) {
            scope.spawn(|| {
                while let Some(case) = usize::try_from(next.fetch_add(1, Ordering::SeqCst))
                    .ok()
                    .and_then(|at| cases.get(at))
                {
                    let (outcome, right) = runs.judged(*case);
                    let mut outcomes = outcomes.lock().unwrap_or_else(PoisonError::into_inner);
                    outcomes.0.extend(outcome.map(|outcome| (*case, outcome)));
                    outcomes.1 = outcomes.1.saturating_add(usize::from(!right));
                }
            });
        }
    });
    outcomes
        .into_inner()
        .unwrap_or_else(PoisonError::into_inner)
}

/// The first line that `program` says of its version.
fn version(program: &Path, argument: &str) -> String {
    let output = std::process::Command::new(program).arg(argument).output();
    let said = output.map(|output| [output.stdout, output.stderr].concat());
    let said = said.map(|said| String::from_utf8_lossy(&said).into_owned());
    said.ok()
        .and_then(|said| said.lines().next().map(str::to_owned))
        .unwrap_or_else(|| format!("{} is not there", program.display()))
}

fn every(arguments: &Arguments) -> Result<bool, String> {
    let root = oer_build_repository_checkout::built_root()
        .join("target/interop")
        .join(std::process::id().to_string());
    println!("{}", version(&cases::laboratorys_hostapd()?, "-v"));
    println!("{}", version(Path::new("wpa_supplicant"), "-v"));
    let runs = Runs {
        root,
        next: AtomicU32::new(0),
    };
    let exchanges = match arguments.exchanges.as_slice() {
        [] => Exchange::value_variants(),
        named => named,
    };
    let roles = match &arguments.role {
        Some(role) => core::slice::from_ref(role),
        None => Role::value_variants(),
    };
    let undisturbed: Vec<Case> = exchanges
        .iter()
        .flat_map(|exchange| {
            roles.iter().map(|role| Case {
                exchange: *exchange,
                role: *role,
                trouble: None,
            })
        })
        .collect();
    let (outcomes, mut wrong) = beside(&runs, &undisturbed, arguments.jobs);
    let mut count = undisturbed.len();
    if !arguments.undisturbed {
        let disturbed: Vec<Case> = outcomes
            .iter()
            .flat_map(|(case, outcome)| cases::disturbed(*case, outcome))
            .collect();
        count = count.saturating_add(disturbed.len());
        wrong = wrong.saturating_add(beside(&runs, &disturbed, arguments.jobs).1);
    }
    println!("{} of {count} runs were right", count.saturating_sub(wrong));
    Ok(wrong == 0)
}
