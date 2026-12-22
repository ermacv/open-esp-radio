//! `cargo regdb <db.txt> <revision>`: compares the regulatory domains' data
//! (`protocols/radio/regulatory/facts/domains.toml`) with a wireless-regdb
//! `db.txt`, or with `--write` takes it from there.
#![expect(
    clippy::print_stdout,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::print_stderr,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![forbid(unsafe_code)]

use clap::Parser as _;
use oer_build_regulatory_generate::Domains;
use std::{path::Path, process::ExitCode};

#[derive(clap::Parser)]
#[command(name = "cargo regdb")]
struct Cli {
    /// The database.
    #[arg(value_name = "db.txt")]
    db: String,
    /// The commit `db.txt` is of.
    revision: String,
    /// Write the listed countries' rules into the data file.
    #[arg(long)]
    write: bool,
}

/// The data file, from this crate's place in the checkout.
const DATA: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../protocols/radio/regulatory/facts/domains.toml"
);

fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(error) => {
            // The refused command line exits 2; one whose refusal could not
            // be written says that instead.
            return match error.print() {
                Ok(()) => ExitCode::from(2),
                Err(_) => ExitCode::FAILURE,
            };
        }
    };
    match run(&cli) {
        Ok(said) => {
            println!("{said}");
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: &Cli) -> Result<&'static str, String> {
    let read =
        |path: &str| std::fs::read_to_string(path).map_err(|error| format!("{path}: {error}"));
    let held = Domains::parse(&read(DATA)?).map_err(|error| format!("{DATA}: {error}"))?;
    let taken = held
        .taken_from(&read(&cli.db)?, &cli.revision)
        .map_err(|error| format!("{}: {error}", cli.db))?;
    if cli.write {
        let text = taken.print().map_err(|error| error.to_string())?;
        std::fs::write(Path::new(DATA), text).map_err(|error| format!("{DATA}: {error}"))?;
        return Ok("written");
    }
    if taken == held {
        Ok("the data is the database's")
    } else {
        Err("the data differs from the database; `--write` takes it from there".to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory as _;

    #[test]
    fn the_command_takes_the_database_and_its_revision() {
        Cli::command().debug_assert();
        let cli = Cli::try_parse_from(["regdb", "db.txt", "revision"]).unwrap();
        assert_eq!(
            (cli.db.as_str(), cli.revision.as_str(), cli.write),
            ("db.txt", "revision", false)
        );
        assert!(Cli::try_parse_from(["regdb", "db.txt"]).is_err());
    }
}
