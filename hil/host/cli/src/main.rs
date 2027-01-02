//! `cargo hil`: the HIL scenarios are the workspace packages whose metadata
//! says `[package.metadata.open-radio] hil-scenario = true`; their names
//! drop the `oer-hil-scenarios-` prefix. `list` prints them, `run NAME`
//! builds and runs that scenario's program with the arguments that follow.
//! It asks the program first which runs the chosen cases need, one for each build that they are for,
//! prints that plan before anything is leased, and makes one run after another; without `--features` that is every
//! build that the scenario declares. The tool knows no scenario, image or result: the program's own exit code
//! is its verdict (0 passed, 1 failed, 2 not judged or skipped, 3 the scenario is wrong), of several the worst. The program runs in a
//! process group the tool owns: a signal to the tool stops the group, with
//! the grace of a tool that ends a stand session
//! ([`oer_lab_access::laboratory::ENDS_A_SESSION`]), and the group
//! dies with the tool however it ends ([`oer_hil_host_cli::owned`]).
#![forbid(unsafe_code)]

use std::process::ExitCode;

use oer_host_os_process::{Parent, Program};

use clap::{Parser, Subcommand};

mod plan;
mod scenarios;

#[derive(Parser)]
#[command(name = "cargo hil", about = "List and run the HIL scenarios")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Print every scenario with its description.
    List,
    /// Build and run one scenario's program; ARGUMENTS go to it (`--help`
    /// shows its own).
    Run {
        scenario: String,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        arguments: Vec<String>,
    },
}

fn main() -> oer_host_os_process::stub::Role<ExitCode> {
    oer_host_os_process::route(hil)
}

fn hil(parent: Parent) -> ExitCode {
    match run(parent, Cli::parse()) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::from(2)
        }
    }
}

fn run(parent: Parent, cli: Cli) -> scenarios::Result<ExitCode> {
    let _signals = oer_host_os_process::install_signal_handlers()?;
    let root = oer_build_repository_checkout::Checkout::discover("cargo hil")?.root;
    let found = scenarios::discover(&scenarios::metadata(parent, &root)?)?;
    match cli.command {
        Command::List => {
            for scenario in &found {
                println!("{:<24} {}", scenario.name, scenario.description);
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Run {
            scenario,
            arguments,
        } => {
            let scenario = scenarios::find(&found, &scenario)?;
            let program = Scenarios {
                parent,
                root: &root,
                package: &scenario.package,
            };
            // What only prints has no plan.
            let prints = ["--list", "--help", "-h"];
            if arguments.iter().any(|one| prints.contains(&one.as_str())) {
                let ran = program.runs(&arguments)?;
                return Ok(ran.code);
            }
            let steps = plan::read(&program.plan(&arguments)?)?;
            print!("{}", plan::told(&steps));
            let mut worst = None;
            for step in 1..=steps.len() {
                let mut arguments = arguments.clone();
                arguments.extend(["--step".to_owned(), step.to_string()]);
                if steps.len() > 1 {
                    println!("run {step} of {}", steps.len());
                }
                let ran = program.runs(&arguments)?;
                let ill = plan::rank(ran.status.code());
                if worst.is_none_or(|(worst, _)| ill > worst) {
                    worst = Some((ill, ran.code));
                }
                if oer_host_os_process::cancellation_requested() {
                    break;
                }
            }
            Ok(worst.map_or(ExitCode::from(2), |(_, code)| code))
        }
    }
}

/// The program of one scenario, which Cargo builds and runs.
struct Scenarios<'a> {
    parent: Parent,
    root: &'a std::path::Path,
    package: &'a str,
}

/// How long the program may take to say its plan, once it is built.
const PLAN_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

impl Scenarios<'_> {
    fn cargo(&self, command: &str) -> Program {
        let mut program = Program::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
        program
            .current_dir(self.root)
            .args([command, "--profile", "tools", "-p", self.package]);
        program
    }

    /// Run `command` to its end. A stopped scenario finishes its session: it ends its
    /// operations, brings the board back and releases its lease.
    fn ends(&self, command: &mut Program) -> scenarios::Result<oer_hil_host_cli::Ran> {
        let grace = oer_lab_access::laboratory::ENDS_A_SESSION;
        let ran = oer_hil_host_cli::owned(self.parent, command, grace)?;
        if let Some(note) = &ran.note {
            eprintln!("{note}");
        }
        Ok(ran)
    }

    fn runs(&self, arguments: &[String]) -> scenarios::Result<oer_hil_host_cli::Ran> {
        self.ends(self.cargo("run").arg("--").args(arguments))
    }

    /// What the program says of `arguments`: the build is seen, and its words are taken.
    fn plan(&self, arguments: &[String]) -> scenarios::Result<String> {
        if !self.ends(&mut self.cargo("build"))?.status.success() {
            return Err("the scenario's program does not build".into());
        }
        let mut asks = self.cargo("run");
        asks.args(["--quiet", "--"]).args(arguments).arg("--plan");
        let said = oer_host_os_process::output(self.parent, &mut asks, PLAN_WAIT)?;
        if !said.status.success() {
            let why = String::from_utf8_lossy(&said.stderr);
            return Err(why.trim().trim_start_matches("error: ").to_owned().into());
        }
        Ok(String::from_utf8(said.stdout)?)
    }
}
