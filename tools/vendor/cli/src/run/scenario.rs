//! Build the chip's typed vendor scenarios and forward their arguments.
use crate::Result;
use oer_tools_os_process as process;
use oer_tools_repository_checkout::Checkout;
use std::ffi::OsString;

pub fn run(ctx: &Checkout, chip: &str, args: &[OsString]) -> Result<std::process::ExitCode> {
    let chip = oer_tools_pins_artifacts::artifacts::project::Project::new(&ctx.root, chip)?;
    let scenarios = chip.scenarios();
    if !ctx.root.join(chip.scenarios_directory()).is_dir() {
        return Err(format!("no vendor scenarios for chip {}", chip.name()).into());
    }
    let Some((scenario, rest)) = args.split_first() else {
        return Err("select a scenario, for example `gain`".into());
    };
    let package = scenarios.entry.as_str();
    let binary = scenarios.binary.as_str();
    super::phase::timed("build vendor scenarios", || -> Result<()> {
        process::run(oer_tools_repository_toolchain::cargo_in(&ctx.root).args([
            "build",
            "--locked",
            "--profile",
            oer_tools_repository_toolchain::workspace::PROFILE,
            "-p",
            package,
            "--bin",
            binary,
        ]))?;
        Ok(())
    })?;
    let mut command = ctx.command(oer_tools_repository_toolchain::workspace::binary(
        &ctx.root, binary,
    ));
    command.arg(scenario).args(rest);
    let label = format!("scenario {}", scenario.to_string_lossy());
    super::phase::timed(&label, || {
        // The scenario has nothing of its own to end: the lowest rung.
        let mut child = process::owned::Child::spawn(&mut command)?;
        let outcome = child.wait_or_end(process::deadline::Deadline::never())?;
        if let Some(process::ending::Ending::Killed { grace, .. }) = outcome.ending() {
            eprintln!(
                "vendor-check: the scenario did not end within its grace of {} s and was killed",
                grace.duration().as_secs()
            );
        }
        Ok(process::exit_code(outcome.status()))
    })
}
